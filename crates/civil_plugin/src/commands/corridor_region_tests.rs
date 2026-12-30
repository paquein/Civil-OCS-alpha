// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_CORRREGION` (F1.2) on the corridor hunt's project and fake host: each
//! edit is saved through the version history, rebuilt and redrawn in one
//! undo step; a refusal changes nothing; paused, it only marks.

use super::*;
use crate::sview::LAYER_CORR_SECT;

/// "Main Road" (100 m) with one "Road" region, every 10 m, drawn.
fn region_project(tag: &str) -> (Project, TestHost) {
    let p = hunt_project(tag, 99.0);
    save_assembly(&p, "Road", 3.5, 1.5, 0.0, None);
    save_assembly(&p, "Wide", 5.0, 0.0, 0.0, None);
    let mut host = TestHost::new();
    with_config(&p, || super::super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Road FREQ=10 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    host.undo.clear();
    host.infos.clear();
    (p, host)
}

fn spans(p: &Project) -> Vec<(f64, f64, String)> {
    let p = reloaded(p);
    let c = p.corridors().into_iter().find(|c| c.name == "Main Road").unwrap();
    let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
    c.effective_regions(&a).into_iter().map(|r| (r.start, r.end, r.assembly)).collect()
}

fn run(p: &Project, host: &mut TestHost, line: &str) {
    with_config(p, || super::super::corr_region(host, line));
}

#[test]
fn add_saves_rebuilds_and_redraws_in_one_undo_step() {
    let (p, mut host) = region_project("corrregion-add");
    let saves = civil_engine::history::saves(&p.core()).len();
    let sections = host.on_layer(LAYER_CORR_SECT).len();
    run(&p, &mut host, "Main Road ADD FROM=30 TO=0+070 ASSEMBLY=Wide");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(spans(&p), [(0.0, 30.0, "Road".into()), (30.0, 70.0, "Wide".into()), (70.0, 100.0, "Road".into())]);
    assert_eq!(host.undo, ["Edit corridor regions – Main Road"]);
    assert_eq!(civil_engine::history::saves(&p.core()).len(), saves + 1, "one version-history save");
    assert!(host.on_layer(LAYER_CORR_SECT).len() >= sections, "redrawn");
    let text = host.infos.join("\n");
    assert!(text.contains("added R2 0+030.00 → 0+070.00 · Wide"), "{text}");
    assert!(text.contains("stands on both sides"), "{text}");
    assert!(civil_engine::corridor_state::read(&p.dir, "Main Road").out_of_date.is_none(), "rebuilt: up to date");
}

#[test]
fn split_move_delete_and_list() {
    let (p, mut host) = region_project("corrregion-ops");
    run(&p, &mut host, "SPLIT AT=40");
    assert_eq!(spans(&p), [(0.0, 40.0, "Road".into()), (40.0, 100.0, "Road".into())]);
    run(&p, &mut host, "MOVE AT=40 TO=55");
    assert_eq!(spans(&p), [(0.0, 55.0, "Road".into()), (55.0, 100.0, "Road".into())]);
    run(&p, &mut host, "DELETE N=2");
    assert_eq!(spans(&p), [(0.0, 100.0, "Road".into())]);
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Edit corridor regions – Main Road", "Move region boundary – Main Road", "Edit corridor regions – Main Road"]);
    host.infos.clear();
    run(&p, &mut host, "Main Road");
    assert!(host.infos.iter().any(|l| l.contains("R1 0+000.00 → 0+100.00 · Road · every 10 m")), "{:?}", host.infos);
    assert_eq!(host.undo.len(), 3, "LIST changes nothing");
}

#[test]
fn a_refusal_leaves_the_project_unchanged() {
    let (p, mut host) = region_project("corrregion-refuse");
    let file = p.core().corridor_path("Main Road");
    let before = std::fs::read(&file).unwrap();
    let saves = civil_engine::history::saves(&p.core()).len();
    for (line, why) in [
        ("ADD FROM=30 TO=35", "frequency step"),
        ("ADD FROM=30 TO=70 ASSEMBLY=Nope", "Nope"),
        ("SPLIT AT=0", "edge"),
        ("MOVE AT=33 TO=40", "No region starts or ends at 0+033.00"),
        ("DELETE N=1", "at least one region"),
        ("DELETE N=4", "names none"),
        ("Side Road SPLIT AT=50", "No corridor named 'Side Road'"),
    ] {
        host.errors.clear();
        run(&p, &mut host, line);
        assert!(host.errors.iter().any(|e| e.contains(why)), "{line}: {:?}", host.errors);
    }
    assert_eq!(std::fs::read(&file).unwrap(), before);
    assert_eq!(civil_engine::history::saves(&p.core()).len(), saves);
    assert!(host.undo.is_empty());
}

#[test]
fn paused_it_saves_and_only_marks() {
    let (p, mut host) = region_project("corrregion-paused");
    civil_engine::update::set_auto_rebuild(&p.dir, false).unwrap();
    run(&p, &mut host, "SPLIT AT=50");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(spans(&p).len(), 2, "saved");
    assert_eq!(host.undo, ["Edit corridor regions – Main Road"], "only its OUT OF DATE cue is drawn (F2.3)");
    assert_eq!(cues(&host).len(), 1);
    assert!(host.infos.iter().any(|l| l.contains("auto rebuild is paused")), "{:?}", host.infos);
    assert!(civil_engine::corridor_state::read(&p.dir, "Main Road").out_of_date.is_some());
}

/// F2.2: Civil Properties' Auto Rebuild On/Off toggles the selected
/// corridor's own setting; with nothing selected it says what to do.
#[test]
fn the_properties_toggle_flips_the_selected_corridor() {
    let (p, mut host) = region_project("autorebuild-toggle");
    let toggle = |host: &mut TestHost| with_config(&p, || super::super::rebuild(host, "AUTOREBUILD=TOGGLE"));
    toggle(&mut host);
    assert!(host.errors.iter().any(|e| e.contains("Select a corridor or a surface")), "{:?}", host.errors);
    host.errors.clear();
    host.selected = vec![host.on_layer(LAYER_CORR_SECT)[0].common().handle];
    toggle(&mut host);
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(!civil_engine::corridor_state::read(&p.dir, "Main Road").rebuild_after_save);
    toggle(&mut host);
    assert!(civil_engine::corridor_state::read(&p.dir, "Main Road").rebuild_after_save);
    assert!(host.infos.iter().any(|l| l.contains("rebuilds after a save: on")), "{:?}", host.infos);
}

/// The cues on C-ANNO-STALE, as (kind, name, text).
fn cues(host: &TestHost) -> Vec<(String, String, String)> {
    host.on_layer(crate::stale_cue::LAYER_STALE)
        .into_iter()
        .map(|e| {
            let tag = host.records.get(&u64::from(e.common().handle)).and_then(Tag::from_record).expect("a cue carries its object's tag");
            let text = match e {
                EntityType::Text(t) => t.value.clone(),
                other => panic!("a cue is a text, not {other:?}"),
            };
            (tag.kind, tag.name, text)
        })
        .collect()
}

/// F2.3: a paused edit leaves the drawn corridor out of date with one amber
/// OUT OF DATE cue in that edit's undo step; RD_REBUILD takes it away in its
/// own one; a second paused edit does not add a second cue.
#[test]
fn an_out_of_date_corridor_shows_a_cue_until_it_is_rebuilt() {
    let (p, mut host) = region_project("stale-cue");
    assert!(cues(&host).is_empty(), "up to date: no cue");
    civil_engine::update::set_auto_rebuild(&p.dir, false).unwrap();
    run(&p, &mut host, "SPLIT AT=50");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(cues(&host), [("CORR".to_string(), "Main Road".to_string(), "OUT OF DATE - RD_REBUILD".to_string())]);
    assert_eq!(host.undo, ["Edit corridor regions – Main Road"], "the cue is part of the edit's one undo step");
    assert!(host.layers.iter().any(|l| l == crate::stale_cue::LAYER_STALE), "{:?}", host.layers);
    run(&p, &mut host, "SPLIT AT=70");
    assert_eq!(cues(&host).len(), 1, "one cue per object");
    host.undo.clear();
    with_config(&p, || super::super::rebuild(&mut host, ""));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(cues(&host).is_empty(), "rebuilt: the cue is gone");
    assert_eq!(host.undo, ["Rebuild Out of Date"], "removed in the rebuild's undo step");
}

/// A corridor that is out of date but not drawn here gets no cue.
#[test]
fn an_undrawn_corridor_gets_no_cue() {
    let (p, mut host) = region_project("stale-cue-undrawn");
    let corridor: Vec<Handle> = host.doc.entities().filter(|e| host.records.get(&u64::from(e.common().handle)).and_then(Tag::from_record).is_some_and(|t| t.kind == "CORR")).map(|e| e.common().handle).collect();
    for h in corridor {
        host.remove_entity(h);
    }
    civil_engine::update::set_auto_rebuild(&p.dir, false).unwrap();
    run(&p, &mut host, "SPLIT AT=50");
    assert!(cues(&host).is_empty());
}

/// A drawn surface that is out of date gets its cue above its top-left
/// corner; cleared, it goes.
#[test]
fn an_out_of_date_surface_shows_a_cue_above_its_corner() {
    let (p, mut host) = region_project("stale-cue-surface");
    let s = p.surface("EG").unwrap();
    with_config(&p, || super::super::surface::draw_surface(&mut host, &p, &s));
    civil_engine::surface_state::mark_out_of_date(&p.dir, "EG", "Points changed").unwrap();
    assert_eq!(crate::stale_cue::sync(&mut host, &p), (0, 1));
    assert_eq!(cues(&host), [("SURF".to_string(), "EG".to_string(), "OUT OF DATE - RD_REBUILD".to_string())]);
    let (x, y) = s.tin.vertices.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(x, y), v| (x.min(v[0]), y.max(v[1])));
    let EntityType::Text(t) = host.on_layer(crate::stale_cue::LAYER_STALE)[0] else { unreachable!() };
    assert!((t.insertion_point.x - x).abs() < 1e-9 && t.insertion_point.y > y, "{:?} vs ({x}, {y})", t.insertion_point);
    assert_eq!(crate::stale_cue::sync(&mut host, &p), (0, 0), "already there: nothing changes");
    civil_engine::surface_state::clear_out_of_date(&p.dir, "EG").unwrap();
    assert_eq!(crate::stale_cue::sync(&mut host, &p), (1, 0));
    assert!(cues(&host).is_empty());
}

// ── F1.4: the Add / Split dialogs and their picks ──────────────────────────

use super::super::corridor_region_dialog::{Mode, RegionDialog};
use ocs_plugin_api::host::{CommandStep, InteractiveCommand, PreviewWire};

fn region_dialog(p: &Project, mode: Mode) -> RegionDialog {
    let lib = std::env::temp_dir().join("civil-no-library");
    RegionDialog::new(p, mode, &lib).unwrap()
}

/// The values as given; the composer tick off unless given (the tick is
/// remembered across tests running at once).
fn submitted(values: &[(&str, DialogValue)]) -> DialogResponse {
    let mut all: std::collections::HashMap<String, DialogValue> = values.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
    all.entry("open".into()).or_insert(DialogValue::Bool(false));
    DialogResponse::Submitted(all)
}

fn line_of(step: CommandStep) -> String {
    match step {
        CommandStep::Dispatch(l) => l,
        other => panic!("expected a dispatch, got {other:?}"),
    }
}

/// The drawing point at a station of "Main Road".
fn at_station(p: &Project, s: f64) -> [f64; 3] {
    let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
    let q = a.point_at_station(s).unwrap();
    [q.e, q.n, 0.0]
}

#[test]
fn add_with_typed_stations_dispatches_the_typed_line_and_it_adds_the_region() {
    let (p, mut host) = region_project("regiondlg-typed");
    let mut d = region_dialog(&p, Mode::Add);
    let shown = d.modal_dialog().expect("the dialog opens first");
    assert!(shown.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::Checkbox { id, .. } if id == "pick")));
    let wide = d.modal_dialog().unwrap().rows.iter().flat_map(|r| &r.controls).collect::<Vec<_>>().into_iter().find_map(|c| match c {
        DialogControl::Choice { id, options, .. } if id == "assembly" => options.iter().position(|o| o == "Wide"),
        _ => None,
    });
    let line = line_of(d.on_dialog_response(submitted(&[
        ("from", DialogValue::Text("0+020".into())),
        ("to", DialogValue::Text("60".into())),
        ("assembly", DialogValue::Choice { index: wide.expect("Wide is offered"), text: "Wide".into() }),
        ("pick", DialogValue::Bool(false)),
    ])));
    assert_eq!(line, "RD_CORRREGION Main Road ADD FROM=0+020 TO=60 ASSEMBLY=Wide");
    assert!(d.modal_dialog().is_none(), "no dialog after OK");
    run(&p, &mut host, line.strip_prefix("RD_CORRREGION ").unwrap());
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(spans(&p), [(0.0, 20.0, "Road".into()), (20.0, 60.0, "Wide".into()), (60.0, 100.0, "Road".into())]);
}

#[test]
fn add_with_picks_snaps_previews_the_outline_and_dispatches_after_the_second_pick() {
    let (p, _) = region_project("regiondlg-pick");
    let mut d = region_dialog(&p, Mode::Add);
    assert!(matches!(d.on_dialog_response(submitted(&[("pick", DialogValue::Bool(true)), ("assembly", DialogValue::Choice { index: 0, text: String::new() })])), CommandStep::NeedPoint));
    assert!(d.modal_dialog().is_none(), "picking: no dialog");
    assert!(d.prompt().contains("From"), "{}", d.prompt());
    assert!(!d.on_cursor_move(at_station(&p, 30.0)).is_empty(), "the tick follows the cursor");
    assert!(matches!(d.on_point(at_station(&p, 30.004)), CommandStep::NeedPoint));
    assert!(d.prompt().contains("To"), "{}", d.prompt());
    let points = |w: Vec<PreviewWire>| w.iter().map(|x| if let PreviewWire::Polyline { points, .. } = x { points.len() } else { 0 }).sum::<usize>();
    let one = points(d.on_cursor_move(at_station(&p, 30.0)));
    let more = points(d.on_cursor_move(at_station(&p, 70.0)));
    assert!(more > one + 20, "the outline grows between the picks: {one} → {more}");
    let line = line_of(d.on_point(at_station(&p, 70.3)));
    assert_eq!(line, "RD_CORRREGION Main Road ADD FROM=30.00 TO=70.30");
    assert!(d.modal_dialog().is_none(), "never a dialog after a pick");
    assert!(matches!(d.on_enter(), CommandStep::Done));
}

#[test]
fn enter_at_to_takes_the_alignment_end_and_picks_in_reverse_are_ordered() {
    let (p, _) = region_project("regiondlg-enter");
    let mut d = region_dialog(&p, Mode::Add);
    d.on_dialog_response(submitted(&[("pick", DialogValue::Bool(true)), ("assembly", DialogValue::Choice { index: 0, text: String::new() })]));
    d.on_point(at_station(&p, 40.0));
    assert_eq!(line_of(d.on_enter()), "RD_CORRREGION Main Road ADD FROM=40.00 TO=100.00");
    let mut d = region_dialog(&p, Mode::Add);
    d.on_dialog_response(submitted(&[("pick", DialogValue::Bool(true)), ("assembly", DialogValue::Choice { index: 0, text: String::new() })]));
    d.on_point(at_station(&p, 80.0));
    assert_eq!(line_of(d.on_point(at_station(&p, 55.0))), "RD_CORRREGION Main Road ADD FROM=55.00 TO=80.00");
}

#[test]
fn split_typed_or_picked_and_bad_values_reopen_the_dialog() {
    let (p, _) = region_project("regiondlg-split");
    let mut d = region_dialog(&p, Mode::Split);
    assert_eq!(line_of(d.on_dialog_response(submitted(&[("at", DialogValue::Text("45".into()))]))), "RD_CORRREGION Main Road SPLIT AT=45");
    let mut d = region_dialog(&p, Mode::Split);
    d.on_dialog_response(submitted(&[("pick", DialogValue::Bool(true)), ("assembly", DialogValue::Choice { index: 0, text: String::new() })]));
    assert_eq!(line_of(d.on_point(at_station(&p, 45.0))), "RD_CORRREGION Main Road SPLIT AT=45.00");
    let mut d = region_dialog(&p, Mode::Split);
    assert!(matches!(d.on_dialog_response(submitted(&[("at", DialogValue::Text("abc".into()))])), CommandStep::NeedPoint));
    let again = d.modal_dialog().expect("a bad station reopens the dialog");
    assert!(again.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.contains("At abc"))));
    assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
    assert!(d.modal_dialog().is_none());
}

/// Review F1 (SPEC F1 flow, step 2): OK checks the typed stations as the
/// edit will (on the alignment, To past From, long enough, a split inside a
/// region) and reopens the dialog with the reason. Dispatching a line the
/// command then refuses would close the dialog and lose what was typed.
#[test]
fn typed_stations_the_edit_would_refuse_reopen_the_dialog_with_the_reason() {
    let (p, _) = region_project("regiondlg-refused");
    let reopened = |d: &mut RegionDialog, values: &[(&str, DialogValue)], why: &str| {
        assert!(matches!(d.on_dialog_response(submitted(values)), CommandStep::NeedPoint), "{values:?} dispatched");
        let again = d.modal_dialog().unwrap_or_else(|| panic!("{values:?}: the dialog reopens"));
        let texts: Vec<String> = again.rows.iter().flat_map(|r| &r.controls).filter_map(|c| if let DialogControl::InfoText { text, .. } = c { Some(text.clone()) } else { None }).collect();
        assert!(texts.iter().any(|t| t.starts_with("Not applied:") && t.contains(why)), "{values:?}: {texts:?}");
    };
    let text = |s: &str| DialogValue::Text(s.into());
    let mut d = region_dialog(&p, Mode::Add);
    reopened(&mut d, &[("from", text("60")), ("to", text("20"))], "must be past From");
    reopened(&mut d, &[("from", text("50")), ("to", text("500"))], "past the end of the alignment");
    reopened(&mut d, &[("from", text("50")), ("to", text("50.4"))], "at least 1 m");
    // What was typed is still in the boxes.
    let kept = d.modal_dialog().unwrap().rows.iter().flat_map(|r| &r.controls).find_map(|c| match c {
        DialogControl::Text { id, default, .. } if id == "to" => Some(default.clone()),
        _ => None,
    });
    assert_eq!(kept.as_deref(), Some("50.4"));
    // Put right, it goes.
    assert_eq!(line_of(d.on_dialog_response(submitted(&[("from", text("50")), ("to", text("70"))]))), "RD_CORRREGION Main Road ADD FROM=50 TO=70");
    let mut d = region_dialog(&p, Mode::Split);
    reopened(&mut d, &[("at", text("0"))], "edge of a region");
    reopened(&mut d, &[("at", text("250"))], "No region holds");
    assert_eq!(line_of(d.on_dialog_response(submitted(&[("at", text("45"))]))), "RD_CORRREGION Main Road SPLIT AT=45");
}

#[test]
fn the_add_dialog_defaults_follow_the_last_region_and_remember_the_choice() {
    let (p, _) = region_project("regiondlg-defaults");
    let d = region_dialog(&p, Mode::Add);
    let texts: Vec<(String, String)> = d
        .modal_dialog()
        .unwrap()
        .rows
        .iter()
        .flat_map(|r| &r.controls)
        .filter_map(|c| match c {
            DialogControl::Text { id, default, .. } => Some((id.clone(), default.clone())),
            _ => None,
        })
        .collect();
    // One region over the whole 100 m: From its middle, To the end.
    assert_eq!(texts, [("from".to_string(), "0+050.00".to_string()), ("to".to_string(), "0+100.00".to_string())]);
}

/// Review of F2.3: a paused edit that changes no cue (it is already there)
/// opens no undo step of its own.
#[test]
fn a_paused_edit_that_changes_no_cue_opens_no_undo_step() {
    let (p, mut host) = region_project("stale-cue-no-step");
    civil_engine::update::set_auto_rebuild(&p.dir, false).unwrap();
    run(&p, &mut host, "SPLIT AT=50");
    assert_eq!(host.undo, ["Edit corridor regions – Main Road"]);
    host.undo.clear();
    run(&p, &mut host, "SPLIT AT=70");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(cues(&host).len(), 1);
    assert!(host.undo.is_empty(), "the cue was there: nothing drawn, no step: {:?}", host.undo);
}

/// Review of F2.3: the cue follows a rename (the state file does), and
/// RD_CORRUNDRAW takes it away with the corridor's drawing.
#[test]
fn the_cue_follows_a_rename_and_goes_with_an_undraw() {
    let (p, mut host) = region_project("stale-cue-rename");
    civil_engine::update::set_auto_rebuild(&p.dir, false).unwrap();
    run(&p, &mut host, "SPLIT AT=50");
    assert_eq!(cues(&host).len(), 1);
    with_config(&p, || super::super::corridor_rename(&mut host, "Main_Road = Ring Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(cues(&host), [("CORR".to_string(), "Ring Road".to_string(), "OUT OF DATE - RD_REBUILD".to_string())]);
    assert_eq!(crate::stale_cue::sync(&mut host, &p), (0, 0), "the renamed cue is the corridor's: nothing to fix");
    with_config(&p, || super::super::corr_undraw(&mut host, "Ring Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(cues(&host).is_empty(), "undrawn: no cue left beside nothing");
}

/// Review of F2.3: RD_SURFDRAW of an out-of-date surface shows its cue at
/// once, RD_SURFRENAME carries it and RD_SURFUNDRAW removes it.
#[test]
fn a_surface_cue_comes_with_its_drawing_and_follows_its_name() {
    let (p, mut host) = region_project("stale-cue-surface-draw");
    civil_engine::surface_state::mark_out_of_date(&p.dir, "EG", "Points changed").unwrap();
    with_config(&p, || super::super::surf_draw(&mut host, "EG"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(cues(&host), [("SURF".to_string(), "EG".to_string(), "OUT OF DATE - RD_REBUILD".to_string())]);
    with_config(&p, || super::super::surf_rename(&mut host, "EG = Ground"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(cues(&host), [("SURF".to_string(), "Ground".to_string(), "OUT OF DATE - RD_REBUILD".to_string())]);
    with_config(&p, || super::super::surf_undraw(&mut host, "Ground"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(cues(&host).is_empty());
}

/// A7 / F1.5: with the composer tick on, the line carries OPEN=yes and the
/// edit opens the composer on the new region (blocked in tests: the line it
/// would run is printed).
#[test]
fn the_composer_tick_opens_the_composer_on_the_new_region() {
    let (p, mut host) = region_project("regiondlg-open");
    let mut d = region_dialog(&p, Mode::Split);
    let line = line_of(d.on_dialog_response(submitted(&[("at", DialogValue::Text("40".into())), ("open", DialogValue::Bool(true))])));
    assert_eq!(line, "RD_CORRREGION Main Road SPLIT AT=40 OPEN=yes");
    run(&p, &mut host, line.strip_prefix("RD_CORRREGION ").unwrap());
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let out = host.infos.join("\n");
    assert!(out.contains("--corridor 'Main Road' --station 70.000"), "the middle of the second half: {out}");
}

/// F1.5: Edit Region picks a point in a corridor and dispatches
/// `RD_CORREDIT <corridor> STATION=`, which opens the composer there; a
/// point in no region asks again.
#[test]
fn edit_region_opens_the_composer_on_the_region_picked() {
    use super::super::corridor_region_dialog::EditRegionPick;
    let (p, mut host) = region_project("regiondlg-editpick");
    let mut pick = EditRegionPick::new(&p).unwrap();
    let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
    let (on, left) = a.orthogonal_at_station(30.0, civil_engine::alignment::Side::Left).unwrap();
    let beside = [on.e + left.e * 3.0, on.n + left.n * 3.0, 0.0];
    assert!(!pick.on_cursor_move(beside).is_empty(), "the tick shows where it would open");
    let far = [on.e + left.e * 500.0, on.n + left.n * 500.0, 0.0];
    assert!(matches!(pick.on_point(far), CommandStep::NeedPoint));
    assert!(pick.prompt().contains("no corridor region"), "{}", pick.prompt());
    let line = line_of(pick.on_point(beside));
    assert_eq!(line, "RD_CORREDIT Main Road STATION=30.000");
    with_config(&p, || super::super::corr_edit(&mut host, line.strip_prefix("RD_CORREDIT ").unwrap()));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|l| l.contains("--corridor 'Main Road' --station 30.000")), "{:?}", host.infos);
    with_config(&p, || super::super::corr_edit(&mut host, "STATION=5"));
    assert!(host.errors.last().is_some_and(|e| e.contains("needs the corridor's name")), "{:?}", host.errors);
}

/// F1.6: the region grips declared for the drawn corridor, by station.
fn region_grips(host: &TestHost, p: &Project) -> Vec<(f64, ocs_plugin_api::host::PluginGrip)> {
    let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
    let mut out: Vec<(f64, ocs_plugin_api::host::PluginGrip)> = host
        .grips
        .iter()
        .filter(|g| {
            // Region grips sit off the alignment; its own grips sit on it.
            // They are squares: the triangles out there are the edge grips.
            let at = Point::new(g.point[1], g.point[0]);
            g.shape == ocs_plugin_api::host::PluginGripShape::Square && a.station_offset(at).is_some_and(|(_, o)| o.abs() > 1.0)
        })
        .map(|g| (a.station_offset(Point::new(g.point[1], g.point[0])).unwrap().0, g.clone()))
        .collect();
    out.sort_by(|x, y| x.0.total_cmp(&y.0));
    out
}

fn grip_event(g: &ocs_plugin_api::host::PluginGrip, phase: ocs_plugin_api::host::CustomGripPhase, to: [f64; 3]) -> ocs_plugin_api::host::CustomGripEvent {
    ocs_plugin_api::host::CustomGripEvent { grip_id: g.grip_id, phase, point: to, anchor: g.anchor }
}

fn grip_drag(grips: &PiGrips, p: &Project, host: &mut TestHost, g: &ocs_plugin_api::host::PluginGrip, to: [f64; 3]) {
    use ocs_plugin_api::host::CustomGripPhase as Ph;
    with_config(p, || {
        grips.on_event(host, grip_event(g, Ph::Begin, g.point));
        grips.on_event(host, grip_event(g, Ph::Move, to));
        grips.on_event(host, grip_event(g, Ph::Settle, to));
    });
}

/// F1.6: a grip at each boundary of the drawn corridor, the ends included,
/// left of the alignment; dragging one moves the boundary through
/// `RD_CORRREGION MOVE` (one save, one undo step) and the grips follow.
#[test]
fn a_region_grip_drag_moves_the_boundary() {
    let (p, mut host) = region_project("regiongrip-drag");
    run(&p, &mut host, "SPLIT AT=40");
    host.undo.clear();
    let grips = PiGrips::new();
    with_config(&p, || grips.refresh(&mut host));
    let declared = region_grips(&host, &p);
    let stations: Vec<f64> = declared.iter().map(|(s, _)| (s * 100.0).round() / 100.0).collect();
    assert_eq!(stations, [0.0, 40.0, 100.0], "{:?}", host.grips);
    let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
    let off = a.station_offset(Point::new(declared[1].1.point[1], declared[1].1.point[0])).unwrap().1;
    assert!(off.abs() > 1.0, "off the alignment, clear of its end grips: {off}");
    // Each grip is at the outer end of its drawn boundary line, beside the
    // region label: the place tells it from the alignment's grips.
    let ends: Vec<[f64; 2]> = host
        .on_layer(crate::corrstyle::LAYER_CORR_RGN)
        .into_iter()
        .filter_map(|e| match e {
            EntityType::Line(l) => Some([[l.start.x, l.start.y], [l.end.x, l.end.y]]),
            _ => None,
        })
        .flatten()
        .collect();
    assert!(!ends.is_empty(), "the corridor draws its boundaries");
    for (s, g) in &declared {
        assert!(ends.iter().any(|q| (q[0] - g.point[0]).abs() < 1e-9 && (q[1] - g.point[1]).abs() < 1e-9), "grip at {s} is not on a boundary line end: {:?} vs {ends:?}", g.point);
    }
    // The preview: the tick and its label at the cursor's station.
    let moved = with_config(&p, || {
        use ocs_plugin_api::host::CustomGripPhase as Ph;
        let g = &declared[1].1;
        grips.on_event(&mut host, grip_event(g, Ph::Begin, g.point));
        let r = grips.on_event(&mut host, grip_event(g, Ph::Move, at_station(&p, 55.0)));
        grips.on_event(&mut host, grip_event(g, Ph::Cancel, at_station(&p, 55.0)));
        r
    });
    assert!(moved.preview.len() > 3, "tick and label: {:?}", moved.preview);
    assert_eq!(spans(&p)[0].1, 40.0, "a cancelled drag changes nothing");
    grip_drag(&grips, &p, &mut host, &declared[1].1, at_station(&p, 55.0));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(spans(&p), [(0.0, 55.0, "Road".into()), (55.0, 100.0, "Road".into())]);
    assert_eq!(host.undo, ["Move region boundary – Main Road"]);
    let after: Vec<f64> = region_grips(&host, &p).iter().map(|(s, _)| (s * 100.0).round() / 100.0).collect();
    assert_eq!(after, [0.0, 55.0, 100.0], "re-declared after the settle");
    // The corridor's end: shortening the last region.
    let end = region_grips(&host, &p)[2].1.clone();
    grip_drag(&grips, &p, &mut host, &end, at_station(&p, 90.0));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(spans(&p), [(0.0, 55.0, "Road".into()), (55.0, 90.0, "Road".into())]);
}

/// F1.6: a boundary dragged onto its neighbour is refused with the reason,
/// and a grip whose corridor changed since it was declared is refused.
#[test]
fn a_region_grip_refuses_past_its_neighbour_and_when_stale() {
    let (p, mut host) = region_project("regiongrip-refuse");
    run(&p, &mut host, "SPLIT AT=40");
    let grips = PiGrips::new();
    with_config(&p, || grips.refresh(&mut host));
    let declared = region_grips(&host, &p);
    let saves = civil_engine::history::saves(&p.core()).len();
    host.undo.clear();
    grip_drag(&grips, &p, &mut host, &declared[1].1, at_station(&p, 100.0));
    assert!(host.errors.last().is_some_and(|e| e.contains("was not moved") && e.contains("Merge with next")), "{:?}", host.errors);
    assert!(host.infos.iter().any(|l| l.contains("Merge with next")), "the drag said so while moving: {:?}", host.infos);
    assert_eq!(spans(&p), [(0.0, 40.0, "Road".into()), (40.0, 100.0, "Road".into())]);
    assert_eq!(civil_engine::history::saves(&p.core()).len(), saves, "nothing saved");
    assert!(host.undo.is_empty());
    // Changed behind the grips' back (no refresh): refused, not guessed.
    let declared = region_grips(&host, &p);
    run(&p, &mut host, "SPLIT AT=70");
    host.errors.clear();
    grip_drag(&grips, &p, &mut host, &declared[1].1, at_station(&p, 50.0));
    assert!(host.errors.iter().any(|e| e.contains("that grip was out of date (")), "{:?}", host.errors);
    assert_eq!(spans(&p).len(), 3, "the split stands, the boundary did not move");
    assert_eq!(spans(&p)[0].1, 40.0);
    // Paused: the edit saves without redrawing, so the drawing (the grip's
    // anchor) stays and only the regions moved under the grip.
    with_config(&p, || grips.refresh(&mut host));
    let declared = region_grips(&host, &p);
    civil_engine::update::set_auto_rebuild(&p.dir, false).unwrap();
    run(&p, &mut host, "MOVE AT=70 TO=80");
    host.errors.clear();
    grip_drag(&grips, &p, &mut host, &declared[1].1, at_station(&p, 50.0));
    assert!(host.errors.iter().any(|e| e.contains("regions of corridor 'Main Road' changed")), "{:?}", host.errors);
    assert_eq!(spans(&p)[0].1, 40.0);
}

/// F1.6: an undrawn corridor has no region grips; RD_CORRGRIPS takes ON or
/// OFF only.
#[test]
fn an_undrawn_corridor_has_no_region_grips() {
    let (p, mut host) = region_project("regiongrip-undrawn");
    with_config(&p, || super::super::corr_undraw(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let grips = PiGrips::new();
    with_config(&p, || grips.refresh(&mut host));
    assert!(region_grips(&host, &p).is_empty(), "{:?}", host.grips);
    super::super::corr_grips(&mut host, "MAYBE");
    assert!(host.errors.last().is_some_and(|e| e.contains("ON or OFF")), "{:?}", host.errors);
}

/// The way from a drawn corridor to its cross sections: Corridors › Edit ›
/// Section Viewer (Pick Station) picks a point in a corridor and dispatches
/// `RD_SECTIONWINDOW <alignment> STATION=`, which opens the viewer there.
#[test]
fn a_point_picked_in_a_corridor_opens_the_section_viewer_at_that_station() {
    let (p, mut host) = region_project("sectionviewer-pick");
    with_config(&p, || super::super::section_window(&mut host, "PICK"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let mut pick = host.dialog.take().expect("the pick");
    assert!(pick.prompt().starts_with("RD_SECTIONWINDOW  Section Viewer \u{2013} Pick a point in a corridor"), "{}", pick.prompt());
    let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
    let (on, left) = a.orthogonal_at_station(30.0, civil_engine::alignment::Side::Left).unwrap();
    assert!(matches!(pick.on_point([on.e + left.e * 500.0, on.n + left.n * 500.0, 0.0]), CommandStep::NeedPoint));
    assert!(pick.prompt().contains("in no corridor"), "{}", pick.prompt());
    let line = line_of(pick.on_point([on.e + left.e * 3.0, on.n + left.n * 3.0, 0.0]));
    assert_eq!(line, "RD_SECTIONWINDOW Main Road STATION=30.000");
    with_config(&p, || super::super::section_window(&mut host, line.strip_prefix("RD_SECTIONWINDOW ").unwrap()));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|l| l.contains("--sections") && l.contains("--open 'Main Road' --station 30.000")), "{:?}", host.infos);
    with_config(&p, || super::super::section_window(&mut host, "STATION=5"));
    assert!(host.errors.last().is_some_and(|e| e.contains("needs the alignment's name")), "{:?}", host.errors);
    with_config(&p, || super::super::section_window(&mut host, "Main Road STATION=x"));
    assert!(host.errors.last().is_some_and(|e| e.contains("STATION=x")), "{:?}", host.errors);
}

/// Civil Properties' buttons run the window commands bare: with a corridor
/// selected in the drawing they open on it (its alignment, the corridor
/// itself) instead of asking which.
#[test]
fn bare_window_commands_open_on_the_selected_corridor() {
    let (p, mut host) = region_project("selected-opens");
    let main = host.on_layer(crate::sview::LAYER_CORR_FEAT)[0].common().handle;
    // A second alignment and a second corridor: bare, both commands would ask.
    let pis = [Pi::new(Point::new(50.0, 0.0), None), Pi::new(Point::new(50.0, 80.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Ramp".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    with_config(&p, || super::super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Wide FREQ=10 NAME=Wide_Road Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    host.infos.clear();
    let before = host.interactive;
    with_config(&p, || super::super::section_window(&mut host, ""));
    with_config(&p, || super::super::corr_edit(&mut host, ""));
    assert_eq!(host.interactive, before + 2, "nothing selected: each asks which");
    assert!(!host.infos.iter().any(|l| l.contains("not opened")), "{:?}", host.infos);

    host.selected = vec![main];
    let sel = with_config(&p, || crate::panels::selected(&host, &p));
    assert_eq!(sel.alignment.as_deref(), Some("Main Road"));
    assert_eq!(sel.corridor.as_deref(), Some("Main Road"));
    with_config(&p, || super::super::section_window(&mut host, ""));
    with_config(&p, || super::super::corr_edit(&mut host, ""));
    with_config(&p, || super::super::super_window(&mut host, ""));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.interactive, before + 2, "a selected corridor: no question");
    assert!(host.infos.iter().any(|l| l.contains("--sections") && l.contains("--open 'Main Road'")), "{:?}", host.infos);
    assert!(host.infos.iter().any(|l| l.contains("--composer --tab corridor --corridor 'Main Road'")), "{:?}", host.infos);
    assert!(host.infos.iter().any(|l| l.contains("--superelevation") && l.contains("--open 'Main Road'")), "{:?}", host.infos);
}

/// F1.7: Civil Properties' Add Region and Split Region buttons run the
/// commands bare; with a corridor selected the dialog is about that one,
/// with the stations that suit it.
#[test]
fn the_region_dialogs_open_on_the_selected_corridor() {
    let (p, mut host) = region_project("regiondlg-selected");
    with_config(&p, || super::super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Wide FREQ=10 NAME=Wide_Road Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let chosen = |d: &RegionDialog| {
        d.modal_dialog().unwrap().rows.iter().flat_map(|r| &r.controls).find_map(|c| match c {
            DialogControl::Choice { id, options, default_index, .. } if id == "corridor" => Some(options[*default_index].clone()),
            _ => None,
        })
    };
    for mode in [Mode::Add, Mode::Split] {
        let mut d = region_dialog(&p, mode);
        for name in ["Wide Road", "Main Road", "No Such Corridor"] {
            let before = chosen(&d);
            d.on_corridor(&p, name);
            let want = if name == "No Such Corridor" { before } else { Some(name.to_owned()) };
            assert_eq!(chosen(&d), want);
        }
    }
    // The buttons are command starts: the dialog opens first.
    let before = host.interactive;
    with_config(&p, || super::super::corr_add_region(&mut host, ""));
    with_config(&p, || super::super::corr_split(&mut host, ""));
    assert_eq!(host.interactive, before + 2);
    assert!(host.errors.is_empty(), "{:?}", host.errors);
}

/// Review F1.9: a pick that snaps to the alignment's END on an alignment
/// 100.046 m long was sent as `TO=100.05`, which the dialog's own check
/// refuses as past the end, again at every try. A pick on the alignment's
/// start or end means that end, as Enter does.
#[test]
fn a_pick_on_the_alignments_end_is_the_end_whatever_its_decimals() {
    use super::super::corridor::CorridorDialog;
    let p = hunt_project("corridor-picked-end", 99.0);
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.046, 0.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Main Road".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    p.save_profile(&ProfileData { name: "FG".into(), alignment: "Main Road".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(100.046, 100.0)], ..Default::default() }).unwrap();
    save_assembly(&p, "Road", 3.5, 1.5, 0.0, None);
    let mut d = CorridorDialog::from_project_with(&p, &std::env::temp_dir().join("civil-no-library")).unwrap();
    let mut v = std::collections::HashMap::new();
    v.insert("surface".to_string(), DialogValue::Choice { index: 0, text: String::new() });
    v.insert("pick".to_string(), DialogValue::Bool(true));
    // The suggested name cleared: a blank name is the alignment's.
    v.insert("name".to_string(), DialogValue::Text(String::new()));
    assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
    d.on_point(at_station(&p, 20.0));
    // 0.3 m short of the end: the pick snaps to END (100.046).
    let line = line_of(d.on_point(at_station(&p, 99.75)));
    assert!(line.contains("FROM=20.00") && !line.contains("TO="), "the end, not a rounded station: {line}");
    let mut host = TestHost::new();
    with_config(&p, || super::super::corridor(&mut host, line.strip_prefix("RD_CORRIDOR ").unwrap()));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let got = spans(&p);
    assert!((got[0].0 - 20.0).abs() < 1e-9 && (got[0].1 - 100.046).abs() < 1e-6, "{got:?}");
}

/// F1.9 through the command: with **Pick From and To on plan** ticked the
/// dialog goes on to two picks, and the line they dispatch builds the
/// corridor over the picked range and opens no dialog and no pick.
#[test]
fn a_corridor_made_with_picked_stations_builds_without_a_dialog() {
    use super::super::corridor::CorridorDialog;
    let p = hunt_project("corridor-picked", 99.0);
    save_assembly(&p, "Road", 3.5, 1.5, 0.0, None);
    let mut d = CorridorDialog::from_project_with(&p, &std::env::temp_dir().join("civil-no-library")).unwrap();
    let def = d.modal_dialog().unwrap();
    let index_of = |id: &str, want: &str| {
        def.rows.iter().flat_map(|r| &r.controls).find_map(|c| match c {
            DialogControl::Choice { id: i, options, .. } if i == id => options.iter().position(|o| o.starts_with(want)),
            _ => None,
        })
    };
    let mut v = std::collections::HashMap::new();
    v.insert("alignment".to_string(), DialogValue::Choice { index: index_of("alignment", "Main Road").expect("Main Road has a design profile"), text: String::new() });
    v.insert("assembly".to_string(), DialogValue::Choice { index: index_of("assembly", "Road").expect("Road is offered"), text: String::new() });
    v.insert("surface".to_string(), DialogValue::Choice { index: 0, text: String::new() });
    v.insert("pick".to_string(), DialogValue::Bool(true));
    // The suggested name cleared: a blank name is the alignment's.
    v.insert("name".to_string(), DialogValue::Text(String::new()));
    assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
    assert!(d.modal_dialog().is_none(), "picking: no dialog");
    d.on_point(at_station(&p, 20.0));
    let line = line_of(d.on_point(at_station(&p, 60.0)));
    assert!(line.contains("FROM=20.00 TO=60.00") && line.ends_with("Main Road"), "{line}");
    let mut host = TestHost::new();
    let before = host.interactive;
    with_config(&p, || super::super::corridor(&mut host, line.strip_prefix("RD_CORRIDOR ").unwrap()));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.interactive, before, "the dispatched line starts no dialog and no pick");
    assert_eq!(spans(&p).iter().map(|(s, e, _)| (*s, *e)).collect::<Vec<_>>(), [(20.0, 60.0)]);
}

/// User, 2026-11-20: a region added past the corridor's end leaves no gap;
/// the end region stretches to meet it and the message says what moved.
#[test]
fn a_region_added_past_the_corridors_end_stretches_the_last_region_to_meet_it() {
    let (p, mut host) = region_project("corrregion-close-gap");
    // The corridor now ends at 40.
    run(&p, &mut host, "MOVE AT=100 TO=40");
    assert_eq!(spans(&p), [(0.0, 40.0, "Road".into())]);
    host.infos.clear();
    run(&p, &mut host, "ADD FROM=70 TO=100 ASSEMBLY=Wide");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(spans(&p), [(0.0, 70.0, "Road".into()), (70.0, 100.0, "Wide".into())]);
    let text = host.infos.join("\n");
    assert!(text.contains("added R2 0+070.00 → 0+100.00 · Wide"), "{text}");
    assert!(text.contains("region 1 stretched to meet it: its end moved from 0+040.00 to 0+070.00 (no gap is left)"), "{text}");
    host.infos.clear();
    run(&p, &mut host, "LIST");
    assert!(!host.infos.join("\n").contains("(no region"), "{}", host.infos.join("\n"));
}

fn red(wires: &[PreviewWire]) -> usize {
    wires.iter().filter(|w| matches!(w, PreviewWire::Polyline { color, .. } | PreviewWire::Circle { color, .. } | PreviewWire::Arc { color, .. } if *color == Some(crate::station_pick::REFUSED))).count()
}

/// User, 2026-11-20: a picked range the edit would refuse is not sent to
/// the command line to fail there. The pick stays active, the preview is
/// red over a refused range, the prompt says why, and no dialog opens.
#[test]
fn a_refused_picked_range_keeps_the_pick_and_says_why_in_the_prompt() {
    let (p, _) = region_project("regiondlg-pick-refused");
    let picking = |d: &mut RegionDialog| {
        assert!(matches!(d.on_dialog_response(submitted(&[("pick", DialogValue::Bool(true)), ("assembly", DialogValue::Choice { index: 0, text: String::new() })])), CommandStep::NeedPoint));
    };
    let mut d = region_dialog(&p, Mode::Add);
    picking(&mut d);
    d.on_point(at_station(&p, 30.0));
    // Too short (the corridor steps every 10 m): red under the cursor.
    assert!(red(&d.on_cursor_move(at_station(&p, 35.0))) > 0, "a refused range is red");
    assert_eq!(red(&d.on_cursor_move(at_station(&p, 70.0))), 0, "a good one is not");
    assert!(matches!(d.on_point(at_station(&p, 35.0)), CommandStep::NeedPoint), "refused: nothing is dispatched");
    let prompt = d.prompt();
    assert!(prompt.starts_with("RD_CORRADDREGION  Can't add there: ") && prompt.contains("longer than one frequency step") && prompt.contains("pick another To station"), "{prompt}");
    assert!(d.modal_dialog().is_none(), "never a dialog after a pick");
    // The pick is still on: a good To goes through.
    assert_eq!(line_of(d.on_point(at_station(&p, 70.0))), "RD_CORRREGION Main Road ADD FROM=30.00 TO=70.00");

    // When it is From that is wrong, the From mark (red under the cursor)
    // takes From back.
    let mut d = region_dialog(&p, Mode::Add);
    picking(&mut d);
    d.on_point(at_station(&p, 95.0));
    assert!(matches!(d.on_point(at_station(&p, 98.0)), CommandStep::NeedPoint));
    assert!(d.prompt().contains("click the From mark to pick From again"), "{}", d.prompt());
    let on_mark = d.on_cursor_move(at_station(&p, 95.0));
    assert!(red(&on_mark) > 0 && red(&on_mark) == on_mark.len(), "the From mark is red under the cursor");
    assert!(matches!(d.on_point(at_station(&p, 95.0)), CommandStep::NeedPoint));
    assert!(d.prompt().contains("Pick the From station") && !d.prompt().contains("Can't"), "{}", d.prompt());
    d.on_point(at_station(&p, 0.0));
    assert_eq!(line_of(d.on_point(at_station(&p, 50.0))), "RD_CORRREGION Main Road ADD FROM=0.00 TO=50.00");

    // Enter (to the alignment's end) is checked the same way.
    let mut d = region_dialog(&p, Mode::Add);
    picking(&mut d);
    d.on_point(at_station(&p, 95.0));
    assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
    assert!(d.prompt().contains("Can't add there"), "{}", d.prompt());
    assert!(matches!(d.on_point(at_station(&p, 95.0)), CommandStep::NeedPoint), "From taken back");
    d.on_point(at_station(&p, 60.0));
    assert_eq!(line_of(d.on_enter()), "RD_CORRREGION Main Road ADD FROM=60.00 TO=100.00");

    // Split at a region's edge.
    let mut d = region_dialog(&p, Mode::Split);
    picking(&mut d);
    assert!(red(&d.on_cursor_move(at_station(&p, 0.0))) > 0);
    assert_eq!(red(&d.on_cursor_move(at_station(&p, 45.0))), 0);
    assert!(matches!(d.on_point(at_station(&p, 0.0)), CommandStep::NeedPoint));
    assert!(d.prompt().starts_with("RD_CORRSPLIT  Can't split there: ") && d.prompt().contains("at the edge of a region"), "{}", d.prompt());
    assert!(d.modal_dialog().is_none());
    assert_eq!(line_of(d.on_point(at_station(&p, 45.0))), "RD_CORRREGION Main Road SPLIT AT=45.00");
}

/// User, 2026-11-25: Create Corridor opens with a real name. It is
/// `<alignment> Corridor`, free in the project (` 2` on a clash), and left as
/// suggested it follows the alignment chosen; a typed name stays.
#[test]
fn create_corridor_opens_with_a_suggested_name() {
    use super::super::corridor::CorridorDialog;
    let p = hunt_project("corridor-suggested-name", 99.0);
    save_assembly(&p, "Road", 3.5, 1.5, 0.0, None);
    let library = std::env::temp_dir().join("civil-no-library");
    let name_of = |d: &CorridorDialog| {
        d.modal_dialog().unwrap().rows.iter().flat_map(|r| &r.controls).find_map(|c| match c {
            DialogControl::Text { id, default, .. } if id == "name" => Some(default.clone()),
            _ => None,
        })
    };
    let mut d = CorridorDialog::from_project_with(&p, &library).unwrap();
    assert_eq!(name_of(&d).as_deref(), Some("Main Road Corridor"));
    // Created as suggested: the typed line carries the name, and the corridor has it.
    let mut v = std::collections::HashMap::new();
    v.insert("surface".to_string(), DialogValue::Choice { index: 0, text: String::new() });
    v.insert("name".to_string(), DialogValue::Text("Main Road Corridor".into()));
    let line = line_of(d.on_dialog_response(DialogResponse::Submitted(v)));
    assert!(line.contains("NAME=Main_Road_Corridor"), "{line}");
    let mut host = TestHost::new();
    with_config(&p, || super::super::corridor(&mut host, line.strip_prefix("RD_CORRIDOR ").unwrap()));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(reloaded(&p).corridors().iter().any(|c| c.name == "Main Road Corridor"));
    // The next one does not land on it.
    let d = CorridorDialog::from_project_with(&reloaded(&p), &library).unwrap();
    assert_eq!(name_of(&d).as_deref(), Some("Main Road Corridor 2"));
    // A typed name is kept when the dialog comes back with a refusal.
    let mut d = CorridorDialog::from_project_with(&reloaded(&p), &library).unwrap();
    let mut v = std::collections::HashMap::new();
    v.insert("name".to_string(), DialogValue::Text("North Leg".into()));
    v.insert("from".to_string(), DialogValue::Text("not a station".into()));
    assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
    assert_eq!(name_of(&d).as_deref(), Some("North Leg"));
}
