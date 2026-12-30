// SPDX-License-Identifier: GPL-3.0-or-later
//! The bare-button dialogs of `forms.rs` on a synthetic project: each
//! button that used to print a line of syntax opens a dialog, its button
//! dispatches the typed line (which then runs), a refusal reopens the page
//! with the reason and the values kept, and only Add Structure goes on to
//! a pick, with its mark following the cursor.

use super::super::profiles_hunt::{flat_surface, hunt_project, with_config, TestHost};
use super::*;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

type Cmd = fn(&mut dyn HostApi, &str);

/// "Main Road" (200 m), ground "EG", the storm network "Storm" (S1 to S3,
/// P1 and P2) and the water network "Main W".
fn project(tag: &str) -> Project {
    let p = hunt_project(tag, 200.0, false, 100.0);
    p.save_surface(&flat_surface("EG", 100.0)).unwrap();
    run(&p, pipe_net, "Storm AT=0,0;0,50;0,100");
    run(&p, pipe_net, "Main_W KIND=water AT=10,0;10,50;10,100");
    p
}

/// Run a typed line; it must not be refused.
fn run(p: &Project, f: Cmd, args: &str) -> TestHost {
    let mut host = TestHost::new();
    with_config(p, || f(&mut host, args));
    assert!(host.errors.is_empty(), "{args}: {:?}", host.errors);
    host
}

/// The dialog a bare press opens.
fn open(p: &Project, f: Cmd) -> Box<dyn InteractiveCommand> {
    let mut host = run(p, f, "");
    assert_eq!(host.started.len(), 1, "a bare press opens one dialog: {:?}", host.infos);
    let d = host.started.pop().unwrap();
    assert!(d.modal_dialog().is_some());
    d
}

fn c(i: usize) -> DialogValue {
    DialogValue::Choice { index: i, text: String::new() }
}

fn t(s: &str) -> DialogValue {
    DialogValue::Text(s.into())
}

fn submit(d: &mut Box<dyn InteractiveCommand>, values: &[(&str, DialogValue)]) -> CommandStep {
    d.on_dialog_response(DialogResponse::Submitted(values.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()))
}

fn line(step: CommandStep) -> String {
    match step {
        CommandStep::Dispatch(l) => l,
        other => panic!("expected a dispatch, got {other:?}"),
    }
}

fn options(def: &DialogDef, id: &str) -> Vec<String> {
    def.rows.iter().flat_map(|r| &r.controls).find_map(|c| match c {
        DialogControl::Choice { id: i, options, .. } if i == id => Some(options.clone()),
        _ => None,
    }).unwrap_or_else(|| panic!("no dropdown '{id}' in '{}'", def.title))
}

fn text_default(def: &DialogDef, id: &str) -> String {
    def.rows.iter().flat_map(|r| &r.controls).find_map(|c| match c {
        DialogControl::Text { id: i, default, .. } if i == id => Some(default.clone()),
        _ => None,
    }).unwrap_or_else(|| panic!("no field '{id}' in '{}'", def.title))
}

fn message(def: &DialogDef) -> String {
    def.rows.iter().flat_map(|r| &r.controls).find_map(|c| match c {
        DialogControl::InfoText { text, .. } => Some(text.clone()),
        _ => None,
    }).unwrap_or_default()
}

fn net(p: &Project, name: &str) -> PipeNetwork {
    pipenet::load_network(&p.dir, name).unwrap().1
}

#[test]
fn add_structure_asks_then_picks_with_the_structure_following_the_cursor() {
    let p = project("forms-structadd");
    let mut d = open(&p, struct_add);
    let def = d.modal_dialog().unwrap();
    assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Add Structure", "Next"));
    assert_eq!(options(&def, "net"), ["Main W, water (pressure)", "Storm, storm"]);
    assert!(matches!(submit(&mut d, &[("net", c(1))]), CommandStep::NeedPoint));
    let def = d.modal_dialog().unwrap();
    assert_eq!(options(&def, "join")[..3], ["No pipe", "A pipe to S1", "A pipe to S2"]);
    // A pipe size with no pipe: refused, and the size is kept.
    assert!(matches!(submit(&mut d, &[("kind", c(2)), ("join", c(0)), ("size", t("375"))]), CommandStep::NeedPoint));
    let def = d.modal_dialog().unwrap();
    assert!(message(&def).starts_with("Not added: a pipe size needs a pipe"), "{}", message(&def));
    assert_eq!(text_default(&def, "size"), "375");
    // A grate inlet with a pipe to S2: the dialog closes and owns the pick.
    assert!(matches!(submit(&mut d, &[("kind", c(2)), ("join", c(2)), ("size", t("375"))]), CommandStep::NeedPoint));
    assert!(d.modal_dialog().is_none());
    assert_eq!(d.prompt(), "RD_STRUCTADD  Pick the structure's centre:");
    // Its outline at the inlet's size, its centre and the pipe to S2
    // (at 0, 50) follow the cursor.
    let wires = d.on_cursor_move([20.0, 25.0, 0.0]);
    assert!(wires.iter().any(|w| matches!(w, PreviewWire::Circle { center, radius, .. } if *center == [20.0, 25.0, 0.0] && *radius >= 0.45)), "{wires:?}");
    assert!(wires.iter().any(|w| matches!(w, PreviewWire::Polyline { points, .. } if points[..] == [[0.0, 50.0, 0.0], [20.0, 25.0, 0.0]])), "{wires:?}");
    let l = line(d.on_point([20.0, 25.0, 0.0]));
    assert_eq!(l, "RD_STRUCTADD Storm KIND=grate TO=S2 SIZE=375 AT=20,25");
    assert!(matches!(d.on_enter(), CommandStep::Done));
    let host = run(&p, struct_add, l.strip_prefix("RD_STRUCTADD ").unwrap());
    assert!(host.started.is_empty(), "the line runs: no dialog, no pick");
    assert_eq!(net(&p, "Storm").structures.len(), 4);
}

#[test]
fn the_edits_open_on_the_parts_values_and_send_only_what_changed() {
    let p = project("forms-edit");
    // Edit Pipe: network, then the pipe, then its values.
    let mut d = open(&p, pipe_edit);
    submit(&mut d, &[("net", c(1))]);
    let def = d.modal_dialog().unwrap();
    assert_eq!((options(&def, "part"), def.submit_label.as_str()), (vec!["P1 (S1 to S2)".to_owned(), "P2 (S2 to S3)".into()], "Next"));
    submit(&mut d, &[("part", c(1))]);
    let def = d.modal_dialog().unwrap();
    let was = net(&p, "Storm").pipes[1].clone();
    assert_eq!((text_default(&def, "n"), text_default(&def, "inv"), def.submit_label.as_str()), (was.n.to_string(), "auto".to_owned(), "Apply"));
    let same = [("d", t(&text_default(&def, "d"))), ("material", t(&was.material)), ("n", t(&was.n.to_string())), ("inv", t("auto"))];
    // Nothing changed: said, not dispatched.
    assert!(matches!(submit(&mut d, &same), CommandStep::NeedPoint));
    assert!(message(&d.modal_dialog().unwrap()).contains("nothing was changed"));
    let mut changed = same.clone();
    changed[2].1 = t("0.011");
    let l = line(submit(&mut d, &changed));
    assert_eq!(l, "RD_PIPEEDIT Storm P2 N=0.011");
    assert!(d.modal_dialog().is_none());
    run(&p, pipe_edit, l.strip_prefix("RD_PIPEEDIT ").unwrap());
    assert_eq!(net(&p, "Storm").pipes[1].n, 0.011);
    // Edit Structure: a junk number reopens with it kept.
    let mut d = open(&p, struct_edit);
    submit(&mut d, &[("net", c(1))]);
    submit(&mut d, &[("part", c(0))]);
    let def = d.modal_dialog().unwrap();
    assert_eq!(text_default(&def, "rim"), "auto");
    let s = net(&p, "Storm").structures[0].clone();
    let values = |sump: &str| [("kind", c(0)), ("rim", t("auto")), ("sump", t(sump)), ("d", t(&s.diameter.to_string())), ("k", t(&text_default(&def, "k"))), ("q", t(&s.inflow.to_string()))];
    assert!(matches!(submit(&mut d, &values("zzq")), CommandStep::NeedPoint));
    let again = d.modal_dialog().unwrap();
    assert!(message(&again).starts_with("Not applied: Sump depth: 'zzq' is not a number"), "{}", message(&again));
    assert_eq!(text_default(&again, "sump"), "zzq");
    let l = line(submit(&mut d, &values("0.75")));
    assert_eq!(l, "RD_STRUCTEDIT Storm S1 SUMP=0.75");
    run(&p, struct_edit, l.strip_prefix("RD_STRUCTEDIT ").unwrap());
    assert_eq!(net(&p, "Storm").structures[0].sump, 0.75);
}

#[test]
fn add_delete_draw_and_flows_dispatch_their_typed_lines() {
    let p = project("forms-lines");
    // Add Pipe: two different structures.
    let mut d = open(&p, pipe_add);
    submit(&mut d, &[("net", c(1))]);
    assert!(matches!(submit(&mut d, &[("from", c(0)), ("to", c(0)), ("d", t(""))]), CommandStep::NeedPoint));
    assert!(message(&d.modal_dialog().unwrap()).starts_with("Not added: a pipe runs between two structures"));
    // S1 drains to S2 already: said here, with the values kept (hunt 4).
    assert!(matches!(submit(&mut d, &[("from", c(0)), ("to", c(2)), ("d", t("450"))]), CommandStep::NeedPoint));
    let def = d.modal_dialog().unwrap();
    assert!(message(&def).starts_with("Not added: S1 has its outlet already (pipe P1 to S2)"), "{}", message(&def));
    assert_eq!(text_default(&def, "d"), "450");
    // With P1 gone the dialog opens on S1 and the first structure it can
    // drain to, and Add sends that pipe.
    let q = project("forms-lines-add");
    run(&q, pipe_del, "Storm P1");
    let mut d = open(&q, pipe_add);
    submit(&mut d, &[("net", c(1))]);
    let def = d.modal_dialog().unwrap();
    let shown = |id: &str| def.rows.iter().flat_map(|r| &r.controls).find_map(|c| match c {
        DialogControl::Choice { id: i, default_index, .. } if i == id => Some(*default_index),
        _ => None,
    });
    assert_eq!((shown("from"), shown("to")), (Some(0), Some(1)));
    assert_eq!(line(submit(&mut d, &[("from", c(0)), ("to", c(2)), ("d", t("450"))])), "RD_PIPEADD Storm FROM=S1 TO=S3 D=450");
    // Delete Pipes: the pipes, then the structures.
    let mut d = open(&p, pipe_del);
    submit(&mut d, &[("net", c(1))]);
    let def = d.modal_dialog().unwrap();
    assert_eq!((options(&def, "what").len(), def.submit_label.as_str()), (5, "Delete"));
    assert_eq!(line(submit(&mut d, &[("what", c(2))])), "RD_PIPEDEL Storm STRUCT=S1");
    let mut d = open(&p, pipe_del);
    submit(&mut d, &[("net", c(1))]);
    let l = line(submit(&mut d, &[("what", c(1))]));
    assert_eq!(l, "RD_PIPEDEL Storm P2");
    run(&p, pipe_del, "Storm P2");
    assert_eq!(net(&p, "Storm").pipes.len(), 1);
    // Draw Pipe Network: every network first.
    let mut d = open(&p, pipe_draw);
    assert_eq!(options(&d.modal_dialog().unwrap(), "net")[0], "All networks (*)");
    assert_eq!(line(submit(&mut d, &[("net", c(0))])), "RD_PIPEDRAW *");
    let mut d = open(&p, pipe_draw);
    assert_eq!(line(submit(&mut d, &[("net", c(1))])), "RD_PIPEDRAW Main_W");
    // Pipe Flows works on gravity networks: one here, so no network page.
    let mut d = open(&p, pipe_flow);
    assert!(message(&d.modal_dialog().unwrap()).starts_with("Network 'Storm': storm, 3 structures, 1 pipe."));
    let l = line(submit(&mut d, &[("what", c(0)), ("struct", c(0)), ("q", t("0.05"))]));
    assert_eq!(l, "RD_PIPEFLOW Storm STRUCT=S1 Q=0.05");
    run(&p, pipe_flow, "Storm STRUCT=S1 Q=0.05");
    assert_eq!(net(&p, "Storm").structures[0].inflow, 0.05);
    let mut d = open(&p, pipe_flow);
    assert_eq!(line(submit(&mut d, &[("what", c(1)), ("struct", c(0)), ("q", t("zzq"))])), "RD_PIPEFLOW Storm LIST");
    // Catchments by area.
    let mut d = open(&p, pipe_catch);
    assert_eq!(line(submit(&mut d, &[("what", c(0)), ("struct", c(1)), ("area", t("1.5")), ("c", t("0.6")), ("name", t("North lot"))])), "RD_PIPECATCH Storm S2 AREA=1.5 C=0.6 NAME=North_lot");
    run(&p, pipe_catch, "Storm S2 AREA=1.5 C=0.6 NAME=North_lot");
}

#[test]
fn the_water_dialogs_take_the_water_network_and_one_network_computes_at_once() {
    let p = project("forms-water");
    // One water network and nothing to ask: the button runs it as before.
    let mut host = TestHost::new();
    with_config(&p, || water_run(&mut host, ""));
    assert!(host.started.is_empty(), "no dialog for one network");
    // A source: the chosen kind's fields are read, the others are not.
    let mut d = open(&p, water_source);
    assert!(message(&d.modal_dialog().unwrap()).starts_with("Network 'Main W': water"));
    let v = |kind: usize, head: &str| [("node", c(0)), ("kind", c(kind)), ("head", t(head)), ("base", t("")), ("level", t("")), ("curve", t("zzq"))];
    assert!(matches!(submit(&mut d, &v(0, "")), CommandStep::NeedPoint));
    assert!(message(&d.modal_dialog().unwrap()).starts_with("Not applied: Reservoir head"));
    let l = line(submit(&mut d, &v(0, "120")));
    assert_eq!(l, "RD_WATERSOURCE Main_W AT=S1 RESERVOIR HEAD=120");
    run(&p, water_source, l.strip_prefix("RD_WATERSOURCE ").unwrap());
    let mut d = open(&p, water_source);
    assert!(matches!(submit(&mut d, &v(2, "")), CommandStep::NeedPoint));
    assert!(message(&d.modal_dialog().unwrap()).contains("Pump curve"));
    // A demand, a fitting and a lowering.
    let mut d = open(&p, water_demand);
    assert_eq!(line(submit(&mut d, &[("what", c(0)), ("node", c(2)), ("q", t("3.5")), ("fire", t(""))])), "RD_WATERDEMAND Main_W AT=S3 Q=3.5");
    run(&p, water_demand, "Main_W AT=S3 Q=3.5");
    let mut d = open(&p, water_fit);
    assert_eq!(line(submit(&mut d, &[("node", c(1)), ("type", t("auto"))])), "RD_WATERFIT Main_W AT=S2 TYPE=auto");
    let mut d = open(&p, water_lower);
    let v = |to: &str| [("pipe", c(0)), ("from", t("10")), ("to", t(to)), ("dz", t("-0.6"))];
    assert!(matches!(submit(&mut d, &v("5")), CommandStep::NeedPoint));
    assert!(message(&d.modal_dialog().unwrap()).contains("must be past From"));
    assert_eq!(line(submit(&mut d, &v("25"))), "RD_WATERLOWER Main_W PIPE=P1 FROM=10 TO=25 DZ=-0.6");
    // With a second water network Compute asks which.
    run(&p, pipe_net, "Loop KIND=water AT=30,0;30,50");
    let mut d = open(&p, water_run);
    let def = d.modal_dialog().unwrap();
    assert_eq!((options(&def, "net"), def.submit_label.as_str()), (vec!["Loop, water (pressure)".to_owned(), "Main W, water (pressure)".into()], "Compute"));
    assert_eq!(line(submit(&mut d, &[("net", c(1))])), "RD_WATERRUN Main_W");
}

#[test]
fn a_project_without_what_the_button_needs_says_so() {
    let p = hunt_project("forms-empty", 200.0, false, 100.0);
    let refused = |f: Cmd| {
        let mut host = TestHost::new();
        with_config(&p, || f(&mut host, ""));
        assert!(host.started.is_empty());
        host.errors.pop().unwrap_or_else(|| panic!("not refused: {:?}", host.infos))
    };
    for f in [struct_add as Cmd, pipe_add, pipe_del, pipe_edit, struct_edit, pipe_draw, pipe_flow, pipe_catch, water_run, water_demand, water_source, water_fit, water_lower] {
        assert!(refused(f).contains("No pipe networks yet: make one with Site & Utilities \u{203a} Pipe Networks \u{203a} Pipe Network"));
    }
    for f in [parcel_table as Cmd, parcel_delete, parcel_edit] {
        assert!(refused(f).contains("no parcels"));
    }
    for f in [trav_delete as Cmd, trav_points] {
        assert!(refused(f).contains("no traverses"));
    }
    // A storm network alone: the water buttons name what is missing.
    p.save_surface(&flat_surface("EG", 100.0)).unwrap();
    run(&p, pipe_net, "Storm AT=0,0;0,50");
    assert!(refused(water_demand).contains("no water network"));
    // Cancel changes nothing and ends.
    let mut d = open(&p, pipe_add);
    assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
    assert!(d.modal_dialog().is_none());
}

#[test]
fn parcel_buttons_ask_for_the_parcel_and_dispatch() {
    let p = hunt_project("forms-parcels", 200.0, false, 100.0);
    run(&p, parcel_cmd, "ROW ALIGN=Main_Road LEFT=10 RIGHT=10");
    let site = || parcel::sites(&p.dir).remove(0);
    let token = site().name.replace(' ', "_");
    // One site: no site page.
    let mut d = open(&p, parcel_table);
    let def = d.modal_dialog().unwrap();
    assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Parcel Tables", "Draw"));
    let l = line(submit(&mut d, &[("kind", c(0))]));
    assert_eq!(l, format!("RD_PARCELTABLE AREA SITE={token}"));
    let host = run(&p, parcel_table, l.strip_prefix("RD_PARCELTABLE ").unwrap());
    assert!(host.started.is_empty());
    // Edit: rename the first parcel.
    let number = site().parcels[0].number;
    let mut d = open(&p, parcel_edit);
    let v = |what: usize, text: &str| [("what", c(what)), ("parcel", c(0)), ("other", c(0)), ("text", t(text)), ("start", t("1"))];
    assert!(matches!(submit(&mut d, &v(1, "")), CommandStep::NeedPoint));
    assert!(message(&d.modal_dialog().unwrap()).starts_with("Not applied:"));
    let l = line(submit(&mut d, &v(1, "Lot A")));
    assert_eq!(l, format!("RD_PARCELEDIT SITE={token} RENAME PARCEL={number} NAME=Lot_A"));
    run(&p, parcel_edit, l.strip_prefix("RD_PARCELEDIT ").unwrap());
    assert_eq!(site().parcels[0].name.as_deref(), Some("Lot A"));
    let mut d = open(&p, parcel_edit);
    assert!(matches!(submit(&mut d, &v(3, "")), CommandStep::NeedPoint), "a parcel is not merged with itself");
    let mut d = open(&p, parcel_edit);
    assert_eq!(line(submit(&mut d, &v(0, ""))), format!("RD_PARCELEDIT SITE={token} RENUMBER START=1"));
    // Delete: the parcels first, the whole site last.
    let mut d = open(&p, parcel_delete);
    let what = options(&d.modal_dialog().unwrap(), "what");
    assert!(what[0].starts_with(&format!("Parcel {number}")) && what.last().unwrap().starts_with("The whole site"), "{what:?}");
    let l = line(submit(&mut d, &[("what", c(what.len() - 1))]));
    assert_eq!(l, format!("RD_PARCELDELETE SITE={token} ALL"));
    run(&p, parcel_delete, l.strip_prefix("RD_PARCELDELETE ").unwrap());
    assert!(parcel::sites(&p.dir).is_empty());
}

#[test]
fn traverse_and_idf_buttons_ask_and_dispatch() {
    let p = hunt_project("forms-survey", 200.0, false, 100.0);
    run(&p, trav_cmd, "T_1 COURSES=A,0,100;B,90,100 CONTROL=A:0,0 BSAZ=0");
    // Not adjusted yet: said in the dialog (hunt 4), not after it closed.
    let mut d = open(&p, trav_points);
    assert_eq!(options(&d.modal_dialog().unwrap(), "trav"), ["T 1 (not adjusted yet)"]);
    assert!(matches!(submit(&mut d, &[("trav", c(0)), ("n", t("")), ("what", c(0))]), CommandStep::NeedPoint));
    assert!(message(&d.modal_dialog().unwrap()).starts_with("Not created: 'T 1' is not adjusted yet"), "{}", message(&d.modal_dialog().unwrap()));
    run(&p, trav_adjust, "T_1");
    let mut d = open(&p, trav_points);
    let v = |n: &str| [("trav", c(0)), ("n", t(n)), ("what", c(1))];
    assert!(matches!(submit(&mut d, &v("zzq")), CommandStep::NeedPoint));
    assert_eq!(text_default(&d.modal_dialog().unwrap(), "n"), "zzq");
    let l = line(submit(&mut d, &v("500")));
    assert_eq!(l, "RD_TRAVPOINTS T_1 N=500 WHAT=STATIONS");
    let mut d = open(&p, trav_delete);
    let def = d.modal_dialog().unwrap();
    assert_eq!((def.title.as_str(), def.submit_label.as_str(), options(&def, "trav")), ("Delete Traverse", "Delete", vec!["T 1".to_owned()]));
    assert_eq!(line(submit(&mut d, &[("trav", c(0))])), "RD_TRAVDELETE T_1");
    run(&p, trav_delete, "T_1");
    assert!(sv::names(&p.dir).is_empty());
    // IDF: no curves yet, so the dialog opens on adding one.
    let mut d = open(&p, idf_cmd);
    let v = |what: usize, rp: &str| [("what", c(what)), ("rp", t(rp)), ("a", t("1000")), ("b", t("10")), ("c", t("0.8"))];
    assert!(matches!(submit(&mut d, &v(0, "")), CommandStep::NeedPoint));
    assert!(message(&d.modal_dialog().unwrap()).starts_with("Not applied: Return period"));
    let l = line(submit(&mut d, &v(0, "10")));
    assert_eq!(l, "RD_IDF SET RP=10 A=1000 B=10 C=0.8");
    run(&p, idf_cmd, l.strip_prefix("RD_IDF ").unwrap());
    // With a curve it opens on the list; the typed list still prints.
    let mut d = open(&p, idf_cmd);
    let def = d.modal_dialog().unwrap();
    assert!(message(&def).contains("The project has 1 curve"));
    let values: Vec<(&str, DialogValue)> = vec![("what", c(1)), ("rp", t("")), ("a", t("")), ("b", t("")), ("c", t(""))];
    assert_eq!(line(submit(&mut d, &values)), "RD_IDF LIST");
    let host = run(&p, idf_cmd, "LIST");
    assert!(host.started.is_empty() && host.infos.iter().any(|l| l.contains("1 IDF curve")), "{:?}", host.infos);
}

// ── Review of round 3 (docs/review-ux3.md) ──────────────────────────────

/// Run a dispatched line through its command, as the host does: it must
/// parse, be accepted, and start no pick (the Enter that ends a dispatched
/// line would cancel one).
fn dispatch(p: &Project, l: &str) -> TestHost {
    let (cmd, args) = l.split_once(' ').unwrap_or((l, ""));
    let f: Cmd = match cmd {
        "RD_STRUCTADD" => struct_add,
        "RD_PIPEADD" => pipe_add,
        "RD_PIPEDEL" => pipe_del,
        "RD_PIPEEDIT" => pipe_edit,
        "RD_STRUCTEDIT" => struct_edit,
        "RD_PIPEDRAW" => pipe_draw,
        "RD_PIPEFLOW" => pipe_flow,
        "RD_PIPECATCH" => pipe_catch,
        "RD_WATERRUN" => water_run,
        "RD_WATERDEMAND" => water_demand,
        "RD_WATERSOURCE" => water_source,
        "RD_WATERFIT" => water_fit,
        "RD_WATERLOWER" => water_lower,
        "RD_PARCELTABLE" => parcel_table,
        "RD_PARCELDELETE" => parcel_delete,
        "RD_PARCELEDIT" => parcel_edit,
        "RD_TRAVDELETE" => trav_delete,
        "RD_TRAVPOINTS" => trav_points,
        "RD_IDF" => idf_cmd,
        other => panic!("no command for '{other}'"),
    };
    assert!(!args.trim().is_empty(), "'{l}' would be a bare press again");
    let mut host = TestHost::new();
    with_config(p, || f(&mut host, args));
    assert!(host.errors.is_empty(), "{l}: {:?}", host.errors);
    assert!(host.started.is_empty(), "{l}: a dispatched line must not start a pick or a dialog");
    host
}

/// Open `f`'s dialog and walk its pages with `pages`; the last one's line.
fn form_line(p: &Project, f: Cmd, pages: &[&[(&str, DialogValue)]]) -> String {
    let mut d = open(p, f);
    let (last, first) = pages.split_last().unwrap();
    for page in first {
        assert!(matches!(submit(&mut d, page), CommandStep::NeedPoint));
        let m = message(&d.modal_dialog().unwrap());
        assert!(!m.starts_with("Not "), "{m}");
    }
    match submit(&mut d, last) {
        CommandStep::Dispatch(l) => l,
        other => panic!("expected a dispatch, got {other:?}: {}", d.modal_dialog().map(|d| message(&d)).unwrap_or_default()),
    }
}

/// Every line a form can dispatch runs in its command (most of these were
/// only compared as text before).
#[test]
fn every_dispatched_line_runs_in_its_command() {
    let p = project("forms-all-lines");
    let storm: &[(&str, DialogValue)] = &[("net", c(1))];
    // Pipe edit: size, material, inverts by hand and back to the rules.
    let was = net(&p, "Storm").pipes[0].clone();
    let l = form_line(&p, pipe_edit, &[storm, &[("part", c(0))], &[("d", t("450")), ("material", t("PVC")), ("n", t(&was.n.to_string())), ("inv", t("98.5, 98.2"))]]);
    dispatch(&p, &l);
    let q = net(&p, "Storm").pipes[0].clone();
    assert!(q.locked && q.inv_start == 98.5 && q.inv_end == 98.2, "{l}: {q:?}");
    let d0 = q.nominal.map(|d| (d * 1000.0).round().to_string()).unwrap_or_default();
    let l = form_line(&p, pipe_edit, &[storm, &[("part", c(0))], &[("d", t(&d0)), ("material", t(&q.material)), ("n", t(&q.n.to_string())), ("inv", t("auto"))]]);
    assert_eq!(l, "RD_PIPEEDIT Storm P1 INV=auto");
    dispatch(&p, &l);
    assert!(!net(&p, "Storm").pipes[0].locked);
    // Structure edit: every field.
    let s = net(&p, "Storm").structures[1].clone();
    let l = form_line(&p, struct_edit, &[storm, &[("part", c(1))], &[("kind", c(2)), ("rim", t("101.25")), ("sump", t("0.3")), ("d", t("1.5")), ("k", t("0.4")), ("q", t("0.02"))]]);
    dispatch(&p, &l);
    let s2 = net(&p, "Storm").structures[1].clone();
    assert!(s2.kind != s.kind && s2.rim == 101.25 && !s2.rim_auto && s2.sump == 0.3 && s2.diameter == 1.5 && s2.inflow == 0.02, "{l}: {s2:?}");
    let l = form_line(&p, struct_edit, &[storm, &[("part", c(1))], &[("kind", c(2)), ("rim", t("auto")), ("sump", t("0.3")), ("d", t("1.5")), ("k", t("none")), ("q", t("0.02"))]]);
    assert_eq!(l, "RD_STRUCTEDIT Storm S2 RIM=auto K=none");
    dispatch(&p, &l);
    // Flows and catchments: list and clear.
    for what in [1, 2] {
        dispatch(&p, &form_line(&p, pipe_flow, &[&[("what", c(what)), ("struct", c(0)), ("q", t("0"))]]));
        // (Catchments: its three adds, then list, delete one and clear.)
        dispatch(&p, &form_line(&p, pipe_catch, &[&[("what", c([3, 5][what - 1])), ("struct", c(0)), ("area", t("")), ("c", t("0.5")), ("name", t(""))]]));
    }
    // Draw: all, and one.
    dispatch(&p, &form_line(&p, pipe_draw, &[&[("net", c(0))]]));
    dispatch(&p, &form_line(&p, pipe_draw, &[&[("net", c(2))]]));
    // Delete a pipe, add it back at a size, delete a structure.
    dispatch(&p, &form_line(&p, pipe_del, &[storm, &[("what", c(0))]]));
    assert_eq!(net(&p, "Storm").pipes.len(), 1);
    dispatch(&p, &form_line(&p, pipe_add, &[storm, &[("from", c(0)), ("to", c(2)), ("d", t("450"))]]));
    assert_eq!(net(&p, "Storm").pipes.len(), 2);
    dispatch(&p, &form_line(&p, pipe_del, &[storm, &[("what", c(2))]]));
    assert_eq!(net(&p, "Storm").structures.len(), 2);
    // Water: demands, sources of every kind, a fitting, a lowering, a run.
    dispatch(&p, &form_line(&p, water_demand, &[&[("what", c(0)), ("node", c(2)), ("q", t("3.5")), ("fire", t("30"))]]));
    for what in [1, 2] {
        dispatch(&p, &form_line(&p, water_demand, &[&[("what", c(what)), ("node", c(0)), ("q", t("0")), ("fire", t(""))]]));
    }
    let src = |kind: usize, curve: &str| -> Vec<(&str, DialogValue)> { vec![("node", c(0)), ("kind", c(kind)), ("head", t("120")), ("base", t("100")), ("level", t("4")), ("curve", t(curve))] };
    dispatch(&p, &form_line(&p, water_source, &[&src(1, "")]));
    dispatch(&p, &form_line(&p, water_source, &[&src(2, "10:40")]));
    dispatch(&p, &form_line(&p, water_source, &[&src(2, "0:50, 10:40, 20:20")]));
    dispatch(&p, &form_line(&p, water_source, &[&src(3, "")]));
    dispatch(&p, &form_line(&p, water_source, &[&src(0, "")]));
    dispatch(&p, &form_line(&p, water_fit, &[&[("node", c(1)), ("type", t("auto"))]]));
    dispatch(&p, &form_line(&p, water_lower, &[&[("pipe", c(0)), ("from", t("10")), ("to", t("25")), ("dz", t("-0.6"))]]));
    run(&p, pipe_net, "Loop KIND=water AT=30,0;30,50");
    dispatch(&p, &form_line(&p, water_run, &[&[("net", c(1))]]));
    // IDF: the example table.
    dispatch(&p, &form_line(&p, idf_cmd, &[&[("what", c(2)), ("rp", t("")), ("a", t("")), ("b", t("")), ("c", t(""))]]));
}

/// The parcel and traverse lines no test ran: tables, a parcel delete, a
/// use, a renumber, traverse points.
#[test]
fn the_parcel_and_traverse_lines_run_in_their_commands() {
    let p = hunt_project("forms-parcel-lines", 200.0, false, 100.0);
    run(&p, parcel_cmd, "ROW ALIGN=Main_Road LEFT=10 RIGHT=10");
    for kind in [1, 2] {
        dispatch(&p, &form_line(&p, parcel_table, &[&[("kind", c(kind))]]));
    }
    let v = |what: usize, text: &str, start: &str| -> Vec<(&str, DialogValue)> { vec![("what", c(what)), ("parcel", c(0)), ("other", c(1)), ("text", t(text)), ("start", t(start))] };
    dispatch(&p, &form_line(&p, parcel_edit, &[&v(2, "Open space", "1")]));
    dispatch(&p, &form_line(&p, parcel_edit, &[&v(0, "", "101")]));
    let n = parcel::sites(&p.dir)[0].parcels.len();
    if n > 1 {
        dispatch(&p, &form_line(&p, parcel_edit, &[&v(3, "", "1")]));
    }
    dispatch(&p, &form_line(&p, parcel_delete, &[&[("what", c(0))]]));
    // Traverse points, of an adjusted traverse: the line runs.
    run(&p, trav_cmd, "T_1 COURSES=A,0,100;B,90,100 CONTROL=A:0,0 BSAZ=0");
    run(&p, trav_adjust, "T_1");
    let l = form_line(&p, trav_points, &[&[("trav", c(0)), ("n", t("500")), ("what", c(2))]]);
    assert_eq!(l, "RD_TRAVPOINTS T_1 N=500 WHAT=SIDESHOTS");
    let mut host = TestHost::new();
    with_config(&p, || trav_points(&mut host, l.strip_prefix("RD_TRAVPOINTS ").unwrap()));
    assert!(host.started.is_empty() && !host.errors.iter().any(|e| e.contains("Unknown option") || e.contains("No traverse")), "{:?}", host.errors);
}

/// A network, structures and a pipe whose names hold spaces, `_` and `:`
/// (from a file made elsewhere): the line names exactly them.
#[test]
fn names_with_spaces_underscores_and_colons_reach_their_command() {
    let p = project("forms-odd-names");
    let mut n = net(&p, "Storm");
    n.structures[0].id = "MH 1".into();
    n.structures[1].id = "MH_2".into();
    n.structures[2].id = "Out:3".into();
    for q in &mut n.pipes {
        for end in [&mut q.from, &mut q.to] {
            *end = match end.as_str() {
                "S1" => "MH 1".into(),
                "S2" => "MH_2".into(),
                _ => "Out:3".into(),
            };
        }
    }
    n.pipes[0].id = "P 1".into();
    const ODD: &str = "Lot 7: North_Side";
    pipenet::save_network(&p.dir, ODD, &n).unwrap();
    // It sorts first of the three networks.
    let odd: &[(&str, DialogValue)] = &[("net", c(0))];
    let l = form_line(&p, pipe_flow, &[odd, &[("what", c(0)), ("struct", c(0)), ("q", t("0.05"))]]);
    dispatch(&p, &l);
    assert_eq!(net(&p, ODD).structures[0].inflow, 0.05, "{l}");
    let l = form_line(&p, struct_edit, &[odd, &[("part", c(0))], &[("kind", c(0)), ("rim", t("auto")), ("sump", t("0.6")), ("d", t(&n.structures[0].diameter.to_string())), ("k", t("none")), ("q", t("0.05"))]]);
    dispatch(&p, &l);
    assert_eq!(net(&p, ODD).structures[0].sump, 0.6, "{l}");
    let was = n.pipes[0].clone();
    let d0 = was.nominal.map(|d| (d * 1000.0).round().to_string()).unwrap_or_default();
    let l = form_line(&p, pipe_edit, &[odd, &[("part", c(0))], &[("d", t(&d0)), ("material", t(&was.material)), ("n", t("0.011")), ("inv", t("auto"))]]);
    dispatch(&p, &l);
    assert_eq!(net(&p, ODD).pipes[0].n, 0.011, "{l}");
    let l = form_line(&p, pipe_catch, &[odd, &[("what", c(0)), ("struct", c(0)), ("area", t("1.5")), ("c", t("0.6")), ("name", t(""))]]);
    dispatch(&p, &l);
    assert_eq!(net(&p, ODD).catchments.len(), 1, "{l}");
    dispatch(&p, &form_line(&p, pipe_catch, &[odd, &[("what", c(5)), ("struct", c(0)), ("area", t("")), ("c", t("0.5")), ("name", t(""))]]));
    // Delete the pipe "P 1", add one from "MH 1", delete the structure "MH 1".
    let l = form_line(&p, pipe_del, &[odd, &[("what", c(0))]]);
    dispatch(&p, &l);
    assert_eq!(net(&p, ODD).pipes.len(), 1, "{l}");
    let l = form_line(&p, pipe_add, &[odd, &[("from", c(0)), ("to", c(2)), ("d", t(""))]]);
    dispatch(&p, &l);
    assert_eq!(net(&p, ODD).pipes.len(), 2, "{l}");
    let l = form_line(&p, pipe_del, &[odd, &[("what", c(2))]]);
    dispatch(&p, &l);
    assert_eq!(net(&p, ODD).structures.len(), 2, "{l}");
    assert_eq!(net(&p, "Storm").structures.len(), 3, "the other network is untouched");
    // Add Structure joined to "Out:3" … and to a structure with a space.
    let mut d = open(&p, struct_add);
    submit(&mut d, odd);
    let join = options(&d.modal_dialog().unwrap(), "join");
    let to = join.iter().position(|j| j == "A pipe to Out:3").unwrap();
    assert!(matches!(submit(&mut d, &[("kind", c(0)), ("join", c(to)), ("size", t(""))]), CommandStep::NeedPoint));
    let l = line(d.on_point([40.0, 40.0, 0.0]));
    dispatch(&p, &l);
    assert_eq!(net(&p, ODD).structures.len(), 3, "{l}");
}

/// Two networks whose names differ only by `_` and a space: the typed
/// line cannot tell them apart, so the dialog refuses instead of editing
/// the other one.
#[test]
fn a_network_the_line_would_mistake_for_another_is_refused() {
    let p = project("forms-twin-names");
    let n = net(&p, "Storm");
    pipenet::save_network(&p.dir, "Storm_A", &n).unwrap();
    pipenet::save_network(&p.dir, "Storm A", &n).unwrap();
    let names: Vec<String> = pipenet::network_names(&p.dir).into_iter().filter(|n| n != "Main W").collect();
    for (pick, name) in names.iter().enumerate() {
        let mut d = open(&p, pipe_flow);
        assert!(options(&d.modal_dialog().unwrap(), "net")[pick].starts_with(&format!("{name},")));
        submit(&mut d, &[("net", c(pick))]);
        match submit(&mut d, &[("what", c(0)), ("struct", c(0)), ("q", t("0.07"))]) {
            CommandStep::Dispatch(l) => {
                dispatch(&p, &l);
                for other in &names {
                    let q = net(&p, other).structures[0].inflow;
                    assert_eq!(q == 0.07, other == name, "'{l}' for '{name}': '{other}' has inflow {q}");
                }
                dispatch(&p, &l.replace("0.07", "0"));
            }
            _ => assert!(message(&d.modal_dialog().unwrap()).contains("typed line"), "{}", message(&d.modal_dialog().unwrap())),
        }
    }
}

/// A typed size the command will refuse after the click (`D=1e308`) must
/// not reach the host as a circle of that radius: the preview falls back
/// to the mark.
#[test]
fn an_absurd_structure_size_previews_as_a_mark_not_a_huge_circle() {
    let p = project("forms-structadd-huge");
    for d in ["1e308", "1e300", "5e6"] {
        let mut host = run(&p, struct_add, &format!("Storm KIND=manhole D={d}"));
        let mut pick = host.started.pop().expect("the typed form without AT= picks");
        let wires = pick.on_cursor_move([5.0, 5.0, 0.0]);
        let radii: Vec<f64> = wires.iter().filter_map(|w| match w { PreviewWire::Circle { radius, .. } => Some(*radius), _ => None }).collect();
        assert_eq!(radii.len(), 1, "D={d}: {wires:?}");
        assert!(radii[0].is_finite() && radii[0] <= 500.0, "D={d}: a circle of radius {}", radii[0]);
    }
}
