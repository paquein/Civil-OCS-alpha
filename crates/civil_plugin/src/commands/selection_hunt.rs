// SPDX-License-Identifier: GPL-3.0-only
//! "The selection is the target" (workflow polish pass, batch 2), through
//! the plugin's own dispatcher on a fake host with a selection: every
//! registered command is run bare with an alignment selected, then with a
//! profile view selected.
//!
//! * A1: no command asks "Select an alignment:" or "Select a profile view
//!   (its grid):" for an object that is already selected.
//! * A4: Edit Corridor and the Section Viewer on a selected alignment that
//!   has no corridor.
//!
//! The pick steps themselves are tested one by one in `common.rs`.

use super::dialogs_hunt::{discard, dispatch, registered, side_road_selected, two_road_project};
use super::profiles_hunt::{with_config, TestHost};
use super::*;

const ASK_ALIGNMENT: &str = "Select an alignment:";
const ASK_VIEW: &str = "Select a profile view (its grid):";
const USING_SIDE_ROAD: &str = "Using the selected alignment 'Side Road'.";

/// The prompts of the commands a run started (dialogs left out).
fn prompts(host: &TestHost) -> Vec<String> {
    host.started.iter().filter(|c| c.modal_dialog().is_none()).map(|c| c.prompt()).collect()
}

/// What a run said, without the line the fake host adds to every command
/// (it has no grips to declare).
fn said(host: &TestHost) -> Vec<&str> {
    host.infos.iter().map(String::as_str).filter(|l| !l.contains("PI grips not declared")).collect()
}

/// The first drawn entity tagged `kind` and named `name`.
fn tagged(host: &TestHost, kind: &str, name: &str) -> Handle {
    host.doc
        .entities()
        .map(|e| e.common().handle)
        .find(|h| host.records.get(&u64::from(*h)).and_then(Tag::from_record).is_some_and(|t| t.kind == kind && t.name == name))
        .unwrap_or_else(|| panic!("nothing drawn is tagged {kind} '{name}'"))
}

/// `host` as it is before a command: nothing said, nothing started.
fn quiet(host: &mut TestHost) {
    host.infos.clear();
    host.errors.clear();
    host.undo.clear();
    host.started.clear();
    host.interactive = 0;
}

/// A1, every call site at once. Each command that asks for an alignment
/// when nothing is selected does not ask with `Side Road` selected, and
/// says in one line that it took it.
#[test]
fn no_command_asks_for_an_alignment_that_is_selected() {
    let mut asked = Vec::new();
    for (i, cmd) in registered().iter().enumerate() {
        // Nothing selected: does it ask?
        let p = two_road_project(&format!("sel-a-{i}"));
        let mut host = TestHost::new();
        with_config(&p, || dispatch(&mut host, cmd));
        let asks = prompts(&host).iter().any(|q| q.contains(ASK_ALIGNMENT));
        discard(&p);

        let p = two_road_project(&format!("sel-b-{i}"));
        let mut host = side_road_selected(&p);
        with_config(&p, || dispatch(&mut host, cmd));
        let now = prompts(&host);
        assert!(now.iter().all(|q| !q.contains(ASK_ALIGNMENT)), "{cmd} asks for the alignment that is selected: {now:?}");
        let said = host.infos.iter().filter(|l| l.as_str() == USING_SIDE_ROAD).count();
        if asks {
            asked.push(cmd.clone());
            assert_eq!(said, 1, "{cmd} took the selection without its one line: {:?}", host.infos);
            // It went on with Side Road, not with a refusal of the handle.
            assert!(host.errors.iter().all(|e| !e.contains("not an alignment") && !e.contains("bad handle")), "{cmd}: {:?}", host.errors);
        } else {
            assert!(said <= 1, "{cmd}: {:?}", host.infos);
        }
        discard(&p);
    }
    // The commands of finding A1 (the ones a two-road project makes ask).
    for cmd in ["RD_ALIGNCHECK", "RD_PIINSERT", "RD_PIDELETE", "RD_PIMOVE", "RD_ALIGNREVERSE", "RD_ALIGNEDIT", "RD_ALIGNELEMENTS", "RD_ALIGNREDRAW", "RD_PROFEDIT", "RD_SUPEREDIT", "RD_SUPERAPPLY", "RD_STAOFF", "RD_ALIGNINQ"] {
        assert!(asked.iter().any(|c| c == cmd), "{cmd} no longer asks with nothing selected, so this test does not cover it: {asked:?}");
    }
}

/// The two commands of the done-when, step by step. `RD_ALIGNCHECK` runs
/// on the selected alignment at once; `RD_PIINSERT` opens on its first
/// click prompt, and its clicks name the selected alignment by handle.
#[test]
fn align_check_and_insert_pi_run_on_the_selected_alignment() {
    let p = two_road_project("sel-two");
    let mut host = side_road_selected(&p);
    let piece = host.selected[0];
    with_config(&p, || dispatch(&mut host, "RD_ALIGNCHECK"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.interactive, 0, "no prompt: {:?}", prompts(&host));
    assert_eq!(host.infos[0], USING_SIDE_ROAD);
    assert!(host.infos.iter().any(|l| l.contains("Side Road") && l != USING_SIDE_ROAD), "the check ran on it: {:?}", host.infos);
    assert!(host.infos.iter().all(|l| !l.contains("Main Road")), "{:?}", host.infos);

    quiet(&mut host);
    with_config(&p, || dispatch(&mut host, "RD_PIINSERT"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(said(&host), [USING_SIDE_ROAD]);
    assert_eq!(host.interactive, 1);
    let step = &mut host.started[0];
    assert!(step.prompt().starts_with("RD_PIINSERT  ") && !step.prompt().contains(ASK_ALIGNMENT), "{}", step.prompt());
    assert!(!step.needs_object_pick(), "the alignment is known: the next click is a point");
    step.on_point([50.0, 150.0, 0.0]);
    let CommandStep::Dispatch(line) = step.on_enter() else { panic!("Enter applies the click") };
    assert!(line.starts_with("RD_PIINSERT ") && line.ends_with(&format!("#{:X}", u64::from(piece))), "{line}");

    // A typed name still wins over the selection, and says nothing of it.
    quiet(&mut host);
    with_config(&p, || dispatch(&mut host, "RD_ALIGNCHECK Main Road"));
    assert!(host.infos.iter().all(|l| l != USING_SIDE_ROAD) && host.infos.iter().any(|l| l.contains("Main Road")), "{:?}", host.infos);

    // Two alignments selected: which one is not known, so it asks.
    quiet(&mut host);
    with_config(&p, || dispatch(&mut host, "RD_ALIGNDRAW Main Road"));
    let main = tagged(&host, "ALIGN", "Main Road");
    host.selected.push(main);
    quiet(&mut host);
    with_config(&p, || dispatch(&mut host, "RD_ALIGNCHECK"));
    assert_eq!(prompts(&host), ["RD_ALIGNCHECK  Design Check \u{2013} Select an alignment:"]);
    assert!(said(&host).is_empty(), "{:?}", host.infos);
    discard(&p);
}

/// A selection longer than what a command reads when it starts (a road
/// selected whole is hundreds of pieces: Cad_Test's `11th Avenue` is 233)
/// is read to its end before a pick is taken (B, 2026-11-30). One road,
/// however long: taken. A second road past the first 200 pieces: the
/// command asks, and Reverse Alignment changes nothing.
#[test]
fn a_long_selection_is_read_to_its_end_before_it_is_the_pick() {
    let p = two_road_project("sel-long");
    let mut host = side_road_selected(&p);
    let side: Vec<Handle> = host.doc.entities().map(|e| e.common().handle).filter(|h| host.records.get(&u64::from(*h)).and_then(Tag::from_record).is_some_and(|t| t.kind == "ALIGN" && t.name == "Side Road")).collect();
    let long: Vec<Handle> = side.iter().copied().cycle().take(260).collect();
    host.selected = long.clone();
    with_config(&p, || dispatch(&mut host, "RD_ALIGNCHECK"));
    assert_eq!(host.interactive, 0, "one road, 260 pieces: no prompt: {:?}", prompts(&host));
    assert_eq!(host.infos[0], USING_SIDE_ROAD);

    quiet(&mut host);
    with_config(&p, || dispatch(&mut host, "RD_ALIGNDRAW Main Road"));
    let main = tagged(&host, "ALIGN", "Main Road");
    host.selected = long;
    host.selected.push(main);
    for command in ["RD_ALIGNCHECK", "RD_ALIGNREVERSE"] {
        quiet(&mut host);
        with_config(&p, || dispatch(&mut host, command));
        let name = command_name(command).unwrap();
        assert_eq!(prompts(&host), [format!("{command}  {name} \u{2013} {ASK_ALIGNMENT}")], "a second road at piece 261");
        assert!(said(&host).is_empty() && host.undo.is_empty(), "{:?}", host.infos);
    }
    discard(&p);
}

/// A command that reads its alignment through `alignment_or_pick` (here
/// `RD_ALIGNWIDEN` with its options typed) goes on with the selected one in
/// the same run.
#[test]
fn a_command_with_typed_options_goes_on_with_the_selected_alignment() {
    let p = two_road_project("sel-opts");
    let mut host = side_road_selected(&p);
    with_config(&p, || dispatch(&mut host, "RD_ALIGNWIDEN LIST"));
    assert!(prompts(&host).is_empty(), "{:?}", prompts(&host));
    assert_eq!(host.infos.iter().filter(|l| l.as_str() == USING_SIDE_ROAD).count(), 1, "{:?}", host.infos);
    assert!(host.errors.iter().all(|e| !e.contains("Main Road")), "{:?}", host.errors);
    discard(&p);
}

/// A project with a profile view on each road, both drawn, and `V2` (Side
/// Road's) selected by its grid.
fn view_selected(tag: &str) -> (Project, TestHost) {
    let p = two_road_project(tag);
    let mut host = TestHost::new();
    with_config(&p, || {
        dispatch(&mut host, "RD_PROFILEVIEW AT=100:200 NAME=V1 Main Road");
        dispatch(&mut host, "RD_PROFILEVIEW AT=100:900 NAME=V2 Side Road");
    });
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    host.selected = vec![tagged(&host, "PVIEW", "V2")];
    quiet(&mut host);
    (p, host)
}

/// A1 for "Select a profile view (its grid)": with two views in the
/// project and one of them selected, no command asks which view.
#[test]
fn no_command_asks_for_a_profile_view_that_is_selected() {
    let mut asked = Vec::new();
    for (i, cmd) in registered().iter().enumerate() {
        let (p, mut host) = view_selected(&format!("sel-v-{i}"));
        let grid = std::mem::take(&mut host.selected);
        with_config(&p, || dispatch(&mut host, cmd));
        let asks = prompts(&host).iter().any(|q| q.contains(ASK_VIEW));
        discard(&p);

        let (p, mut host) = view_selected(&format!("sel-w-{i}"));
        assert_eq!(host.selected.len(), grid.len());
        with_config(&p, || dispatch(&mut host, cmd));
        let now = prompts(&host);
        assert!(now.iter().all(|q| !q.contains(ASK_VIEW)), "{cmd} asks for the profile view that is selected: {now:?}");
        let said = host.infos.iter().filter(|l| l.as_str() == "Using the selected profile view 'V2'.").count();
        if asks {
            asked.push(cmd.clone());
            assert_eq!(said, 1, "{cmd}: {:?}", host.infos);
        }
        discard(&p);
    }
    for cmd in ["RD_PVIINSERT", "RD_PVIMOVE", "RD_PVIDELETE"] {
        assert!(asked.iter().any(|c| c == cmd), "{cmd} no longer asks with nothing selected: {asked:?}");
    }
}

/// Design Profile by PVIs opens its dialog first. With several views and
/// one selected, the dialog's button goes straight to the PVI clicks in
/// that view: no "Select a profile view" after it.
#[test]
fn design_profile_by_pvis_goes_to_the_selected_view() {
    use ocs_plugin_api::dialog::DialogResponse;
    let (p, mut host) = view_selected("sel-pvi");
    with_config(&p, || dispatch(&mut host, "RD_PVI"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(said(&host), ["Using the selected profile view 'V2'."]);
    let dialog = &mut host.started[0];
    let values = super::dialogs_hunt::defaults(&dialog.modal_dialog().expect("its dialog"));
    with_config(&p, || dialog.on_dialog_response(DialogResponse::Submitted(values)));
    assert!(dialog.modal_dialog().is_none(), "the dialog is answered");
    assert!(!dialog.prompt().contains(ASK_VIEW) && dialog.prompt().contains("V2"), "{}", dialog.prompt());
    discard(&p);

    // Nothing selected: the view pick comes after the dialog, as before.
    let (p, mut host) = view_selected("sel-pvi-none");
    host.selected.clear();
    with_config(&p, || dispatch(&mut host, "RD_PVI"));
    assert!(said(&host).is_empty(), "{:?}", host.infos);
    let dialog = &mut host.started[0];
    let values = super::dialogs_hunt::defaults(&dialog.modal_dialog().expect("its dialog"));
    with_config(&p, || dialog.on_dialog_response(DialogResponse::Submitted(values)));
    assert!(dialog.prompt().contains(ASK_VIEW), "{}", dialog.prompt());
    discard(&p);
}

/// A4: with a selected alignment that has no corridor, Edit Corridor says
/// so and opens nothing (it used to open the project's only corridor, on
/// another road), and the Section Viewer says so and still opens on the
/// selected alignment. "The only corridor" is for when nothing is
/// selected.
#[test]
fn a_selected_alignment_with_no_corridor_is_said() {
    let p = two_road_project("sel-a4");
    let side = p.corridors().into_iter().find(|c| c.name == "Side Corr").expect("the fixture's corridor");
    std::fs::remove_file(p.dir.join("corridor").join("Side Corr.json")).expect("its file");
    assert!(p.corridors().iter().all(|c| c.name != side.name), "one corridor left, on Main Road");

    let mut host = side_road_selected(&p);
    with_config(&p, || dispatch(&mut host, "RD_CORREDIT"));
    // Since batch 4 the refusal is the two-button dialog (needs_hunt.rs).
    assert!(host.errors.is_empty() && host.started.len() == 1 && host.started[0].prompt().starts_with("'Side Road' has no corridor yet. Create one first: "), "{:?}", host.errors);
    assert!(host.infos.iter().all(|l| !l.contains("--composer")), "nothing opened: {:?}", host.infos);

    quiet(&mut host);
    with_config(&p, || dispatch(&mut host, "RD_SECTIONWINDOW"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.infos[0], "Civil-OCS: 'Side Road' has no corridor yet.");
    assert!(host.infos.iter().any(|l| l.contains("--sections") && l.contains("Side Road")), "it still opens: {:?}", host.infos);
    // The other windows on that alignment have nothing to say about corridors.
    quiet(&mut host);
    with_config(&p, || dispatch(&mut host, "RD_ALIGNWINDOW"));
    assert!(host.infos.iter().all(|l| !l.contains("no corridor")), "{:?}", host.infos);

    // Nothing selected: the only corridor, with no remark.
    let mut host = TestHost::new();
    with_config(&p, || dispatch(&mut host, "RD_CORREDIT"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|l| l.contains("--corridor 'Main Corr'")), "{:?}", host.infos);

    // The selected alignment has its corridor again: both open on it, silently.
    p.save_corridor(&side).unwrap();
    let mut host = side_road_selected(&p);
    with_config(&p, || {
        dispatch(&mut host, "RD_CORREDIT");
        dispatch(&mut host, "RD_SECTIONWINDOW");
    });
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|l| l.contains("--corridor 'Side Corr'")), "{:?}", host.infos);
    assert!(host.infos.iter().all(|l| !l.contains("no corridor")), "{:?}", host.infos);
    discard(&p);
}

/// B10a through a real dialog: with `Side Road` selected, the dropdowns of
/// profiles and corridors open on its own, in commands that list every
/// profile or corridor of the project.
#[test]
fn profile_and_corridor_dropdowns_open_on_the_selected_alignment() {
    use ocs_plugin_api::dialog::DialogControl;
    let chosen = |cmd: &str, label: &str, selected: bool| -> String {
        let p = two_road_project(&format!("sel-dd-{cmd}-{selected}"));
        let mut host = if selected { side_road_selected(&p) } else { TestHost::new() };
        with_config(&p, || dispatch(&mut host, cmd));
        let def = host.started.first().and_then(|c| c.modal_dialog()).unwrap_or_else(|| panic!("{cmd} opens a dialog"));
        let found = super::dialogs_hunt::controls(&def).into_iter().find_map(|c| match c {
            DialogControl::Choice { label: l, options, default_index, .. } if l == label => Some(options[*default_index].clone()),
            _ => None,
        });
        discard(&p);
        found.unwrap_or_else(|| panic!("{cmd} has no '{label}' dropdown"))
    };
    for (cmd, label, before, after) in [
        ("RD_PROFCHECK", "Profile", "Design (Main Road)", "Side FG (Side Road)"),
        ("RD_PROFSPECCHECK", "Profile to check", "Design (Main Road)", "Side FG (Side Road)"),
        ("RD_PROFRAISE", "Design profile", "Design (Main Road)", "Side FG (Side Road)"),
        ("RD_PROFCOPY", "Profile to copy", "Design (Main Road)", "Side EG (Side Road, surface)"),
        ("RD_PROFREPORT", "Profile", "Design (on Main Road)", "Side EG (on Side Road)"),
        ("RD_CORRIDORSURF", "Corridor", "Main Corr", "Side Corr"),
        ("RD_CORRADDREGION", "Corridor", "Main Corr", "Side Corr"),
        ("RD_CULDESAC", "Road", "Main Road", "Side Road"),
        // No object was chosen: it stays.
        ("RD_PROFCOPY", "Onto alignment", "Same alignment", "Same alignment"),
    ] {
        assert_eq!(chosen(cmd, label, false), before, "{cmd} '{label}' with nothing selected");
        assert_eq!(chosen(cmd, label, true), after, "{cmd} '{label}' with Side Road selected");
    }
}
