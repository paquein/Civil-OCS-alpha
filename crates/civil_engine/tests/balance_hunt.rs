// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunt 25: the Balance workflow's files and the corridor built from them
//! (#2463). See `docs/superelevation-hunt.md`.
//!
//! On copies of the user's FP_CEPA and Cad_Test projects (read only; a project
//! that is not on this machine is skipped): for each alignment with curves, a
//! set of plans (no file, the automatic balance, "Balance all" and its clash
//! choices, one pair left plain, a runoff reduction) is saved with
//! `history::apply_super`, as the window's Save does. Checked for each:
//!
//! * the file reads back as written and gives the same rows;
//! * the eight critical stations of every curve are in order, finite, and the
//!   cross slope never jumps between samples 2.5 m apart unless the rows
//!   warned of an overlap or a short curve;
//! * a corridor built from the saved file puts the lane edges where the rows'
//!   cross slopes say, at every section;
//! * every section's areas are finite (the projects' assemblies have no shapes;
//!   Hunt 26's `pavement_volumes_follow_the_rotations` gives one a pavement shape);
//! * Restore puts the previous file back byte for byte (or removes it).

use std::path::{Path, PathBuf};

use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::balance::{alignment_curve_info, balance_alignment, BalanceSettings, CurveStatus, PairOutcome};
use civil_engine::corridor::{build, Assembly, CorridorData, Targets, ORIGIN};
use civil_engine::history;
use civil_engine::project::Project;
use civil_engine::superelevation::*;
use civil_engine::test_support::TempDir;

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if src.is_dir() {
            copy_dir(&src, &dst);
        } else {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
}

fn home(project: &str) -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var("HOME").ok()?).join("CivilProjects").join(project);
    dir.is_dir().then_some(dir)
}

/// The plans the window can save for an alignment, by name.
fn plans(a: &Alignment, settings: &SuperelevationSettings) -> Vec<(&'static str, Option<SuperFile>)> {
    let info = alignment_curve_info(a);
    let auto = balance_alignment(a, settings, &BalanceSettings::default(), false).ok();
    let base = SuperFile { settings: settings.clone(), balance: true, ..Default::default() };
    let all_curves: Vec<CurveChoice> = match &auto {
        Some(b) => b
            .curves
            .iter()
            .enumerate()
            .filter(|(_, s)| matches!(s, CurveStatus::Balanced(_)))
            .map(|(k, _)| CurveChoice { curve_start: info[k].start, pct_in: None, pct_out: None })
            .collect(),
        None => Vec::new(),
    };
    let fixes: Vec<PairChoice> = match &auto {
        Some(b) => b
            .pairs
            .iter()
            .filter_map(|p| {
                let fix = match p.outcome {
                    PairOutcome::FixedSameDirection => PairFix::ShareTangent,
                    PairOutcome::FixedDirectRotation => PairFix::DirectRotation,
                    _ => return None,
                };
                Some(PairChoice { first_start: info[p.first].start, second_start: info[p.second].start, fix, forced: false })
            })
            .collect(),
        None => Vec::new(),
    };
    let manual = |curves: Vec<CurveChoice>, pairs: Vec<PairChoice>| SuperFile {
        plan: BalancePlan { mode: BalanceMode::Manual, curves, pairs, ..Default::default() },
        ..base.clone()
    };
    let mut leave = fixes.clone();
    if let Some(p) = leave.first_mut() {
        p.fix = PairFix::Leave;
    }
    let mut reduced = manual(all_curves.clone(), fixes.clone());
    reduced.plan.reduce_pct = Some(10.0);
    vec![
        ("no file", None),
        ("balance on (auto)", Some(base.clone())),
        ("Balance all (no pair choices)", Some(manual(all_curves.clone(), Vec::new()))),
        ("Balance all + the automatic fixes", Some(manual(all_curves.clone(), fixes.clone()))),
        ("first pair left plain", Some(manual(all_curves.clone(), leave))),
        ("reduce runoff 10 %", Some(reduced)),
        ("Start from calculated rows", Some(manual(Vec::new(), Vec::new()))),
    ]
}

/// `read` with its station values snapped to `written`'s where they differ by
/// rounding only. serde_json (without its float_roundtrip feature) can read a
/// printed f64 one ulp away, e.g. 116.25989856275112 as ...113; the plan
/// matches stations within a tolerance, so nothing depends on it.
fn same_to_a_ulp(written: &SuperFile, read: &SuperFile) -> SuperFile {
    let mut out = read.clone();
    let snap = |a: &mut f64, b: f64| {
        if (*a - b).abs() < 1e-9 {
            *a = b;
        }
    };
    for (o, w) in out.plan.curves.iter_mut().zip(&written.plan.curves) {
        snap(&mut o.curve_start, w.curve_start);
    }
    for (o, w) in out.plan.pairs.iter_mut().zip(&written.plan.pairs) {
        snap(&mut o.first_start, w.first_start);
        snap(&mut o.second_start, w.second_start);
    }
    out
}

/// The lane edges' heights at every 10 m section against the rows' slopes.
fn check_sections(tag: &str, a: &Alignment, rows: &[CurveSuper], settings: &SuperelevationSettings, asm: &Assembly, profile: &civil_engine::profile::Profile) -> f64 {
    let d = CorridorData {
        name: "H".into(),
        alignment: "A".into(),
        profile: "P".into(),
        assembly: asm.name.clone(),
        surface: None,
        start: None,
        end: None,
        frequency: 10.0,
        targets: Vec::new(),
        elevation_targets: Vec::new(),
        regions: Vec::new(),
        slots: Default::default(),
        curve_frequency: None,
    };
    let t = Targets { superelevation: Some((rows, settings)), ..Default::default() };
    let secs = build(a, profile, std::slice::from_ref(asm), &d, None, &t).unwrap_or_else(|e| panic!("{tag}: corridor: {e}"));
    assert!(!secs.is_empty(), "{tag}: no sections");
    let mut area = 0.0;
    for s in &secs {
        let (l, r) = cross_slopes(rows, settings, s.station);
        let yl = s.placed.get("ETW_L").unwrap().1;
        let yr = s.placed.get("ETW_R").unwrap().1;
        let w = 3.5;
        assert!((yl - w * l / 100.0).abs() < 1e-9, "{tag}: station {:.3}: left edge {yl} but the rows say {l} %", s.station);
        assert!((yr - w * r / 100.0).abs() < 1e-9, "{tag}: station {:.3}: right edge {yr} but the rows say {r} %", s.station);
        // The assemblies in these projects have no shapes, so there is no
        // pavement volume to compare; the steepest edge is what a rotation changes.
        let sum: f64 = s.placed.material_areas().iter().map(|(_, a)| a).sum();
        assert!(sum.is_finite() && yl.is_finite() && yr.is_finite(), "{tag}: station {:.3}: area {sum}", s.station);
        area = f64::max(area, l.abs().max(r.abs()));
    }
    area
}

fn check_rows(tag: &str, a: &Alignment, rows: &[CurveSuper], warnings: &[String], settings: &SuperelevationSettings) {
    for (k, c) in rows.iter().enumerate() {
        let st = [c.begin_normal_crown, c.level_crown, c.reverse_crown, c.begin_full_super, c.end_full_super, c.reverse_crown_out, c.level_crown_out, c.end_normal_crown];
        assert!(st.iter().all(|x| x.is_finite()) && c.e_design.is_finite(), "{tag}: curve {}: not finite {st:?}", k + 1);
        // The ramps run forward; a direct rotation has no crown points between.
        let ordered = st.windows(2).all(|w| w[0] <= w[1] + 1e-6);
        let warned = warnings.iter().any(|w| w.contains("short") || w.contains("overlap"));
        assert!(ordered || warned, "{tag}: curve {}: stations out of order {st:?} with no warning", k + 1);
    }
    let warned = warnings.iter().any(|w| w.contains("overlap") || w.contains("short") || w.contains("Overlap"));
    let (start, end) = (0.0, a.length);
    let (mut prev, mut x) = (cross_slopes(rows, settings, start), start);
    while x < end {
        x += 2.5;
        let now = cross_slopes(rows, settings, x.min(end));
        let jump = (now.0 - prev.0).abs().max((now.1 - prev.1).abs());
        assert!(jump.is_finite(), "{tag}: slope at {x} not finite");
        assert!(warned || jump < 1.5, "{tag}: the cross slope jumps {jump:.2} points at {x:.1} m with no warning");
        prev = now;
    }
}

#[test]
fn saved_balance_plans_give_the_corridor_the_rows_slopes_and_restore_cleanly() {
    let mut ran = 0;
    for (pname, only) in [("FP_CEPA", None), ("Cad_Test", Some(["Cornwall", "L1000 - North", "L2000 - South", "N1000-MOD"]))] {
        let Some(src) = home(pname) else {
            println!("skip {pname}: not on this machine");
            continue;
        };
        let root = TempDir::new(&format!("balance-hunt-{pname}"));
        copy_dir(&src, root.path());
        let project = Project::new(pname, root.path());
        let asm = Assembly::basic("Road", 3.5, -2.0, 1.5, -4.0, 50.0, 50.0);
        let mut table = Vec::new();
        for data in project.alignments() {
            let name = data.name.clone().unwrap_or_default();
            if only.is_some_and(|o| !o.contains(&name.as_str())) {
                continue;
            }
            let Ok(a) = Alignment::new(&data) else { continue };
            if alignment_curve_info(&a).len() < 2 {
                continue;
            }
            // Any profile of the alignment that builds; a corridor needs one.
            let Some(profile) = project.profiles(&name).into_iter().find_map(|p| p.profile().ok()) else {
                println!("{pname} {name}: no profile, sections not checked");
                continue;
            };
            let stored_before = std::fs::read(project.super_path(&name)).ok();
            let settings = project.load_super_file(&name).map(|f| f.settings).unwrap_or_default();
            let mut picked = project.read_super_file(&name).unwrap();
            for (plan_name, file) in plans(&a, &settings) {
                let tag = format!("{pname} / {name} / {plan_name}");
                let before = std::fs::read(project.super_path(&name)).ok();
                let (rows, warnings) = match &file {
                    Some(f) => {
                        let rec = history::apply_super(&project, &name, picked.as_ref(), &data, f, &format!("hunt {plan_name}")).unwrap_or_else(|e| panic!("{tag}: {e}"));
                        // The file reads back as written, and gives the same rows.
                        let back = project.read_super_file(&name).unwrap().unwrap_or_else(|| panic!("{tag}: no file after the save"));
                        assert_eq!(same_to_a_ulp(&rec.applied.file, &back), rec.applied.file, "{tag}: the file does not read back as written");
                        assert_eq!(calculate_file(&a, &back).0, calculate_file(&a, &rec.applied.file).0, "{tag}: rows differ after a reload");
                        picked = Some(back.clone());
                        // A plan the project already holds saves nothing new,
                        // so there is nothing to restore (the user may have
                        // applied it in OCS).
                        if std::fs::read(project.super_path(&name)).ok() == before {
                            calculate_file(&a, &back)
                        } else {
                        // Restore puts the previous file back, byte for byte.
                        let was = history::restore(&project, &rec.save.id).unwrap_or_else(|e| panic!("{tag}: restore: {e}"));
                        assert_eq!(std::fs::read(project.super_path(&name)).ok(), before, "{tag}: Restore did not put the previous file back");
                        // Put the plan back by restoring the restore.
                        history::restore(&project, &was.save.id).unwrap_or_else(|e| panic!("{tag}: restore the restore: {e}"));
                        assert_eq!(project.read_super_file(&name).unwrap().as_ref(), Some(&back), "{tag}: restoring the restore lost the plan");
                        calculate_file(&a, &back)
                        }
                    }
                    None => calculate_file(&a, &SuperFile { settings: settings.clone(), ..Default::default() }),
                };
                check_rows(&tag, &a, &rows, &warnings, &settings);
                let area = check_sections(&tag, &a, &rows, &settings, &asm, &profile);
                table.push(format!("| {name} | {plan_name} | {} | {:.2} |", warnings.len(), area));
                ran += 1;
            }
            // Leave the copy as it came.
            let _ = std::fs::remove_file(project.super_path(&name));
            if let Some(b) = stored_before {
                std::fs::write(project.super_path(&name), b).unwrap();
            }
        }
        println!("| {pname}: alignment | plan | warnings | steepest lane edge (%) |\n|---|---|---|---|\n{}", table.join("\n"));
    }
    println!("{ran} plans checked");
}

/// An assembly whose pavement has a flat, level bottom `depth` m under the
/// origin, so the shape's area changes with the lane's cross slope:
/// `lane * (depth + slope / 2)` a side.
fn flat_bottom_assembly(lane: f64, depth: f64) -> Assembly {
    use civil_engine::corridor::{ComponentPoint, Rule, Shape};
    use civil_engine::subassembly::Mark;
    let mut asm = Assembly::basic("FlatBottom", lane, -2.0, 1.5, -4.0, 50.0, 50.0);
    for c in &mut asm.components {
        let t = if c.name.ends_with('L') { "L" } else { "R" };
        let pt = |name: String, rule: Rule| ComponentPoint { name, from: None, rule, reverse: false, below: true, superelevation: false, shoulder: false, mark: Mark::Always, when: None, values: Vec::new(), auxiliary: false };
        c.points.push(pt(format!("ETWB_{t}"), Rule::DeltaXY { dx: lane, dy: -depth }));
        c.points.push(pt(format!("PB_{t}"), Rule::DeltaXY { dx: 0.0, dy: -depth }));
        c.shapes.push(Shape { name: format!("Pave_{t}"), material: Some("Pavement".into()), points: vec![ORIGIN.into(), format!("ETW_{t}"), format!("ETWB_{t}"), format!("PB_{t}")], look: None });
    }
    asm
}

/// Pavement material area and volume (average end area) of a corridor built
/// from `rows`, with the area each section should have from the rows' slopes.
fn pavement(tag: &str, a: &Alignment, rows: &[CurveSuper], settings: &SuperelevationSettings, asm: &Assembly, profile: &civil_engine::profile::Profile, lane: f64, depth: f64) -> (f64, f64) {
    let d = CorridorData {
        name: "H".into(),
        alignment: "A".into(),
        profile: "P".into(),
        assembly: asm.name.clone(),
        surface: None,
        start: None,
        end: None,
        frequency: 10.0,
        targets: Vec::new(),
        elevation_targets: Vec::new(),
        regions: Vec::new(),
        slots: Default::default(),
        curve_frequency: None,
    };
    let t = Targets { superelevation: Some((rows, settings)), ..Default::default() };
    let secs = build(a, profile, std::slice::from_ref(asm), &d, None, &t).unwrap_or_else(|e| panic!("{tag}: corridor: {e}"));
    let mut areas = Vec::new();
    let mut expected = Vec::new();
    for s in &secs {
        let (l, r) = cross_slopes(rows, settings, s.station);
        let got: f64 = s.placed.material_areas().iter().filter(|(m, _)| m == "Pavement").map(|(_, a)| a).sum();
        let want = lane * (2.0 * depth + (l + r) / 200.0 * lane);
        assert!((got - want).abs() < 1e-9, "{tag}: station {:.3}: pavement area {got} but the rows' slopes ({l} %, {r} %) give {want}", s.station);
        areas.push((s.station, got, 0.0));
        expected.push((s.station, want, 0.0));
    }
    let vol = civil_engine::section::average_end_area(&areas).last().map_or(0.0, |r| r.cum_cut);
    let want = civil_engine::section::average_end_area(&expected).last().map_or(0.0, |r| r.cum_cut);
    assert!((vol - want).abs() < 1e-6, "{tag}: volume {vol} against {want}");
    (vol, areas.len() as f64)
}

#[test]
fn pavement_volumes_follow_the_rotations() {
    let (lane, depth) = (3.5, 0.3);
    let mut ran = 0;
    for pname in ["FP_CEPA", "Cad_Test"] {
        let Some(src) = home(pname) else {
            println!("skip {pname}: not on this machine");
            continue;
        };
        let root = TempDir::new(&format!("balance-vol-{pname}"));
        copy_dir(&src, root.path());
        let project = Project::new(pname, root.path());
        let asm = flat_bottom_assembly(lane, depth);
        let mut table = Vec::new();
        for data in project.alignments() {
            let name = data.name.clone().unwrap_or_default();
            let Ok(a) = Alignment::new(&data) else { continue };
            if alignment_curve_info(&a).len() < 2 {
                continue;
            }
            let Some(profile) = project.profiles(&name).into_iter().find_map(|p| p.profile().ok()) else { continue };
            let stored_before = std::fs::read(project.super_path(&name)).ok();
            let settings = project.load_super_file(&name).map(|f| f.settings).unwrap_or_default();
            let mut picked = project.read_super_file(&name).unwrap();
            let mut flat = None;
            let mut last: Option<f64> = None;
            for (plan_name, file) in plans(&a, &settings) {
                let tag = format!("{pname} / {name} / {plan_name}");
                let Some(f) = file else {
                    let rows = calculate_file(&a, &SuperFile { settings: settings.clone(), ..Default::default() }).0;
                    flat = Some(pavement(&tag, &a, &rows, &settings, &asm, &profile, lane, depth).0);
                    continue;
                };
                let plan_before = std::fs::read(project.super_path(&name)).ok();
                let rec = history::apply_super(&project, &name, picked.as_ref(), &data, &f, &format!("hunt {plan_name}")).unwrap();
                let back = project.read_super_file(&name).unwrap().unwrap();
                picked = Some(back.clone());
                let rows = calculate_file(&a, &back).0;
                let (vol, _) = pavement(&tag, &a, &rows, &settings, &asm, &profile, lane, depth);
                // The project already held this plan: nothing to restore.
                if std::fs::read(project.super_path(&name)).ok() == plan_before {
                    last = Some(vol);
                    continue;
                }
                // Restore gives the previous plan's volume back, and restoring
                // the restore gives this plan's.
                let was = history::restore(&project, &rec.save.id).unwrap();
                let prev = project.read_super_file(&name).unwrap();
                let prev_rows = match &prev {
                    Some(p) => calculate_file(&a, p).0,
                    None => calculate_file(&a, &SuperFile { settings: settings.clone(), ..Default::default() }).0,
                };
                let (prev_vol, _) = pavement(&tag, &a, &prev_rows, &settings, &asm, &profile, lane, depth);
                if let Some(l) = last {
                    assert!((prev_vol - l).abs() < 1e-9, "{tag}: Restore gave volume {prev_vol}, the previous plan had {l}");
                }
                history::restore(&project, &was.save.id).unwrap();
                let again = calculate_file(&a, &project.read_super_file(&name).unwrap().unwrap()).0;
                let (vol2, _) = pavement(&tag, &a, &again, &settings, &asm, &profile, lane, depth);
                assert!((vol2 - vol).abs() < 1e-9, "{tag}: restoring the restore changed the volume {vol} -> {vol2}");
                table.push(format!("| {name} | {plan_name} | {:.2} | {:+.2} |", vol, vol - flat.unwrap_or(vol)));
                last = Some(vol);
                ran += 1;
            }
            let _ = std::fs::remove_file(project.super_path(&name));
            if let Some(b) = stored_before {
                std::fs::write(project.super_path(&name), b).unwrap();
            }
        }
        println!("| {pname}: alignment | plan | pavement m3 | against the calculated rows |\n|---|---|---|---|\n{}", table.join("\n"));
    }
    println!("{ran} plans checked");
}

/// Not a test: `tools/hunt_superview.py` runs it (`--ignored`) to get the
/// cross slopes the saved super files give, from `cross_slopes`, which is not
/// the code that draws the view. `HUNT_PROJECT` is the project folder and
/// `HUNT_OUT` the JSON to write: per alignment with a file, its internal start
/// and length, its curves' internal starts and ends, and the left and right
/// slopes every 2.5 m (and at the ends).
#[test]
#[ignore]
fn dump_super_slopes() {
    let dir = std::env::var("HUNT_PROJECT").expect("HUNT_PROJECT");
    let out = std::env::var("HUNT_OUT").expect("HUNT_OUT");
    let project = Project::new("hunt", Path::new(&dir));
    let mut all = serde_json::Map::new();
    for data in project.alignments() {
        let name = data.name.clone().unwrap_or_default();
        let Some(file) = project.load_super_file(&name) else { continue };
        let Ok(a) = Alignment::new(&data) else { continue };
        let (rows, _) = calculate_file(&a, &file);
        let x0 = a.internal_start();
        let mut samples = Vec::new();
        let mut x = x0;
        loop {
            let (l, r) = cross_slopes(&rows, &file.settings, x);
            samples.push(serde_json::json!([x, l, r]));
            if x >= x0 + a.length {
                break;
            }
            x = (x + 2.5).min(x0 + a.length);
        }
        let curves: Vec<_> = rows.iter().map(|c| serde_json::json!({"start": c.start, "end": c.end, "stations": c.stations(), "direct_entry": c.direct_entry, "direct_exit": c.direct_exit, "e": c.e_design})).collect();
        all.insert(name, serde_json::json!({"x0": x0, "length": a.length, "samples": samples, "curves": curves}));
    }
    std::fs::write(out, serde_json::Value::Object(all).to_string()).unwrap();
}

#[allow(dead_code)]
fn _types(_: AlignmentData) {}
