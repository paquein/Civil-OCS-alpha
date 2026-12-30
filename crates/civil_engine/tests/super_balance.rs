// SPDX-License-Identifier: GPL-3.0-or-later
//! The balance choices a superelevation file stores (task #2346, design in
//! docs/super-balance-design.md): the file format, the engine entry points,
//! what each decision does, and the history save that writes them.

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::balance::{
    balance_alignment, balance_and_fix_with, calculate_balanced, calculate_balanced_file, plain_fallbacks_file, BalanceChoices, BalanceCurve, BalanceSettings,
    CurveDirection, CurveSel, CurveStatus, PairOutcome, PairSel,
};
use civil_engine::history;
use civil_engine::project::Project;
use civil_engine::superelevation::{
    calculate, calculate_file, BalanceMode, BalancePlan, CurveChoice, CurveOverride, PairChoice, PairFix, SuperFile, SuperFormula, SuperelevationSettings,
};
use civil_engine::test_support::TempDir;
use civil_engine::Point;

/// A 45° R 200 fillet's tangent length.
fn t45() -> f64 {
    200.0 * std::f64::consts::FRAC_PI_8.tan()
}

/// North 500 m, then two 45° R 200 curves `tangent` m apart, then 300 m
/// straight. `first` and `second` are +1 for a right turn, -1 for a left.
/// Overlap of the two transitions is 86.39 − `tangent` (balance defaults).
fn two_data(first: f64, second: f64, tangent: f64) -> AlignmentData {
    let d = 2.0 * t45() + tangent;
    let a1 = first * std::f64::consts::FRAC_PI_4;
    let a2 = a1 + second * std::f64::consts::FRAC_PI_4;
    let (n2, e2) = (500.0 + d * a1.cos(), d * a1.sin());
    let pis = [
        Pi::new(Point::new(0.0, 0.0), None),
        Pi::new(Point::new(500.0, 0.0), Some(200.0)),
        Pi::new(Point::new(n2, e2), Some(200.0)),
        Pi::new(Point::new(n2 + 300.0 * a2.cos(), e2 + 300.0 * a2.sin()), None),
    ];
    AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }
}

fn two_curves(first: f64, second: f64, tangent: f64) -> Alignment {
    Alignment::new(&two_data(first, second, tangent)).unwrap()
}

/// Three right-hand 45° R 200 curves `gap` m apart.
fn three_curves(gap: f64) -> Alignment {
    let k = t45();
    let mut pis = vec![Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), Some(200.0))];
    let (mut n, mut e) = (500.0, 0.0);
    let d = 2.0 * k + gap;
    for i in 1..3 {
        let ang = std::f64::consts::FRAC_PI_4 * i as f64;
        n += d * ang.cos();
        e += d * ang.sin();
        pis.push(Pi::new(Point::new(n, e), Some(200.0)));
    }
    pis.push(Pi::new(Point::new(n + 300.0 * 1.0, e + 300.0), None));
    Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
}

fn starts(a: &Alignment) -> Vec<f64> {
    civil_engine::balance::alignment_curve_info(a).iter().map(|c| c.start).collect()
}

fn on(plan: BalancePlan) -> SuperFile {
    SuperFile { balance: true, plan, ..Default::default() }
}

fn full_file() -> SuperFile {
    SuperFile {
        settings: SuperelevationSettings { e_max: 8.0, ..Default::default() },
        overrides: vec![CurveOverride { curve_start: 12.5, e_design: Some(5.0), ..Default::default() }],
        formula: Some(SuperFormula::Method5),
        balance: true,
        plan: BalancePlan {
            settings: Some(BalanceSettings { pct_min: 70.0, direct_overlap_min: 10.0, ..Default::default() }),
            whole_metre: true,
            reduce_pct: Some(10.0),
            mode: BalanceMode::Manual,
            curves: vec![CurveChoice { curve_start: 500.0, pct_in: Some(71.0), pct_out: None }, CurveChoice { curve_start: 900.0, ..Default::default() }],
            pairs: vec![PairChoice { first_start: 500.0, second_start: 900.0, fix: PairFix::DirectRotation, forced: true }],
        },
    }
}

// --- the file ---

#[test]
fn old_files_load_and_a_file_without_choices_is_written_as_before() {
    let bare = serde_json::to_string(&SuperelevationSettings::default()).unwrap();
    let f: SuperFile = serde_json::from_str(&bare).unwrap();
    assert_eq!(f, SuperFile::default());
    assert_eq!(serde_json::to_string(&f).unwrap(), bare);
    let old = r#"{"settings":{},"overrides":[],"formula":"method5","balance":true}"#;
    let f: SuperFile = serde_json::from_str(old).unwrap();
    assert!(f.balance && f.plan.is_empty() && f.plan.mode == BalanceMode::Auto);
    let text = serde_json::to_string(&f).unwrap();
    assert!(!text.contains("curve_choices") && !text.contains("balance_mode") && !text.contains("whole_metre"), "{text}");
}

#[test]
fn a_file_with_every_field_round_trips_and_a_settings_rewrite_keeps_all_of_them() {
    let f = full_file();
    let back: SuperFile = serde_json::from_str(&serde_json::to_string_pretty(&f).unwrap()).unwrap();
    assert_eq!(back, f);
    // The helper RD_SUPERELEV's save uses: new settings, everything else kept.
    let s = SuperelevationSettings { design_speed_kmh: 60.0, ..Default::default() };
    let g = f.with_settings(s.clone());
    assert_eq!(g.settings, s);
    assert_eq!(SuperFile { settings: f.settings.clone(), ..g }, f);
}

// --- the arithmetic ---

fn bc(dir: CurveDirection, pc: f64, pt: f64) -> BalanceCurve {
    BalanceCurve { dir, pc, pt, se: 6.0, runoff: 40.0, spiral: false }
}

#[test]
fn reduce_scales_the_runoffs_after_the_search_and_recomputes_the_runouts_from_the_crown() {
    let s = BalanceSettings::default();
    let one = [bc(CurveDirection::Right, 100.0, 300.0)];
    let plain = balance_and_fix_with(&one, &s, &BalanceChoices::default()).unwrap();
    let red = balance_and_fix_with(&one, &s, &BalanceChoices { reduce_pct: Some(10.0), ..Default::default() }).unwrap();
    let (CurveStatus::Balanced(p), CurveStatus::Balanced(r)) = (&plain.curves[0], &red.curves[0]) else { panic!() };
    // 40 m runoff, 6% Se, 2% crown: runout 13.33; reduced by 10%: 36 m, 12.00.
    assert_eq!((p.roff_in, p.rout_in), (40.0, 13.33));
    assert_eq!((r.roff_in, r.roff_out, r.rout_in, r.rout_out), (36.0, 36.0, 12.0, 12.0));
    // The search ran on the unreduced runoff: same percent, then reduced.
    assert_eq!((r.pct_in, r.pct_out), (p.pct_in, p.pct_out));
    assert!((r.begin - (100.0 - 36.0 * r.pct_in / 100.0 - 12.0)).abs() < 1e-9);
}

#[test]
fn a_typed_percent_is_held_while_the_other_end_searches() {
    let s = BalanceSettings::default();
    let one = [bc(CurveDirection::Right, 100.0, 300.0)];
    let sel = |pi, po| BalanceChoices { curves: vec![Some(CurveSel { balanced: true, pct_in: pi, pct_out: po })], ..Default::default() };
    let both = balance_and_fix_with(&one, &s, &sel(Some(50.0), Some(40.0))).unwrap();
    let CurveStatus::Balanced(b) = &both.curves[0] else { panic!() };
    assert_eq!((b.pct_in, b.pct_out), (50.0, 40.0));
    let half = balance_and_fix_with(&one, &s, &sel(Some(50.0), None)).unwrap();
    let CurveStatus::Balanced(h) = &half.curves[0] else { panic!() };
    assert_eq!((h.pct_in, h.pct_out), (50.0, 66.66));
}

#[test]
fn a_forced_direct_rotation_below_the_minimum_works_and_is_refused_when_the_full_points_meet() {
    let a = two_curves(1.0, -1.0, 80.0); // overlap 6.39 m, below the 15 m rule
    let sup = SuperelevationSettings::default();
    let auto = on(BalancePlan::default());
    let pf = plain_fallbacks_file(&a, &auto).unwrap();
    assert_eq!(pf.balance.pairs[0].outcome, PairOutcome::Skipped);
    assert!(pf.fallback.iter().all(|f| f.is_some()), "auto: both curves go plain");
    let st = starts(&a);
    let plan = BalancePlan { pairs: vec![PairChoice { first_start: st[0], second_start: st[1], fix: PairFix::DirectRotation, forced: true }], ..Default::default() };
    let forced = plain_fallbacks_file(&a, &on(plan.clone())).unwrap();
    assert_eq!(forced.balance.pairs[0].outcome, PairOutcome::FixedDirectRotation);
    assert!(forced.fallback.iter().all(|f| f.is_none()));
    assert!(forced.notes.iter().any(|n| n.contains("forced") && n.contains("6.39")), "{:?}", forced.notes);
    let (rows, w) = calculate_file(&a, &on(plan.clone()));
    assert!(rows[0].direct_exit && rows[1].direct_entry);
    assert!(w.iter().all(|x| !x.contains("transitions overlap")), "{w:?}");
    // Not forced: the VB rule still says no.
    let mut unforced = plan;
    unforced.pairs[0].forced = false;
    assert_eq!(plain_fallbacks_file(&a, &on(unforced)).unwrap().balance.pairs[0].outcome, PairOutcome::Skipped);
    let _ = sup;
    // Forcing cannot help when the two full-Se points meet (100 % outside both ends, no tangent).
    let two = [bc(CurveDirection::Right, 0.0, 100.0), bc(CurveDirection::Left, 100.0, 200.0)];
    let ch = BalanceChoices {
        curves: vec![Some(CurveSel { balanced: true, pct_in: Some(100.0), pct_out: Some(100.0) }); 2],
        pairs: vec![Some(PairSel::DirectRotation { forced: true })],
        ..Default::default()
    };
    let r = balance_and_fix_with(&two, &BalanceSettings::default(), &ch).unwrap();
    assert!(matches!(r.pairs[0].outcome, PairOutcome::Refused(_)), "{:?}", r.pairs[0].outcome);
}

// --- auto and manual ---

#[test]
fn a_file_without_choices_balances_as_before() {
    for (f, s, t) in [(1.0, -1.0, 20.0), (1.0, 1.0, 30.0), (1.0, -1.0, 80.0), (1.0, 1.0, 100.0)] {
        let a = two_curves(f, s, t);
        let sup = SuperelevationSettings::default();
        let want = calculate_balanced(&a, &sup);
        let file = SuperFile { settings: sup, balance: true, ..Default::default() };
        assert_eq!(calculate_file(&a, &file), want);
        assert_eq!(calculate_balanced_file(&a, &file), want);
    }
}

#[test]
fn in_manual_mode_a_curve_without_a_choice_stays_plain() {
    let a = two_curves(1.0, -1.0, 150.0);
    let st = starts(&a);
    let plan = BalancePlan { mode: BalanceMode::Manual, curves: vec![CurveChoice { curve_start: st[0], ..Default::default() }], ..Default::default() };
    let file = on(plan);
    let (rows, w) = calculate_file(&a, &file);
    let (plain, _) = calculate(&a, &file.settings);
    let (auto, _) = calculate_file(&a, &on(BalancePlan::default()));
    assert_eq!(rows[0], auto[0], "the chosen curve is balanced");
    assert_eq!(rows[1], plain[1], "the other stays plain");
    assert!(w.iter().any(|x| x.contains("1 curve is not balanced in this file")), "{w:?}");
    // A curve added later is plain too: no choice for it.
}

#[test]
fn in_manual_mode_a_clash_stays_listed_and_both_balanced_rows_are_kept() {
    let a = two_curves(1.0, -1.0, 80.0); // a clash the rules leave alone
    let st = starts(&a);
    let both = |mode| BalancePlan { mode, curves: st.iter().map(|&s| CurveChoice { curve_start: s, ..Default::default() }).collect(), ..Default::default() };
    // Auto: the clash sends both curves plain.
    let (auto_rows, _) = calculate_file(&a, &on(both(BalanceMode::Auto)));
    let (plain, _) = calculate(&a, &SuperelevationSettings::default());
    assert_eq!(auto_rows, plain);
    // Manual: the user's balanced rows stay, overlapping, with a warning.
    let manual = on(both(BalanceMode::Manual));
    let pf = plain_fallbacks_file(&a, &manual).unwrap();
    assert_eq!(pf.unresolved, vec![0]);
    assert!(pf.fallback.iter().all(|f| f.is_none()));
    let (rows, w) = calculate_file(&a, &manual);
    assert_ne!(rows, plain);
    assert!(w.iter().any(|x| x.contains("not resolved")), "{w:?}");
    assert!(w.iter().any(|x| x.contains("transitions overlap")), "{w:?}");
    // The window and the corridor read the same function: same rows.
    assert_eq!(calculate_balanced_file(&a, &manual).0, rows);
    // Leave is the explicit "plain rows" for the pair, in either mode.
    let mut left = both(BalanceMode::Manual);
    left.pairs.push(PairChoice { first_start: st[0], second_start: st[1], fix: PairFix::Leave, forced: false });
    assert_eq!(calculate_file(&a, &on(left)).0, plain);
}

#[test]
fn a_pair_fix_that_cannot_apply_is_dropped_with_a_warning_and_kept() {
    let a = two_curves(1.0, -1.0, 20.0);
    let st = starts(&a);
    let plan = BalancePlan { pairs: vec![PairChoice { first_start: st[0], second_start: st[1], fix: PairFix::ShareTangent, forced: false }], ..Default::default() };
    let pf = plain_fallbacks_file(&a, &on(plan)).unwrap();
    assert_eq!(pf.plan.orphan_pairs, vec![0]);
    assert!(pf.notes.iter().any(|n| n.contains("turn opposite ways")), "{:?}", pf.notes);
    // Auto still fixes the pair.
    assert_eq!(pf.balance.pairs[0].outcome, PairOutcome::FixedDirectRotation);
}

// --- keys ---

#[test]
fn choices_match_within_half_a_metre_and_the_rest_are_listed_not_dropped() {
    let a = two_curves(1.0, -1.0, 150.0);
    let st = starts(&a);
    let typed = |d: f64| on(BalancePlan { curves: vec![CurveChoice { curve_start: st[0] + d, pct_in: Some(70.0), pct_out: Some(70.0) }], ..Default::default() });
    let pct = |f: &SuperFile| match &plain_fallbacks_file(&a, f).unwrap().balance.curves[0] {
        CurveStatus::Balanced(b) => (b.pct_in, b.pct_out),
        _ => panic!(),
    };
    assert_eq!(pct(&typed(0.4)), (70.0, 70.0));
    let moved = plain_fallbacks_file(&a, &typed(0.6)).unwrap();
    assert_eq!(moved.plan.orphan_curves, vec![0]);
    assert!(moved.notes.iter().any(|n| n.contains("no longer matches a curve") && n.contains("kept in the file")), "{:?}", moved.notes);
    assert_ne!(pct(&typed(0.6)), (70.0, 70.0));
    // A pair whose curves have a third between them is not applied.
    let c3 = three_curves(60.0);
    let s3 = starts(&c3);
    let plan = BalancePlan { pairs: vec![PairChoice { first_start: s3[0], second_start: s3[2], fix: PairFix::ShareTangent, forced: false }], ..Default::default() };
    let r = plain_fallbacks_file(&c3, &on(plan)).unwrap();
    assert_eq!(r.plan.orphan_pairs, vec![0]);
    assert!(r.notes.iter().any(|n| n.contains("not neighbours")), "{:?}", r.notes);
    // A choice for a pair that no longer clashes is kept and inert.
    let far = two_curves(1.0, 1.0, 150.0);
    let sf = starts(&far);
    let plan = BalancePlan { pairs: vec![PairChoice { first_start: sf[0], second_start: sf[1], fix: PairFix::ShareTangent, forced: false }], ..Default::default() };
    let r = plain_fallbacks_file(&far, &on(plan)).unwrap();
    assert!(r.notes.iter().any(|n| n.contains("no longer clash")), "{:?}", r.notes);
}

#[test]
fn a_hand_override_wins_over_a_choice_for_the_cell_it_pins() {
    let a = two_curves(1.0, -1.0, 150.0);
    let st = starts(&a);
    let plan = |p: f64| BalancePlan { curves: vec![CurveChoice { curve_start: st[0], pct_in: Some(p), pct_out: Some(p) }], ..Default::default() };
    let pinned = |p: f64| {
        let mut f = on(plan(p));
        let rows = calculate_file(&a, &f).0;
        let mut stations = [None; 8];
        stations[0] = Some(rows[0].begin_normal_crown - 3.0);
        f.overrides.push(CurveOverride { curve_start: st[0], stations, e_design: None });
        f
    };
    let (r70, _) = calculate_file(&a, &pinned(70.0));
    let (r80, _) = calculate_file(&a, &on(plan(80.0)));
    let (n70, _) = calculate_file(&a, &on(plan(70.0)));
    assert!(r70[0].overridden[0]);
    assert_eq!(r70[0].begin_normal_crown, n70[0].begin_normal_crown - 3.0);
    // The choice re-balances the other stations.
    assert_ne!(n70[0].begin_full_super, r80[0].begin_full_super);
    assert_eq!(r70[0].begin_full_super, n70[0].begin_full_super);
}

#[test]
fn choices_do_nothing_with_the_balance_off_and_the_rows_say_so() {
    let a = two_curves(1.0, -1.0, 150.0);
    let st = starts(&a);
    let f = SuperFile { balance: false, plan: BalancePlan { curves: vec![CurveChoice { curve_start: st[0], ..Default::default() }], ..Default::default() }, ..Default::default() };
    let (rows, w) = calculate_file(&a, &f);
    assert_eq!(rows, calculate(&a, &f.settings).0);
    assert!(w.iter().any(|x| x.contains("ignored while the balance is off")), "{w:?}");
}

#[test]
fn the_window_inputs_agree_with_the_balance_alignment_wrapper() {
    // balance_alignment is balance_alignment_with and no choices.
    let a = two_curves(1.0, -1.0, 20.0);
    let sup = SuperelevationSettings::default();
    let w = balance_alignment(&a, &sup, &BalanceSettings::default(), false).unwrap();
    let f = on(BalancePlan::default());
    assert_eq!(plain_fallbacks_file(&a, &f).unwrap().balance, w);
}

// --- the save ---

fn project(tag: &str) -> (TempDir, Project, AlignmentData) {
    let root = TempDir::new(tag);
    let p = Project::new("P", root.path().join("proj"));
    let data = two_data(1.0, -1.0, 20.0);
    p.save_alignment(&data).unwrap();
    let corridor = |name: &str, alignment: &str, target: Option<&str>| {
        let mut v = serde_json::json!({ "name": name, "alignment": alignment, "profile": "FG", "assembly": "Road", "frequency": 10.0 });
        if let Some(t) = target {
            v["targets"] = serde_json::json!([{ "point": "X", "alignment": t }]);
        }
        std::fs::create_dir_all(p.dir.join("corridor")).unwrap();
        std::fs::write(p.corridor_path(name), serde_json::to_string(&v).unwrap()).unwrap();
    };
    corridor("Own", "A", None);
    corridor("AsTarget", "B", Some("A"));
    corridor("Unrelated", "B", None);
    let stored = p.alignment_stored("A").unwrap();
    (root, p, stored)
}

fn write_super(p: &Project, f: &SuperFile) {
    std::fs::create_dir_all(p.super_path("A").parent().unwrap()).unwrap();
    std::fs::write(p.super_path("A"), serde_json::to_string_pretty(f).unwrap()).unwrap();
}

fn marked(p: &Project) -> Vec<String> {
    let mut v: Vec<String> = civil_engine::corridor_state::out_of_date(&p.dir).into_iter().map(|c| c.name).collect();
    v.sort();
    v
}

#[test]
fn apply_super_records_the_file_marks_the_corridors_that_use_the_alignment_and_restore_undoes_it() {
    let (_r, p, stored) = project("sb_apply");
    let a = Alignment::new(&stored).unwrap();
    let st = starts(&a);
    let new = SuperFile {
        balance: false, // the window's choices switch it on
        plan: BalancePlan { mode: BalanceMode::Manual, curves: vec![CurveChoice { curve_start: st[0], ..Default::default() }], ..Default::default() },
        ..Default::default()
    };
    assert!(!p.super_path("A").exists());
    let rec = history::apply_super(&p, "a", None, &stored, &new, "Superelevation window").unwrap();
    assert_eq!(rec.applied.name, "A");
    assert_eq!(rec.save.files.len(), 1);
    assert!(!rec.save.files[0].existed);
    assert!(history::finished(&p, &rec.save.id));
    assert_eq!(rec.save.alignments, vec!["A".to_string()]);
    let saved = p.read_super_file("A").unwrap().unwrap();
    assert!(saved.balance && saved.plan == new.plan && saved.formula == Some(SuperFormula::Method5));
    // Its own corridor and the one that targets it; not the unrelated one.
    assert_eq!(marked(&p), vec!["AsTarget".to_string(), "Own".to_string()]);
    let reason = civil_engine::corridor_state::out_of_date(&p.dir)[0].out_of_date.clone().unwrap();
    assert!(reason.contains("superelevation window"), "{reason}");
    // Restore removes a file that was not there.
    history::restore(&p, &rec.save.id).unwrap();
    assert!(!p.super_path("A").exists());
}

#[test]
fn apply_super_takes_what_the_window_owns_overrides_included_and_restore_puts_back_the_old_file() {
    let (_r, p, stored) = project("sb_owned");
    let mut old = full_file();
    old.plan = BalancePlan::default();
    old.overrides = vec![CurveOverride { curve_start: 500.0, e_design: Some(5.0), ..Default::default() }];
    write_super(&p, &old);
    let before = std::fs::read_to_string(p.super_path("A")).unwrap();
    let mut new = old.clone();
    new.overrides.clear(); // the window cleared them
    new.formula = None; // not the window's: ignored
    new.settings.design_speed_kmh = 60.0;
    new.plan = full_file().plan;
    let rec = history::apply_super(&p, "A", Some(&old), &stored, &new, "x").unwrap();
    assert!(rec.save.files[0].existed);
    let saved = p.read_super_file("A").unwrap().unwrap();
    assert!(saved.overrides.is_empty());
    assert_eq!((saved.settings.design_speed_kmh, saved.plan.clone()), (60.0, full_file().plan));
    history::restore(&p, &rec.save.id).unwrap();
    assert_eq!(std::fs::read_to_string(p.super_path("A")).unwrap(), before);
}

#[test]
fn apply_super_refuses_a_stale_copy_a_changed_alignment_and_an_unreadable_file() {
    let (_r, p, stored) = project("sb_stale");
    let old = SuperFile::default();
    write_super(&p, &old);
    let new = SuperFile { balance: true, ..Default::default() };
    // RD_SUPEREDIT wrote an override after the window opened.
    let mut other = old.clone();
    other.overrides.push(CurveOverride { curve_start: 500.0, e_design: Some(5.0), ..Default::default() });
    write_super(&p, &other);
    let e = history::apply_super(&p, "A", Some(&old), &stored, &new, "x").unwrap_err();
    assert!(e.contains("changed since the window opened") && e.contains("nothing was saved"), "{e}");
    assert_eq!(p.read_super_file("A").unwrap().unwrap(), other);
    assert!(history::saves(&p).is_empty() && marked(&p).is_empty());
    // The alignment changed.
    let mut moved = stored.clone();
    moved.sta_start = Some(100.0);
    let e = history::apply_super(&p, "A", Some(&other), &moved, &new, "x").unwrap_err();
    assert!(e.contains("Alignment 'A' changed"), "{e}");
    // An unreadable file.
    std::fs::write(p.super_path("A"), "{ not json").unwrap();
    let e = history::apply_super(&p, "A", Some(&other), &stored, &new, "x").unwrap_err();
    assert!(e.contains("Cannot read"), "{e}");
    assert_eq!(std::fs::read_to_string(p.super_path("A")).unwrap(), "{ not json");
    assert!(history::saves(&p).is_empty());
}

#[test]
fn a_corridor_built_from_the_saved_file_gets_the_window_rows() {
    // Both read the file through calculate_file: the saved rows are the rows
    // the window computes from the same decisions.
    let (_r, p, stored) = project("sb_same");
    let a = Alignment::new(&stored).unwrap();
    let st = starts(&a);
    let plan = BalancePlan { mode: BalanceMode::Manual, curves: st.iter().map(|&s| CurveChoice { curve_start: s, ..Default::default() }).collect(), ..Default::default() };
    let window = on(plan);
    history::apply_super(&p, "A", None, &stored, &window, "x").unwrap();
    let file = p.read_super_file("A").unwrap().unwrap();
    assert_eq!(calculate_file(&a, &file), calculate_file(&a, &SuperFile { formula: Some(SuperFormula::Method5), ..window }));
}
