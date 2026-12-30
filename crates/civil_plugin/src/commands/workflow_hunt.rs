// SPDX-License-Identifier: GPL-3.0-only
//! Workflow pass, batch 6, "Say what comes next" (A9, A8, B5 wording, A20,
//! A21).
//!
//! `civil_ribbon::WORKFLOW` is the one table of the road job. These tests
//! hold three things against it: the commands (a real job is walked from an
//! empty project, and each step's closing line must be the table's next
//! step), `docs/HELP.md` → *Typical workflow* (row by row), and the editor
//! windows, which name OCS buttons by ribbon path and never by a command
//! to type.

use super::dialogs_hunt::dispatch;
use super::profiles_hunt::{with_config, with_no_project, TestHost};
use crate::project::tests::temp_project;
use crate::project::Project;
use civil_ribbon::{next_after, place_of, place_of_line, StepKind, WORKFLOW, WORKFLOW_WINDOWS};
use ocs_plugin_api::host::codec::entities::Line;
use ocs_plugin_api::host::codec::types::Vector3;
use ocs_plugin_api::host::{EntityType, HostApi};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The closing line the table asks of `cmd`.
fn next_line(cmd: &str) -> String {
    format!("  Next: {}.", next_after(cmd).unwrap_or_else(|| panic!("{cmd} is no workflow command")))
}

/// What a run said, without the line the fake host itself causes.
fn said(host: &TestHost) -> Vec<&str> {
    host.infos.iter().map(String::as_str).filter(|l| !l.contains("PI grips not declared")).collect()
}

/// A square of survey points, 50 m apart, 10 m high, wide enough for the
/// road of [`each_step_ends_with_the_next_steps_path`].
fn survey_csv(dir: &Path) -> PathBuf {
    let mut text = String::new();
    let mut n = 0;
    for i in -2..=9 {
        for j in -2..=9 {
            n += 1;
            text += &format!("{n},{},{},10.0,GR\n", f64::from(i) * 50.0, f64::from(j) * 50.0);
        }
    }
    let file = dir.join("survey.csv");
    std::fs::write(&file, text).unwrap();
    file
}

/// Walked in another test: Create Sheets needs layouts, which this
/// module's fake host does not have. `plan_production_tests::
/// view_frames_then_sheets_then_rebuild_and_delete` runs it on a host with
/// layout tables and holds its closing line against the same table.
const ELSEWHERE: [&str; 1] = ["RD_SHEETS"];

/// Done-when, first half (A9): a job is walked through the table from an
/// empty project, each step by its typed line (what its dialog or its pick
/// dispatches), and every step ends with `Next:` and the path the table
/// gives. The walk must cover every command of the table that is not an
/// editor window, so a command added to the table without its line fails
/// here.
#[test]
fn each_step_ends_with_the_next_steps_path() {
    let p = temp_project("workflow-walk");
    let mut host = TestHost::new();
    let mut walked: BTreeSet<&str> = BTreeSet::new();

    // Step 1 runs with no project open; the others in project `P`.
    with_no_project(p.dir.parent().unwrap(), || dispatch(&mut host, "RD_PROJECT P"));
    assert_eq!(said(&host).last().copied(), Some(next_line("RD_PROJECT").as_str()), "RD_PROJECT: {:?}", host.infos);
    walked.insert("RD_PROJECT");

    let csv = survey_csv(&p.dir);
    let xml = p.dir.join("survey.xml");
    std::fs::write(
        &xml,
        "<?xml version=\"1.0\"?>\n<LandXML xmlns=\"http://www.landxml.org/schema/LandXML-1.2\" version=\"1.2\">\n<Units><Metric linearUnit=\"meter\" areaUnit=\"squareMeter\" volumeUnit=\"cubicMeter\"/></Units>\n<CgPoints>\n<CgPoint name=\"9001\">700 700 10</CgPoint>\n</CgPoints>\n</LandXML>\n",
    )
    .unwrap();
    // The source of From Objects: a line in the drawing.
    let line = host.add_entity(EntityType::Line(Line::from_points(Vector3::new(600.0, 0.0, 0.0), Vector3::new(600.0, 200.0, 0.0))));

    let steps: Vec<(&str, String)> = vec![
        ("RD_POINTIMPORT", csv.display().to_string()),
        ("RD_LANDXMLIMPORT", xml.display().to_string()),
        ("RD_SURFCREATE", "EG".into()),
        ("RD_ALIGNLAYOUT", "NAME=Main S=0 AT=0,0;0,300;300,300 R=200".into()),
        ("RD_ALIGNDEFINE", format!("#{:X}@600,0 Second", u64::from(line))),
        ("RD_ALIGNSPEED", "Main 0=50".into()),
        ("RD_ALIGNCHECK", "Main".into()),
        ("RD_PROFILESURF", "SURF=EG Main".into()),
        ("RD_PROFILEVIEW", "AT=1000:2000 NAME=V1 Main".into()),
        ("RD_PVI", "PTS=0:11/400:12 NAME=FG V1".into()),
        ("RD_SUPERELEV", "Main".into()),
        ("RD_CORRIDOR", "PROFILE=FG ASSEMBLY=Road SURF=EG FREQ=25 Main".into()),
        ("RD_CORRIDORSURF", "Main".into()),
        ("RD_SAMPLELINES", "INC=25 NAME=SL Main".into()),
        ("RD_SECTIONVIEWS", "AT=5000:5000 GROUP=SL Main".into()),
        ("RD_VOLUMES", "GROUP=SL CORRIDOR=Main SURF=EG Main".into()),
        ("RD_QUANTITIES", "GROUP=SL CORRIDOR=Main Main".into()),
        ("RD_VOLUMETABLE", "GROUP=SL CORRIDOR=Main SURF=EG AT=0:9000 Main".into()),
        ("RD_MASSHAUL", "GROUP=SL AT=100,9500 NAME=MH Main".into()),
        ("RD_VIEWFRAMES", "SCALE=1:500 SHEET=A3 TEMPLATE=plan-profile NAME=VF Main".into()),
    ];
    for (cmd, args) in &steps {
        // The assembly is made in a window (step 9): its saved copy.
        if *cmd == "RD_CORRIDOR" {
            crate::project::tests::save_road_copy(&p, "Road", 0.5);
        }
        host.infos.clear();
        host.errors.clear();
        with_config(&p, || dispatch(&mut host, &format!("{cmd} {args}")));
        assert!(host.errors.is_empty(), "{cmd}: {:?}", host.errors);
        // Ground Profile from Surface has no view yet: its own Next is the
        // view, the other half of its step.
        assert_eq!(said(&host).last().copied(), Some(next_line(cmd).as_str()), "{cmd} {args}: {:#?}", host.infos);
        assert_eq!(said(&host).iter().filter(|l| l.trim_start().starts_with("Next:")).count(), 1, "{cmd}: one Next line: {:#?}", host.infos);
        walked.insert(cmd);
    }

    // Every command of the table was walked, or opens an editor window.
    for step in &WORKFLOW {
        for cmd in step.commands() {
            assert!(walked.contains(cmd) || WORKFLOW_WINDOWS.contains(&cmd) || ELSEWHERE.contains(&cmd), "{} ({cmd}) is in the table and was not walked", step.name);
        }
    }
    // What the walk left: a road, as the last steps need it.
    let p = Project::open(p.dir.parent().unwrap(), "P").unwrap();
    assert_eq!(p.corridors().len(), 1);
    assert!(p.surfaces().len() >= 2, "the ground and the corridor surface");
}

/// The lines along the walk that are not a plain "table's next step": a
/// second run of a step says nothing twice, and a step that went further
/// names what follows from there.
#[test]
fn next_is_said_where_the_step_made_something() {
    let p = super::dialogs_hunt::project("workflow-where");
    let mut host = TestHost::new();
    let run = |host: &mut TestHost, line: &str| {
        host.infos.clear();
        host.errors.clear();
        with_config(&p, || dispatch(host, line));
        assert!(host.errors.is_empty(), "{line}: {:?}", host.errors);
    };
    // A ground profile on an alignment that has a view: the view shows it,
    // so the step is over and the design profile is next.
    run(&mut host, "RD_PROFILEVIEW AT=1000:2000 NAME=V1 Main Road");
    run(&mut host, "RD_PROFILESURF SURF=EG NAME=EG_2 Main Road");
    assert_eq!(said(&host).last().copied(), Some(next_line("RD_PROFILEVIEW").as_str()), "{:#?}", host.infos);
    // A design check that fails names no next step: the curve is fixed first.
    run(&mut host, "RD_ALIGNCHECK Main Road");
    assert!(said(&host).iter().any(|l| l.contains("has no design speeds, so nothing is checked. Set them first: Road Design › Alignments › Modify › Design Speeds.")), "{:#?}", host.infos);
    assert!(!said(&host).iter().any(|l| l.contains("Next:") || l.contains("RD_")), "{:#?}", host.infos);
    // A list is no step.
    run(&mut host, "RD_ALIGNSPEED Main Road");
    assert!(!said(&host).iter().any(|l| l.contains("Next:")), "{:#?}", host.infos);
    // More points into a project that has its ground: Create Surface is
    // not what follows.
    assert!(!p.surfaces().is_empty());
    run(&mut host, &format!("RD_POINTIMPORT {}", survey_csv(&p.dir).display()));
    assert!(said(&host).iter().any(|l| l.contains("imported 144 points")), "{:#?}", host.infos);
    assert!(!said(&host).iter().any(|l| l.contains("Next:")), "{:#?}", host.infos);
}

/// A20: the first build says `Created corridor`, a rebuild `Updated
/// corridor`; neither counts entities, and the first build is not listed
/// as `Updated:`.
#[test]
fn a_new_corridor_is_created_not_updated() {
    let p = super::profiles_hunt::hunt_project("workflow-a20", 100.0, false, 99.0);
    super::profiles_hunt::save_design(&p, "FG", vec![civil_engine::profile::Pvi::new(0.0, 100.0), civil_engine::profile::Pvi::new(100.0, 100.0)]);
    crate::project::tests::save_composer_copy(&p, "Road");
    let mut host = TestHost::new();
    with_config(&p, || dispatch(&mut host, "RD_CORRIDOR PROFILE=FG ASSEMBLY=Road SURF=EG FREQ=25 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let all = said(&host).join("\n");
    assert!(all.contains("Civil-OCS: Created corridor 'Main Road' on 'Main Road': 5 stations."), "{all}");
    assert!(!all.contains("Updated") && !all.contains("entities"), "{all}");
    assert_eq!(said(&host).last().copied(), Some(next_line("RD_CORRIDOR").as_str()), "{all}");
    host.infos.clear();
    with_config(&p, || dispatch(&mut host, "RD_CORRIDOR FREQ=50 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let all = said(&host).join("\n");
    assert!(all.contains("Updated: corridor Main Road.") && all.contains("Civil-OCS: Updated corridor 'Main Road' on 'Main Road': 3 stations."), "{all}");
    // A rebuild is no step (a rerun, or the Project Browser's tick): what
    // follows the corridor was said when it was made.
    assert!(!all.contains("entities") && !all.contains("Next:"), "{all}");
}

/// A8: Calculate Superelevation takes the alignment's Design Speeds; with
/// none it says so first and names the button; the warnings are a count
/// and the report's path.
#[test]
fn superelevation_uses_the_design_speeds_and_counts_its_warnings() {
    let p = temp_project("workflow-a8");
    let mut host = TestHost::new();
    let run = |host: &mut TestHost, line: &str| {
        host.infos.clear();
        host.errors.clear();
        with_config(&p, || dispatch(host, line));
        assert!(host.errors.is_empty(), "{line}: {:?}", host.errors);
    };
    // A curve far too tight for the default 80 km/h.
    run(&mut host, "RD_ALIGNLAYOUT NAME=Tight S=0 AT=0,0;0,100;100,100 R=20");
    run(&mut host, "RD_SUPERELEV Tight");
    let lines: Vec<String> = said(&host).iter().map(|l| l.to_string()).collect();
    let speeds = place_of("RD_ALIGNSPEED").unwrap().full_path();
    assert_eq!(lines[0], format!("  No design speed set for 'Tight': using 80 km/h. Set it in {speeds}."), "said first: {lines:#?}");
    assert!(lines.iter().any(|l| l.contains("Tight: 80 km/h")), "{lines:#?}");
    assert!(!lines.iter().any(|l| l.contains("Warning:")), "no warning lines: {lines:#?}");
    let report = p.dir.join("reports").join("Tight_Superelevation.csv");
    let closing = &lines[lines.len() - 2];
    assert!(closing.starts_with("Civil-OCS: 'Tight' superelevated: 1 curve, ") && closing.ends_with(&format!(". Listed in {}.", report.display())), "{closing}");
    let count: usize = closing.split(", ").nth(1).and_then(|w| w.split(' ').next()).and_then(|n| n.parse().ok()).unwrap();
    assert!(count >= 1, "{closing}");
    let text = std::fs::read_to_string(&report).unwrap();
    assert!(text.contains("below the minimum"), "the warnings are in the report: {text}");
    assert_eq!(lines.last().unwrap(), &next_line("RD_SUPERELEV"));

    // A typed speed is not second-guessed.
    run(&mut host, "RD_SUPERELEV SPEED=30 Tight");
    assert!(!said(&host).iter().any(|l| l.contains("No design speed set")), "{:?}", host.infos);
    // The stored 30 is what a bare rerun uses while no Design Speeds are
    // set, and it says so.
    run(&mut host, "RD_SUPERELEV Tight");
    assert!(said(&host)[0].contains("No design speed set for 'Tight': using 30 km/h."), "{:?}", host.infos);

    // Design Speeds set afterwards: the next calculation takes them, over
    // the speed stored by the runs before, and says nothing about a default.
    run(&mut host, "RD_ALIGNSPEED Tight 0=40");
    run(&mut host, "RD_SUPERELEV Tight");
    assert!(said(&host).iter().any(|l| l.contains("Tight: 40 km/h")), "{:?}", host.infos);
    assert!(!said(&host).iter().any(|l| l.contains("No design speed set")), "{:?}", host.infos);
    assert_eq!(p.load_super("Tight").unwrap().design_speed_kmh, 40.0);
    // The 30 was typed: it is not replaced in silence.
    assert_eq!(said(&host)[0], "  Design speed 40 km/h, from the Design Speeds of 'Tight'. The last calculation used 30 km/h; SPEED= sets another for one run.", "{:?}", host.infos);
    // Once they agree there is nothing to say; a typed speed still wins.
    run(&mut host, "RD_SUPERELEV Tight");
    assert!(!said(&host).iter().any(|l| l.contains("last calculation")), "{:?}", host.infos);
    run(&mut host, "RD_SUPERELEV SPEED=30 Tight");
    assert!(said(&host).iter().any(|l| l.contains("Tight: 30 km/h")) && !said(&host).iter().any(|l| l.contains("last calculation")), "{:?}", host.infos);
    run(&mut host, "RD_SUPERELEV Tight");
    assert_eq!(p.load_super("Tight").unwrap().design_speed_kmh, 40.0);

    // The dialog says the same before Calculate, for the alignment it shows.
    let texts = |p: &Project| -> String {
        let mut host = TestHost::new();
        with_config(p, || dispatch(&mut host, "RD_SUPERELEV"));
        let def = host.started.iter().find_map(|c| c.modal_dialog()).expect("Calculate Superelevation opens its dialog");
        format!("{def:?}")
    };
    assert!(texts(&p).contains("at the first of its Design Speeds") && !texts(&p).contains("No design speed set") && !texts(&p).contains("RD_"), "{}", texts(&p));
    run(&mut host, "RD_ALIGNSPEED Tight 0=-");
    assert!(texts(&p).contains(&format!("No design speed set for 'Tight': using 40 km/h. Set it in {speeds}.")), "{}", texts(&p));
}

/// A21: pausing and resuming auto rebuild read alike, in plain case, and
/// name the button by its label.
#[test]
fn auto_rebuild_messages_name_no_command() {
    let p = temp_project("workflow-a21");
    let mut host = TestHost::new();
    with_config(&p, || dispatch(&mut host, "RD_AUTOREBUILD"));
    assert_eq!(said(&host), ["Civil-OCS: Auto rebuild paused. Edits mark things out of date; Rebuild Out of Date rebuilds now."]);
    host.infos.clear();
    with_config(&p, || dispatch(&mut host, "RD_AUTOREBUILD OFF"));
    assert_eq!(said(&host), ["Civil-OCS: Auto rebuild is already paused."]);
    host.infos.clear();
    with_config(&p, || dispatch(&mut host, "RD_AUTOREBUILD"));
    assert_eq!(said(&host)[0], "Civil-OCS: Auto rebuild on.");
    assert!(!said(&host).iter().any(|l| l.contains("RD_")), "{:?}", host.infos);
}

/// The rows of HELP's *Typical workflow* table: (number, step, where).
fn help_rows() -> Vec<(usize, String, String)> {
    let help = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/HELP.md")).unwrap();
    let section = help.split("\n## Typical workflow\n").nth(1).expect("HELP has a Typical workflow section");
    let section = section.split("\n## ").next().unwrap();
    section
        .lines()
        .filter(|l| l.starts_with("| ") && l.as_bytes().get(2).is_some_and(u8::is_ascii_digit))
        .map(|l| {
            let cells: Vec<&str> = l.trim_matches('|').split(" | ").map(str::trim).collect();
            (cells[0].parse().unwrap(), cells[1].to_string(), cells[2].to_string())
        })
        .collect()
}

/// A9: HELP's table and the commands' `Next:` lines come from one table.
/// Each HELP row is the table's step of that number: the same name, marked
/// *(optional)* exactly when a `Next:` line goes past it; its *Where* cell
/// names the first button by its full ribbon path and every other button
/// of the step by its label.
#[test]
fn help_typical_workflow_is_the_workflow_table() {
    let rows = help_rows();
    assert_eq!(rows.len(), WORKFLOW.len(), "HELP's table has {} rows, the workflow {}", rows.len(), WORKFLOW.len());
    for (i, ((n, name, at), step)) in rows.iter().zip(&WORKFLOW).enumerate() {
        assert_eq!(*n, i + 1, "HELP's rows are numbered in order");
        let want = if step.kind == StepKind::Optional { format!("{} *(optional)*", step.name) } else { step.name.to_string() };
        assert_eq!(*name, want, "step {n}");
        let first = place_of_line(step.doors[0]).unwrap();
        assert!(at.contains(&format!("**{}", first.full_path())), "step {n}: '{at}' does not start a bold path with '{}'", first.full_path());
        for line in step.doors.iter().chain(step.also) {
            let label = place_of_line(line).unwrap().label;
            assert!(at.contains(&format!("{label}**")), "step {n}: '{at}' does not name the button '{label}'");
        }
    }
    // HELP's line on the Next lines names the same rule.
    let help = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/HELP.md")).unwrap();
    assert!(help.contains("- **A finished step names the next one.**") && help.contains("*(optional)*"), "HELP explains the Next lines");
}

/// The `.rs` files under `dir`.
fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let f = e.unwrap().path();
        if f.is_dir() {
            rs_files(&f, out);
        } else if f.extension().is_some_and(|x| x == "rs") {
            out.push(f);
        }
    }
}

fn editor_src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../civil_editor/src")
}

/// B5: the buttons the editor windows send the user to are written out in
/// `civil_editor/src/ocs_path.rs` (the editor does not link the ribbon).
/// Every line there is the ribbon's own path for the command it names.
#[test]
fn the_editor_names_ocs_buttons_as_the_ribbon_has_them() {
    let places = editor_places();
    for (cmd, path) in &places {
        let place = place_of_line(cmd).unwrap_or_else(|| panic!("{cmd} has no ribbon button"));
        assert_eq!(*path, place.full_path(), "{cmd} in ocs_path.rs");
    }
    assert!(places.len() >= 10, "only {} places read from ocs_path.rs", places.len());
}

/// Every `Place("<command>", "<path>")` of the editor's `ocs_path.rs`: the
/// named buttons and the table for the engine's texts (`ENGINE_NAMES`).
fn editor_places() -> Vec<(String, String)> {
    let src = std::fs::read_to_string(editor_src().join("ocs_path.rs")).unwrap();
    let mut out = Vec::new();
    for line in src.lines().filter(|l| !l.trim_start().starts_with("//")) {
        let Some(at) = line.find("Place(\"RD_") else { continue };
        let mut quoted = line[at..].split('"').skip(1).step_by(2);
        out.push((quoted.next().unwrap().to_owned(), quoted.next().unwrap().to_owned()));
    }
    out
}

/// The engine's texts reach the user in OCS and in the editor windows
/// (a report source's notes and errors, what its rows are). Both word them
/// by the one rule (`civil_engine::button_names`): the plugin with the
/// ribbon's paths, the editor with its `ocs_path.rs` table, which does not
/// link the ribbon. So every string of the engine must read the same in
/// both: a command the table lacks would stay a command to remember in a
/// window (user, 2026-12-01: refusals say the ribbon path, `RD_` only
/// after a typed `KEY=`).
#[test]
fn the_editor_words_the_engines_texts_as_the_plugin_does() {
    let places = editor_places();
    let in_editor = |name: &str| places.iter().find(|(cmd, _)| cmd == name).map(|(_, path)| path.clone());
    let mut files = Vec::new();
    rs_files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../civil_engine/src"), &mut files);
    let (mut literals, mut named, mut missing) = (0, 0, BTreeSet::new());
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap();
        for line in text.lines().filter(|l| !l.trim_start().starts_with("//") && !l.contains("assert")) {
            for literal in line.replace("\\\"", "").split('"').skip(1).step_by(2) {
                literals += 1;
                let in_ocs = super::name_the_buttons(literal);
                let in_window = civil_engine::button_names::name_the_buttons(literal, &in_editor);
                if in_ocs != literal {
                    named += 1;
                }
                if in_ocs == in_window {
                    continue;
                }
                // Which command the table lacks: the names OCS gave a path.
                for (at, _) in literal.match_indices("RD_") {
                    let name: String = literal[at..].chars().take_while(|c| c.is_ascii_uppercase() || *c == '_').collect();
                    if let Some(place) = place_of_line(&name).filter(|_| in_editor(&name).is_none()) {
                        missing.insert(format!("    Place(\"{name}\", \"{}\"),", place.full_path()));
                    }
                }
            }
        }
    }
    assert!(literals > 5000 && named >= 30, "{literals} strings, {named} naming a button: the scan lost the engine's sources");
    assert!(missing.is_empty(), "engine texts name commands the editor's table lacks; add to ENGINE_NAMES in civil_editor/src/ocs_path.rs:\n{}", missing.into_iter().collect::<Vec<_>>().join("\n"));
    // The table holds nothing the engine no longer names.
    let src = std::fs::read_to_string(editor_src().join("ocs_path.rs")).unwrap();
    let table = src.split("pub const ENGINE_NAMES").nth(1).and_then(|t| t.split("];").next()).expect("ENGINE_NAMES in ocs_path.rs");
    let all: String = files.iter().map(|f| std::fs::read_to_string(f).unwrap()).collect();
    for line in table.lines().filter(|l| l.contains("Place(\"")) {
        let cmd = line.split('"').nth(1).unwrap();
        assert!(all.contains(cmd), "{cmd} is in ENGINE_NAMES but no engine text names it");
    }
}

/// Done-when, second half (B5): no string of the editor windows names a
/// command that has a ribbon button. `ocs_path.rs` is the table the paths
/// come from; a command with no button (`RD_ALIGNEDIT`, the typed PI
/// table) can only be named.
#[test]
fn no_editor_string_names_a_command_that_has_a_button() {
    let mut files = Vec::new();
    rs_files(&editor_src(), &mut files);
    let (mut literals, mut found, mut typed_only) = (0, Vec::new(), BTreeSet::new());
    for f in files.iter().filter(|f| !f.ends_with("ocs_path.rs")) {
        let text = std::fs::read_to_string(f).unwrap();
        for (n, line) in text.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            for literal in line.replace("\\\"", "").split('"').skip(1).step_by(2) {
                literals += 1;
                for (at, _) in literal.match_indices("RD_") {
                    let name: String = literal[at..].chars().take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_').collect();
                    if name.ends_with('_') {
                        continue;
                    }
                    if place_of(&name).is_some() {
                        found.push(format!("{}:{}: {name}", f.display(), n + 1));
                    } else {
                        typed_only.insert(name);
                    }
                }
            }
        }
    }
    assert!(literals > 5000, "only {literals} strings read: the scan lost the editor's sources");
    assert!(found.is_empty(), "editor strings that name a command with a button (use crate::ocs_path):\n{}", found.join("\n"));
    assert_eq!(typed_only.into_iter().collect::<Vec<_>>(), ["RD_ALIGNEDIT"], "the commands the editor may name: those with no button");
}

/// A9 for the steps done in a window: the command only starts the window,
/// so the window says what follows, after the Save that makes the step's
/// thing. Edit Profile and the Assembly Composer do; both lead to Create
/// Corridor, as the table says. The two other windows make nothing new for
/// the road (Edit Superelevation reviews a calculation, the Section Viewer
/// is the look the corridor's own line names) and say nothing.
#[test]
fn the_windows_that_make_a_step_say_what_follows() {
    let corridor = place_of("RD_CORRIDOR").unwrap();
    let said_by = [("RD_PROFWINDOW", "profile_save_view.rs"), ("RD_COMPOSER", "composer_assembly.rs")];
    for (cmd, file) in said_by {
        assert_eq!(next_after(cmd).unwrap(), corridor.full_path(), "{cmd}");
        let src = std::fs::read_to_string(editor_src().join(file)).unwrap();
        assert!(src.contains("crate::ocs_path::CREATE_CORRIDOR.next_line()"), "{file} closes its Save with the Next line");
    }
    // The line itself, as ocs_path builds it: `Next: <button> (OCS: <tab> › <group>).`
    let want = format!("Next: {} (OCS: {} › {}).", corridor.label, civil_ribbon::TABS[corridor.tab].title, corridor.group);
    assert_eq!(want, "Next: Create Corridor (OCS: Road Design › Corridors).");
    for w in WORKFLOW_WINDOWS {
        assert!(said_by.iter().any(|(c, _)| *c == w) || ["RD_SUPERWINDOW", "RD_SECTIONWINDOW"].contains(&w), "{w}: say whether its window names a next step");
    }
}
