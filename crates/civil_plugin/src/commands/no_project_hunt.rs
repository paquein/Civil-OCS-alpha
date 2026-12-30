// SPDX-License-Identifier: GPL-3.0-only
//! "No project: a door, not a refusal" (workflow polish pass, batch 3),
//! through the plugin's own dispatcher on a fake host with no project open
//! (the settings name a projects root and no current project, as on a first
//! start).
//!
//! * A2.1: every registered command run bare opens the Project dialog, or
//!   is on the short list of commands that need no project; none starts a
//!   pick. After the dialog: `Opened 'X'. Press <button path> again.`, and
//!   the command is not carried on.
//! * A3: Create Corridor no longer asks for an alignment first.
//! * B17a: the Project dialog's help line and the opened message.
//!
//! The Project Browser half (A10) is tested in `panels.rs`.

use super::dialogs_hunt::{defaults, dispatch, registered};
use super::profiles_hunt::{with_no_project, TestHost};
use super::*;
use crate::project::tests::temp_project;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use std::path::Path;

const NO_PROJECT: &str = "Civil-OCS: No project open. Open one with Civil-OCS › Project › Project.";

/// The projects root of a temp project: the project `P` is in it, to be
/// opened, and nothing is open.
fn root_of(p: &Project) -> &Path {
    p.dir.parent().expect("a project under a root")
}

/// What a run said, without the lines the fake host itself causes (it has
/// no grips to declare).
fn said(host: &TestHost) -> Vec<&str> {
    host.infos.iter().map(String::as_str).filter(|l| !l.contains("PI grips not declared")).collect()
}

/// The errors of a run, without the one the fake host causes when a project
/// is opened: it keeps no xrecords, so the drawing's link cannot be stored.
fn errors(host: &TestHost) -> Vec<&str> {
    host.errors.iter().map(String::as_str).filter(|l| !l.contains("could not store the project in the drawing")).collect()
}

/// The dialogs and the pick prompts a run started.
fn started(host: &TestHost) -> (Vec<DialogDef>, Vec<String>) {
    let dialogs = host.started.iter().filter_map(|c| c.modal_dialog()).collect();
    let prompts = host.started.iter().filter(|c| c.modal_dialog().is_none()).map(|c| c.prompt()).collect();
    (dialogs, prompts)
}

/// `host` as it is before a command: nothing said, nothing started.
fn quiet(host: &mut TestHost) {
    host.infos.clear();
    host.errors.clear();
    host.undo.clear();
    host.started.clear();
    host.interactive = 0;
}

/// True when the run opened the Project dialog and did nothing else: no
/// other dialog, no pick, no refusal, no undo step.
fn only_the_project_dialog(host: &TestHost) -> bool {
    let (dialogs, prompts) = started(host);
    dialogs.len() == 1 && dialogs[0].title == "Project" && prompts.is_empty() && errors(host).is_empty() && said(host).is_empty() && host.undo.is_empty()
}

/// The dialog's texts.
fn info_texts(def: &DialogDef) -> Vec<String> {
    def.rows
        .iter()
        .flat_map(|r| &r.controls)
        .filter_map(|c| match c {
            DialogControl::InfoText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// Press OK on the dialog `host` started last, as it opened, and return the
/// line it dispatches.
fn ok(host: &mut TestHost) -> String {
    let command = host.started.last_mut().expect("a dialog");
    let def = command.modal_dialog().expect("a dialog");
    match command.on_dialog_response(DialogResponse::Submitted(defaults(&def))) {
        CommandStep::Dispatch(line) => line,
        _ => panic!("OK on '{}' dispatches the project line", def.title),
    }
}

/// The done-when of the batch. Every registered command, run bare with no
/// project open, opens the Project dialog and nothing else, or is on the
/// short list of commands that need no project. None starts a pick, and
/// none refuses with a line to type.
#[test]
fn every_bare_command_with_no_project_opens_the_project_dialog() {
    let p = temp_project("door-all");
    let all = registered();
    let mut doors = 0;
    for cmd in &all {
        let mut host = TestHost::new();
        with_no_project(root_of(&p), || dispatch(&mut host, cmd));
        let (dialogs, prompts) = started(&host);
        assert!(prompts.is_empty(), "{cmd} starts a pick with no project open: {prompts:?}");
        assert!(host.errors.iter().all(|e| !e.contains("No project open") && !e.contains("No current project")), "{cmd} refuses instead of opening the Project dialog: {:?}", host.errors);
        if NO_PROJECT_OK.contains(&cmd.as_str()) {
            let own = cmd == "RD_PROJECT";
            assert_eq!(dialogs.iter().any(|d| d.title == "Project"), own, "{cmd} needs no project: it runs as it is");
        } else {
            assert!(only_the_project_dialog(&host), "{cmd}: dialogs {:?}, said {:?}, errors {:?}, undo {:?}", dialogs.iter().map(|d| &d.title).collect::<Vec<_>>(), host.infos, host.errors, host.undo);
            doors += 1;
        }
    }
    // The list is short, and every name on it is a command.
    assert!(NO_PROJECT_OK.len() <= 12, "the list of commands that need no project is meant to be short");
    for cmd in NO_PROJECT_OK {
        assert!(all.contains(cmd), "{cmd} is on the list but is not a command");
    }
    assert_eq!(doors + NO_PROJECT_OK.len(), all.len());
    // A3: Create Corridor asked "Select an alignment:" before this.
    assert!(!NO_PROJECT_OK.contains(&"RD_CORRIDOR") && !NO_PROJECT_OK.contains(&"RD_COMPOSERPLINES"));
}

/// The ribbon's buttons that run a command with arguments (`RD_REBUILD
/// CORRIDORS`, `RD_SECTIONWINDOW PICK`) are presses too: the same door.
#[test]
fn every_ribbon_button_with_no_project_opens_the_project_dialog() {
    let p = temp_project("door-ribbon");
    let mut with_arguments = 0;
    for place in civil_ribbon::places() {
        let verb = place.line.split_whitespace().next().unwrap();
        if verb.starts_with("RD_NOTHING_") {
            continue;
        }
        let mut host = TestHost::new();
        with_no_project(root_of(&p), || dispatch(&mut host, &place.line));
        let (_, prompts) = started(&host);
        assert!(prompts.is_empty(), "{} ({}) starts a pick with no project open: {prompts:?}", place.full_path(), place.line);
        if !NO_PROJECT_OK.contains(&verb) {
            assert!(only_the_project_dialog(&host), "{} ({}): said {:?}, errors {:?}", place.full_path(), place.line, host.infos, host.errors);
            with_arguments += usize::from(place.line.contains(' '));
        }
    }
    assert!(with_arguments > 3, "the ribbon has buttons that run a line with arguments: {with_arguments}");
}

/// The buttons of the Project Browser and of Civil Properties are presses
/// too, whatever their line: each opens the Project dialog (or needs no
/// project), and none refuses or starts a pick. A line no ribbon button
/// runs is named `the button` afterwards, not as a line to type.
#[test]
fn every_panel_button_with_no_project_opens_the_project_dialog() {
    fn walk(c: &DialogControl, out: &mut Vec<String>) {
        match c {
            DialogControl::Button { action: Some(line), .. } => out.push(line.clone()),
            DialogControl::Fields { controls, .. } | DialogControl::Row { controls, .. } | DialogControl::Column { controls, .. } => controls.iter().for_each(|c| walk(c, out)),
            _ => {}
        }
    }
    let mut lines = Vec::new();
    for panel in [crate::panels::project_panel(), crate::panels::properties_panel()] {
        panel.controls.iter().for_each(|c| walk(c, &mut lines));
    }
    assert!(lines.len() > 40 && lines.iter().any(|l| l == "RD_PROJECT"), "{}", lines.len());
    let p = temp_project("door-panel");
    let mut panel_only = Vec::new();
    for line in &lines {
        let verb = line.split_whitespace().next().unwrap();
        let mut host = TestHost::new();
        with_no_project(root_of(&p), || dispatch(&mut host, line));
        let (_, prompts) = started(&host);
        assert!(prompts.is_empty(), "{line} starts a pick with no project open: {prompts:?}");
        if !NO_PROJECT_OK.contains(&verb) {
            assert!(only_the_project_dialog(&host), "{line}: said {:?}, errors {:?}", host.infos, host.errors);
            if civil_ribbon::place_of_line(line).is_none() {
                panel_only.push(line.clone());
            }
        }
    }
    let line = panel_only.first().expect("a panel button whose line the ribbon does not have");
    let mut host = TestHost::new();
    with_no_project(root_of(&p), || {
        dispatch(&mut host, line);
        let project_line = ok(&mut host);
        quiet(&mut host);
        dispatch(&mut host, &project_line);
    });
    assert_eq!(said(&host), ["Civil-OCS: Opened 'P'. Press the button again."], "{line}");
}

/// The whole door: press Create Corridor with no project, choose the
/// project, and the message names the button to press again. Nothing is
/// carried on (U5), and the second press runs the command.
#[test]
fn after_the_dialog_the_message_names_the_button_to_press_again() {
    let p = temp_project("door-again");
    let mut host = TestHost::new();
    with_no_project(root_of(&p), || {
        dispatch(&mut host, "RD_CORRIDOR");
        assert!(only_the_project_dialog(&host));
        // The dialog offers the project that is there, and says where a new one goes.
        let line = ok(&mut host);
        assert_eq!(line, "RD_PROJECT P", "the plain typed form");
        quiet(&mut host);
        dispatch(&mut host, &line);
        assert!(errors(&host).is_empty(), "{:?}", host.errors);
        assert_eq!(said(&host), ["Civil-OCS: Opened 'P'. Press Road Design › Corridors › Create Corridor again."]);
        assert_eq!(host.interactive, 0, "opening the project starts nothing: no dialog, no pick");
        assert_eq!(Settings::load().current_project.as_deref(), Some("P"));

        // The second press is the command itself, not the door.
        quiet(&mut host);
        dispatch(&mut host, "RD_CORRIDOR");
        let (dialogs, _) = started(&host);
        assert!(dialogs.iter().all(|d| d.title != "Project"), "the project is open now");
        assert!(host.errors.iter().all(|e| !e.contains("No project open")), "{:?}", host.errors);

        // The note was used once: opening the project again says nothing of the button.
        quiet(&mut host);
        dispatch(&mut host, "RD_PROJECT P");
        assert!(said(&host).iter().all(|l| !l.contains("again")), "{:?}", host.infos);
    });
}

/// A button whose line has arguments is named by that line's own button,
/// and a command with no button by its name.
#[test]
fn the_button_named_is_the_one_that_was_pressed() {
    for (pressed, want) in [
        ("RD_SECTIONWINDOW PICK", format!("Press {} again.", civil_ribbon::place_of_line("RD_SECTIONWINDOW PICK").unwrap().full_path())),
        ("RD_ALIGNWINDOW", format!("Press {} again.", civil_ribbon::place_of("RD_ALIGNWINDOW").unwrap().full_path())),
        ("RD_ALIGNEDIT", "Run RD_ALIGNEDIT again.".to_string()),
    ] {
        let p = temp_project("door-named");
        let mut host = TestHost::new();
        with_no_project(root_of(&p), || {
            dispatch(&mut host, pressed);
            assert!(only_the_project_dialog(&host), "{pressed}");
            let line = ok(&mut host);
            quiet(&mut host);
            dispatch(&mut host, &line);
        });
        assert_eq!(said(&host), [format!("Civil-OCS: Opened 'P'. {want}")], "{pressed}");
        assert!(!want.contains("RD_") || pressed == "RD_ALIGNEDIT", "rule 5: a button is named by its place: {want}");
    }
}

/// Cancel leaves everything as it was, and a note left for a project whose
/// line never came is not said on a later, typed `RD_PROJECT`.
#[test]
fn cancel_or_another_project_says_nothing_of_the_button() {
    let p = temp_project("door-cancel");
    let mut host = TestHost::new();
    with_no_project(root_of(&p), || {
        dispatch(&mut host, "RD_CORRIDOR");
        let step = host.started.last_mut().unwrap().on_dialog_response(DialogResponse::Cancelled);
        assert!(matches!(step, CommandStep::Done));
        assert!(host.started.last().unwrap().modal_dialog().is_none(), "the dialog is closed");
        assert_eq!(Settings::load().current_project, None);

        // OK on a second door, but its line does not arrive; another name is typed.
        quiet(&mut host);
        dispatch(&mut host, "RD_ALIGNCHECK");
        assert_eq!(ok(&mut host), "RD_PROJECT P");
        quiet(&mut host);
        dispatch(&mut host, "RD_PROJECT Other");
        assert_eq!(said(&host)[0].split(" (").next(), Some("Civil-OCS: Created project 'Other'"));
        assert!(said(&host).iter().all(|l| !l.contains("again")), "{:?}", host.infos);
        quiet(&mut host);
        dispatch(&mut host, "RD_PROJECT P");
        assert!(said(&host).iter().all(|l| !l.contains("again")), "the note was dropped: {:?}", host.infos);
    });
}

/// What is not a press keeps its own answer: a typed line with arguments
/// refuses, naming the Project button by its place (rule 5); a name that is
/// no command of ours is left to the host; `RD_PROJECT` with a name opens
/// or creates as before.
#[test]
fn a_typed_line_with_arguments_refuses_with_the_buttons_place() {
    let p = temp_project("door-typed");
    with_no_project(root_of(&p), || {
        for line in ["RD_ALIGNCHECK Main Road", "RD_CORRIDOR PROFILE=FG", "RD_SURFDRAW EG", "RD_ALIGNEDIT Main Road"] {
            let mut host = TestHost::new();
            dispatch(&mut host, line);
            assert_eq!(host.interactive, 0, "{line}");
            assert_eq!(host.errors, [NO_PROJECT], "{line}");
        }
        for line in ["RD_NOSUCHCOMMAND", "LINE", "MOVE", "rd_"] {
            let mut host = TestHost::new();
            let _flags = crate::panels::FLAG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            assert!(!crate::CivilPlugin::new().dispatch(&mut host, line), "{line} is not ours");
            assert_eq!(host.interactive, 0, "{line}");
        }
        // Lower case is the same command.
        let mut host = TestHost::new();
        dispatch(&mut host, "rd_corridor");
        assert!(only_the_project_dialog(&host));
    });
}

/// With a project open nothing changes: the door is for no project only.
#[test]
fn with_a_project_open_the_command_runs() {
    let p = temp_project("door-open");
    let mut host = TestHost::new();
    super::profiles_hunt::with_config(&p, || dispatch(&mut host, "RD_SURFCREATE"));
    let (dialogs, _) = started(&host);
    assert!(!dialogs.is_empty() && dialogs.iter().all(|d| d.title != "Project"), "{:?}", dialogs.iter().map(|d| &d.title).collect::<Vec<_>>());
}

/// The same for every command (reviewer B): with a project open, a bare
/// press never opens the Project dialog, except `RD_PROJECT` itself.
#[test]
fn with_a_project_open_no_command_opens_the_project_dialog() {
    let p = temp_project("door-open-all");
    for cmd in registered() {
        let mut host = TestHost::new();
        super::profiles_hunt::with_config(&p, || dispatch(&mut host, &cmd));
        let (dialogs, _) = started(&host);
        assert_eq!(dialogs.iter().any(|d| d.title == "Project"), cmd == "RD_PROJECT", "{cmd}");
    }
}

/// A drawing whose project link is broken is not "no project" (reviewer
/// B): the settings name no project, the drawing names one that is gone.
/// A press keeps the refusal that says what to restore, and opens no
/// dialog. A link to a project that is there is a project open: the
/// command runs.
#[test]
fn a_broken_project_link_refuses_and_a_good_one_runs() {
    let p = temp_project("door-link");
    with_no_project(root_of(&p), || {
        for line in ["RD_ALIGNCHECK", "RD_CORRIDOR", "RD_REBUILD CORRIDORS", "RD_ALIGNCHECK Main Road"] {
            let mut host = TestHost::new();
            host.link = Some("Gone".into());
            dispatch(&mut host, line);
            assert_eq!(host.interactive, 0, "{line}");
            assert_eq!(host.errors.len(), 1, "{line}: {:?}", host.errors);
            assert!(host.errors[0].contains("The drawing is linked to project 'Gone', which is not in"), "{line}: {:?}", host.errors);
        }
        let mut host = TestHost::new();
        host.link = Some(p.name.clone());
        dispatch(&mut host, "RD_SURFCREATE");
        let (dialogs, _) = started(&host);
        assert!(!dialogs.is_empty() && dialogs.iter().all(|d| d.title != "Project"), "{:?}", dialogs.iter().map(|d| &d.title).collect::<Vec<_>>());
    });
}

/// B17a, the dialog: where a new project goes and which field wins.
#[test]
fn the_project_dialog_says_where_new_projects_go() {
    let p = temp_project("door-help");
    let mut host = TestHost::new();
    with_no_project(root_of(&p), || dispatch(&mut host, "RD_PROJECT"));
    let (dialogs, _) = started(&host);
    let texts = info_texts(&dialogs[0]);
    assert_eq!(texts, ["Open a project, or type a name to create a new one.".to_string(), format!("New projects go in {}. A typed name wins.", root_of(&p).display())]);
    // The door's dialog is the same dialog.
    let mut door = TestHost::new();
    with_no_project(root_of(&p), || dispatch(&mut door, "RD_ALIGNLAYOUT"));
    assert_eq!(info_texts(&started(&door).0[0]), texts);
    assert_eq!(defaults(&started(&door).0[0]).get("project"), Some(&DialogValue::Choice { index: 0, text: "P".into() }));
}

/// B17a, the message: `Opened 'X'.` and a `Next:` line. The text-size
/// sentence is said only when SCALE= or PAPER= was given; a new project
/// still says where it is and how its text is sized.
#[test]
fn opening_a_project_says_one_line_and_what_comes_next() {
    let p = temp_project("door-opened");
    let import = "  Next: Survey & Ground › Points › Import Points, or Civil-OCS › Project › Import LandXML.";
    let mut host = TestHost::new();
    with_no_project(root_of(&p), || {
        // An empty project: the survey comes next.
        dispatch(&mut host, "RD_PROJECT P");
        assert_eq!(said(&host), ["Civil-OCS: Opened 'P'.", import]);

        // SCALE= or PAPER= given: the size is said.
        quiet(&mut host);
        dispatch(&mut host, "RD_PROJECT P SCALE=1:1000");
        assert_eq!(said(&host)[0], "Civil-OCS: Opened 'P'. Text is 2 mm on paper at 1:1000 = 2 m in the drawing.");

        // A project that holds something: it is drawn from the Project Browser.
        let mut store = p.points().unwrap();
        store.points.push(serde_json::from_value(serde_json::json!({"number": 1, "northing": 0.0, "easting": 0.0})).unwrap());
        p.save_points(&store).unwrap();
        quiet(&mut host);
        dispatch(&mut host, "RD_PROJECT P");
        assert_eq!(said(&host), ["Civil-OCS: Opened 'P'.", "  Next: tick what to draw in the Project Browser (Civil-OCS › Update › Project Browser shows it if it is closed)."]);

        // A new project: as before.
        quiet(&mut host);
        dispatch(&mut host, "RD_PROJECT New Job");
        let lines = said(&host);
        assert!(lines[0].starts_with("Civil-OCS: Created project 'New Job' (") && lines[0].ends_with("). Text is 2 mm on paper at 1:500 = 1 m in the drawing."), "{lines:?}");
        assert_eq!(lines[1], import);
    });
}
