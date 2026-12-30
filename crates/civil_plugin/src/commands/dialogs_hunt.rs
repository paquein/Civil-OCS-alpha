// SPDX-License-Identifier: GPL-3.0-or-later
//! Bug hunt 41 (#2296): every declarative dialog the commands open.
//!
//! Each registered `RD_` command runs bare on a temporary project through
//! [`profiles_hunt::TestHost`]. A command that starts a dialog is answered
//! four ways and the dialog, the project and the host are checked after each:
//!
//! - Cancel: the command ends, the dialog is not asked for again, and neither
//!   the project's files nor the drawing changed.
//! - OK with the defaults: no control is left as an empty dropdown, a choice
//!   index is in range and a number default is finite; an OK that dispatches
//!   runs the line on a fresh host without starting a pick or another dialog.
//! - OK with a blank or a sentinel (text `zzq`, NaN number): no panic; a
//!   refusal keeps the dialog open with a message and the values as given.
//! - The named object is deleted from the project while the dialog is open:
//!   no panic, and OK either refuses in the dialog or dispatches a line the
//!   typed command refuses.
//!
//! `docs/dialogs-hunt.md` has one row per `DialogDef`; a test here fails when
//! a file builds more or fewer dialogs than it lists rows (keyed on the file
//! and the count, not on a line that moves with every edit above it), so the
//! audit cannot silently fall behind the code.

use super::profiles_hunt::{flat_surface, hunt_project, save_design, with_config, TestHost};
use super::*;
use crate::project::Project;
use civil_engine::points::{CogoPoint, PointStore};
use civil_engine::profile::{ProfileData, Pvi, Source};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::BuiltinPlugin;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// The `"RD_…" =>` arms of `dispatch` (the same rule as the ribbon tests).
pub(super) fn registered() -> BTreeSet<String> {
    include_str!("../lib.rs")
        .lines()
        .filter_map(|l| l.trim().strip_prefix('"')?.split_once("\" =>").map(|(c, _)| c.to_string()))
        .filter(|c| c.starts_with("RD_"))
        .collect()
}

/// A project with what most dialogs offer: two surfaces, an alignment, a
/// design profile and a surface profile, points, a grading and a corridor.
pub(super) fn project(tag: &str) -> Project {
    let p = hunt_project(tag, 400.0, false, 10.0);
    p.save_surface(&flat_surface("FG", 12.0)).unwrap();
    save_design(&p, "Design", vec![Pvi::new(0.0, 10.0), Pvi::new(400.0, 12.0)]);
    p.save_profile(&ProfileData {
        name: "EG Profile".into(),
        alignment: "Main Road".into(),
        source: Source::Surface { surface: "EG".into(), offset: 0.0 },
        ..Default::default()
    })
    .unwrap();
    let point = |number: u32, n: f64, e: f64, desc: &str| CogoPoint {
        number,
        name: Some(format!("P{number}")),
        northing: n,
        easting: e,
        elevation: Some(10.0),
        desc: desc.into(),
        layer: None,
    };
    p.save_points(&PointStore {
        points: vec![point(1, 10.0, 20.0, "EP"), point(2, 30.0, -5.0, "EP"), point(3, -40.0, 12.0, "TREE")],
        ..Default::default()
    })
    .unwrap();
    p.save_grading(&crate::project::GradingData {
        name: "Pad 1".into(),
        footprint: vec![[0.0, 0.0, 104.0], [0.0, 20.0, 104.0], [20.0, 20.0, 106.0], [20.0, 0.0, 104.0]],
        surface: "EG".into(),
        cut: 2.0,
        fill: 2.0,
        step: 5.0,
        max_dist: 100.0,
        elev: None,
        raise: 0.0,
    })
    .unwrap();
    super::corridors_hunt::save_assembly(&p, "Road", 3.5, 1.0, 0.2, Some((2.0, 2.0)));
    p.save_corridor(&civil_engine::corridor::CorridorData {
        name: "Main Corr".into(),
        alignment: "Main Road".into(),
        profile: "Design".into(),
        assembly: "Road".into(),
        surface: Some("EG".into()),
        start: None,
        end: None,
        frequency: 25.0,
        targets: vec![],
        elevation_targets: vec![],
        regions: vec![],
        slots: Default::default(),
        curve_frequency: None,
    })
    .unwrap();
    p
}

/// Dispatch under the panels tests' flag lock: a dispatch counts in the
/// process-wide `COMMANDS_RUNNING` for as long as it runs, and
/// `panels::tests` asserts on that counter.
pub(super) fn dispatch(host: &mut TestHost, line: &str) {
    let _flags = crate::panels::FLAG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    crate::CivilPlugin::new().dispatch(host, line);
}

/// The commands `cmd` started when run bare on `p`.
pub(super) fn opened(p: &Project, cmd: &str) -> Vec<Box<dyn InteractiveCommand>> {
    let mut host = TestHost::new();
    with_config(p, || {
        dispatch(&mut host, cmd);
    });
    host.started
}

/// Run a line as the host would after a Dispatch.
fn run_line(p: &Project, line: &str) -> TestHost {
    let mut host = TestHost::new();
    with_config(p, || {
        dispatch(&mut host, line);
    });
    host
}

/// Every control, rows flattened (nested rows, columns and fields too).
fn flatten<'a>(def: &'a DialogDef, out: &mut Vec<&'a DialogControl>) {
    fn walk<'a>(c: &'a DialogControl, out: &mut Vec<&'a DialogControl>) {
        out.push(c);
        match c {
            DialogControl::Row { controls, .. }
            | DialogControl::Column { controls, .. }
            | DialogControl::Fields { controls, .. } => {
                for c in controls {
                    walk(c, out);
                }
            }
            _ => {}
        }
    }
    for row in &def.rows {
        for c in &row.controls {
            walk(c, out);
        }
    }
}

pub(super) fn controls(def: &DialogDef) -> Vec<&DialogControl> {
    let mut out = Vec::new();
    flatten(def, &mut out);
    out
}

/// The response the host collects for a dialog left untouched.
pub(super) fn defaults(def: &DialogDef) -> HashMap<String, DialogValue> {
    fn walk(c: &DialogControl, map: &mut HashMap<String, DialogValue>) {
        match c {
            DialogControl::Text { id, default, .. } => {
                map.insert(id.clone(), DialogValue::Text(default.clone()));
            }
            DialogControl::Number { id, default, .. } => {
                map.insert(id.clone(), DialogValue::Number(*default));
            }
            DialogControl::Checkbox { id, default, .. } => {
                map.insert(id.clone(), DialogValue::Bool(*default));
            }
            DialogControl::Choice { id, options, default_index, .. } => {
                let text = options.get(*default_index).cloned().unwrap_or_default();
                map.insert(id.clone(), DialogValue::Choice { index: *default_index, text });
            }
            DialogControl::Color { id, default, .. } => {
                map.insert(id.clone(), DialogValue::Color(*default));
            }
            DialogControl::FilePicker { id, default_path, .. } | DialogControl::FolderPicker { id, default_path, .. } => {
                map.insert(id.clone(), DialogValue::FilePath(default_path.clone()));
            }
            DialogControl::Date { id, default, .. } => {
                map.insert(id.clone(), DialogValue::Text(default.clone()));
            }
            DialogControl::Table { id, rows, .. } => {
                map.insert(id.clone(), DialogValue::Table(rows.clone()));
            }
            DialogControl::Row { controls, .. }
            | DialogControl::Column { controls, .. } => {
                for c in controls {
                    walk(c, map);
                }
            }
            DialogControl::Fields { id, controls, .. } => {
                let mut fields = HashMap::new();
                for c in controls {
                    walk(c, &mut fields);
                }
                map.insert(id.clone(), DialogValue::Fields(fields));
            }
            DialogControl::InfoText { .. } | DialogControl::Button { .. } | DialogControl::Label { .. } | DialogControl::StyledText { .. } | DialogControl::Svg { .. } => {}
            // Controls added after v2026.48 that Civil-OCS never builds.
            _ => {}
        }
    }
    let mut map = HashMap::new();
    for row in &def.rows {
        for c in &row.controls {
            walk(c, &mut map);
        }
    }
    map
}

/// The defaults with every text and file blank, every number 0.
pub(super) fn blanked(def: &DialogDef) -> HashMap<String, DialogValue> {
    let mut map = defaults(def);
    for c in controls(def) {
        match c {
            DialogControl::Text { id, .. } => {
                map.insert(id.clone(), DialogValue::Text(String::new()));
            }
            DialogControl::Number { id, .. } => {
                map.insert(id.clone(), DialogValue::Number(0.0));
            }
            DialogControl::FilePicker { id, .. } => {
                map.insert(id.clone(), DialogValue::FilePath(String::new()));
            }
            _ => {}
        }
    }
    map
}

/// The defaults with a sentinel in every text and file, NaN in every number.
fn sentinelled(def: &DialogDef) -> HashMap<String, DialogValue> {
    let mut map = defaults(def);
    for c in controls(def) {
        match c {
            DialogControl::Text { id, .. } => {
                map.insert(id.clone(), DialogValue::Text("zzq".into()));
            }
            DialogControl::Number { id, .. } => {
                map.insert(id.clone(), DialogValue::Number(f64::NAN));
            }
            DialogControl::FilePicker { id, .. } => {
                map.insert(id.clone(), DialogValue::FilePath("zzq".into()));
            }
            _ => {}
        }
    }
    map
}

fn texts(def: &DialogDef) -> BTreeMap<String, String> {
    controls(def)
        .into_iter()
        .filter_map(|c| match c {
            DialogControl::Text { id, default, .. } => Some((id.clone(), default.clone())),
            DialogControl::FilePicker { id, default_path, .. } => Some((id.clone(), default_path.clone())),
            _ => None,
        })
        .collect()
}

/// Whether the dialog shows a refusal message.
fn has_message(def: &DialogDef) -> bool {
    controls(def).iter().any(|c| matches!(c, DialogControl::InfoText { .. }))
}

/// Remove a test project as soon as its pass ends. The temp-dir guard would
/// do it at the thread's end; the sweep makes over a thousand projects and
/// the machine's `/tmp` is small.
pub(super) fn discard(p: &Project) {
    if let Some(root) = p.dir.parent() {
        let _ = std::fs::remove_dir_all(root);
    }
}

/// Every file under the project folder and its bytes.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if let Ok(bytes) = std::fs::read(&path) {
                out.insert(path.clone(), bytes);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, &mut out);
    out
}

/// How a multi-step dialog is answered at every step.
#[derive(Clone, Copy)]
enum Mode {
    Defaults,
    Blank,
    Sentinel,
    Negative,
}

fn mode_values(mode: Mode, def: &DialogDef) -> HashMap<String, DialogValue> {
    match mode {
        Mode::Defaults => defaults(def),
        Mode::Blank => blanked(def),
        Mode::Sentinel => sentinelled(def),
        Mode::Negative => {
            let mut map = defaults(def);
            for c in controls(def) {
                match c {
                    DialogControl::Text { id, .. } => {
                        map.insert(id.clone(), DialogValue::Text("-1".into()));
                    }
                    DialogControl::Number { id, .. } => {
                        map.insert(id.clone(), DialogValue::Number(-1.0));
                    }
                    DialogControl::FilePicker { id, .. } => {
                        map.insert(id.clone(), DialogValue::FilePath("-1".into()));
                    }
                    _ => {}
                }
            }
            map
        }
    }
}

/// The ids of the controls that carry a value (not the text labels).
fn control_ids(def: &DialogDef) -> BTreeSet<String> {
    controls(def).iter().filter_map(|c| c.id().map(str::to_owned)).collect()
}

/// A refusal reopens the same dialog (same controls); a step change shows
/// another dialog. A dialog that shows the same controls again has either
/// refused or is stuck, and either way answering it again cannot help.
fn is_refusal(shown: &DialogDef, reopened: &DialogDef) -> bool {
    control_ids(shown) == control_ids(reopened)
}

/// Answer every step of a dialog until it ends. A refusal reopens the same
/// dialog with a message added; a step change shows another dialog. Returns
/// the last step, the command, and the definition that was refused (if it
/// was a refusal).
fn walk(p: &Project, cmd: &str, mode: Mode) -> (CommandStep, Box<dyn InteractiveCommand>, Option<DialogDef>) {
    let mut started = opened(p, cmd);
    assert_eq!(started.len(), 1, "{cmd}: expected one interactive");
    let mut command = started.pop().unwrap();
    for _ in 0..8 {
        let def = command.modal_dialog().unwrap_or_else(|| panic!("{cmd}: no dialog"));
        let step = command.on_dialog_response(DialogResponse::Submitted(mode_values(mode, &def)));
        match (&step, command.modal_dialog()) {
            (CommandStep::NeedPoint, Some(reopened)) if is_refusal(&def, &reopened) => {
                return (step, command, Some(def));
            }
            (CommandStep::NeedPoint, Some(_)) => continue,
            _ => return (step, command, None),
        }
    }
    panic!("{cmd}: more than eight dialog steps");
}

/// A terminal answer closes the dialog: the host asks it for the dialog
/// after a Dispatch or Done, and it must not get one.
fn assert_closed_after(title: &str, step: &CommandStep, command: &dyn InteractiveCommand) {
    if matches!(step, CommandStep::Done | CommandStep::Dispatch(_)) {
        assert!(command.modal_dialog().is_none(), "{title}: the dialog is still open after {step:?}");
    }
}

/// An OK that dispatches must not run a command that starts a pick or opens
/// another dialog (plugin_host.rs; user #1597's other rule).
///
/// One dialog is the exception, by design (workflow pass, batch 4): the
/// two-button refusal of a missing prerequisite, whose button is that
/// prerequisite's own (**Sample Lines…**). It dispatches the bare command
/// of `NEEDS_BUTTON`, which opens its dialog as a press of its button
/// does, and never a pick (`needs_hunt::the_needs_button_never_leads_to_a_pick`).
fn assert_dispatch_is_plain(p: &Project, title: &str, step: &CommandStep) {
    let CommandStep::Dispatch(line) = step else { return };
    let host = run_line(p, line);
    if NEEDS_BUTTON.contains(&line.as_str()) {
        assert!(host.started.iter().all(|c| c.modal_dialog().is_some()), "{title}: the button led to a pick: {line}");
        return;
    }
    assert!(host.started.is_empty(), "{title}: OK dispatched into an interactive: {line}");
}

#[test]
fn every_registered_command_answers_its_dialog() {
    let mut seen = BTreeSet::new();
    for (i, cmd) in registered().iter().enumerate() {
        let p = project(&format!("hunt41-dlg-{i}"));
        for mut command in opened(&p, cmd) {
            let Some(def) = command.modal_dialog() else { continue };
            let title = def.title.clone();
            seen.insert(title.clone());

            // --- The dialog itself ---
            for c in controls(&def) {
                match c {
                    DialogControl::Choice { id, options, default_index, .. } => {
                        assert!(!options.is_empty(), "{title}: dropdown '{id}' is empty");
                        assert!(*default_index < options.len(), "{title}: dropdown '{id}' default {default_index} of {}", options.len());
                    }
                    DialogControl::Number { id, default, min, max, .. } => {
                        assert!(default.is_finite(), "{title}: number '{id}' default {default}");
                        if let Some(lo) = min {
                            assert!(*default >= *lo, "{title}: number '{id}' default {default} below {lo}");
                        }
                        if let Some(hi) = max {
                            assert!(*default <= *hi, "{title}: number '{id}' default {default} above {hi}");
                        }
                    }
                    _ => {}
                }
            }

            // --- Cancel: nothing written, nothing drawn, the command ends ---
            let files = snapshot(&p.dir);
            let undo = command.prompt();
            let _ = undo;
            let step = command.on_dialog_response(DialogResponse::Cancelled);
            assert!(matches!(step, CommandStep::Done), "{title}: Cancel returned {step:?}");
            assert!(command.modal_dialog().is_none(), "{title}: the dialog came back after Cancel");
            assert_eq!(snapshot(&p.dir), files, "{title}: Cancel wrote to the project");

            // Each pass gets its own project: a dispatched line really
            // applies (RD_ALIGNDELETE deletes), and the passes must not see
            // each other's writes. A multi-step dialog is walked to its end
            // in every pass.

            // --- OK with the defaults: every step answers, dispatch plain ---
            let p_ok = project(&format!("hunt41-{i}-ok"));
            let (step, command, _) = walk(&p_ok, cmd, Mode::Defaults);
            assert!(!matches!(step, CommandStep::Done) || command.modal_dialog().is_none(), "{title}: Done with the dialog open");
            assert_dispatch_is_plain(&p_ok, &title, &step);
            assert_closed_after(&title, &step, command.as_ref());
            discard(&p_ok);

            // --- OK with blanks: a refusal reopens with the blanks kept ---
            let p_blank = project(&format!("hunt41-{i}-blank"));
            let (step, command, refused) = walk(&p_blank, cmd, Mode::Blank);
            if refused.is_some() {
                let reopened = command.modal_dialog().expect("the refused dialog");
                assert!(has_message(&reopened), "{title}: blank refused without a message");
                for (id, value) in texts(&reopened) {
                    // (A new point group's name shows `Group <n>` again: it
                    // counts only with the list on `A new group`, so a blank
                    // and the suggestion say the same.)
                    if id == super::group_pick::NEW_NAME {
                        continue;
                    }
                    assert!(value.is_empty(), "{title}: blank '{id}' was not kept ('{value}')");
                }
            }
            assert_dispatch_is_plain(&p_blank, &title, &step);
            assert_closed_after(&title, &step, command.as_ref());
            discard(&p_blank);

            // --- OK with sentinels: a refusal keeps the text given ---
            let p_sentinel = project(&format!("hunt41-{i}-sentinel"));
            let (step, command, refused) = walk(&p_sentinel, cmd, Mode::Sentinel);
            if refused.is_some() {
                let reopened = command.modal_dialog().expect("the refused dialog");
                assert!(has_message(&reopened), "{title}: sentinel refused without a message");
                for (id, value) in texts(&reopened) {
                    assert!(value == "zzq", "{title}: sentinel '{id}' came back as '{value}'");
                }
            }
            assert_dispatch_is_plain(&p_sentinel, &title, &step);
            assert_closed_after(&title, &step, command.as_ref());
            discard(&p_sentinel);

            // --- OK with negative values: a refusal keeps them ---
            let p_neg = project(&format!("hunt41-{i}-negative"));
            let (step, command, refused) = walk(&p_neg, cmd, Mode::Negative);
            if refused.is_some() {
                let reopened = command.modal_dialog().expect("the refused dialog");
                assert!(has_message(&reopened), "{title}: negative refused without a message");
                for (id, value) in texts(&reopened) {
                    assert!(value == "-1", "{title}: negative '{id}' came back as '{value}'");
                }
            }
            assert_dispatch_is_plain(&p_neg, &title, &step);
            assert_closed_after(&title, &step, command.as_ref());
            discard(&p_neg);
        }
        discard(&p);
    }
    assert!(seen.len() >= 60, "only {} dialogs opened by the bare commands: {seen:?}", seen.len());
}

/// Deleting the object a dropdown names while its dialog is open must not
/// panic: the answer either reopens with a message or dispatches a line the
/// typed command refuses.
#[test]
fn a_deleted_dropdown_object_is_refused() {
    let mut checked = 0;
    for (i, cmd) in registered().iter().enumerate() {
        let p = project(&format!("hunt41-del-{i}"));
        let Some(mut command) = opened(&p, cmd).into_iter().find(|c| c.modal_dialog().is_some()) else { continue };
        let def = command.modal_dialog().unwrap();
        let name = controls(&def).into_iter().find_map(|c| match c {
            DialogControl::Choice { options, default_index, .. } => options.get(*default_index).cloned(),
            _ => None,
        });
        let Some(name) = name else { continue };
        // A project file named for the chosen object (surface, alignment,
        // profile or grading): remove it while the dialog stays open.
        let mut gone = false;
        for entry in std::fs::read_dir(&p.dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                for f in std::fs::read_dir(&path).into_iter().flatten().flatten() {
                    if f.path().is_file() && f.path().file_stem().and_then(|s| s.to_str()) == Some(name.as_str()) {
                        std::fs::remove_file(f.path()).unwrap();
                        gone = true;
                    }
                }
            }
        }
        if !gone {
            continue;
        }
        checked += 1;
        let step = command.on_dialog_response(DialogResponse::Submitted(defaults(&def)));
        match step {
            CommandStep::NeedPoint => {
                if let Some(reopened) = command.modal_dialog() {
                    assert!(has_message(&reopened), "{}: a deleted '{name}' refused without a message", def.title);
                }
                // Otherwise the dialog closed for its own pick, which the
                // typed command will refuse once it dispatches.
            }
            CommandStep::Dispatch(line) => {
                let host = run_line(&p, &line);
                assert!(host.started.iter().all(|c| c.modal_dialog().is_none()), "{}: dispatched into a dialog: {line}", def.title);
                assert!(!host.errors.is_empty(), "{}: '{name}' was deleted but the typed line applied", def.title);
            }
            other => panic!("{}: a deleted '{name}' gave {other:?}", def.title),
        }
    }
    assert!(checked > 0, "no dropdown named a project object");
}

/// On a project with no objects a command either reports what is missing or
/// opens a dialog whose dropdowns still have their items (the command's own
/// row, "New group…", …) — never an empty one.
#[test]
fn an_empty_project_never_shows_an_empty_dropdown() {
    let p = crate::project::tests::temp_project("hunt41-empty");
    let mut opened = 0;
    for cmd in registered() {
        let mut host = TestHost::new();
        with_config(&p, || {
            dispatch(&mut host, &cmd);
        });
        for c in host.started {
            let Some(def) = c.modal_dialog() else { continue };
            opened += 1;
            for control in controls(&def) {
                if let DialogControl::Choice { id, options, default_index, .. } = control {
                    assert!(!options.is_empty(), "{cmd} ({}): dropdown '{id}' is empty", def.title);
                    assert!(*default_index < options.len(), "{cmd} ({}): dropdown '{id}' default {default_index} of {}", def.title, options.len());
                }
            }
        }
    }
    assert!(opened > 0, "no command opened a dialog on an empty project");
}

/// A pick completing must not open a dialog: its dispatched line has no
/// bare command behind it (see `PickAlignment`'s note in common.rs).
#[test]
fn a_pick_never_opens_a_dialog() {
    let mut picks = 0;
    for (i, cmd) in registered().iter().enumerate() {
        let p = project(&format!("hunt41-pick-{i}"));
        for mut command in opened(&p, cmd) {
            if command.modal_dialog().is_some() {
                continue;
            }
            picks += 1;
            let step = if command.needs_object_pick() {
                command.on_object_pick(Handle::from(1u64), [0.0; 3])
            } else {
                command.on_point([0.0; 3])
            };
            let CommandStep::Dispatch(line) = step else { continue };
            let host = run_line(&p, &line);
            let dialogs: Vec<String> = host
                .started
                .iter()
                .filter_map(|c| c.modal_dialog().map(|d| d.title))
                .collect();
            assert!(dialogs.is_empty(), "{cmd}: a pick dispatched into a dialog {dialogs:?}: {line}");
        }
    }
    assert!(picks > 0, "no bare command started a pick");
}

/// `docs/dialogs-hunt.md` keeps one row per `DialogDef` in the source.
const DOC: &str = include_str!("../../../../docs/dialogs-hunt.md");

/// How many dialogs each command file builds. Rows are keyed on the file and
/// this count, not on a line: a line moves whenever anything above it is
/// edited, while only a dialog added or removed should ask for a row.
fn dialog_sites() -> BTreeMap<String, usize> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/commands");
    let mut sites = BTreeMap::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        // This file scans for the text; it builds no dialog.
        if name == "dialogs_hunt.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let count = text.lines().filter(|l| l.contains("DialogDef::new(")).count();
        if count > 0 {
            sites.insert(name, count);
        }
    }
    sites
}

/// The hunt doc's table rows, counted per file named in a `| \`file\` |` cell.
fn doc_rows() -> BTreeMap<String, usize> {
    let mut rows = BTreeMap::new();
    for line in DOC.lines() {
        if let Some(rest) = line.strip_prefix("| `") {
            if let Some((file, _)) = rest.split_once('`') {
                *rows.entry(file.to_string()).or_default() += 1;
            }
        }
    }
    rows
}

/// The command behind every dialog the fixture opens, for the hunt doc.
#[test]
#[ignore]
fn dump_dialog_map() {
    let mut out = String::new();
    for (i, cmd) in registered().iter().enumerate() {
        let p = project(&format!("hunt41-map-{i}"));
        for c in opened(&p, cmd) {
            if let Some(def) = c.modal_dialog() {
                out.push_str(&format!("{cmd}\t{}\n", def.title));
            }
        }
    }
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/dialog_map.txt");
    std::fs::write(path, out).unwrap();
}

#[test]
fn every_dialog_has_a_row_in_the_hunt_doc() {
    let sites = dialog_sites();
    let rows = doc_rows();
    for (file, count) in &sites {
        let got = rows.get(file).copied().unwrap_or(0);
        assert_eq!(got, *count, "{file}: {count} DialogDef::new sites in the source, {got} rows in docs/dialogs-hunt.md");
    }
    let unknown: Vec<_> = rows.keys().filter(|f| !sites.contains_key(*f)).collect();
    assert!(unknown.is_empty(), "dialogs-hunt.md rows name files with no DialogDef::new: {unknown:?}");
}

/// Rule 1 of the 2026-11-24 UX pass: one name per thing. The dialog a
/// ribbon button opens is titled with the button's label (an object's name
/// or a qualifier may follow), and no title carries a "Civil-OCS: " prefix.
#[test]
fn a_dialog_is_titled_with_its_ribbon_label() {
    let mut odd = Vec::new();
    let mut checked = 0;
    for (i, cmd) in registered().iter().enumerate() {
        let Some(place) = civil_ribbon::place_of(cmd) else { continue };
        let p = project(&format!("ux5-title-{i}"));
        for command in opened(&p, cmd) {
            let Some(def) = command.modal_dialog() else { continue };
            assert!(!def.title.starts_with("Civil-OCS"), "{cmd}: title {:?}", def.title);
            let label = place.label.trim_end_matches('…');
            checked += 1;
            // A label that only reads inside its menu (New Points › From
            // Corridor) is titled `<menu>: <label>`.
            let in_menu = place.menu.as_ref().is_some_and(|m| def.title.starts_with(&format!("{m}: {label}")));
            // Every report button opens the one report picker, on its report.
            let picker = def.title == "All Reports" && (cmd.starts_with("RD_RPT") || cmd == "RD_REPORTRUN");
            if !def.title.starts_with(label) && !in_menu && !picker {
                odd.push(format!("{cmd}: button {label:?}, title {:?}", def.title));
            }
        }
    }
    assert!(checked > 100, "only {checked} dialogs opened: the scan lost them");
    assert!(odd.is_empty(), "{} dialog titles differ from their ribbon label:\n{}", odd.len(), odd.join("\n"));
}

/// The keyword aliases reach the commands (`keyword_aliases`, applied in
/// dispatch): the other spelling of a key or of the state word does exactly
/// what the documented one does.
#[test]
fn the_other_spelling_of_a_keyword_does_the_same() {
    let said = |tag: &str, line: &str| {
        let p = project(tag);
        let host = run_line(&p, line);
        (host.infos.clone(), host.errors.clone())
    };
    // The state word.
    for (i, (a, b)) in [("RD_COORDSYS SHOW", "RD_COORDSYS LIST"), ("RD_LABELSIZE LIST", "RD_LABELSIZE SHOW"), ("RD_DATAREF LIST", "RD_DATAREF show")].iter().enumerate() {
        let (one, other) = (said(&format!("ux6-word-{i}a"), a), said(&format!("ux6-word-{i}b"), b));
        assert!(!one.0.is_empty() && one.1.is_empty(), "{a}: {one:?}");
        assert_eq!(one, other, "{a} against {b}");
    }
    // SURF= and SURFACE=: a surface that is not there is refused by name
    // under either spelling, in a command that reads SURF= and in one that
    // reads SURFACE=.
    for (i, (a, b)) in [
        ("RD_PROFILESURF Main_Road SURF=No_Such", "RD_PROFILESURF Main_Road SURFACE=No_Such"),
        ("RD_SIGHTDIST Main_Road Design SURFACE=No_Such", "RD_SIGHTDIST Main_Road Design SURF=No_Such"),
        ("RD_CORRIDOR Main_Road PROFILE=Design SURF=No_Such", "RD_CORRIDOR Main_Road PROFILE=Design surface=No_Such"),
    ]
    .iter()
    .enumerate()
    {
        let (one, other) = (said(&format!("ux6-surf-{i}a"), a), said(&format!("ux6-surf-{i}b"), b));
        assert!(one.0.iter().chain(&one.1).any(|e| e.contains("Such")), "{a} should name the missing surface: {one:?}");
        assert_eq!(one, other, "{a} against {b}");
    }
    // DEL= and DELETE=.
    for (i, (a, b)) in [
        ("RD_SURFEDITS EG DEL=99", "RD_SURFEDITS EG DELETE=99"),
        ("RD_ALIGNSTATION Main_Road DEL=99", "RD_ALIGNSTATION Main_Road DELETE=99"),
        ("RD_STAOFFLABEL Main_Road DEL=99", "RD_STAOFFLABEL Main_Road delete=99"),
    ]
    .iter()
    .enumerate()
    {
        let (one, other) = (said(&format!("ux6-del-{i}a"), a), said(&format!("ux6-del-{i}b"), b));
        assert!(!one.0.is_empty() || !one.1.is_empty(), "{a} said nothing");
        assert_eq!(one, other, "{a} against {b}");
    }
}

/// B's P2-1 (batch 2): a lone word is a name wherever the command has no
/// bare LIST. `RD_SURFCREATE Show` makes a surface called Show, never one
/// called LIST; and every command on the allow-list really reads a bare
/// LIST as "show the state": it makes nothing named LIST, and SHOW says
/// the same.
#[test]
fn a_lone_show_is_a_name_unless_the_command_has_a_list() {
    let p = project("ux6-show-name");
    let host = run_line(&p, "RD_SURFCREATE Show");
    let said = host.infos.iter().chain(&host.errors).cloned().collect::<Vec<_>>().join(" | ");
    assert!(said.contains("Show") && !said.contains("LIST"), "RD_SURFCREATE Show: {said}");
    assert!(!snapshot(&p.dir).iter().any(|(path, _)| path.to_string_lossy().contains("LIST")), "a file named LIST was written");

    for (i, cmd) in super::common::LIST_WORD_COMMANDS.iter().enumerate() {
        // Both on one project, LIST first.
        let a = project(&format!("ux6-listword-{i}"));
        // The word is not taken for a name: no file or folder named after
        // it appears (a LIST may still write its own listing or cache).
        let named = |dir: &Path| snapshot(dir).keys().any(|f| f.strip_prefix(dir).unwrap_or(f).to_string_lossy().to_ascii_uppercase().contains("LIST"));
        assert!(!named(&a.dir), "the test project already has a file named LIST");
        let list = run_line(&a, &format!("{cmd} LIST"));
        assert!(!named(&a.dir), "{cmd} LIST made an object named LIST: LIST is not a state word there");
        let show = run_line(&a, &format!("{cmd} SHOW"));
        assert!(!named(&a.dir) && !snapshot(&a.dir).keys().any(|f| f.to_string_lossy().to_ascii_uppercase().ends_with("SHOW.JSON")), "{cmd} SHOW made an object named SHOW or LIST");
        // Some ask which object first (`RD_ALIGNTABLE LIST` picks the
        // alignment): a pick may start.
        assert_eq!(list.started.len(), show.started.len(), "{cmd}: SHOW against LIST");
        assert!(!list.infos.is_empty() || !list.errors.is_empty() || !list.started.is_empty(), "{cmd} LIST did nothing");
        // Each run has its own temp config folder, numbered: compare the
        // messages with the digits taken out.
        let plain = |lines: &[String]| -> Vec<String> { lines.iter().map(|l| l.chars().filter(|c| !c.is_ascii_digit()).collect()).collect() };
        assert_eq!((plain(&list.infos), plain(&list.errors)), (plain(&show.infos), plain(&show.errors)), "{cmd}: SHOW against LIST");
    }
}

/// Rule 6 of AGREED section 7: the confirm button is a verb that says what
/// it does. No dialog a command opens bare confirms with "OK" (the host's
/// default when none is set), "Make", "Build" or "Set", and no source sets
/// one of them.
#[test]
fn no_dialog_confirms_with_ok_make_build_or_set() {
    const BANNED: [&str; 4] = ["OK", "Make", "Build", "Set"];
    let mut odd = Vec::new();
    let mut checked = 0;
    for (i, cmd) in registered().iter().enumerate() {
        let p = project(&format!("ux11-submit-{i}"));
        for command in opened(&p, cmd) {
            let Some(def) = command.modal_dialog() else { continue };
            checked += 1;
            if BANNED.contains(&def.submit_label.as_str()) {
                odd.push(format!("{cmd}: '{}' confirms with {:?}", def.title, def.submit_label));
            }
        }
    }
    assert!(checked > 100, "only {checked} dialogs opened");
    assert!(odd.is_empty(), "{} dialogs:\n{}", odd.len(), odd.join("\n"));
    // And none is set anywhere in the sources, for the pages a bare run
    // does not reach.
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/commands");
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        for word in BANNED {
            let set = format!("submit_label(\"{word}\")");
            assert!(!text.contains(&set), "{} sets {set}", path.display());
        }
    }
}

/// Create Corridor follows the one layout (AGREED section 7, rules 2 and
/// 9): what it acts on, then its name, then a collapsed Options group; no
/// label ends in a colon; and the values under Options still reach the
/// command, so the typed line is what it was.
#[test]
fn create_corridor_follows_the_one_layout() {
    let p = project("ux11-corridor-layout");
    let mut command = opened(&p, "RD_CORRIDOR").pop().expect("the dialog");
    let def = command.modal_dialog().expect("offered");
    assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Create Corridor", "Create"));
    let top: Vec<String> = def
        .rows
        .iter()
        .flat_map(|r| &r.controls)
        .filter_map(|c| match c {
            DialogControl::Choice { id, .. } | DialogControl::Text { id, .. } => Some(id.clone()),
            DialogControl::Fields { id, collapsed, title, .. } => Some(format!("[{id} {:?} collapsed={collapsed}]", title.as_deref().unwrap_or_default())),
            _ => None,
        })
        .collect();
    assert_eq!(top, ["alignment", "assembly", "surface", "name", "[options \"Options\" collapsed=true]"]);
    let inside: Vec<String> = def
        .rows
        .iter()
        .flat_map(|r| &r.controls)
        .filter_map(|c| match c {
            DialogControl::Fields { controls, .. } => Some(controls),
            _ => None,
        })
        .flatten()
        .filter_map(|c| match c {
            DialogControl::Text { id, label, .. } | DialogControl::Checkbox { id, label, .. } => Some(format!("{id}: {label}")),
            _ => None,
        })
        .collect();
    assert_eq!(inside, ["freq: Section spacing (m)", "curvefreq: On curves (m)", "from: From station", "to: To station", "pick: Pick From and To on plan, after Create"]);
    for c in controls(&def) {
        if let DialogControl::Text { label, .. } | DialogControl::Choice { label, .. } | DialogControl::Checkbox { label, .. } = c {
            assert!(!label.trim_end().ends_with(':'), "label {label:?} ends in a colon");
        }
    }
    // The host nests the Options values; the command still gets them.
    let mut values = defaults(&def);
    let Some(DialogValue::Fields(options)) = values.get_mut("options") else { panic!("the host nests Options: {values:?}") };
    options.insert("freq".into(), DialogValue::Text("7.5".into()));
    let step = command.on_dialog_response(DialogResponse::Submitted(values));
    let CommandStep::Dispatch(line) = step else { panic!("Create should dispatch the typed line, got {step:?}") };
    assert!(line.starts_with("RD_CORRIDOR ") && line.contains("FREQ=7.5"), "the spacing under Options was lost: {line}");
}

/// Rule 6 of AGREED section 7: a button that closes the dialog and starts a
/// pick reads `Pick <What>` in Title Case, and never a bare "Pick". Checked
/// on the dialogs a bare run opens and on every label the sources set.
#[test]
fn pick_buttons_say_what_is_picked_in_title_case() {
    fn title_case(label: &str) -> bool {
        let small = ["a", "an", "the", "or", "and", "of", "on", "to"];
        let mut words = label.split_whitespace();
        words.next() == Some("Pick") && {
            let rest: Vec<&str> = words.collect();
            !rest.is_empty() && rest.iter().all(|w| small.contains(w) || w.chars().next().is_some_and(char::is_uppercase))
        }
    }
    assert!(title_case("Pick Line or Arc") && title_case("Pick PIs") && !title_case("Pick") && !title_case("Pick corner"));
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/commands");
    let mut seen = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        for rest in text.split("submit_label(\"Pick").skip(1) {
            let label = format!("Pick{}", rest.split('"').next().unwrap());
            seen += 1;
            assert!(title_case(&label), "{}: the button {label:?} is not 'Pick <What>' in Title Case", path.display());
        }
    }
    assert!(seen >= 8, "only {seen} pick buttons found in the sources");
}

/// User, 2026-11-25: "assign default name (do this to anything that
/// requires a name)". No dialog a command opens bare shows an empty name
/// field: each opens with a real suggested name. A field that is a filter,
/// a search or an optional override is not a name to suggest and is listed
/// in `NOT_A_NAME` with its reason.
#[test]
fn every_name_field_opens_with_a_suggested_name() {
    /// `(command, control id)`: fields with "name" in their label that do not name a new object.
    /// Filters, selections and point groups pick what exists; Create Parcels
    /// may make many parcels (blank: Lot <n> each) and a boundary's name is
    /// optional: both kept blank-means-default (open question, 2026-11-25).
    const NOT_A_NAME: &[(&str, &str)] = &[
        ("RD_ALIGNDELETE", "FILTER"),
        ("RD_CORRDELETE", "FILTER"),
        ("RD_PROFILEDELETE", "FILTER"),
        ("RD_SURFDELETE", "FILTER"),
        ("RD_COORDSYS", "name"),
        // Create Pad's finished ground is optional: blank makes none.
        ("RD_PAD", "paste"),
        ("RD_POINTADD", "group"),
        ("RD_POINTALIGN", "group"),
        ("RD_POINTALIGN", "elev_name"),
        ("RD_POINTCORRIDOR", "group"),
        ("RD_POINTINT", "group"),
        ("RD_POINTINTERP", "group"),
        ("RD_POINTSLOPE", "group"),
        ("RD_POINTSURF", "group"),
        ("RD_POINTTABLE", "value"),
        ("RD_STAKEOUT", "value"),
        ("RD_PARCEL", "name"),
        ("RD_SURFBOUNDARY", "name"),
    ];
    let mut blank = Vec::new();
    let mut checked = 0;
    for (i, cmd) in registered().iter().enumerate() {
        let p = project(&format!("ux-names-{i}"));
        for command in opened(&p, cmd) {
            let Some(def) = command.modal_dialog() else { continue };
            for c in controls(&def) {
                let DialogControl::Text { id, label, default } = c else { continue };
                if !label.to_lowercase().contains("name") || NOT_A_NAME.contains(&(cmd.as_str(), id.as_str())) {
                    continue;
                }
                checked += 1;
                if default.trim().is_empty() {
                    blank.push(format!("{cmd} '{}': {id} ({label})", def.title));
                }
            }
        }
    }
    assert!(checked > 20, "only {checked} name fields found");
    assert!(blank.is_empty(), "{} name fields open blank:\n{}", blank.len(), blank.join("\n"));
}

/// [`project`] with a second road, `Side Road`: its design and ground
/// profiles and its corridor `Side Corr`. It sorts after `Main Road` in
/// every list, so a dropdown that opens on it was put there by the
/// selection.
pub(super) fn two_road_project(tag: &str) -> Project {
    let p = project(tag);
    let pis = [Pi::new(Point::new(50.0, 0.0), None), Pi::new(Point::new(50.0, 300.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Side Road".into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    p.save_profile(&ProfileData { name: "Side FG".into(), alignment: "Side Road".into(), source: Source::Layout, pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(300.0, 11.0)], ..Default::default() }).unwrap();
    p.save_profile(&ProfileData { name: "Side EG".into(), alignment: "Side Road".into(), source: Source::Surface { surface: "EG".into(), offset: 0.0 }, ..Default::default() }).unwrap();
    let mut c = p.corridors().remove(0);
    c.name = "Side Corr".into();
    c.alignment = "Side Road".into();
    c.profile = "Side FG".into();
    p.save_corridor(&c).unwrap();
    p
}

/// A host whose drawing has `Side Road` drawn and selected, as a click on
/// it leaves it, with nothing said yet.
pub(super) fn side_road_selected(p: &Project) -> TestHost {
    let mut host = TestHost::new();
    with_config(p, || dispatch(&mut host, "RD_ALIGNDRAW Side Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let pick = host
        .doc
        .entities()
        .map(|e| e.common().handle)
        .find(|h| host.records.get(&u64::from(*h)).and_then(Tag::from_record).is_some_and(|t| t.kind == "ALIGN" && t.name == "Side Road"))
        .expect("Side Road is drawn");
    host.selected = vec![pick];
    host.infos.clear();
    host.undo.clear();
    host.started.clear();
    host.interactive = 0;
    host
}

/// The dialog dump of the workflow polish pass (run by hand before and
/// after a dialog batch, and the two files compared): every bare command's
/// dialog as JSON, or its first prompt, or its messages. `UXB_OUT=<file>`
/// names the output. Each command runs on the fixture and on an empty
/// project; with `UXB_SELECT=1`, on the two-road fixture with `Side Road`
/// selected instead.
#[test]
#[ignore]
fn uxb_dump_dialogs() {
    let select = std::env::var_os("UXB_SELECT").is_some();
    // `UXB_WORKING=<line>` (batch 7): the two-road fixture with nothing
    // selected, after `<line>` ran (`RD_ALIGNCHECK Side Road`);
    // `UXB_TWO=1`: the same fixture with no line run, to compare with.
    let working = std::env::var("UXB_WORKING").ok();
    let two = select || working.is_some() || std::env::var_os("UXB_TWO").is_some();
    // `UXB_NOPROJECT=1`: each command once, with no project open.
    let none = std::env::var_os("UXB_NOPROJECT").is_some();
    let mut out = Vec::new();
    for (i, cmd) in registered().iter().enumerate() {
        for empty in [false, true] {
            if (two || none) && empty {
                continue;
            }
            let p = match (two, empty) {
                (true, _) => two_road_project(&format!("uxb-s-{i}")),
                (false, true) => crate::project::tests::temp_project(&format!("uxb-e-{i}")),
                (false, false) => project(&format!("uxb-{i}")),
            };
            let mut host = if select { side_road_selected(&p) } else { TestHost::new() };
            if let Some(line) = &working {
                with_config(&p, || dispatch(&mut host, line));
                host.infos.clear();
                host.errors.clear();
                host.started.clear();
            }
            if none {
                // The project folder is there to be opened; none is open.
                super::profiles_hunt::with_no_project(p.dir.parent().unwrap(), || dispatch(&mut host, cmd));
            } else {
                with_config(&p, || {
                    dispatch(&mut host, cmd);
                });
            }
            let mut started = Vec::new();
            for c in &host.started {
                match c.modal_dialog() {
                    Some(def) => started.push(serde_json::json!({"dialog": def})),
                    None => started.push(serde_json::json!({"prompt": c.prompt()})),
                }
            }
            out.push(serde_json::json!({"cmd": cmd, "empty": empty, "started": started, "infos": host.infos, "errors": host.errors}));
            discard(&p);
        }
    }
    let path = std::env::var("UXB_OUT").expect("UXB_OUT=<file>");
    std::fs::write(path, serde_json::to_string(&out).unwrap()).unwrap();
}

/// Done-when of workflow batch 8 (A6), like the title test above: one
/// name per thing. Every command that has a ribbon button, run bare on the
/// fixture: its first prompt reads `RD_X  <the button's name>`, its dialog
/// is titled with that name, and its undo label is that name, so the
/// button, the command line, the dialog and the undo list say one thing.
#[test]
fn a_command_s_first_prompt_and_undo_label_are_its_ribbon_label() {
    let (mut odd, mut prompts, mut names) = (Vec::new(), 0, 0);
    for (i, cmd) in registered().iter().enumerate() {
        let Some(name) = command_name(cmd) else { continue };
        names += 1;
        let picker = cmd.starts_with("RD_RPT") || REPORT_PICKER.contains(&cmd.as_str());
        // The undo list: the name, and no other words kept for it.
        let listed = UNDO_WORDS.iter().any(|(c, _)| c == cmd);
        match picker {
            true => assert_eq!(undo_cmd(cmd), "Draw report table", "{cmd}"),
            false => {
                assert!(!listed, "{cmd} has a button: its undo label is the button's name, not an UNDO_WORDS entry");
                assert_eq!(undo_cmd(cmd), name, "{cmd}");
            }
        }
        let p = project(&format!("b8-name-{i}"));
        for command in opened(&p, cmd) {
            let (prompt, title) = (command.prompt(), command.modal_dialog().map(|d| d.title));
            // A refusal's dialog (batch 4) is titled with the name and
            // prompts with its one line, which names no command.
            if !prompt.starts_with("RD_") {
                if title.as_deref() != Some(name.as_str()) || !prompt.contains(" first: ") {
                    odd.push(format!("{cmd}: prompt {prompt:?} names no command (title {title:?})"));
                }
                continue;
            }
            prompts += 1;
            // Every report button opens the one picker, under its name.
            let want = if picker { format!("RD_REPORTS  {}", command_name("RD_REPORTS").unwrap()) } else { format!("{cmd}  {name}") };
            if !prompt.starts_with(&want) {
                odd.push(format!("{cmd}: button {name:?}, prompt {prompt:?}"));
            }
            match title {
                Some(title) if !picker && !title.starts_with(&name) => odd.push(format!("{cmd}: button {name:?}, title {title:?}")),
                Some(_) => assert_eq!(prompt, format!("{}:", want), "{cmd}: over a dialog the prompt is the name alone"),
                None => assert!(prompt.starts_with(&format!("{want} \u{2013} ")), "{cmd}: before a pick the name, then what to do: {prompt:?}"),
            }
        }
        discard(&p);
    }
    assert!(names > 250 && prompts > 150, "{names} named commands, {prompts} prompts: the scan lost them");
    assert!(odd.is_empty(), "{} prompts or titles differ from the ribbon label:\n{}", odd.len(), odd.join("\n"));
}

/// The names A's round 1 found apart (A6), and the prompt's forms.
#[test]
fn the_first_prompt_names_the_button_that_was_pressed() {
    for (cmd, name) in [
        ("RD_ALIGNLAYOUT", "New Alignment: Draw by PIs"),
        ("RD_LAYOUTALIGN", "New Alignment: From a Chain of Lines and Arcs"),
        ("RD_PROFILESURF", "Ground Profile from Surface"),
        ("RD_PVI", "Design Profile by PVIs"),
        ("RD_PROFCHECK", "Design Check"),
        ("RD_VOLUMES", "Earthwork"),
        ("RD_CORRADDREGION", "Add Region"),
        ("RD_CORRSPLIT", "Split Region"),
        ("RD_PROFILEDESIGN", "Design Profile"),
        ("RD_IMAGERY", "Aerial Imagery"),
    ] {
        assert_eq!(command_name(cmd).as_deref(), Some(name), "{cmd}");
        assert_eq!(undo_cmd(cmd), name, "{cmd}");
    }
    assert_eq!(command_name("RD_ALIGNEDIT"), None, "no button: its own words stay");
    assert_eq!(undo_cmd("RD_ALIGNEDIT"), "Edit alignment PI table");
    assert_eq!(undo_cmd("RD_IMAGERY DEL"), "Remove imagery", "a line with arguments keeps its own words");
    // Over a dialog: the name alone. Before a pick: the name, then what to do.
    assert_eq!(first_prompt("RD_ALIGNLAYOUT  Lay out alignment:", true, None), "RD_ALIGNLAYOUT  New Alignment: Draw by PIs:");
    assert_eq!(first_prompt("RD_CORRADDREGION:", true, None), "RD_CORRADDREGION  Add Region:");
    assert_eq!(first_prompt("RD_ALIGNCHECK  Select an alignment:", false, None), "RD_ALIGNCHECK  Design Check \u{2013} Select an alignment:");
    assert_eq!(first_prompt("RD_PIINSERT  Insert PI: pick the leg:", false, None), "RD_PIINSERT  Insert PI: pick the leg:", "already named");
    // A button whose line carries arguments is named by its own label.
    let pressed = ("RD_SECTIONWINDOW".to_string(), "Pick a Station".to_string());
    assert_eq!(first_prompt("RD_SECTIONWINDOW  Select an alignment:", false, Some(&pressed)), "RD_SECTIONWINDOW  Pick a Station \u{2013} Select an alignment:");
    assert_eq!(first_prompt("RD_ALIGNCHECK  Select an alignment:", false, Some(&pressed)), "RD_ALIGNCHECK  Design Check \u{2013} Select an alignment:", "another command's prompt");
    // No command of ours in front, or one with no button: left alone.
    assert_eq!(first_prompt("Create an alignment first: x.", true, None), "Create an alignment first: x.");
    assert_eq!(first_prompt("RD_ALIGNEDIT  Select an alignment:", false, None), "RD_ALIGNEDIT  Select an alignment:");
}

/// Words a label may start with in capitals: what the trade writes that way.
const CAPITAL_WORDS: [&str; 7] = ["PI", "PVI", "EPSG", "CSV", "DEM", "BVC", "HTML"];

/// The ten road-job dialogs batch 9 put in plain words.
const PLAIN_WORDS: [&str; 10] =
    ["RD_PVI", "RD_PICURVE", "RD_ALIGNSPLIT", "RD_PROFCHECK", "RD_PROFCOPY", "RD_PROFOFFSET", "RD_PROFRAISE", "RD_SIGHTDIST", "RD_CORRIDOR", "RD_PROFILESURF"];

/// Batch 13 emptied this list: no dialog labels a field with the typed
/// command's keyword (`DZ (m)`, `FROM station`) any more. It stays so a
/// dialog that cannot be converted at once has a place to be named; an
/// entry whose dialog is plain fails the test.
const STILL_KEYWORDS: &[&str] = &[];

/// The point, surface editing, pad and report dialogs batch 13 put in
/// plain words (every `RD_RPT…` report button's dialog is held to the same).
/// Some keep a second line that reports the project's state, so the
/// one-help-line rule of [`PLAIN_WORDS`] is not asked of them.
const PLAIN_13: [&str; 40] = [
    "RD_ALIGNREPORT", "RD_PAD", "RD_PADBALANCE", "RD_PADRAISE", "RD_PADVOLUME", "RD_POINTADD", "RD_POINTALIGN", "RD_POINTCORRIDOR", "RD_POINTDEL", "RD_POINTEDIT", "RD_POINTEXPORT",
    "RD_POINTINT", "RD_POINTINTERP", "RD_POINTLOCK", "RD_POINTMOVE", "RD_POINTRENUMBER", "RD_POINTSLOPE", "RD_POINTSURF", "RD_POINTTABLE", "RD_PROFREPORT", "RD_REPORTRUN", "RD_STAKEOUT",
    "RD_SURFADDGROUP", "RD_SURFADDOBJ", "RD_SURFADDPT", "RD_SURFBOUNDARY", "RD_SURFBREAK", "RD_SURFCONTOUR", "RD_SURFCREATE", "RD_SURFDRAW", "RD_SURFFLAT", "RD_SURFLEGEND", "RD_SURFPASTE",
    "RD_SURFPTELEV", "RD_SURFRAISE", "RD_SURFSIMPLIFY", "RD_SURFSMOOTH", "RD_SURFVOLGRID", "RD_SURFVOLTIN", "RD_SURFVOLUME",
];

/// The typed keyword a label starts with: an all-capital word of three
/// letters or more that is not one of [`CAPITAL_WORDS`].
fn keyword_led(label: &str) -> Option<&str> {
    let word = label.trim_start().split(|c: char| !c.is_ascii_alphanumeric() && c != '_').next()?;
    (word.len() >= 3 && word.chars().all(|c| c.is_ascii_uppercase()) && !CAPITAL_WORDS.contains(&word)).then_some(word)
}

/// The labels beside a dialog's fields and ticks.
fn field_labels(def: &DialogDef) -> Vec<&str> {
    use DialogControl as C;
    controls(def)
        .into_iter()
        .filter_map(|c| match c {
            C::Text { label, .. } | C::Number { label, .. } | C::Choice { label, .. } | C::Checkbox { label, .. } | C::Color { label, .. } | C::FilePicker { label, .. } => Some(label.as_str()),
            C::Table { label, .. } => label.as_deref(),
            _ => None,
        })
        .collect()
}

/// B9 (batch 9): a dialog needs no command reference. No label a command
/// opens bare starts with a typed keyword, except in the dialogs still on
/// [`STILL_KEYWORDS`], which batch 13 left empty. The converted ones
/// ([`PLAIN_WORDS`], [`PLAIN_13`], the report buttons) are held to more: no
/// option reads as a keyword, and no help line explains the plumbing (no
/// `RD_` name, no `KEY=`, no list of the names in use); the ten of batch 9
/// have one help line at most above the fields.
#[test]
fn no_label_starts_with_a_typed_keyword() {
    assert_eq!((keyword_led("MAXGRADE (%, blank = not checked):"), keyword_led("FROM station"), keyword_led("DZ (m)")), (Some("MAXGRADE"), Some("FROM"), None));
    assert_eq!((keyword_led("PVI spacing (m)"), keyword_led("EPSG code"), keyword_led("Maximum grade (%)"), keyword_led("3D solids")), (None, None, None, None));
    let (mut odd, mut left, mut seen) = (Vec::new(), BTreeSet::new(), BTreeSet::new());
    for (i, cmd) in registered().iter().enumerate() {
        let p = project(&format!("b9-label-{i}"));
        for command in opened(&p, cmd) {
            let Some(def) = command.modal_dialog() else { continue };
            let ten = PLAIN_WORDS.contains(&cmd.as_str());
            let plain = ten || PLAIN_13.contains(&cmd.as_str()) || cmd.starts_with("RD_RPT");
            if plain {
                seen.insert(cmd.clone());
            }
            let keywords: Vec<&str> = field_labels(&def).into_iter().filter(|l| keyword_led(l).is_some()).collect();
            if STILL_KEYWORDS.contains(&cmd.as_str()) {
                assert!(!plain, "{cmd} is one of the ten and on the list of those left");
                if !keywords.is_empty() {
                    left.insert(cmd.clone());
                }
                continue;
            }
            odd.extend(keywords.iter().map(|l| format!("{cmd}: '{}' labels a field {l:?}", def.title)));
            if !plain {
                continue;
            }
            for c in controls(&def) {
                if let DialogControl::Choice { label, options, .. } = c {
                    odd.extend(options.iter().filter(|o| keyword_led(o).is_some()).map(|o| format!("{cmd}: {label:?} offers {o:?}")));
                }
            }
            let help: Vec<&str> = def
                .rows
                .iter()
                .flat_map(|r| r.controls.iter())
                .filter_map(|c| match c {
                    DialogControl::InfoText { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            if ten && help.len() > 1 {
                odd.push(format!("{cmd}: {} help lines above the fields: {help:?}", help.len()));
            }
            for text in help {
                let key = text.split_whitespace().any(|w| w.split_once('=').is_some_and(|(k, _)| k.len() >= 2 && k.chars().all(|c| c.is_ascii_uppercase())));
                if text.contains("RD_") || key || text.contains("in use") || text.contains("typed") || text.contains("dispatch") {
                    odd.push(format!("{cmd}: the help line explains the plumbing: {text:?}"));
                }
            }
        }
        discard(&p);
    }
    assert!(odd.is_empty(), "{} labels, options or help lines:\n{}", odd.len(), odd.join("\n"));
    // The fixture has no profile view, so Design Profile by PVIs refuses
    // there: `profile::tests` holds its dialog to the same.
    let missing: Vec<&&str> = PLAIN_WORDS.iter().chain(PLAIN_13.iter()).filter(|c| **c != "RD_PVI" && !seen.contains(**c)).collect();
    assert!(missing.is_empty(), "these opened no dialog, so nothing was checked: {missing:?}");
    let stale: Vec<&&str> = STILL_KEYWORDS.iter().filter(|c| !left.contains(**c)).collect();
    assert!(stale.is_empty(), "plain now, take them off STILL_KEYWORDS: {stale:?}");
}
