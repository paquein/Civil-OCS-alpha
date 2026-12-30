// SPDX-License-Identifier: GPL-3.0-only
//! "Remember the road" (workflow polish pass, batch 7), through the
//! plugin's own dispatcher on a fake host.
//!
//! * B10b: the working alignment. The alignment a command line, a pick or
//!   a dialog's answer acted on is written down in the project folder, and
//!   with nothing selected the next dialogs open on it. A selection wins.
//! * B10c: Ground Profile from Surface's `Draw a profile view` tick goes
//!   on to the view's corner in the same command, and the line the corner
//!   dispatches opens nothing more.
//! * B17b: opening a project from the Project dialog into a drawing that
//!   shows none of it offers **Draw the project?**; Draw draws it.

use super::dialogs_hunt::{controls, defaults, discard, dispatch, registered, side_road_selected, two_road_project};
use super::profiles_hunt::{with_config, TestHost};
use super::*;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::CommandStep;

fn quiet(host: &mut TestHost) {
    host.infos.clear();
    host.errors.clear();
    host.undo.clear();
    host.started.clear();
    host.interactive = 0;
}

/// The option a dropdown labelled `label` opens on.
fn chosen(def: &DialogDef, label: &str) -> Option<String> {
    controls(def).into_iter().find_map(|c| match c {
        DialogControl::Choice { label: l, options, default_index, .. } if l == label => options.get(*default_index).cloned(),
        _ => None,
    })
}

/// The first dialog `cmd` opens when run bare on `p` with `host`.
fn dialog_of(p: &Project, host: &mut TestHost, cmd: &str) -> Option<DialogDef> {
    quiet(host);
    with_config(p, || dispatch(host, cmd));
    host.started.first().and_then(|c| c.modal_dialog())
}

fn line_of(step: CommandStep) -> String {
    match step {
        CommandStep::Dispatch(line) => line,
        _ => panic!("the step dispatches a line"),
    }
}

/// The entities tagged `kind` for the object `name`.
fn tagged(host: &TestHost, kind: &str, name: &str) -> usize {
    host.doc.entities().filter(|e| host.records.get(&u64::from(e.common().handle)).and_then(Tag::from_record).is_some_and(|t| t.kind == kind && t.name == name)).count()
}

/// Done when (B10b): after `RD_ALIGNCHECK Side Road`, with nothing
/// selected, the next dialogs are preset to `Side Road`: every list of
/// alignments that holds it, and the lists of profiles and corridors in
/// the commands that list the whole project's.
#[test]
fn after_a_command_on_an_alignment_the_next_dialogs_open_on_it() {
    let p = two_road_project("working-next");
    let mut host = TestHost::new();
    with_config(&p, || dispatch(&mut host, "RD_ALIGNCHECK Side Road"));
    assert_eq!(crate::project::working_in(&p.dir).as_deref(), Some("Side Road"), "written down in the project folder");
    for (cmd, label, on) in [
        ("RD_PROFCHECK", "Profile", "Side FG (Side Road)"),
        ("RD_PROFSPECCHECK", "Profile to check", "Side FG (Side Road)"),
        ("RD_PROFRAISE", "Design profile", "Side FG (Side Road)"),
        ("RD_PROFCOPY", "Profile to copy", "Side EG (Side Road, surface)"),
        ("RD_PROFREPORT", "Profile", "Side EG (on Side Road)"),
        ("RD_CORRIDORSURF", "Corridor", "Side Corr"),
        ("RD_CORRADDREGION", "Corridor", "Side Corr"),
        ("RD_CULDESAC", "Road", "Side Road"),
        ("RD_PROFILESURF", "Alignment", "Side Road"),
        ("RD_PROFILEVIEW", "Alignment", "Side Road (2 profiles)"),
        // No object was chosen: it stays.
        ("RD_PROFCOPY", "Onto alignment", "Same alignment"),
    ] {
        let def = dialog_of(&p, &mut host, cmd).unwrap_or_else(|| panic!("{cmd} opens a dialog"));
        assert_eq!(chosen(&def, label).as_deref(), Some(on), "{cmd} '{label}' after RD_ALIGNCHECK Side Road");
    }
    // Every command, bare: a list of alignments that holds `Side Road`
    // opens on it. It is no pick: a pick step still asks, and nothing says
    // "Using the selected".
    let mut lists = 0;
    for cmd in registered() {
        quiet(&mut host);
        with_config(&p, || dispatch(&mut host, &cmd));
        assert!(!host.infos.iter().any(|l| l.contains("Using the selected")), "{cmd}: the working alignment is not a pick: {:?}", host.infos);
        let Some(def) = host.started.first().and_then(|c| c.modal_dialog()) else { continue };
        let first = controls(&def).into_iter().find_map(|c| match c {
            DialogControl::Choice { label, options, default_index, .. } if label.to_lowercase().starts_with("alignment") && options.iter().any(|o| o == "Side Road") => Some(options[*default_index].clone()),
            _ => None,
        });
        if let Some(on) = first {
            assert_eq!(on, "Side Road", "{cmd}: its list of alignments");
            lists += 1;
        }
    }
    assert!(lists >= 10, "only {lists} dialogs list the alignments");
    quiet(&mut host);
    with_config(&p, || dispatch(&mut host, "RD_ALIGNREVERSE"));
    assert!(host.started.iter().any(|c| c.prompt().contains("Select an alignment:")), "a pick step still asks");
    assert_eq!(crate::project::working_in(&p.dir).as_deref(), Some("Side Road"), "bare commands change nothing");
    discard(&p);
}

/// Selection first, else the remembered one: a selected alignment wins
/// over the working alignment, and the command run on it makes it the
/// working one. One that is gone from the project presets nothing.
#[test]
fn the_selection_wins_over_the_working_alignment() {
    let p = two_road_project("working-selection");
    let mut host = side_road_selected(&p);
    with_config(&p, || dispatch(&mut host, "RD_ALIGNCHECK Main Road"));
    assert_eq!(crate::project::working_in(&p.dir).as_deref(), Some("Main Road"));
    let def = dialog_of(&p, &mut host, "RD_PROFCHECK").unwrap();
    assert_eq!(chosen(&def, "Profile").as_deref(), Some("Side FG (Side Road)"), "the selected road's");
    assert_eq!(crate::project::working_in(&p.dir).as_deref(), Some("Side Road"), "a command started on the one selected alignment acts on it");
    // A command that is not about alignments leaves it alone.
    crate::project::set_working_in(&p.dir, "Main Road");
    quiet(&mut host);
    with_config(&p, || dispatch(&mut host, "RD_SURFDRAW"));
    assert_eq!(crate::project::working_in(&p.dir).as_deref(), Some("Main Road"));
    // The selection stands in for the pick: the line it leaves names the
    // alignment by its handle, and that is the working alignment now.
    quiet(&mut host);
    with_config(&p, || dispatch(&mut host, "RD_ALIGNCHECK"));
    assert!(host.infos.iter().any(|l| l.contains("Using the selected alignment 'Side Road'")), "{:?}", host.infos);
    assert_eq!(crate::project::working_in(&p.dir).as_deref(), Some("Side Road"));
    // Nothing selected: the working alignment; once it is gone, the
    // command's own first choice.
    host.selected.clear();
    let def = dialog_of(&p, &mut host, "RD_PROFCHECK").unwrap();
    assert_eq!(chosen(&def, "Profile").as_deref(), Some("Side FG (Side Road)"));
    crate::project::set_working_in(&p.dir, "Gone Road");
    assert_eq!(p.working_alignment(), None);
    let def = dialog_of(&p, &mut host, "RD_PROFCHECK").unwrap();
    assert_eq!(chosen(&def, "Profile").as_deref(), Some("Design (Main Road)"));
    discard(&p);
}

/// What a line acts on, as the commands read their lines; and what names
/// no alignment leaves the working one alone.
#[test]
fn a_line_names_the_alignment_it_acts_on() {
    let p = two_road_project("working-lines");
    let mut host = TestHost::new();
    for (line, working) in [
        ("RD_ALIGNCHECK Main Road", "Main Road"),
        ("RD_ALIGNCHECK side_road", "Side Road"),
        ("RD_PROFCHECK Main Road Design", "Main Road"),
        ("RD_CORRIDOR ALIGN=Side_Road LIST", "Side Road"),
        // A surface command's name is a surface; a bare line and a name
        // that is no alignment name none.
        ("RD_SURFDRAW Main Road", "Side Road"),
        ("RD_ALIGNCHECK", "Side Road"),
        ("RD_ALIGNCHECK Nowhere", "Side Road"),
        ("RD_PANELS DRAWN alignments", "Side Road"),
    ] {
        with_config(&p, || dispatch(&mut host, line));
        assert_eq!(crate::project::working_in(&p.dir).as_deref(), Some(working), "after {line}");
    }
    // A rename takes the working alignment with it; a delete leaves a
    // name the project no longer holds, which presets nothing.
    with_config(&p, || dispatch(&mut host, "RD_ALIGNRENAME Side Road = Side Street"));
    assert_eq!(p.working_alignment().as_deref(), Some("Side Street"), "{:?}", host.errors);
    with_config(&p, || dispatch(&mut host, "RD_ALIGNDELETE Side Street"));
    assert_eq!(p.working_alignment(), None, "{:?}", host.errors);
    discard(&p);
}

/// A dialog's answer names the alignment the command goes on with, also
/// when its OK does the work itself and dispatches no line.
#[test]
fn a_dialogs_answer_sets_the_working_alignment() {
    let p = two_road_project("working-dialog");
    let mut host = TestHost::new();
    let def = dialog_of(&p, &mut host, "RD_PROFILEVIEW").unwrap();
    assert_eq!(chosen(&def, "Alignment").as_deref(), Some("Main Road (2 profiles)"), "nothing remembered yet");
    host.started[0].on_dialog_response(DialogResponse::Cancelled);
    assert_eq!(crate::project::working_in(&p.dir), None, "Cancel names nothing");
    let def = dialog_of(&p, &mut host, "RD_PROFILEVIEW").unwrap();
    let id = controls(&def).into_iter().find_map(|c| match c {
        DialogControl::Choice { id, label, .. } if label == "Alignment" => Some(id.clone()),
        _ => None,
    });
    let mut values = defaults(&def);
    values.insert(id.unwrap(), DialogValue::Choice { index: 1, text: "Side Road".into() });
    host.started[0].on_dialog_response(DialogResponse::Submitted(values));
    assert_eq!(crate::project::working_in(&p.dir).as_deref(), Some("Side Road"));
    discard(&p);
}

/// The answer of Ground Profile from Surface's dialog on `Side Road`.
fn surf_answer(def: &DialogDef, view: bool) -> DialogResponse {
    let mut values = defaults(def);
    values.insert("view".into(), DialogValue::Bool(view));
    DialogResponse::Submitted(values)
}

/// B10c: the tick is on for a road with no profile view. Create then asks
/// for the view's corner in the same command (never a second command: a
/// dialog's OK may not dispatch into a pick), and the corner dispatches one
/// line that makes the profile and draws its view, with no dialog and no
/// pick after it. Enter at the corner makes the profile alone.
#[test]
fn ground_profile_from_surface_goes_on_to_its_view() {
    let p = two_road_project("working-view");
    assert!(p.profile_views().is_empty(), "the fixture has no profile view");
    let mut host = TestHost::new();
    with_config(&p, || dispatch(&mut host, "RD_ALIGNCHECK Side Road"));
    let def = dialog_of(&p, &mut host, "RD_PROFILESURF").unwrap();
    let tick = controls(&def).into_iter().find_map(|c| match c {
        DialogControl::Checkbox { id, label, default } if id == "view" => Some((label.clone(), *default)),
        _ => None,
    });
    assert_eq!(tick, Some(("Draw a profile view (pick its corner next)".to_string(), true)));
    assert_eq!(chosen(&def, "Alignment").as_deref(), Some("Side Road"));
    let name = controls(&def).into_iter().find_map(|c| match c {
        DialogControl::Text { id, default, .. } if id == "name" => Some(default.clone()),
        _ => None,
    });
    assert_eq!(name.as_deref(), Some("Side Road - EG"), "the suggested name is the working road's from the start");

    // Ticked: the corner, in this command.
    let mut cmd = host.started.remove(0);
    assert!(matches!(cmd.on_dialog_response(surf_answer(&def, true)), CommandStep::NeedPoint));
    assert!(cmd.modal_dialog().is_none(), "the dialog is closed");
    assert!(cmd.prompt().contains("Pick the lower-left corner of the profile view"), "{}", cmd.prompt());
    assert!(!cmd.needs_object_pick());
    assert!(!cmd.on_cursor_move([5.0, 5.0, 0.0]).is_empty(), "the corner mark follows the cursor");
    let line = line_of(cmd.on_point([1000.0, 2000.0, 0.0]));
    assert!(line.starts_with("RD_PROFILESURF ") && line.contains("AT=1000:2000") && line.contains("Side Road"), "{line}");
    assert!(!line.contains('\n'), "one line: {line}");

    // The line: the profile, then its view; nothing interactive after it.
    quiet(&mut host);
    with_config(&p, || dispatch(&mut host, &line));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.interactive, 0, "no dialog and no pick after the corner");
    assert!(p.profiles("Side Road").iter().any(|q| q.name == "Side Road - EG"), "the profile is made");
    let views = p.profile_views();
    assert_eq!(views.len(), 1);
    assert_eq!((views[0].alignment.as_str(), views[0].origin), ("Side Road", [1000.0, 2000.0]));
    assert!(tagged(&host, "PVIEW", &views[0].name) > 0, "the view is drawn");
    assert!(host.infos.iter().any(|l| l.contains("profile 'Side Road - EG'")) && host.infos.iter().any(|l| l.contains("profile view")), "{:?}", host.infos);

    // The road has a view now: the tick starts off. The profile is there
    // too, but it is this same sample of 'EG', so Create does not ask
    // (batch 9, B's review) and dispatches the plain line at once.
    let def = dialog_of(&p, &mut host, "RD_PROFILESURF").unwrap();
    let on = controls(&def).into_iter().find_map(|c| match c {
        DialogControl::Checkbox { id, default, .. } if id == "view" => Some(*default),
        _ => None,
    });
    assert_eq!(on, Some(false));
    let mut cmd = host.started.remove(0);
    let line = line_of(cmd.on_dialog_response(surf_answer(&def, false)));
    assert!(!line.contains("AT="), "{line}");
    assert!(cmd.modal_dialog().is_none(), "no confirm for the same sample");

    // Enter at the corner: the profile only.
    let def = dialog_of(&p, &mut host, "RD_PROFILESURF").unwrap();
    let mut cmd = host.started.remove(0);
    assert!(matches!(cmd.on_dialog_response(surf_answer(&def, true)), CommandStep::NeedPoint));
    assert!(cmd.modal_dialog().is_none(), "the corner next: no dialog is left");
    let line = line_of(cmd.on_enter());
    assert!(line.starts_with("RD_PROFILESURF ") && !line.contains("AT="), "{line}");
    assert!(matches!(cmd.on_enter(), CommandStep::Done), "answered: a later Enter ends it");

    // A corner the line cannot read is refused before anything is made.
    quiet(&mut host);
    with_config(&p, || dispatch(&mut host, "RD_PROFILESURF SURF=EG NAME=X AT=here Main Road"));
    assert!(host.errors.iter().any(|e| e.contains("AT=here")), "{:?}", host.errors);
    assert!(!p.profiles("Main Road").iter().any(|q| q.name == "X"));
    discard(&p);
}

/// The Project dialog on `p`, answered with its defaults (Open on the
/// current project): the step, and the command to go on with.
fn open_project(p: &Project, host: &mut TestHost) -> (CommandStep, Box<dyn InteractiveCommand>) {
    let def = dialog_of(p, host, "RD_PROJECT").expect("the Project dialog");
    assert_eq!(def.title, "Project");
    let mut cmd = host.started.remove(0);
    let step = cmd.on_dialog_response(DialogResponse::Submitted(defaults(&def)));
    (step, cmd)
}

/// Done when (B17b): the Project dialog opens the project into an empty
/// drawing, **Draw the project?** follows in the same command with a tick
/// per kind, all on; accepting it dispatches one line that opens the
/// project and draws the alignments (and the rest), with no pick and no
/// further dialog. Opened again, the drawing shows it: no offer.
#[test]
fn opening_a_project_into_an_empty_drawing_offers_to_draw_it() {
    let p = two_road_project("working-draw");
    let mut host = TestHost::new();
    let (step, mut cmd) = open_project(&p, &mut host);
    assert!(matches!(step, CommandStep::NeedPoint), "the second dialog is this command's own, not a dispatched line's");
    let def = cmd.modal_dialog().expect("Draw the project? follows the Project dialog");
    assert_eq!((def.title.as_str(), def.submit_label.as_str(), def.cancel_label.as_str()), ("Draw the project?", "Draw", "Not Now"));
    let ticks: Vec<(String, bool)> = controls(&def)
        .into_iter()
        .filter_map(|c| match c {
            DialogControl::Checkbox { label, default, .. } => Some((label.clone(), *default)),
            _ => None,
        })
        .collect();
    let labels: Vec<&str> = ticks.iter().map(|(l, _)| l.split(" (").next().unwrap()).collect();
    assert!(ticks.iter().all(|(_, on)| *on), "all on: {ticks:?}");
    assert!(labels.starts_with(&["Alignments", "Surfaces"]) && labels.contains(&"Corridors"), "{labels:?}");
    assert_eq!(ticks[0].0, "Alignments (2)");

    // Accept: one line, and it opens and draws.
    let draw = line_of(cmd.on_dialog_response(DialogResponse::Submitted(defaults(&def))));
    assert!(draw.starts_with(&format!("RD_PROJECT {} DRAW=ALIGNMENTS,SURFACES", p.name)) && !draw.contains('\n'), "{draw}");
    assert!(cmd.modal_dialog().is_none());
    quiet(&mut host);
    with_config(&p, || dispatch(&mut host, &draw));
    assert_eq!(host.interactive, 0, "the line opens no dialog and asks for no pick");
    // The fake host stores no drawing link; nothing else may go wrong.
    assert!(host.errors.iter().all(|e| e.contains("could not store the project in the drawing")), "{:?}", host.errors);
    assert!(host.infos.iter().any(|l| l.contains(&format!("Opened '{}'.", p.name))), "{:?}", host.infos);
    assert!(tagged(&host, "ALIGN", "Main Road") > 0 && tagged(&host, "ALIGN", "Side Road") > 0, "the alignments are drawn");
    assert!(host.infos.iter().any(|l| l.contains(&format!("drew project '{}': 2 alignments", p.name))), "{:?}", host.infos);
    assert_eq!(host.infos.iter().filter(|l| l.contains("Next:")).count(), 1, "one Next line, not one per kind: {:?}", host.infos);

    // The drawing shows Civil objects now: opening again offers nothing.
    let (step, _) = open_project(&p, &mut host);
    let line = line_of(step);
    assert_eq!(line, format!("RD_PROJECT {}", p.name));
    quiet(&mut host);
    with_config(&p, || dispatch(&mut host, &line));
    assert_eq!(host.interactive, 0);
    assert!(host.infos.iter().any(|l| l.contains("Next:") && l.contains("Project Browser")), "{:?}", host.infos);
    discard(&p);
}

/// **Not Now**, and Draw with every tick cleared, open the project and
/// draw nothing. A typed `RD_PROJECT <name>` never asks (scripts and the
/// automation API run it); a project that holds nothing and a new name
/// get no offer; `DRAW=` reads its kinds.
#[test]
fn not_now_opens_the_project_and_draws_nothing() {
    let p = two_road_project("working-notnow");
    let mut host = TestHost::new();
    let (_, mut cmd) = open_project(&p, &mut host);
    let line = line_of(cmd.on_dialog_response(DialogResponse::Cancelled));
    assert_eq!(line, format!("RD_PROJECT {}", p.name), "Not Now still opens it");
    assert!(cmd.modal_dialog().is_none());
    let (_, mut cmd) = open_project(&p, &mut host);
    let mut none = defaults(&cmd.modal_dialog().unwrap());
    none.values_mut().for_each(|v| {
        if let DialogValue::Bool(on) = v {
            *on = false;
        }
    });
    assert_eq!(line_of(cmd.on_dialog_response(DialogResponse::Submitted(none))), line);

    // The typed line: one line, nothing drawn, the Browser named.
    quiet(&mut host);
    with_config(&p, || dispatch(&mut host, &line));
    assert_eq!(host.interactive, 0);
    assert!(host.infos.iter().any(|l| l.contains("Project Browser")), "{:?}", host.infos);
    assert_eq!(tagged(&host, "ALIGN", "Main Road"), 0, "nothing was drawn");

    // A new name typed in the dialog is created, not asked about.
    let def = dialog_of(&p, &mut host, "RD_PROJECT").unwrap();
    let mut new = defaults(&def);
    new.insert("new".into(), DialogValue::Text("Brand New".into()));
    assert_eq!(line_of(host.started[0].on_dialog_response(DialogResponse::Submitted(new))), "RD_PROJECT Brand New");

    // The typed form: one kind, a kind the project lacks, a word that is none.
    quiet(&mut host);
    with_config(&p, || dispatch(&mut host, "RD_PROJECT DRAW=alignments"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(tagged(&host, "ALIGN", "Side Road") > 0);
    assert!(host.infos.iter().any(|l| l.ends_with("2 alignments.")), "{:?}", host.infos);
    quiet(&mut host);
    with_config(&p, || dispatch(&mut host, "RD_PROJECT DRAW=views"));
    assert!(host.infos.iter().any(|l| l.contains("holds nothing of what DRAW= names")), "{:?}", host.infos);
    quiet(&mut host);
    with_config(&p, || dispatch(&mut host, "RD_PROJECT DRAW=roads"));
    assert!(host.errors.iter().any(|e| e.contains("'roads' is not a kind")), "{:?}", host.errors);
    discard(&p);

    // A project that holds nothing: no offer, the plain line.
    let empty = crate::project::tests::temp_project("working-empty");
    let mut host = TestHost::new();
    let (step, _) = open_project(&empty, &mut host);
    assert_eq!(line_of(step), format!("RD_PROJECT {}", empty.name));
    discard(&empty);
}
