// SPDX-License-Identifier: GPL-3.0-only
//! "Missing prerequisite: one refusal, with the button" (workflow polish
//! pass, batch 4), through the plugin's own dispatcher on a fake host.
//!
//! * A2.2, B2: a road-job button pressed in a project that has nothing for
//!   it to work on is refused before its own dialog or pick, in one
//!   wording, `<What> first: <tab> › <group> › <button>.`; when the
//!   prerequisite opens a dialog itself, as a two-button dialog whose
//!   button runs it.
//! * B19: every `RD_` name in a message is a registered command.
//! * B27: Create Surface with no points.
//! * A4: Edit Corridor on a selected road with no corridor offers Create
//!   Corridor….

use super::dialogs_hunt::{defaults, dispatch, project, registered, side_road_selected, two_road_project};
use super::profiles_hunt::{with_config, TestHost};
use super::*;
use crate::project::tests::temp_project;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse};

/// What a run said, without the line the fake host itself causes.
fn said(host: &TestHost) -> Vec<&str> {
    host.infos.iter().map(String::as_str).filter(|l| !l.contains("PI grips not declared")).collect()
}

/// The dialogs and the pick prompts a run started.
fn started(host: &TestHost) -> (Vec<DialogDef>, Vec<String>) {
    let dialogs = host.started.iter().filter_map(|c| c.modal_dialog()).collect();
    let prompts = host.started.iter().filter(|c| c.modal_dialog().is_none()).map(|c| c.prompt()).collect();
    (dialogs, prompts)
}

/// Every text a dialog shows: its texts, labels and dropdown options.
fn texts(def: &DialogDef) -> Vec<String> {
    fn walk(c: &DialogControl, out: &mut Vec<String>) {
        match c {
            DialogControl::InfoText { text, .. } => out.push(text.clone()),
            DialogControl::Choice { label, options, .. } => {
                out.push(label.clone());
                out.extend(options.iter().cloned());
            }
            DialogControl::Fields { controls, .. } | DialogControl::Row { controls, .. } | DialogControl::Column { controls, .. } => controls.iter().for_each(|c| walk(c, out)),
            _ => {}
        }
    }
    let mut out = vec![def.title.clone(), def.submit_label.clone()];
    def.rows.iter().flat_map(|r| &r.controls).for_each(|c| walk(c, &mut out));
    out
}

/// `cmd` run on project `p` with nothing selected.
fn run(p: &Project, cmd: &str) -> TestHost {
    let mut host = TestHost::new();
    with_config(p, || dispatch(&mut host, cmd));
    host
}

/// How a run refused for a missing prerequisite: `(the line, the button's
/// label when it came as the two-button dialog)`. Panics when the run did
/// anything else: another dialog, a pick, more lines, an undo step.
fn refusal(cmd: &str, host: &TestHost) -> (String, Option<String>) {
    let (dialogs, prompts) = started(host);
    assert!(prompts.is_empty(), "{cmd}: a pick with nothing to pick: {prompts:?}");
    assert!(host.undo.is_empty() && said(host).is_empty(), "{cmd}: {:?}", said(host));
    match (dialogs.as_slice(), host.errors.as_slice()) {
        ([], [line]) => (line.strip_prefix("Civil-OCS: ").unwrap_or_else(|| panic!("{cmd}: {line}")).to_string(), None),
        ([def], []) => {
            let [DialogControl::InfoText { text, .. }] = def.rows.iter().flat_map(|r| &r.controls).collect::<Vec<_>>()[..] else { panic!("{cmd}: the refusal is one text: {def:?}") };
            assert_eq!(def.cancel_label, "Cancel", "{cmd}");
            (text.clone(), Some(def.submit_label.clone()))
        }
        other => panic!("{cmd}: neither one line nor one dialog: {other:?}"),
    }
}

/// A project with one alignment and nothing else.
fn one_alignment(tag: &str) -> Project {
    let p = temp_project(tag);
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 300.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Main Road".into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    p
}

const ALIGNMENT: &str = "Create an alignment first: Road Design › Alignments › New Alignment › Draw by PIs.";
const SURFACE: &str = "Create a surface first: Survey & Ground › Surfaces › New Surface › Create Surface.";
const POINTS: &str = "Import points first: Survey & Ground › Points › Import Points.";
const DESIGN: &str = "Create a design profile first: Road Design › Profiles › Edit Profile.";
const CORRIDOR: &str = "Create a corridor first: Road Design › Corridors › Create Corridor.";
const SAMPLE_LINES: &str = "Create a sample line group first: Road Design › Cross Sections › Sample Lines.";
const VIEW_FRAMES: &str = "Create view frames first: Quantities & Sheets › Sheets › Create View Frames.";

/// The one wording, and its path read from the ribbon (rule 5): each kind
/// of prerequisite names a real button, and no command to type.
#[test]
fn the_refusal_names_the_button_by_its_ribbon_path() {
    let all = [Need::Points, Need::Surface, Need::Alignment, Need::DesignProfile, Need::Corridor, Need::SampleLines, Need::ViewFrames];
    let lines: Vec<String> = all.iter().map(|n| n.line()).collect();
    assert_eq!(lines, [POINTS, SURFACE, ALIGNMENT, DESIGN, CORRIDOR, SAMPLE_LINES, VIEW_FRAMES]);
    for need in all {
        let (prerequisite, what) = need.ask();
        let place = civil_ribbon::place_of(prerequisite).unwrap_or_else(|| panic!("{prerequisite} has no button"));
        assert_eq!(need.line(), format!("{what} first: {}.", place.full_path()));
        assert!(registered().contains(prerequisite), "{prerequisite}");
    }
    // Every command of the table is registered, and listed once.
    let listed: Vec<&str> = ROAD_NEEDS.iter().chain(&SHEET_NEEDS).map(|(c, _)| *c).collect();
    for cmd in &listed {
        assert!(registered().contains(*cmd), "{cmd}");
        assert_eq!(listed.iter().filter(|c| *c == cmd).count(), 1, "{cmd} listed twice");
    }
}

/// Done-when, first half (B19): every `RD_` name inside a string of the
/// plugin and of the editor windows is a registered command. It caught
/// `RD_ALIGNMENT` (Create View Frames) and `RD_PVIADD` (PVI Curve).
#[test]
fn every_rd_name_in_a_message_is_a_registered_command() {
    // Not command names: prefixes the code matches on, and the made-up
    // names the tests type.
    const NOT_A_COMMAND: [&str; 4] = ["RD_RPT", "RD_NOSUCH", "RD_NOSUCHCOMMAND", "RD_COMMANDS"];
    fn rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let f = e.unwrap().path();
            if f.is_dir() {
                rs_files(&f, out);
            } else if f.extension().is_some_and(|x| x == "rs") {
                out.push(f);
            }
        }
    }
    let known = registered();
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    rs_files(&crates.join("civil_plugin/src"), &mut files);
    rs_files(&crates.join("civil_editor/src"), &mut files);
    let (mut names, mut unknown) = (0, Vec::new());
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap();
        for (n, line) in text.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            // The string literals of the line: every second piece between quotes.
            for literal in line.replace("\\\"", "").split('"').skip(1).step_by(2) {
                for (at, _) in literal.match_indices("RD_") {
                    let name: String = literal[at..].chars().take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_').collect();
                    // `RD_` alone and `RD_NOTHING_` are prefixes.
                    if name.ends_with('_') || NOT_A_COMMAND.contains(&name.as_str()) {
                        continue;
                    }
                    names += 1;
                    if !known.contains(&name) {
                        unknown.push(format!("{}:{}: {name}", f.display(), n + 1));
                    }
                }
            }
        }
    }
    assert!(names > 2000, "only {names} names read: the scan lost the sources");
    assert!(unknown.is_empty(), "names that are no command:\n{}", unknown.join("\n"));
}

/// Done-when, second half (B2): on an empty project no road-job command
/// opens a dialog of its own or asks for a pick. Each is refused at once
/// with the one line, as text or as the two-button dialog; nothing it
/// shows names a command to type.
#[test]
fn an_empty_project_gives_no_dialog_and_no_pick_in_the_road_job() {
    let mut buttons = 0;
    for (i, (cmd, _)) in ROAD_NEEDS.iter().chain(&SHEET_NEEDS).enumerate() {
        let p = temp_project(&format!("needs-empty-{i}"));
        let host = run(&p, cmd);
        let (line, button) = refusal(cmd, &host);
        // What the empty project lacks first, in the order of the work.
        let want = match *cmd {
            "RD_SURFCREATE" => POINTS,
            "RD_SURFBOUNDARY" | "RD_SURFSTYLE" | "RD_PROFILESURF" | "RD_VOLUMES" | "RD_VOLUMETABLE" | "RD_MASSHAUL" => SURFACE,
            _ => ALIGNMENT,
        };
        assert_eq!(line, want, "{cmd}");
        let label = match want {
            POINTS => "Import Points…",
            SURFACE => "Create Surface…",
            _ => "Draw by PIs…",
        };
        assert_eq!(button.as_deref(), Some(label), "{cmd}");
        buttons += 1;
        let _ = std::fs::remove_dir_all(p.dir.parent().unwrap());
    }
    assert_eq!(buttons, 34);
}

/// The empty-project dump of the whole plugin: no dropdown offers a
/// `(none: make … with RD_…)` entry any more, and nothing a road-job
/// command shows there names a command to type.
#[test]
fn no_dialog_of_an_empty_project_offers_a_none_option_that_names_a_command() {
    for (i, cmd) in registered().iter().enumerate() {
        let p = temp_project(&format!("needs-none-{i}"));
        let host = run(&p, cmd);
        for def in started(&host).0 {
            for t in texts(&def) {
                assert!(!t.starts_with("(none: make"), "{cmd} '{}': {t}", def.title);
                if road_needs(cmd).is_some() {
                    assert!(!t.contains("RD_"), "{cmd} '{}': {t}", def.title);
                }
            }
        }
        let _ = std::fs::remove_dir_all(p.dir.parent().unwrap());
    }
}

/// Host limit: the button of the two-button dialog dispatches the bare
/// prerequisite, so that command must open a dialog and never a pick,
/// whatever the project holds and whatever is selected. A prerequisite
/// that is not on the list is never given the button.
#[test]
fn the_needs_button_never_leads_to_a_pick() {
    for (i, cmd) in NEEDS_BUTTON.iter().enumerate() {
        let empty = temp_project(&format!("needs-btn-e-{i}"));
        let one = one_alignment(&format!("needs-btn-1-{i}"));
        let full = project(&format!("needs-btn-f-{i}"));
        let two = two_road_project(&format!("needs-btn-2-{i}"));
        let mut hosts = vec![("empty", run(&empty, cmd)), ("one alignment", run(&one, cmd)), ("full", run(&full, cmd)), ("two roads", run(&two, cmd))];
        let mut selected = side_road_selected(&two);
        with_config(&two, || dispatch(&mut selected, cmd));
        hosts.push(("Side Road selected", selected));
        for (state, host) in &hosts {
            let (dialogs, prompts) = started(host);
            assert!(prompts.is_empty(), "{cmd}, {state}: the button would lead to a pick: {prompts:?}");
            // Its own dialog, or the two-button one of what it lacks in
            // its turn; or that refusal as a line, with nothing started.
            let line_only = dialogs.is_empty() && host.errors.len() == 1 && host.errors[0].contains(" first: ");
            assert!((dialogs.len() == 1 && host.errors.is_empty()) || line_only, "{cmd}, {state}: {:?} {:?}", dialogs.len(), host.errors);
        }
        for p in [&empty, &one, &full, &two] {
            let _ = std::fs::remove_dir_all(p.dir.parent().unwrap());
        }
    }
    // Edit Profile opens a window, not a dialog: its refusal is the line.
    assert!(!NEEDS_BUTTON.contains(&Need::DesignProfile.ask().0));
    for need in [Need::Points, Need::Surface, Need::Alignment, Need::Corridor, Need::SampleLines, Need::ViewFrames] {
        assert!(NEEDS_BUTTON.contains(&need.ask().0), "{need:?}");
    }
}

/// The two-button dialog, start to end: its title is the pressed button's
/// name, its one text the line, its button the prerequisite's label with
/// `…`. The button runs the prerequisite, whose dialog opens; Cancel ends
/// with nothing said.
#[test]
fn the_dialog_runs_the_prerequisite_or_cancels() {
    let p = temp_project("needs-dialog");
    let mut host = run(&p, "RD_SAMPLELINES");
    let def = host.started[0].modal_dialog().expect("the dialog");
    assert_eq!((def.title.as_str(), def.submit_label.as_str(), def.cancel_label.as_str()), ("Sample Lines", "Draw by PIs…", "Cancel"));
    assert_eq!(texts(&def)[2..], [ALIGNMENT]);
    let command = host.started.last_mut().unwrap();
    let step = command.on_dialog_response(DialogResponse::Submitted(defaults(&def)));
    let CommandStep::Dispatch(line) = step else { panic!("the button dispatches") };
    assert_eq!(line, "RD_ALIGNLAYOUT");
    assert!(command.modal_dialog().is_none(), "closed once answered");
    assert!(matches!(command.on_enter(), CommandStep::Done));
    let next = run(&p, &line);
    let (dialogs, prompts) = started(&next);
    assert!(prompts.is_empty() && next.errors.is_empty(), "{prompts:?} {:?}", next.errors);
    assert_eq!(dialogs[0].title, "New Alignment: Draw by PIs");

    let mut host = run(&p, "RD_SAMPLELINES");
    let command = host.started.last_mut().unwrap();
    assert!(matches!(command.on_enter(), CommandStep::NeedPoint), "an Enter keeps the open dialog");
    assert!(matches!(command.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
    assert!(command.modal_dialog().is_none());
    assert!(host.errors.is_empty() && said(&host).is_empty());

    // A ribbon button that runs a line with arguments is a press too, and
    // the dialog wears that button's name.
    let host = run(&p, "RD_SECTIONWINDOW PICK");
    let def = host.started[0].modal_dialog().expect("the dialog");
    assert_eq!(def.title, civil_ribbon::place_of_line("RD_SECTIONWINDOW PICK").unwrap().label);
    let _ = std::fs::remove_dir_all(p.dir.parent().unwrap());
}

/// A prerequisite that opens a window or asks for a pick gets the line
/// only (rule 2); and what the missing thing needs itself is said first.
#[test]
fn the_line_only_where_the_prerequisite_opens_no_dialog() {
    let p = one_alignment("needs-line");
    // No design profile: Edit Profile is the step (B19), and it opens a window.
    for cmd in ["RD_CORRIDOR", "RD_CORREDIT", "RD_CORRIDORSURF", "RD_CORRADDREGION", "RD_CORRSPLIT", "RD_QUANTITIES"] {
        assert_eq!(refusal(cmd, &run(&p, cmd)), (DESIGN.to_string(), None), "{cmd}");
    }
    // The alignment is there: its tools start as before.
    for cmd in ["RD_ALIGNCHECK", "RD_PIINSERT", "RD_SAMPLELINES", "RD_PROFILEVIEW", "RD_VIEWFRAMES"] {
        let host = run(&p, cmd);
        assert!(host.errors.is_empty() && host.interactive == 1, "{cmd}: {:?}", host.errors);
    }
    assert_eq!(refusal("RD_SECTIONVIEWS", &run(&p, "RD_SECTIONVIEWS")), (SAMPLE_LINES.to_string(), Some("Sample Lines…".into())));
    assert_eq!(refusal("RD_SHEETS", &run(&p, "RD_SHEETS")), (VIEW_FRAMES.to_string(), Some("Create View Frames…".into())));
    assert_eq!(refusal("RD_PROFILESURF", &run(&p, "RD_PROFILESURF")), (SURFACE.to_string(), Some("Create Surface…".into())));
    let _ = std::fs::remove_dir_all(p.dir.parent().unwrap());
}

/// A project that has it all is never stopped; one that lacks only the
/// later steps is told the nearest one.
#[test]
fn a_project_that_has_the_prerequisite_starts_the_command() {
    let p = project("needs-full");
    // The fixture has no sample line group and no view frames.
    for (cmd, _) in ROAD_NEEDS.iter().chain(&SHEET_NEEDS) {
        let host = run(&p, cmd);
        let want = match *cmd {
            "RD_SECTIONVIEWS" | "RD_SLEDIT" | "RD_VOLUMES" | "RD_QUANTITIES" | "RD_VOLUMETABLE" | "RD_MASSHAUL" | "RD_SECTIONREPORT" => Some((SAMPLE_LINES, "Sample Lines…")),
            "RD_SHEETS" => Some((VIEW_FRAMES, "Create View Frames…")),
            _ => None,
        };
        match want {
            Some((line, label)) => assert_eq!(refusal(cmd, &host), (line.to_string(), Some(label.to_string())), "{cmd}"),
            None => {
                let all: Vec<String> = started(&host).0.iter().flat_map(texts).chain(host.errors.clone()).collect();
                assert!(all.iter().all(|t| !t.contains(" first: ")), "{cmd} was refused: {all:?}");
            }
        }
    }
    let _ = std::fs::remove_dir_all(p.dir.parent().unwrap());
}

/// A line with typed arguments is left to the command (the door is for a
/// press): the typed setting of Design Check still saves with no profile.
#[test]
fn a_typed_line_is_not_stopped_at_the_door() {
    let p = one_alignment("needs-typed");
    let host = run(&p, "RD_PROFCHECK MAXGRADE=8");
    assert!(host.errors.is_empty() && host.started.is_empty(), "{:?}", host.errors);
    assert!(said(&host).iter().any(|l| l.contains("Maximum grade: 8%")), "{:?}", said(&host));
    // Where a typed line does refuse for a missing prerequisite, it is the
    // same line, never the dialog.
    let host = run(&p, "RD_SHEETS LIST");
    assert!(host.started.is_empty());
    let host = run(&p, "RD_CORRIDORSURF NAME=Top");
    assert_eq!(host.errors, [format!("Civil-OCS: {CORRIDOR}")]);
    assert!(host.started.is_empty());
    let _ = std::fs::remove_dir_all(p.dir.parent().unwrap());
}

/// A4's button: Edit Corridor on a selected road with no corridor says so
/// and offers Create Corridor…, whose dialog then opens.
#[test]
fn edit_corridor_on_a_road_with_no_corridor_offers_create_corridor() {
    let p = two_road_project("needs-a4");
    std::fs::remove_file(p.dir.join("corridor").join("Side Corr.json")).expect("its file");
    let mut host = side_road_selected(&p);
    with_config(&p, || dispatch(&mut host, "RD_CORREDIT"));
    let (line, button) = refusal("RD_CORREDIT", &host);
    assert_eq!(line, "'Side Road' has no corridor yet. Create one first: Road Design › Corridors › Create Corridor.");
    assert_eq!(button.as_deref(), Some("Create Corridor…"));
    let def = host.started[0].modal_dialog().unwrap();
    assert_eq!(def.title, "Edit Corridor");
    let step = host.started[0].on_dialog_response(DialogResponse::Submitted(defaults(&def)));
    assert!(matches!(&step, CommandStep::Dispatch(l) if l == "RD_CORRIDOR"), "{step:?}");
    // The road the last command worked on is another one (batch 7): the
    // refusal's road still wins over it.
    crate::project::set_working_in(&p.dir, "Main Road");
    // The host runs that line from an empty selection (B, review of batch
    // 4): Create Corridor still opens on Side Road, the road the refusal
    // was about. Once: the next bare press opens as it always did.
    let chosen = || -> Vec<String> {
        let mut host = TestHost::new();
        with_config(&p, || dispatch(&mut host, "RD_CORRIDOR"));
        let def = host.started[0].modal_dialog().expect("Create Corridor's dialog");
        super::dialogs_hunt::controls(&def)
            .into_iter()
            .filter_map(|c| match c {
                DialogControl::Choice { options, default_index, .. } => options.get(*default_index).cloned(),
                _ => None,
            })
            .collect()
    };
    let carried = chosen();
    assert!(carried.iter().any(|o| o.starts_with("Side Road")), "{carried:?}");
    let plain = chosen();
    assert!(!plain.iter().any(|o| o.starts_with("Side Road")), "{plain:?}");
    let _ = std::fs::remove_dir_all(p.dir.parent().unwrap());
}

/// Delete View Frames (`RD_VIEWFRAMES DELETE`, a ribbon line) is not Create
/// View Frames: with no alignment it is left to the command, which says
/// what it always said, and is not told to draw an alignment.
#[test]
fn delete_view_frames_is_not_sent_to_draw_an_alignment() {
    let p = temp_project("needs-vf-delete");
    let host = run(&p, "RD_VIEWFRAMES DELETE");
    let all: Vec<String> = started(&host).0.iter().flat_map(texts).chain(host.errors.clone()).collect();
    assert!(all.iter().all(|t| !t.contains("Create an alignment first")), "{all:?}");
    let _ = std::fs::remove_dir_all(p.dir.parent().unwrap());
}

/// Design Check (Profile) is the only button that sets the project's
/// maximum grade, which Design Profile reads before there is a design
/// profile: with an alignment and no design profile its dialog opens, on
/// **None: only save the setting**.
#[test]
fn design_check_profile_still_offers_the_setting_with_no_design_profile() {
    let p = one_alignment("needs-profcheck");
    let host = run(&p, "RD_PROFCHECK");
    let (dialogs, prompts) = started(&host);
    assert!(prompts.is_empty() && host.errors.is_empty(), "{:?}", host.errors);
    assert!(dialogs.len() == 1 && texts(&dialogs[0]).iter().any(|t| t.contains("None: only save the setting")), "{:?}", dialogs.iter().map(texts).collect::<Vec<_>>());
    let _ = std::fs::remove_dir_all(p.dir.parent().unwrap());
}

/// One alignment has a sample line group and a corridor, another has not:
/// the dialogs that list both say `(none)` and refuse in the one wording,
/// naming the alignment.
#[test]
fn an_alignment_without_its_own_group_is_named_in_the_same_wording() {
    assert_eq!(sample_lines_first("Side Road"), "Create a sample line group for 'Side Road' first: Road Design › Cross Sections › Sample Lines.");
    assert_eq!(corridor_first("Side Road"), "Create a corridor for 'Side Road' first: Road Design › Corridors › Create Corridor.");
    let p = project("needs-volumes");
    assert_eq!(super::sections::no_volumes_yet(&p), SAMPLE_LINES);
    let _ = std::fs::remove_dir_all(p.dir.parent().unwrap());
}
