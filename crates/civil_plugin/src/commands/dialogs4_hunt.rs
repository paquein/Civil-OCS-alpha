// SPDX-License-Identifier: GPL-3.0-or-later
//! Hunt 4: every plugin dialog, driven as the host drives it.
//!
//! `dialogs_hunt.rs` answers each dialog with its defaults, blanks and
//! sentinels. This pass goes on from there, on a project with two roads
//! (so a list that depends on another has something to follow):
//!
//! - OK with the defaults dispatches a line the command then accepts;
//! - every list is changed to each of its other rows, as the host reports
//!   it (`on_dialog_action`), and OK pressed with what the dialog then
//!   holds: a line it dispatches is accepted too, so no stale choice of a
//!   dependent list is sent;
//! - `Back to the page before instead` shows the page before;
//! - a name field's suggestion is a name the project does not have yet;
//! - no label, note or button shows a command's `RD_` name.
//!
//! [`every_dialog_is_driven_to_its_end`] is that pass; the tests after it
//! hold one fix each. `hunt4_dump` (ignored) writes what every run showed,
//! for reading: it is how the findings in the hunt's report were found.

use super::dialog_rules::{notes, untouched};
use super::dialogs_hunt::{controls, discard, dispatch, opened, registered, two_road_project};
use super::profiles_hunt::{with_config, TestHost};
use super::*;
use crate::project::Project;
use ocs_plugin_api::dialog::{DialogActionResponse, DialogControl, DialogDef, DialogEvent, DialogResponse, DialogValue};
use civil_engine::profile::{ProfileData, Pvi, Source};
use std::collections::{BTreeSet, HashMap};

/// How a dialog ended.
#[derive(Debug, Clone)]
pub(super) enum Outcome {
    /// The dialog came back with a message.
    Refused { title: String, message: String },
    /// The dialog closed for the command's own pick.
    Pick(String),
    /// The command ended with nothing dispatched.
    Done,
    /// A line was dispatched and run on a fresh host.
    Dispatch { line: String, errors: Vec<String>, infos: Vec<String>, started: usize },
    /// Any other step (a commit).
    Other(String),
}

/// One change of a list, at one page of a command's dialogs.
#[derive(Debug, Clone)]
pub(super) struct Change {
    pub(super) page: usize,
    pub(super) id: String,
    pub(super) index: usize,
}

/// What one run through a command's dialogs showed.
pub(super) struct Run {
    /// Each page as it was shown.
    pub(super) pages: Vec<DialogDef>,
    /// How the host's answer to the change read: `none`, `values` or `dialog`.
    pub(super) answer: &'static str,
    /// The values submitted on the changed page.
    pub(super) sent: HashMap<String, DialogValue>,
    pub(super) outcome: Outcome,
}

fn ids(def: &DialogDef) -> BTreeSet<String> {
    controls(def).iter().filter_map(|c| c.id().map(str::to_owned)).collect()
}

/// Change the list `id` of the open dialog to `index` as the host does:
/// the event, then the answer applied to the values the dialog holds.
pub(super) fn change(command: &mut dyn InteractiveCommand, def: &mut DialogDef, values: &mut HashMap<String, DialogValue>, id: &str, index: usize) -> &'static str {
    let text = super::dialog_rules::control_options(def, id).get(index).cloned().unwrap_or_default();
    let value = DialogValue::Choice { index, text };
    values.insert(id.to_string(), value.clone());
    let event = DialogEvent { control_id: id.into(), action: "change".into(), value: Some(value), current_values: values.clone() };
    match command.on_dialog_action(event) {
        DialogActionResponse::UpdateValues(set) => {
            values.extend(set);
            "values"
        }
        DialogActionResponse::ReplaceDialog(d) => {
            *values = untouched(&d);
            *def = *d;
            "dialog"
        }
        _ => "none",
    }
}

/// Run `cmd` bare on `p` and answer every page with what it shows, but for
/// `change` (one list moved before its page is answered) and `back` (the
/// page whose `back` tick is set, once).
pub(super) fn run(p: &Project, cmd: &str, change_at: Option<&Change>, back_at: Option<usize>) -> Option<Run> {
    let mut command = opened(p, cmd).into_iter().find(|c| c.modal_dialog().is_some())?;
    let mut pages = Vec::new();
    let mut answer = "none";
    let mut sent = HashMap::new();
    let mut went_back = false;
    for page in 0..10 {
        let mut def = command.modal_dialog()?;
        let mut values = untouched(&def);
        if let Some(c) = change_at.filter(|c| c.page == page) {
            answer = change(command.as_mut(), &mut def, &mut values, &c.id, c.index);
            sent = values.clone();
        }
        if back_at == Some(page) && !went_back {
            values.insert("back".into(), DialogValue::Bool(true));
            went_back = true;
        }
        pages.push(def.clone());
        let step = command.on_dialog_response(DialogResponse::Submitted(values));
        let outcome = match (step, command.modal_dialog()) {
            (CommandStep::NeedPoint, Some(again)) if ids(&again) == ids(&def) && !(went_back && back_at == Some(page)) => {
                // The same page again: a refusal, unless only its lists moved.
                if notes(&again) == notes(&def) && untouched(&again) != untouched(&def) {
                    continue;
                }
                pages.push(again.clone());
                Outcome::Refused { title: again.title.clone(), message: notes(&again) }
            }
            (CommandStep::NeedPoint, Some(_)) => continue,
            (CommandStep::NeedPoint, None) => Outcome::Pick(command.prompt()),
            (CommandStep::Done | CommandStep::Cancel, _) => Outcome::Done,
            (CommandStep::Dispatch(line), _) => {
                // (A script of several lines: each one, as the host runs it.)
                let mut host = TestHost::new();
                with_config(p, || line.lines().for_each(|l| dispatch(&mut host, l)));
                Outcome::Dispatch { line, errors: host.errors, infos: host.infos, started: host.started.len() }
            }
            (other, _) => Outcome::Other(format!("{other:?}").chars().take(60).collect()),
        };
        return Some(Run { pages, answer, sent, outcome });
    }
    Some(Run { pages, answer, sent, outcome: Outcome::Other("more than ten pages".into()) })
}

/// The lists of `def` with more than one row: `(id, label, rows, default)`.
pub(super) fn lists(def: &DialogDef) -> Vec<(String, String, Vec<String>, usize)> {
    controls(def)
        .into_iter()
        .filter_map(|c| match c {
            DialogControl::Choice { id, label, options, default_index } if options.len() > 1 => Some((id.clone(), label.clone(), options.clone(), *default_index)),
            _ => None,
        })
        .collect()
}

/// The lines that give the two-road project what the other dialogs need:
/// a storm and a water network, sample lines and their section views, a
/// profile view, a traverse, parcels, a feature line and its grading, view
/// frames and a mass haul view.
const RICH: [&str; 11] = [
    "RD_PIPENET Storm_1 ALIGN=Main_Road SURF=EG EVERY=60 OFFSET=3",
    "RD_PIPENET Water_1 KIND=WATER ALIGN=Side_Road SURF=EG EVERY=60 OFFSET=-3",
    "RD_SAMPLELINES Main Road NAME=SL INC=25 LEFT=20 RIGHT=20",
    "RD_SECTIONVIEWS Main Road GROUP=SL AT=0,-500",
    "RD_PROFILEVIEW Main Road AT=600:0",
    "RD_TRAVERSE T1 COURSES=A,0,100;B,270-00-00,100;C,270-00-00,100;D,270-00-00,100;A CONTROL=A:1000,1000 BSAZ=180",
    "RD_PARCEL ROW ALIGN=Main_Road LEFT=10 RIGHT=10 SITE=RW",
    "RD_FEATLINE NAME=Kerb ALIGN=Main_Road PROFILE=Design STEP=10",
    "RD_FEATGRADE Kerb NAME=Grading_1 SIDE=LEFT SURF=EG TARGET=SURFACE CUT=2 FILL=2 MAXDIST=100 STEP=5 INFILL=yes",
    "RD_VIEWFRAMES Main Road NAME=VF",
    "RD_MASSHAUL Main Road GROUP=SL CORRIDOR=Main_Corr AT=0,-900 NAME=MH",
];

/// The project every trial of this hunt starts from, built once and copied
/// for each trial (a dispatched line really applies). It is the two-road
/// project with ground profiles that have their points, and what [`RICH`]
/// adds; or, with `HUNT4_REAL=<projects root>/<name>`, that project (read
/// only: the copies are what the commands write to).
pub(super) struct Fixture {
    project: Project,
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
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

impl Fixture {
    pub(super) fn new(tag: &str) -> Self {
        if let Some(real) = std::env::var_os("HUNT4_REAL") {
            let real = std::path::PathBuf::from(real);
            let name = real.file_name().unwrap().to_string_lossy().into_owned();
            return Self { project: Project::open(real.parent().unwrap(), &name).unwrap() };
        }
        let p = two_road_project(tag);
        // A ground profile as Ground Profile from Surface leaves it: sampled.
        for (name, align, len) in [("EG Profile", "Main Road", 400.0), ("Side EG", "Side Road", 300.0)] {
            p.save_profile(&ProfileData { name: name.into(), alignment: align.into(), source: Source::Surface { surface: "EG".into(), offset: 0.0 }, pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(len / 2.0, 10.0), Pvi::new(len, 10.0)], ..Default::default() }).unwrap();
        }
        // A design profile with a PVI between its ends (Vertical Curve's list).
        p.save_profile(&ProfileData { name: "Side FG".into(), alignment: "Side Road".into(), source: Source::Layout, pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(150.0, 10.6), Pvi::new(300.0, 11.0)], ..Default::default() }).unwrap();
        let mut refused = Vec::new();
        for line in RICH {
            let mut host = TestHost::new();
            with_config(&p, || dispatch(&mut host, line));
            refused.extend(host.errors.iter().map(|e| format!("{line}: {e}")));
        }
        assert!(refused.is_empty(), "the fixture was not built:\n{}", refused.join("\n"));
        Self { project: p }
    }

    /// A copy of the project for one trial.
    pub(super) fn copy(&self, tag: &str) -> Project {
        let root = civil_engine::test_support::TempDir::new(&format!("ocs-hunt4-{tag}"));
        copy_dir(&self.project.dir, &root.path().join(&self.project.name));
        Project::open(root.path(), &self.project.name).unwrap()
    }
}

fn brief(o: &Outcome) -> String {
    match o {
        Outcome::Refused { message, .. } => format!("REFUSED: {}", message.replace('\n', " / ")),
        Outcome::Pick(prompt) => format!("PICK: {prompt}"),
        Outcome::Done => "DONE".into(),
        Outcome::Dispatch { line, errors, infos, started } => {
            let mut s = format!("DISPATCH `{line}`");
            if *started > 0 {
                s += &format!(" STARTED {started}");
            }
            if !errors.is_empty() {
                s += &format!(" ERRORS {errors:?}");
            } else if let Some(i) = infos.last() {
                s += &format!(" ok: {}", i.chars().take(90).collect::<String>());
            }
            s
        }
        Outcome::Other(s) => format!("OTHER {s}"),
    }
}

/// The dump this hunt was read from (run by hand): every command's dialog
/// pages, what OK does with the defaults, with each list changed and with
/// Back. `HUNT4_OUT=<file>` names the output.
#[test]
#[ignore]
fn hunt4_dump() {
    let mut out = String::new();
    let only = std::env::var("HUNT4_ONLY").ok();
    let fixture = Fixture::new("h4d");
    for (i, cmd) in registered().iter().enumerate() {
        if only.as_deref().is_some_and(|o| !cmd.contains(o)) {
            continue;
        }
        let p = fixture.copy(&format!("h4d-{i}"));
        let mut host = TestHost::new();
        with_config(&p, || dispatch(&mut host, cmd));
        if !host.started.iter().any(|c| c.modal_dialog().is_some()) {
            let prompt = host.started.first().map(|c| c.prompt());
            out += &format!("\n## {cmd}: no dialog. prompt={prompt:?} errors={:?} infos={:?}\n", host.errors, host.infos.iter().map(|s| s.chars().take(100).collect::<String>()).collect::<Vec<_>>());
            discard(&p);
            continue;
        }
        drop(host);
        let Some(base) = run(&p, cmd, None, None) else { continue };
        let again = name_fields(&p, cmd);
        discard(&p);
        out += &format!("\n## {cmd}: {}\n", base.pages.iter().map(|d| d.title.clone()).collect::<Vec<_>>().join(" > "));
        for (n, def) in base.pages.iter().enumerate() {
            out += &format!("  page {n} '{}' [{} / {}]\n", def.title, def.submit_label, def.cancel_label);
            for c in controls(def) {
                match c {
                    DialogControl::Text { id, label, default } => out += &format!("    text {id} '{label}' = '{default}'\n"),
                    DialogControl::Number { id, label, default, .. } => out += &format!("    num  {id} '{label}' = {default}\n"),
                    DialogControl::Checkbox { id, label, default } => out += &format!("    tick {id} '{label}' = {default}\n"),
                    DialogControl::Choice { id, label, options, default_index } => out += &format!("    list {id} '{label}' = {default_index} of {:?}\n", options.iter().take(8).collect::<Vec<_>>()),
                    DialogControl::InfoText { text, .. } => out += &format!("    note '{}'\n", text.replace('\n', " / ")),
                    DialogControl::Label { text, .. } => out += &format!("    label '{text}'\n"),
                    DialogControl::Button { id, label, .. } => out += &format!("    button {id} '{label}'\n"),
                    DialogControl::FilePicker { id, label, default_path, .. } => out += &format!("    file {id} '{label}' = '{default_path}'\n"),
                    DialogControl::Fields { id, title, collapsed, .. } => out += &format!("    group {id} {title:?} collapsed={collapsed}\n"),
                    DialogControl::Table { id, headers, rows, .. } => out += &format!("    table {id} {headers:?} {} rows\n", rows.len()),
                    _ => {}
                }
            }
        }
        out += &format!("  OK defaults -> {}\n", brief(&base.outcome));
        if matches!(&base.outcome, Outcome::Dispatch { errors, .. } if errors.is_empty()) || matches!(base.outcome, Outcome::Done) {
            let first: Vec<(String, String)> = base.pages.iter().flat_map(name_texts).collect();
            for (id, name) in &again {
                if first.contains(&(id.clone(), name.clone())) {
                    out += &format!("  NAME AGAIN {id} '{name}'\n");
                }
            }
        }
        for (n, def) in base.pages.iter().enumerate() {
            for (id, _, options, default) in lists(def) {
                let mut alts: Vec<usize> = (0..options.len()).filter(|k| *k != default).collect();
                if alts.len() > 4 {
                    alts = vec![alts[0], alts[1], alts[alts.len() / 2], alts[alts.len() - 1]];
                }
                for index in alts {
                    let p = fixture.copy(&format!("h4d-{i}-c"));
                    let c = Change { page: n, id: id.clone(), index };
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&p, cmd, Some(&c), None)));
                    match r {
                        Ok(Some(r)) => {
                            let moved: Vec<String> = match r.pages.get(n) {
                                Some(shown) => {
                                    let before = untouched(def);
                                    let mut m: Vec<String> = r.sent.iter().filter(|(k, v)| *k != &id && before.get(*k) != Some(*v)).map(|(k, v)| format!("{k}={}", show(v))).collect();
                                    let lists_now = lists(shown);
                                    for (lid, _, opts, _) in lists(def) {
                                        if let Some((_, _, now, _)) = lists_now.iter().find(|l| l.0 == lid) {
                                            if *now != opts {
                                                m.push(format!("{lid} rows {:?}", now.iter().take(5).collect::<Vec<_>>()));
                                            }
                                        }
                                    }
                                    m.sort();
                                    m
                                }
                                None => vec![],
                            };
                            out += &format!("  p{n} {id} -> {index} '{}' [{}] {moved:?} -> {}\n", options[index], r.answer, brief(&r.outcome));
                        }
                        Ok(None) => out += &format!("  p{n} {id} -> {index}: no dialog\n"),
                        Err(_) => out += &format!("  p{n} {id} -> {index} '{}': PANIC\n", options[index]),
                    }
                    discard(&p);
                }
            }
            if controls(def).iter().any(|c| c.id() == Some("back")) {
                let p = fixture.copy(&format!("h4d-{i}-b"));
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&p, cmd, None, Some(n)))) {
                    Ok(Some(r)) => out += &format!("  p{n} BACK -> pages {:?} -> {}\n", r.pages.iter().map(|d| ids(d).len()).collect::<Vec<_>>(), brief(&r.outcome)),
                    Ok(None) => out += &format!("  p{n} BACK: no dialog\n"),
                    Err(_) => out += &format!("  p{n} BACK: PANIC\n"),
                }
                discard(&p);
            }
        }
    }
    std::fs::write(std::env::var("HUNT4_OUT").expect("HUNT4_OUT=<file>"), out).unwrap();
}

fn show(v: &DialogValue) -> String {
    match v {
        DialogValue::Text(t) => format!("'{t}'"),
        DialogValue::Number(x) => x.to_string(),
        DialogValue::Bool(b) => b.to_string(),
        DialogValue::Choice { index, text } => format!("{index}:{text}"),
        other => format!("{other:?}").chars().take(40).collect(),
    }
}

/// The text fields of `def` that name something: `(id, default)`.
pub(super) fn name_texts(def: &DialogDef) -> Vec<(String, String)> {
    controls(def)
        .into_iter()
        .filter_map(|c| match c {
            DialogControl::Text { id, label, default } if label.to_lowercase().contains("name") => Some((id.clone(), default.clone())),
            _ => None,
        })
        .collect()
}

/// The name fields of every page `cmd` shows on `p` when answered with
/// what it shows (nothing is dispatched).
pub(super) fn name_fields(p: &Project, cmd: &str) -> Vec<(String, String)> {
    let Some(mut command) = opened(p, cmd).into_iter().find(|c| c.modal_dialog().is_some()) else { return vec![] };
    let mut out = Vec::new();
    for _ in 0..10 {
        let Some(def) = command.modal_dialog() else { break };
        out.extend(name_texts(&def));
        let step = command.on_dialog_response(DialogResponse::Submitted(untouched(&def)));
        match (step, command.modal_dialog()) {
            (CommandStep::NeedPoint, Some(again)) if ids(&again) != ids(&def) => continue,
            _ => break,
        }
    }
    out
}

// --- The sweep ---

/// A dispatched line the command refuses on the fixture, each with why it
/// is not the dialog's doing: `(command, part of the message)`.
const KNOWN_REFUSALS: &[(&str, &str)] = &[
    // The test host has no control API, system variables, xrecords or layouts.
    ("RD_ALIGNWINDOW", "query_entities is not supported"),
    ("RD_PROFWINDOW", "query_entities is not supported"),
    ("RD_GRIPSTYLE", "OCS refused SETVAR"),
    ("RD_PROJECT", "XRecord creation is not supported"),
    ("RD_SHEETS", "table operations are not supported"),
    // The fixture's data: three scattered points are no line to fit, its
    // surfaces are flat, its pad has nothing to balance.
    ("RD_ALIGNBESTFIT", "can't be fitted"),
    ("RD_SURFFLAT", "flat triangles"),
    ("RD_PADBALANCE", "no balance within"),
    // Typed only: the PVI table dialog dispatches it with the file it wrote.
    ("RD_PROFAPPLY", "Cannot read"),
];

/// Dialogs whose help line, list row or tick names a command on purpose:
/// the typed form of something the dialog does not offer. None since the
/// user's answer C (2026-12-02): each of the ten that did has a list row,
/// a field, a table column or a pick for it
/// ([`what_was_typed_only_has_a_control`]).
const TYPED_HINTS: &[&str] = &[];

/// Dialogs whose refusals still name a typed key (`DROP=:`), as the
/// labels of `dialogs_hunt::STILL_KEYWORDS` do: found by this sweep, left
/// for the labels pass that gives each dialog its words.
const STILL_KEYED: &[&str] = &[];

/// A name field that opens on the name of what the dialog makes again:
/// running it twice rebuilds the same object, by design.
const REBUILDS: &[(&str, &str)] = &[
    // `<corridor> Top`: the corridor's surface, rebuilt in place.
    ("RD_CORRIDORSURF", "name"),
    // `<alignment> - <surface>`: the same sample again, `updated`.
    ("RD_PROFILESURF", "name"),
    // `<profile> (<alignment>)`: "running it again with the same name rebuilds it".
    ("RD_PROFSUPERIMPOSE", "name"),
    // The group being edited.
    ("RD_POINTGROUP", "name"),
];

/// Every string a dialog shows.
fn shown(def: &DialogDef) -> Vec<String> {
    let mut out = vec![def.title.clone(), def.submit_label.clone(), def.cancel_label.clone()];
    for c in controls(def) {
        match c {
            DialogControl::InfoText { text, .. } | DialogControl::Label { text, .. } => out.push(text.clone()),
            DialogControl::Text { label, .. } | DialogControl::Number { label, .. } | DialogControl::Checkbox { label, .. } | DialogControl::Button { label, .. } | DialogControl::FilePicker { label, .. } => out.push(label.clone()),
            DialogControl::Choice { label, options, .. } => {
                out.push(label.clone());
                out.extend(options.iter().cloned());
            }
            DialogControl::Fields { title: Some(t), .. } => out.push(t.clone()),
            _ => {}
        }
    }
    out
}

/// Whether `text` holds a typed key: a word of two or more capitals and `=`.
fn keyed(text: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '=')).any(|w| w.split_once('=').is_some_and(|(k, _)| k.len() >= 2 && k.chars().all(|c| c.is_ascii_uppercase())))
}

/// What a refusal may write in capitals: abbreviations of the trade and
/// of file kinds, which are no key of a typed line.
const ABBREVIATIONS: &[&str] = &["BOW", "BVC", "CB", "COG", "COGO", "CSV", "DEM", "DTM", "EG", "EPSG", "EVC", "FG", "HGL", "HTML", "IDF", "JPEG", "LAS", "LAZ", "MAX", "OCS", "OK", "PI", "PNG", "PVI", "TIN", "URL", "XML"];

/// The first word of `text` that is a typed line's key named alone (G:
/// `Give DZ`, `LINECOLOR: type the colour number`): two or more capitals
/// and nothing else, outside a quoted name, and no abbreviation.
fn bare_key(text: &str) -> Option<String> {
    let chars: Vec<char> = text.lines().next().unwrap_or_default().chars().collect();
    let (mut quoted, mut plain) = (false, String::new());
    for (i, c) in chars.iter().enumerate() {
        let (before, after) = (i.checked_sub(1).map(|k| chars[k]), chars.get(i + 1).copied());
        if *c == '\'' && !quoted && before.is_none_or(|b| !b.is_alphanumeric()) {
            quoted = true;
        } else if *c == '\'' && quoted && after.is_none_or(|a| !a.is_alphanumeric()) {
            quoted = false;
        }
        plain.push(if quoted { ' ' } else { *c });
    }
    plain.split(|c: char| !(c.is_alphanumeric() || c == '_')).find(|w| w.len() >= 2 && w.chars().all(|c| c.is_ascii_uppercase()) && !ABBREVIATIONS.contains(w)).map(str::to_owned)
}

/// [`run`], with a panic caught and reported as text.
fn attempt(p: &Project, cmd: &str, change_at: Option<&Change>, back_at: Option<usize>) -> Result<Option<Run>, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(p, cmd, change_at, back_at))).map_err(|e| {
        e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_else(|| "a panic".into())
    })
}

/// What is wrong with one run, if anything: `what` says how it was answered.
fn judge(cmd: &str, what: &str, r: &Run, bad: &mut BTreeSet<String>, excused: &mut BTreeSet<String>) {
    match &r.outcome {
        Outcome::Dispatch { line, errors, started, .. } => {
            if *started > 0 && !NEEDS_BUTTON.contains(&line.as_str()) {
                bad.insert(format!("{cmd} ({what}): OK dispatched into a pick or a dialog: {line}"));
            }
            for e in errors {
                match KNOWN_REFUSALS.iter().find(|(c, part)| *c == cmd && e.contains(part)) {
                    Some((c, part)) => excused.insert(format!("{c}: {part}")),
                    None => bad.insert(format!("{cmd} ({what}): `{line}` was refused: {e}")),
                };
            }
            // No required name goes out blank.
            if line.split_whitespace().any(|w| w == "NAME=" || w == "NAME=_") {
                bad.insert(format!("{cmd} ({what}): a blank name was dispatched: {line}"));
            }
        }
        Outcome::Refused { title, message } => {
            if message.trim().is_empty() {
                bad.insert(format!("{cmd} ({what}): '{title}' came back with no message"));
            }
        }
        Outcome::Other(step) => {
            bad.insert(format!("{cmd} ({what}): {step}"));
        }
        Outcome::Pick(_) | Outcome::Done => {}
    }
    for def in &r.pages {
        for text in shown(def) {
            if text.contains("RD_") {
                match TYPED_HINTS.contains(&cmd) {
                    true => excused.insert(cmd.to_owned()),
                    false => bad.insert(format!("{cmd}: '{}' names a command: {text}", def.title)),
                };
            }
            if text.starts_with("Not ") && keyed(&text) && !STILL_KEYED.contains(&cmd) {
                bad.insert(format!("{cmd}: '{}' refuses in the typed line's keys: {text}", def.title));
            }
            // (A word the dialog's own labels use is the field's name there:
            // Vertical Curve's `LIN (m)`.)
            if let Some(key) = bare_key(&text).filter(|_| text.starts_with("Not ")) {
                let labelled = shown(def).iter().any(|t| !t.starts_with("Not ") && t.split(|c: char| !c.is_alphanumeric()).any(|w| w == key));
                if !labelled {
                    bad.insert(format!("{cmd}: '{}' refuses with the key {key}: {text}", def.title));
                }
            }
        }
    }
}

/// The rows a list is changed to: every other one, or four of a long list.
fn other_rows(rows: usize, default: usize) -> Vec<usize> {
    let alts: Vec<usize> = (0..rows).filter(|k| *k != default).collect();
    if alts.len() > 4 {
        vec![alts[0], alts[1], alts[alts.len() / 2], alts[alts.len() - 1]]
    } else {
        alts
    }
}

/// Hunt 4, the whole pass: every registered command that opens a dialog on
/// the fixture, answered as its first user will.
///
/// - **OK with what it shows**, every page: no panic; a line it dispatches
///   starts no pick and no other dialog (the host opens none after one)
///   and the command accepts it; a refusal says why.
/// - **Each list changed to its other rows** through `on_dialog_action`,
///   then OK with what the dialog holds after the answer: the same. A list
///   that depends on the changed one is so never sent stale.
/// - **Back** (`Back to the page before instead`): another page is shown,
///   and from the second page on it is the page before.
/// - **Names**: after an OK that made something, the dialog opened again
///   does not suggest the name just used.
/// - **Plain words**: nothing shown names an `RD_` command, and no refusal
///   speaks in the typed line's `KEY=`, or names a key alone (`Give DZ`).
///
/// The allow lists above are the exceptions, each with its reason; one
/// that no longer applies fails the test too.
#[test]
fn every_dialog_is_driven_to_its_end() {
    let fixture = Fixture::new("h4");
    let (mut bad, mut excused) = (BTreeSet::new(), BTreeSet::new());
    let (mut dialogs, mut trials) = (0, 0);
    let mut used: BTreeSet<&str> = BTreeSet::new();
    let commands = registered();
    for (i, cmd) in commands.iter().enumerate() {
        let p = fixture.copy(&format!("h4-{i}"));
        let base = match attempt(&p, cmd, None, None) {
            Ok(Some(base)) => base,
            Ok(None) => {
                discard(&p);
                continue;
            }
            Err(panic) => {
                bad.insert(format!("{cmd} (OK): panicked: {panic}"));
                discard(&p);
                continue;
            }
        };
        dialogs += 1;
        trials += 1;
        judge(cmd, "OK", &base, &mut bad, &mut excused);
        // --- The name just used is not suggested again ---
        if matches!(&base.outcome, Outcome::Dispatch { errors, .. } if errors.is_empty()) || matches!(base.outcome, Outcome::Done) {
            let first: Vec<(String, String)> = base.pages.iter().flat_map(name_texts).collect();
            for (id, name) in name_fields(&p, cmd) {
                if name.trim().is_empty() || !first.contains(&(id.clone(), name.clone())) {
                    continue;
                }
                if REBUILDS.contains(&(cmd.as_str(), id.as_str())) {
                    used.insert(cmd.as_str());
                } else {
                    bad.insert(format!("{cmd}: '{id}' suggests '{name}' again after it was used"));
                }
            }
        }
        discard(&p);
        // A refusal's last page is the first again, with its message.
        let pages = if matches!(base.outcome, Outcome::Refused { .. }) { &base.pages[..base.pages.len() - 1] } else { &base.pages[..] };
        for (n, def) in pages.iter().enumerate() {
            // --- Each list, each other row ---
            for (id, _, rows, default) in lists(def) {
                for index in other_rows(rows.len(), default) {
                    let p = fixture.copy(&format!("h4-{i}-c"));
                    let what = format!("{id} = {}", rows[index]);
                    trials += 1;
                    match attempt(&p, cmd, Some(&Change { page: n, id: id.clone(), index }), None) {
                        Ok(Some(r)) => {
                            // The answer leaves the list where the user put it.
                            match r.sent.get(&id) {
                                Some(DialogValue::Choice { index: now, .. }) if *now == index || r.answer != "none" => {}
                                other => {
                                    bad.insert(format!("{cmd} ({what}): the list went to {other:?}"));
                                }
                            }
                            judge(cmd, &what, &r, &mut bad, &mut excused);
                        }
                        Ok(None) => {
                            bad.insert(format!("{cmd} ({what}): no dialog the second time"));
                        }
                        Err(panic) => {
                            bad.insert(format!("{cmd} ({what}): panicked: {panic}"));
                        }
                    }
                    discard(&p);
                }
            }
            // --- Back ---
            if controls(def).iter().any(|c| c.id() == Some("back")) {
                let p = fixture.copy(&format!("h4-{i}-b"));
                trials += 1;
                match attempt(&p, cmd, None, Some(n)) {
                    Ok(Some(r)) => {
                        let after = r.pages.get(n + 1).map(ids);
                        if after.is_none() || after == Some(ids(def)) {
                            bad.insert(format!("{cmd}: Back on page {} of '{}' shows no other page", n + 1, def.title));
                        } else if n > 0 && after != Some(ids(&pages[n - 1])) {
                            bad.insert(format!("{cmd}: Back on page {} of '{}' is not the page before", n + 1, def.title));
                        }
                        judge(cmd, "Back", &r, &mut bad, &mut excused);
                    }
                    Ok(None) => {}
                    Err(panic) => {
                        bad.insert(format!("{cmd} (Back on page {}): panicked: {panic}", n + 1));
                    }
                }
                discard(&p);
            }
        }
    }
    assert!(bad.is_empty(), "{} findings over {dialogs} dialogs, {trials} runs:\n{}", bad.len(), bad.into_iter().collect::<Vec<_>>().join("\n"));
    // The fixture must keep opening what the hunt covered.
    assert!(dialogs >= 210, "only {dialogs} commands opened a dialog on the fixture");
    assert!(trials >= 850, "only {trials} runs");
    let unused: Vec<String> = KNOWN_REFUSALS.iter().map(|(c, part)| format!("{c}: {part}")).chain(TYPED_HINTS.iter().map(|c| c.to_string())).filter(|k| !excused.contains(k)).collect();
    assert!(unused.is_empty(), "these exceptions excused nothing, take them off their list: {unused:?}");
    let stale: Vec<&&str> = REBUILDS.iter().map(|(c, _)| c).filter(|c| **c != "RD_POINTGROUP" && !used.contains(**c)).collect();
    assert!(stale.is_empty(), "these suggest a free name now, take them off REBUILDS: {stale:?}");
}

// --- One test per fix ---

/// The first dialog of `cmd` on a copy of the fixture.
fn first(p: &Project, cmd: &str) -> Box<dyn InteractiveCommand> {
    opened(p, cmd).into_iter().find(|c| c.modal_dialog().is_some()).unwrap_or_else(|| panic!("{cmd} opens a dialog"))
}

/// New Points: Along Alignment offered `Profile: EG Profile` and refused it
/// (`'Main Road' has no profile 'EG_Profile'`): the line carries a name's
/// spaces as `_`, and the profile was looked up without reading them back.
#[test]
fn points_along_an_alignment_take_a_profile_named_in_two_words() {
    let fixture = Fixture::new("h4-ptalign");
    let p = fixture.copy("h4-ptalign-1");
    let def = first(&p, "RD_POINTALIGN").modal_dialog().unwrap();
    let rows = super::dialog_rules::control_options(&def, "elev");
    let index = rows.iter().position(|r| r.starts_with("Profile: EG Profile")).unwrap_or_else(|| panic!("{rows:?}"));
    let r = run(&p, "RD_POINTALIGN", Some(&Change { page: 0, id: "elev".into(), index }), None).unwrap();
    let Outcome::Dispatch { line, errors, .. } = &r.outcome else { panic!("{:?}", r.outcome) };
    assert!(line.contains("PROFILE=EG_Profile") && errors.is_empty(), "{line}: {errors:?}");
    // A name that is not there is said as the user reads it.
    let mut host = TestHost::new();
    with_config(&p, || dispatch(&mut host, "RD_POINTALIGN Main Road GEOM PROFILE=No_Such"));
    assert!(host.errors.iter().any(|e| e.contains("has no profile 'No Such'")), "{:?}", host.errors);
}

/// Add Region and Split Region suggest stations for the corridor they open
/// on. Another corridor chosen brings its own, unless a station was typed.
#[test]
fn region_stations_follow_the_corridor_chosen() {
    use super::dialog_rules::{change_list, sets};
    let fixture = Fixture::new("h4-region");
    let p = fixture.copy("h4-region-1");
    // Main Corr is 400 m long, Side Corr 300 m.
    let mut add = first(&p, "RD_CORRADDREGION");
    let def = add.modal_dialog().unwrap();
    let before = untouched(&def);
    assert_eq!((before.get("from"), before.get("to")), (Some(&DialogValue::Text("0+200.00".into())), Some(&DialogValue::Text("0+300.00".into()))));
    let set = sets(change_list(add.as_mut(), "corridor", 1, &[]));
    assert_eq!((set.get("from"), set.get("to")), (Some(&DialogValue::Text("0+150.00".into())), Some(&DialogValue::Text("0+250.00".into()))), "{set:?}");
    // Back to Main Corr with From typed over: To follows, From stays.
    let set = sets(change_list(add.as_mut(), "corridor", 0, &[("from", DialogValue::Text("0+010".into())), ("to", DialogValue::Text("0+250.00".into()))]));
    assert_eq!(set, HashMap::from([("to".to_string(), DialogValue::Text("0+300.00".into()))]));
    // OK sends what the dialog shows for the corridor chosen.
    let r = run(&p, "RD_CORRADDREGION", Some(&Change { page: 0, id: "corridor".into(), index: 1 }), None).unwrap();
    assert!(matches!(&r.outcome, Outcome::Dispatch { line, errors, .. } if line.starts_with("RD_CORRREGION Side Corr ADD FROM=0+150.00 TO=0+250.00") && errors.is_empty()), "{:?}", r.outcome);
    // Split Region, on a project the Add above has not changed.
    let p = fixture.copy("h4-region-2");
    let mut split = first(&p, "RD_CORRSPLIT");
    let at = untouched(&split.modal_dialog().unwrap()).get("at").cloned();
    assert_eq!(at, Some(DialogValue::Text("0+200.00".into())));
    assert_eq!(sets(change_list(split.as_mut(), "corridor", 1, &[])), HashMap::from([("at".to_string(), DialogValue::Text("0+150.00".into()))]));
}

/// The built-in All Points group is not a row beside the list's own `All
/// points`, nor a tick under `none ticked: all points`.
#[test]
fn the_built_in_group_is_not_listed_beside_all_points() {
    let fixture = Fixture::new("h4-allpoints");
    let p = fixture.copy("h4-allpoints-1");
    let mut store = p.points().unwrap();
    assert!(store.groups.iter().any(|g| g.is_all_points()), "the fixture has the built-in group");
    let mut ep = store.groups[0].clone();
    ep.name = "Edges".into();
    store.groups.push(ep);
    p.save_points(&store).unwrap();
    for (cmd, id) in [("RD_RPTPOINTLIST", "object"), ("RD_RPTDESCKEYS", "object"), ("RD_RPTPOINTINVERSE", "object"), ("RD_RPTPOINTSTAOFF", "with")] {
        let rows = super::dialog_rules::control_options(&first(&p, cmd).modal_dialog().unwrap(), id);
        assert!(rows.iter().any(|r| r == "Edges") && !rows.iter().any(|r| r == "All Points"), "{cmd}: {rows:?}");
    }
    let def = first(&p, "RD_SURFCREATE").modal_dialog().unwrap();
    let ticks: Vec<&str> = controls(&def).into_iter().filter_map(|c| match c { DialogControl::Checkbox { label, .. } => Some(label.as_str()), _ => None }).collect();
    assert_eq!(ticks, ["Edges"]);
}

/// Connected Alignment suggests the name a blank one gets, which its help
/// line gives (`Connected N`), not another (`Connector 1`).
#[test]
fn a_connected_alignment_is_suggested_the_name_its_help_gives() {
    let fixture = Fixture::new("h4-connect");
    let p = fixture.copy("h4-connect-1");
    let def = first(&p, "RD_ALIGNCONNECT").modal_dialog().unwrap();
    assert_eq!(untouched(&def).get("name"), Some(&DialogValue::Text("Connected 1".into())));
    assert!(notes(&def).contains("Blank name: \"Connected N\""), "{}", notes(&def));
}

/// Compute Pipe Network lists the networks it computes: with a storm and a
/// water network it runs the storm one, and never offers the water one.
#[test]
fn compute_pipe_network_does_not_offer_a_water_network() {
    let fixture = Fixture::new("h4-piperun");
    let p = fixture.copy("h4-piperun-1");
    let mut host = TestHost::new();
    with_config(&p, || dispatch(&mut host, "RD_PIPERUN"));
    assert!(host.started.is_empty() && host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|l| l.contains("pipe network 'Storm 1' analysed")), "{:?}", host.infos);
    // Two storm networks and the water one: the list has the two.
    with_config(&p, || dispatch(&mut host, "RD_PIPENET Storm_2 ALIGN=Side_Road SURF=EG EVERY=60 OFFSET=3"));
    let rows = super::dialog_rules::control_options(&first(&p, "RD_PIPERUN").modal_dialog().unwrap(), "net");
    assert_eq!(rows.iter().filter(|r| r.contains("Storm")).count(), 2, "{rows:?}");
    assert!(!rows.iter().any(|r| r.contains("Water 1")), "{rows:?}");
}

/// Pipe Network refuses, in the dialog, a parts list copied from a network
/// of another kind: its line carried a material the new network has not.
#[test]
fn pipe_network_parts_are_copied_from_the_same_kind() {
    let fixture = Fixture::new("h4-parts");
    let p = fixture.copy("h4-parts-1");
    let def = first(&p, "RD_PIPENET").modal_dialog().unwrap();
    let rows = super::dialog_rules::control_options(&def, "parts");
    let water = rows.iter().position(|r| r == "Copy from 'Water 1'").unwrap_or_else(|| panic!("{rows:?}"));
    let r = run(&p, "RD_PIPENET", Some(&Change { page: 0, id: "parts".into(), index: water }), None).unwrap();
    assert!(matches!(&r.outcome, Outcome::Refused { message, .. } if message.contains("Not applied: 'Water 1' is a water (pressure) network: its parts list has a material a storm network does not (")), "{:?}", r.outcome);
    let storm = rows.iter().position(|r| r == "Copy from 'Storm 1'").unwrap();
    let r = run(&p, "RD_PIPENET", Some(&Change { page: 0, id: "parts".into(), index: storm }), None).unwrap();
    assert!(matches!(&r.outcome, Outcome::Dispatch { errors, .. } if errors.is_empty()), "{:?}", r.outcome);
}

/// The first page of Pipe Network has no page before it and offers no
/// Back; the later pages do.
#[test]
fn the_first_page_of_pipe_network_offers_no_back() {
    let fixture = Fixture::new("h4-pipenet");
    let p = fixture.copy("h4-pipenet-1");
    let r = run(&p, "RD_PIPENET", None, None).unwrap();
    let back: Vec<bool> = r.pages.iter().map(|d| controls(d).iter().any(|c| c.id() == Some("back"))).collect();
    assert_eq!(back, [false, true, true]);
}

/// A refusal speaks in the dialog's labels: `Raise by`, not `DZ=<m>`; the
/// join's name, not `JOIN=CURVE`; the style's rows, not `ANALYSIS=cutfill`
/// and the two commands in brackets after it.
#[test]
fn three_refusals_speak_in_their_dialog_s_words() {
    let fixture = Fixture::new("h4-words");
    let p = fixture.copy("h4-words-1");
    let r = run(&p, "RD_PROFRAISE", None, None).unwrap();
    assert!(matches!(&r.outcome, Outcome::Refused { message, .. } if message.starts_with("Not run: Give Raise by (negative lowers)")), "{:?}", r.outcome);
    let r = run(&p, "RD_LAYOUTALIGN", Some(&Change { page: 0, id: "kind".into(), index: 1 }), None).unwrap();
    assert!(matches!(&r.outcome, Outcome::Refused { message, .. } if message.starts_with("Not created: Free curve radius: '' needs a number above 0")), "{:?}", r.outcome);
    let def = run(&p, "RD_SURFSTYLE", None, None).unwrap().pages.pop().unwrap();
    let cutfill = super::dialog_rules::control_options(&def, "analysis").iter().position(|r| r == "cutfill").unwrap();
    let r = run(&p, "RD_SURFSTYLE", Some(&Change { page: 1, id: "analysis".into(), index: cutfill }), None).unwrap();
    let Outcome::Refused { message, .. } = &r.outcome else { panic!("{:?}", r.outcome) };
    assert!(message.starts_with("Not set: The cutfill analysis needs a volume surface (") && !message.contains("RD_") && !keyed(message.lines().next().unwrap()), "{message}");
    // Superimpose Profile's field is a name, not the key NAME.
    let def = first(&p, "RD_PROFSUPERIMPOSE").modal_dialog().unwrap();
    assert!(shown(&def).iter().any(|t| t == "Name on that alignment") && !shown(&def).iter().any(|t| t.contains("NAME")), "{:?}", shown(&def));
}

/// A long list is one name per line on one page, with Tick All, Untick All
/// and the filter: no dialog shows twelve or more ticks without them.
#[test]
fn a_long_list_is_ticks_with_tick_all_and_a_filter() {
    use super::ticklist::{FILTER, FILTER_FROM, TICK_ALL, UNTICK_ALL};
    let p = two_road_project("h4-long");
    let main = p.alignments().into_iter().find(|a| a.name.as_deref() == Some("Main Road")).unwrap();
    for i in 1..=14 {
        let name = format!("Road {i:02}");
        p.save_alignment(&AlignmentData { name: Some(name.clone()), ..main.clone() }).unwrap();
        p.save_profile(&ProfileData { name: format!("FG {i:02}"), alignment: name.clone(), source: Source::Layout, pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(400.0, 12.0)], ..Default::default() }).unwrap();
        p.save_surface(&super::profiles_hunt::flat_surface(&format!("Ground {i:02}"), 10.0)).unwrap();
        let mut c = p.corridors().remove(0);
        c.name = format!("Corridor {i:02}");
        p.save_corridor(&c).unwrap();
    }
    let mut long = Vec::new();
    for cmd in registered() {
        for command in opened(&p, &cmd) {
            let Some(def) = command.modal_dialog() else { continue };
            let all = controls(&def);
            let ticks = all.iter().filter(|c| matches!(c, DialogControl::Checkbox { .. })).count();
            if ticks < FILTER_FROM {
                continue;
            }
            long.push(cmd.clone());
            // (A list in a group box has its own: the ids end so.)
            for id in [TICK_ALL, UNTICK_ALL, FILTER] {
                assert!(all.iter().any(|c| c.id().is_some_and(|i| i.ends_with(id))), "{cmd} '{}': {ticks} ticks and no {id}", def.title);
            }
            // Every object on the one page: nothing is behind a "next".
            assert!(ticks >= 14, "{cmd}: {ticks} ticks for 14 objects");
            assert!(!shown(&def).iter().any(|t| t.to_lowercase().contains("next page") || t.to_lowercase().contains("more…")), "{cmd}: {:?}", shown(&def));
        }
    }
    for want in ["RD_ALIGNDELETE", "RD_ALIGNDRAW", "RD_CORRDELETE", "RD_PROFILEDELETE", "RD_PROFVIEWBATCH", "RD_QUICKPROFILE", "RD_SURFDELETE"] {
        assert!(long.iter().any(|c| c == want), "{want} showed no long list: {long:?}");
    }
    discard(&p);
}

// --- Hunt 4, the user's answers (2026-12-02) ---

/// The Label `id` of `def`.
fn label(def: &DialogDef, id: &str) -> String {
    controls(def).into_iter().find_map(|c| match c { DialogControl::Label { id: i, text, .. } if i == id => Some(text.clone()), _ => None }).unwrap_or_default()
}

/// The event of `text` typed in the field `id`.
fn typed(id: &str, text: &str, values: &HashMap<String, DialogValue>) -> DialogEvent {
    DialogEvent { control_id: id.into(), action: "change".into(), value: Some(DialogValue::Text(text.into())), current_values: values.clone() }
}

/// A (user): the names that open on what the dialog made last stay, and
/// the dialog says what OK does with one: it rebuilds a name that is
/// there, and a new name makes another. The line follows the typing.
#[test]
fn a_rebuild_by_default_name_says_what_ok_does_with_it() {
    use super::dialog_rules::{sets, REBUILDS};
    let fixture = Fixture::new("h4-rebuilds");
    for (cmd, submit, name) in [("RD_CORRIDORSURF", "Create", "Main Corr Top"), ("RD_PROFILESURF", "Create", "Main Road - EG"), ("RD_PROFSUPERIMPOSE", "Superimpose", "Design (Main Road)")] {
        let p = fixture.copy("h4-rebuilds-1");
        // Nothing of that name yet: OK makes it.
        let def = first(&p, cmd).modal_dialog().unwrap();
        assert_eq!(label(&def, REBUILDS), format!("{submit} makes '{name}'. The same name again rebuilds it."), "{cmd}");
        let r = run(&p, cmd, None, None).unwrap();
        assert!(matches!(&r.outcome, Outcome::Dispatch { errors, .. } if errors.is_empty()), "{cmd}: {:?}", r.outcome);
        // Made: the dialog opens on it again, and says OK rebuilds it.
        let mut again = first(&p, cmd);
        let def = again.modal_dialog().unwrap();
        assert_eq!(untouched(&def).get("name"), Some(&DialogValue::Text(name.into())), "{cmd}");
        assert_eq!(label(&def, REBUILDS), format!("{submit} rebuilds '{name}'. A new name makes another."), "{cmd}");
        // Another name typed: the line follows, and back.
        let set = sets(again.on_dialog_action(typed("name", "Another", &untouched(&def))));
        assert_eq!(set.get(REBUILDS), Some(&DialogValue::Text(format!("{submit} makes 'Another'. The same name again rebuilds it."))), "{cmd}");
        let set = sets(again.on_dialog_action(typed("name", name, &untouched(&def))));
        assert_eq!(set.get(REBUILDS), Some(&DialogValue::Text(format!("{submit} rebuilds '{name}'. A new name makes another."))), "{cmd}");
        discard(&p);
    }
}

/// D (user): a `none ticked: all` list has Tick All, Untick All and, when
/// long, the filter and the count, like every other tick list. A dialog
/// with two such lists (a point group's rule and its exclusion) has a set
/// for each, and a button of one leaves the other's ticks alone.
#[test]
fn a_none_ticked_is_all_list_has_tick_all_and_the_filter() {
    use super::dialog_rules::sets;
    use super::ticklist::{event, FILTER, STATUS, TICK_ALL, UNTICK_ALL};
    let p = two_road_project("h4-noneall");
    for i in 1..=12 {
        p.save_surface(&super::profiles_hunt::flat_surface(&format!("Ground {i:02}"), 10.0)).unwrap();
    }
    let mut store = p.points().unwrap();
    let all = store.groups.iter().find(|g| g.is_all_points()).cloned().expect("the built-in group");
    for name in ["Edges", "Kerbs", "Trees"] {
        store.groups.push(civil_engine::points::PointGroup { name: name.into(), ..all.clone() });
    }
    p.save_points(&store).unwrap();
    let ticked = |set: &HashMap<String, DialogValue>, prefix: &str| set.iter().filter(|(k, v)| k.starts_with(prefix) && k[prefix.len()..].parse::<usize>().is_ok() && **v == DialogValue::Bool(true)).count();
    // Quick Profile: every surface, the long list's filter and count.
    let mut quick = first(&p, "RD_QUICKPROFILE");
    let def = quick.modal_dialog().unwrap();
    let surfaces = p.surfaces().len();
    assert!(surfaces >= 12 && label(&def, &format!("surf{STATUS}")) == format!("0 of {surfaces} ticked."), "{}", label(&def, &format!("surf{STATUS}")));
    let set = sets(quick.on_dialog_action(event(&format!("surf{TICK_ALL}"), None, untouched(&def))));
    assert_eq!(ticked(&set, "surf"), surfaces);
    assert_eq!(set.get(&format!("surf{STATUS}")), Some(&DialogValue::Text(format!("{surfaces} of {surfaces} ticked."))));
    // The filter hides rows; Untick All then acts on the rows shown.
    let set = sets(quick.on_dialog_action(event(&format!("surf{FILTER}"), Some("ground 0"), untouched(&quick.modal_dialog().unwrap()))));
    assert_eq!(set.values().filter(|v| **v == DialogValue::Visible(true)).count(), 9, "{set:?}");
    let mut values = untouched(&quick.modal_dialog().unwrap());
    values.insert(format!("surf{FILTER}"), DialogValue::Text("ground 0".into()));
    let set = sets(quick.on_dialog_action(event(&format!("surf{UNTICK_ALL}"), None, values)));
    assert_eq!(set.values().filter(|v| **v == DialogValue::Bool(false)).count(), 9, "{set:?}");
    // The dialog asked for again holds the ticks as left.
    let again = untouched(&quick.modal_dialog().unwrap());
    assert_eq!(ticked(&again, "surf"), surfaces - 9);
    // Create Surface: three groups, the buttons and no filter.
    let mut create = first(&p, "RD_SURFCREATE");
    let def = create.modal_dialog().unwrap();
    let ids: Vec<&str> = controls(&def).into_iter().filter_map(|c| c.id()).collect();
    assert!(ids.contains(&TICK_ALL) && ids.contains(&UNTICK_ALL) && !ids.contains(&FILTER), "{ids:?}");
    let set = sets(create.on_dialog_action(event(TICK_ALL, None, untouched(&def))));
    assert_eq!(ticked(&set, "group"), 3);
    let r = create.on_dialog_response(DialogResponse::Submitted(untouched(&create.modal_dialog().unwrap())));
    assert!(matches!(&r, CommandStep::Dispatch(line) if line.contains("GROUP=Edges,Kerbs,Trees")), "{r:?}");
    // A point group's rule: two lists, a set of buttons each.
    let mut group = first(&p, "RD_POINTGROUP");
    let pick = group.modal_dialog().unwrap();
    let rows = super::dialog_rules::control_options(&pick, "group");
    let mut values = untouched(&pick);
    values.insert("group".into(), DialogValue::Choice { index: rows.len() - 1, text: rows[rows.len() - 1].clone() });
    group.on_dialog_response(DialogResponse::Submitted(values));
    let def = group.modal_dialog().unwrap();
    let ids: Vec<&str> = controls(&def).into_iter().filter_map(|c| c.id()).collect();
    for id in ["GTICK_ALL", "GUNTICK_ALL", "XGTICK_ALL", "XGUNTICK_ALL"] {
        assert!(ids.contains(&id), "{id}: {ids:?}");
    }
    let set = sets(group.on_dialog_action(event("XGTICK_ALL", None, untouched(&def))));
    assert!(ticked(&set, "XG") == 3 && set.keys().all(|k| k.starts_with("XG")), "{set:?}");
    let again = untouched(&group.modal_dialog().unwrap());
    assert!(ticked(&again, "XG") == 3 && again.iter().all(|(k, v)| !(k.starts_with('G') && *v == DialogValue::Bool(true))), "{again:?}");
    discard(&p);
}

/// E: what the data refuses is said in the dialog, which stays open with
/// the values. Each of these sent a line that was refused on the command
/// line, after the dialog had closed.
#[test]
fn what_the_data_refuses_is_said_in_the_dialog() {
    let fixture = Fixture::new("h4-refusals");
    let refused = |p: &Project, cmd: &str, change: Option<Change>| match run(p, cmd, change.as_ref(), None).unwrap().outcome {
        Outcome::Refused { message, .. } => message,
        other => panic!("{cmd}: {other:?}"),
    };
    let p = fixture.copy("h4-refusals-1");
    // No coordinate system: Aerial Imagery and Online Terrain say so, and
    // where it is set, before any corner is asked for.
    for (cmd, list) in [("RD_IMAGERY", "source"), ("RD_TERRAIN", "area")] {
        for index in [0, 1] {
            let said = refused(&p, cmd, Some(Change { page: 0, id: list.into(), index }));
            assert!(said.starts_with("Not fetched: The project has no coordinate system") && said.contains("Civil-OCS › Project › Coordinate System") && !said.contains("RD_"), "{cmd}: {said}");
        }
    }
    // With one, Fetch goes on (the line is not run here: it would fetch).
    let mut host = TestHost::new();
    with_config(&p, || dispatch(&mut host, "RD_COORDSYS EPSG=2956"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let mut terrain = first(&p, "RD_TERRAIN");
    let step = terrain.on_dialog_response(DialogResponse::Submitted(untouched(&terrain.modal_dialog().unwrap())));
    assert!(matches!(&step, CommandStep::Dispatch(line) if line == "RD_TERRAIN SOURCE=auto NAME=Terrain"), "{step:?}");
    // A graded feature line: its grading is named, and the row to choose.
    let said = refused(&p, "RD_FEATDELETE", None);
    assert!(said.starts_with("Not deleted: 'Kerb' is graded by 'Grading 1'. Delete that grading first: choose 'Grading: Grading 1' in the list"), "{said}");
    let r = run(&p, "RD_FEATDELETE", Some(&Change { page: 0, id: "item".into(), index: 1 }), None).unwrap();
    assert!(matches!(&r.outcome, Outcome::Dispatch { errors, .. } if errors.is_empty()), "{:?}", r.outcome);
    // A breakline goes into a surface made from points: only those are listed.
    let mut edit = first(&p, "RD_FEATEDIT");
    let mut values = untouched(&edit.modal_dialog().unwrap());
    values.insert("action".into(), DialogValue::Choice { index: 5, text: "Add to a surface as a breakline".into() });
    edit.on_dialog_response(DialogResponse::Submitted(values));
    let page = edit.modal_dialog().unwrap();
    let made_from_points: Vec<String> = p.surfaces().into_iter().filter(|s| matches!(s.definition, civil_engine::surface::Definition::Points { .. })).map(|s| s.name).collect();
    let rows = super::dialog_rules::control_options(&page, "surf");
    match made_from_points.is_empty() {
        true => {
            assert_eq!(rows, ["(no surface made from points)"]);
            edit.on_dialog_response(DialogResponse::Submitted(untouched(&page)));
            assert!(notes(&edit.modal_dialog().unwrap()).starts_with("Not applied: the project has no surface made from points"), "{}", notes(&edit.modal_dialog().unwrap()));
        }
        false => assert_eq!(rows, made_from_points),
    }
    // A traverse that is not adjusted has no points to write.
    let def = first(&p, "RD_TRAVPOINTS").modal_dialog().unwrap();
    assert_eq!(super::dialog_rules::control_options(&def, "trav"), ["T1 (not adjusted yet)"]);
    let said = refused(&p, "RD_TRAVPOINTS", None);
    assert!(said.starts_with("Not created: 'T1' is not adjusted yet") && said.contains("Adjust Traverse") && !said.contains("RD_"), "{said}");
    with_config(&p, || dispatch(&mut host, "RD_TRAVADJUST T1"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let r = run(&p, "RD_TRAVPOINTS", None, None).unwrap();
    assert!(matches!(&r.outcome, Outcome::Dispatch { line, errors, .. } if line == "RD_TRAVPOINTS T1" && errors.is_empty()), "{:?}", r.outcome);
    discard(&p);
}

/// E: Add Pipe opens on a pair of structures the network takes a pipe
/// between, and says in the dialog why another pair can't have one.
#[test]
fn add_pipe_opens_on_a_pipe_the_network_takes() {
    let fixture = Fixture::new("h4-pipeadd");
    let p = fixture.copy("h4-pipeadd-1");
    // Every manhole of the fixture's storm run has its outlet, and a pipe
    // from the outfall would lead back upstream: no pipe can be added.
    let r = run(&p, "RD_PIPEADD", None, None).unwrap();
    assert!(matches!(&r.outcome, Outcome::Refused { message, .. } if message.starts_with("Not added: S1 has its outlet already (pipe P1 to S2), and a structure of a gravity network keeps one. Choose another From, or delete that pipe first")), "{:?}", r.outcome);
    let r = run(&p, "RD_PIPEADD", Some(&Change { page: 1, id: "from".into(), index: 7 }), None).unwrap();
    assert!(matches!(&r.outcome, Outcome::Refused { message, .. } if message.starts_with("Not added: a pipe from S8 to S2 would make a loop: S2 drains to S8 already")), "{:?}", r.outcome);
    // With a pipe deleted, the dialog opens on the structure left without
    // an outlet and the first one it can drain to, and Add adds the pipe.
    let mut host = TestHost::new();
    with_config(&p, || dispatch(&mut host, "RD_PIPEDEL Storm_1 P3"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let r = run(&p, "RD_PIPEADD", None, None).unwrap();
    let Outcome::Dispatch { line, errors, .. } = &r.outcome else { panic!("{:?}", r.outcome) };
    assert!(line == "RD_PIPEADD Storm_1 FROM=S3 TO=S4" && errors.is_empty(), "{line}: {errors:?}");
    discard(&p);
}

/// F: a list of profiles holds the rows of the alignment chosen beside it
/// (or of the profile's own alignment), and follows it in the open dialog.
/// Every profile of the project was listed, and another alignment's was
/// refused on OK.
#[test]
fn a_profile_list_holds_the_chosen_alignments_profiles() {
    use super::dialog_rules::control_options;
    let fixture = Fixture::new("h4-narrow");
    let p = fixture.copy("h4-narrow-1");
    let s = |rows: &[&str]| rows.iter().map(|r| r.to_string()).collect::<Vec<_>>();
    // (command, the list that leads, its other row, the list that follows,
    //  its rows as the dialog opens, its rows after the change)
    let cases: [(&str, &str, usize, &str, Vec<String>, Vec<String>); 6] = [
        ("RD_PROFILEDESIGN", "align", 1, "eg", s(&["Default (the alignment's first surface profile)", "EG Profile"]), s(&["Default (the alignment's first surface profile)", "Side EG"])),
        ("RD_PROFILEDESIGN", "align", 1, "bow", s(&["None", "Design", "EG Profile"]), s(&["None", "Side EG", "Side FG"])),
        ("RD_PROFSPECCHECK", "profile", 1, "eg", s(&["Default (the alignment's first surface profile)", "EG Profile"]), s(&["Default (the alignment's first surface profile)", "Side EG"])),
        ("RD_PROFREPORT", "profile", 3, "eg", s(&["Automatic (the first ground profile other than the reported one)", "EG Profile"]), s(&["Automatic (the first ground profile other than the reported one)", "Side EG"])),
        ("RD_STAKEOUT", "alignment", 1, "profile", s(&["None", "Design", "EG Profile"]), s(&["None", "Side EG", "Side FG"])),
        ("RD_RPTPROFDIFF", "object", 2, "with", s(&["(none)", "EG Profile"]), s(&["(none)", "Side FG"])),
    ];
    for (cmd, lead, to, list, before, after) in cases {
        let mut command = first(&p, cmd);
        let mut def = command.modal_dialog().unwrap();
        assert_eq!(control_options(&def, list), before, "{cmd} {list}");
        let mut values = untouched(&def);
        // A row of the first alignment chosen, then the other alignment:
        // the list is the other's, and nothing of the first stays chosen.
        values.insert(list.into(), DialogValue::Choice { index: 1, text: before[1].clone() });
        assert_eq!(change(command.as_mut(), &mut def, &mut values, lead, to), "dialog", "{cmd}: the list follows {lead}");
        assert_eq!(control_options(&def, list), after, "{cmd} {list} after {lead}");
        assert!(matches!(values.get(list), Some(DialogValue::Choice { index: 0, .. })), "{cmd} {list}: {:?}", values.get(list));
    }
    // What a narrowed list sends is the row it shows.
    let r = run(&p, "RD_RPTPROFDIFF", Some(&Change { page: 0, id: "with".into(), index: 1 }), None).unwrap();
    assert!(matches!(&r.outcome, Outcome::Dispatch { line, errors, .. } if line == "RD_RPTPROFDIFF Design ALIGN=Main_Road WITH=EG_Profile" && errors.is_empty()), "{:?}", r.outcome);
    let r = run(&p, "RD_STAKEOUT", Some(&Change { page: 0, id: "profile".into(), index: 2 }), None).unwrap();
    assert!(matches!(&r.outcome, Outcome::Dispatch { line, errors, .. } if line == "RD_STAKEOUT Main Road PROFILE=EG_Profile" && errors.is_empty()), "{:?}", r.outcome);
    discard(&p);
}

/// H: Back in Pipe Network keeps what was typed on the page it leaves, and
/// the page come back to is as it was answered.
#[test]
fn pipe_network_back_keeps_what_was_typed() {
    let fixture = Fixture::new("h4-pipeback");
    let p = fixture.copy("h4-pipeback-1");
    let mut d = first(&p, "RD_PIPENET");
    let text = |def: &DialogDef, id: &str| match untouched(def).get(id) {
        Some(DialogValue::Text(t)) => t.clone(),
        other => panic!("{id}: {other:?}"),
    };
    let answer = |d: &mut Box<dyn InteractiveCommand>, set: &[(&str, DialogValue)]| {
        let mut values = untouched(&d.modal_dialog().unwrap());
        values.extend(set.iter().map(|(k, v)| (k.to_string(), v.clone())));
        d.on_dialog_response(DialogResponse::Submitted(values));
        d.modal_dialog().unwrap()
    };
    let t = |s: &str| DialogValue::Text(s.into());
    // Page 1: a name; page 2: a cover typed, then Back.
    let page2 = answer(&mut d, &[("name", t("Trunk"))]);
    assert!(text(&page2, "mincover") != "1.7");
    let page1 = answer(&mut d, &[("mincover", t("1.7")), ("back", DialogValue::Bool(true))]);
    assert_eq!(text(&page1, "name"), "Trunk");
    // Forward again: the cover typed is there, and so is page 3's spacing
    // after a Back from it.
    let page2 = answer(&mut d, &[]);
    assert_eq!(text(&page2, "mincover"), "1.7", "Back dropped it");
    let page3 = answer(&mut d, &[]);
    assert_eq!(text(&page3, "every"), "50");
    let page2 = answer(&mut d, &[("every", t("35")), ("run", DialogValue::Bool(true)), ("back", DialogValue::Bool(true))]);
    assert_eq!(text(&page2, "mincover"), "1.7");
    let page3 = answer(&mut d, &[]);
    assert_eq!(text(&page3, "every"), "35");
    assert_eq!(untouched(&page3).get("run"), Some(&DialogValue::Bool(true)));
    assert_eq!(untouched(&page3).get("back"), Some(&DialogValue::Bool(false)), "the Back tick is not kept");
    // What is sent holds the values kept.
    let mut values = untouched(&page3);
    values.insert("layout".into(), DialogValue::Choice { index: 1, text: String::new() });
    let step = d.on_dialog_response(DialogResponse::Submitted(values));
    assert!(matches!(&step, CommandStep::Dispatch(line) if line.starts_with("RD_PIPENET Trunk ") && line.contains("MINCOVER=1.7") && line.contains("EVERY=35")), "{step:?}");
    // Another kind chosen on page 1: page 2 is that kind's rules, not what
    // was typed for the storm network.
    let mut d = first(&p, "RD_PIPENET");
    answer(&mut d, &[]);
    answer(&mut d, &[("mincover", t("1.7")), ("back", DialogValue::Bool(true))]);
    let page2 = answer(&mut d, &[("kind", DialogValue::Choice { index: 2, text: String::new() })]);
    assert!(text(&page2, "mincover") != "1.7", "{}", text(&page2, "mincover"));
    discard(&p);
}

/// B (user): a name field that opened blank shows the name a blank one
/// gets, where that can be known. Left as it is, the dialog sends what it
/// sent with the field blank; the Project dialog's New project stays blank.
#[test]
fn a_name_field_shows_the_default_it_would_get() {
    use super::dialog_rules::control_options;
    let fixture = Fixture::new("h4-defaults");
    let p = fixture.copy("h4-defaults-1");
    let text = |def: &DialogDef, id: &str| match untouched(def).get(id) {
        Some(DialogValue::Text(t)) => t.clone(),
        other => panic!("{id}: {other:?}"),
    };
    let choose = |values: &mut HashMap<String, DialogValue>, id: &str, index: usize| values.insert(id.to_string(), DialogValue::Choice { index, text: String::new() });
    // A new point group: `Group <n>`, a free one. With the list on None
    // the suggestion is not a group to make; on `A new group` it is.
    for (cmd, to_new) in [("RD_POINTADD", false), ("RD_POINTADD", true)] {
        let mut d = first(&p, cmd);
        let def = d.modal_dialog().unwrap();
        assert_eq!(text(&def, "newgroup"), "Group 1", "{cmd}");
        let mut values = untouched(&def);
        let rows = control_options(&def, "group");
        if to_new {
            choose(&mut values, "group", rows.len() - 1);
        }
        d.on_dialog_response(DialogResponse::Submitted(values));
        assert!(d.modal_dialog().is_none(), "{cmd}: the pick is next");
        let CommandStep::Dispatch(line) = ({ d.on_point([5.0, 6.0, 0.0]); d.on_enter() }) else { panic!("{cmd}: no line") };
        assert_eq!(line.contains("GROUP=Group_1"), to_new, "{line}");
    }
    let mut store = p.points().unwrap();
    let mut g = store.groups[0].clone();
    g.name = "group 1".into();
    store.groups.push(g);
    p.save_points(&store).unwrap();
    assert_eq!(text(&first(&p, "RD_POINTADD").modal_dialog().unwrap(), "newgroup"), "Group 2");
    // Point Groups, a new group.
    let mut groups = first(&p, "RD_POINTGROUP");
    let pick = groups.modal_dialog().unwrap();
    let mut values = untouched(&pick);
    choose(&mut values, "group", control_options(&pick, "group").len() - 1);
    groups.on_dialog_response(DialogResponse::Submitted(values));
    assert_eq!(text(&groups.modal_dialog().unwrap(), "name"), "Group 2");
    // Catchments: `<structure>-<n>`, following the structure; sent only
    // when it is typed over.
    let mut catch = first(&p, "RD_PIPECATCH");
    let mut def = catch.modal_dialog().unwrap();
    assert_eq!(text(&def, "name"), "S1-1");
    let mut values = untouched(&def);
    assert_eq!(change(catch.as_mut(), &mut def, &mut values, "struct", 2), "values");
    assert_eq!(values.get("name"), Some(&DialogValue::Text("S3-1".into())));
    values.insert("area".into(), DialogValue::Text("1.5".into()));
    let step = catch.on_dialog_response(DialogResponse::Submitted(values.clone()));
    assert!(matches!(&step, CommandStep::Dispatch(line) if line == "RD_PIPECATCH Storm_1 S3 AREA=1.5 C=0.5"), "{step:?}");
    let mut catch = first(&p, "RD_PIPECATCH");
    values.insert("name".into(), DialogValue::Text("North lot".into()));
    let step = catch.on_dialog_response(DialogResponse::Submitted(values));
    assert!(matches!(&step, CommandStep::Dispatch(line) if line.ends_with("NAME=North_lot")), "{step:?}");
    // Create Parcels: `Lot <n>` of the site (`ROW <n>` for a right of way).
    let mut parcels = first(&p, "RD_PARCEL");
    let mut def = parcels.modal_dialog().unwrap();
    assert_eq!(text(&def, "name"), "Lot 2", "site RW has one parcel");
    let mut values = untouched(&def);
    assert_eq!(change(parcels.as_mut(), &mut def, &mut values, "method", 2), "values");
    assert_eq!(values.get("name"), Some(&DialogValue::Text("ROW 2".into())));
    assert_eq!(change(parcels.as_mut(), &mut def, &mut values, "site", 1), "values");
    assert_eq!(values.get("name"), Some(&DialogValue::Text("ROW 1".into())), "a new site starts at 1");
    let r = run(&p, "RD_PARCEL", Some(&Change { page: 0, id: "method".into(), index: 2 }), None).unwrap();
    assert!(matches!(&r.outcome, Outcome::Dispatch { line, errors, .. } if !line.contains("NAME=") && errors.is_empty()), "{:?}", r.outcome);
    // Add Boundaries: `<Type> <n>`, following the type.
    let mut bounds = first(&p, "RD_SURFBOUNDARY");
    let mut def = bounds.modal_dialog().unwrap();
    assert_eq!(text(&def, "name"), "Outer 1");
    let mut values = untouched(&def);
    assert_eq!(change(bounds.as_mut(), &mut def, &mut values, "type", 1), "values");
    assert_eq!(values.get("name"), Some(&DialogValue::Text("Hide 1".into())));
    bounds.on_dialog_response(DialogResponse::Submitted(values));
    bounds.on_selection_complete(vec![Handle::from(0x2A_u64)]);
    let step = bounds.on_enter();
    assert!(matches!(&step, CommandStep::Dispatch(line) if line == "RD_SURFBOUNDARY #2A EG TYPE=HIDE NONDESTRUCTIVE=NO"), "{step:?}");
    // Create Feature Line: the site a line with no site goes to.
    let def = first(&p, "RD_FEATLINE").modal_dialog().unwrap();
    assert_eq!(text(&def, "site"), "default");
    let r = run(&p, "RD_FEATLINE", Some(&Change { page: 0, id: "source".into(), index: 1 }), None).unwrap();
    assert!(matches!(&r.outcome, Outcome::Dispatch { line, errors, .. } if !line.contains("SITE=") && errors.is_empty()), "{:?}", r.outcome);
    // Design Profile by PVIs: two views of one alignment name it; views
    // of two alignments can't, until the view is picked.
    let mut host = TestHost::new();
    with_config(&p, || dispatch(&mut host, "RD_PROFILEVIEW Main Road NAME=Second AT=600:-400"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(text(&first(&p, "RD_PVI").modal_dialog().unwrap(), "name"), "Main Road - FG 1");
    with_config(&p, || dispatch(&mut host, "RD_PROFILEVIEW Side Road AT=600:-800"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(text(&first(&p, "RD_PVI").modal_dialog().unwrap(), "name"), "");
    // The Project dialog's New project stays blank.
    assert_eq!(text(&first(&p, "RD_PROJECT").modal_dialog().unwrap(), "new"), "");
    discard(&p);
}

// --- C (user): what was typed only has a control ---

/// Answer the open page of `d` with what it shows but for `set`; the step.
fn answered(d: &mut Box<dyn InteractiveCommand>, set: &[(&str, DialogValue)]) -> CommandStep {
    let mut values = untouched(&d.modal_dialog().expect("an open page"));
    values.extend(set.iter().map(|(k, v)| (k.to_string(), v.clone())));
    d.on_dialog_response(DialogResponse::Submitted(values))
}

fn row(index: usize) -> DialogValue {
    DialogValue::Choice { index, text: String::new() }
}

fn typed_in(text: &str) -> DialogValue {
    DialogValue::Text(text.into())
}

/// The refusal the open dialog of `d` shows.
fn said(d: &dyn InteractiveCommand) -> String {
    notes(&d.modal_dialog().expect("the dialog stays open"))
}

/// Run a dispatched step on `p`; its errors.
fn sent(p: &Project, step: &CommandStep) -> (String, Vec<String>) {
    let CommandStep::Dispatch(line) = step else { panic!("no line: {step:?}") };
    let mut host = TestHost::new();
    with_config(p, || line.lines().for_each(|l| dispatch(&mut host, l)));
    (line.clone(), host.errors)
}

/// Answer the open page of `d` with `set` and run the line it sends on
/// `p`: the line and its errors. A refusal panics with what it said.
fn applied(p: &Project, d: &mut Box<dyn InteractiveCommand>, set: &[(&str, DialogValue)]) -> (String, Vec<String>) {
    let step = answered(d, set);
    if !matches!(step, CommandStep::Dispatch(_)) {
        panic!("no line: {step:?}: {}", d.modal_dialog().map(|d| notes(&d)).unwrap_or_default());
    }
    sent(p, &step)
}

/// C: the pipe and water forms. Pipe Flows computes by the rational method
/// from its list; Catchments takes a polyline or a drop by picking, and
/// deletes one from a list; Water Demands defines patterns and peaking
/// factors; Water Fittings places one along a pipe and lists the types.
#[test]
fn what_was_typed_only_has_a_control() {
    use super::dialog_rules::control_options;
    let fixture = Fixture::new("h4-controls");
    let p = fixture.copy("h4-controls-1");
    // --- Pipe Flows ---
    let mut flows = first(&p, "RD_PIPEFLOW");
    let rows = control_options(&flows.modal_dialog().unwrap(), "what");
    assert_eq!(rows[3], "Compute the flows by the rational method (return period below)");
    assert!(!rows.iter().any(|r| r.contains("sanitary") || r.contains("Go back")), "a storm network with its inflows: {rows:?}");
    answered(&mut flows, &[("what", row(3))]);
    assert!(said(flows.as_ref()).starts_with("Not applied: Return period: '' is not a number"), "{}", said(flows.as_ref()));
    answered(&mut flows, &[("what", row(3)), ("rp", typed_in("10"))]);
    let no_curves = said(flows.as_ref());
    assert!(no_curves.starts_with("Not applied: The project has no IDF curves yet. Add them first with ") && no_curves.contains("IDF Curves") && !no_curves.contains("RD_"), "{no_curves}");
    let mut host = TestHost::new();
    with_config(&p, || dispatch(&mut host, "RD_IDF EXAMPLE"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    answered(&mut flows, &[("what", row(3)), ("rp", typed_in("7"))]);
    assert!(said(flows.as_ref()).starts_with("Not applied: Return period: the project has no IDF curve for 7 years (it has "), "{}", said(flows.as_ref()));
    let years = civil_engine::hydraulics::rational::load_idf(&p.dir).unwrap().unwrap().curves[0].return_period;
    let (line, errors) = applied(&p, &mut flows, &[("what", row(3)), ("rp", typed_in(&years.to_string()))]);
    assert!(line == format!("RD_PIPEFLOW Storm_1 RATIONAL RP={years}") && errors.is_empty(), "{line}: {errors:?}");
    // The flows are computed now: the list offers the way back.
    let mut flows = first(&p, "RD_PIPEFLOW");
    let def = flows.modal_dialog().unwrap();
    let rows = control_options(&def, "what");
    assert_eq!(rows.last().map(String::as_str), Some("Go back to the structure inflows"));
    assert_eq!(untouched(&def).get("rp"), Some(&typed_in(&years.to_string())), "the return period in use");
    let (line, errors) = applied(&p, &mut flows, &[("what", row(rows.len() - 1))]);
    assert!(line == "RD_PIPEFLOW Storm_1 RATIONAL OFF" && errors.is_empty(), "{line}: {errors:?}");

    // --- Catchments ---
    let mut catch = first(&p, "RD_PIPECATCH");
    assert_eq!(control_options(&catch.modal_dialog().unwrap(), "what").len(), 6);
    // From a closed polyline: the dialog closes and takes the pick itself.
    assert!(matches!(answered(&mut catch, &[("what", row(1)), ("struct", row(1)), ("c", typed_in("0.6"))]), CommandStep::NeedPoint));
    assert!(catch.modal_dialog().is_none() && catch.needs_object_pick());
    assert_eq!(catch.prompt(), "RD_PIPECATCH  Select the closed polyline around the catchment:");
    let step = catch.on_object_pick(Handle::from(0x2A_u64), [0.0; 3]);
    assert!(matches!(&step, CommandStep::Dispatch(line) if line == "RD_PIPECATCH Storm_1 S2 C=0.6 #2A"), "{step:?}");
    // From a drop on the surface: a point, sent as x,y (easting first).
    let mut catch = first(&p, "RD_PIPECATCH");
    assert!(matches!(answered(&mut catch, &[("what", row(2)), ("name", typed_in("Low spot"))]), CommandStep::NeedPoint));
    assert!(catch.modal_dialog().is_none() && !catch.needs_object_pick());
    assert!(catch.prompt().starts_with("RD_PIPECATCH  Pick where the water drops"), "{}", catch.prompt());
    let step = catch.on_point([12.5, 40.0, 0.0]);
    assert!(matches!(&step, CommandStep::Dispatch(line) if line == "RD_PIPECATCH Storm_1 S1 C=0.5 NAME=Low_spot DROP=12.5,40"), "{step:?}");
    // An area typed with a polyline is said, not dropped.
    let mut catch = first(&p, "RD_PIPECATCH");
    answered(&mut catch, &[("what", row(1)), ("area", typed_in("2"))]);
    assert!(said(catch.as_ref()).starts_with("Not applied: Area: leave it blank"), "{}", said(catch.as_ref()));
    // Delete one: from a list of the network's catchments.
    answered(&mut catch, &[("what", row(4))]);
    assert!(said(catch.as_ref()).starts_with("Not applied: 'Storm 1' has no catchments yet"), "{}", said(catch.as_ref()));
    with_config(&p, || dispatch(&mut host, "RD_PIPECATCH Storm_1 S2 AREA=1.5 C=0.6 NAME=North_lot"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let mut catch = first(&p, "RD_PIPECATCH");
    assert_eq!(control_options(&catch.modal_dialog().unwrap(), "which"), ["North lot (to S2, 1.5000 ha)"]);
    let (line, errors) = applied(&p, &mut catch, &[("what", row(4))]);
    assert!(line == "RD_PIPECATCH Storm_1 DELETE=North_lot" && errors.is_empty(), "{line}: {errors:?}");

    // --- Water Demands ---
    let mut demand = first(&p, "RD_WATERDEMAND");
    answered(&mut demand, &[("what", row(3))]);
    assert!(said(demand.as_ref()).starts_with("Not applied: A pattern: give its name"), "{}", said(demand.as_ref()));
    let (line, errors) = applied(&p, &mut demand, &[("what", row(3)), ("pname", typed_in("Week day")), ("factors", typed_in("1, 1.4, 0.8"))]);
    assert!(line == "RD_WATERDEMAND Water_1 PATTERN=Week_day FACTORS=1,1.4,0.8" && errors.is_empty(), "{line}: {errors:?}");
    let mut demand = first(&p, "RD_WATERDEMAND");
    assert_eq!(control_options(&demand.modal_dialog().unwrap(), "pattern"), ["As it is", "None", "Week day"]);
    let (line, errors) = applied(&p, &mut demand, &[("what", row(0)), ("node", row(1)), ("q", typed_in("3.5")), ("pattern", row(2))]);
    assert!(line == "RD_WATERDEMAND Water_1 AT=S2 Q=3.5 PATTERN=Week_day" && errors.is_empty(), "{line}: {errors:?}");
    let mut demand = first(&p, "RD_WATERDEMAND");
    let (line, errors) = applied(&p, &mut demand, &[("what", row(4)), ("maxday", typed_in("1.8")), ("peakhour", typed_in("2.7"))]);
    assert!(line == "RD_WATERDEMAND Water_1 MAXDAY=1.8 PEAKHOUR=2.7" && errors.is_empty(), "{line}: {errors:?}");
    let def = first(&p, "RD_WATERDEMAND").modal_dialog().unwrap();
    assert_eq!((untouched(&def).get("maxday"), untouched(&def).get("peakhour")), (Some(&typed_in("1.8")), Some(&typed_in("2.7"))), "the factors in use");

    // --- Water Fittings ---
    let mut fit = first(&p, "RD_WATERFIT");
    let def = fit.modal_dialog().unwrap();
    let types = control_options(&def, "type");
    assert!(types[0].starts_with("Automatic") && types.contains(&"Gate valve".to_string()) && types.len() == 14, "{types:?}");
    let bend = types.iter().position(|t| t.starts_with("Bend")).unwrap();
    answered(&mut fit, &[("type", row(bend))]);
    assert_eq!(said(fit.as_ref()).lines().next(), Some("Not applied: Bend angle: give it"));
    answered(&mut fit, &[("type", row(0)), ("angle", typed_in("45"))]);
    assert!(said(fit.as_ref()).starts_with("Not applied: Bend angle is for a bend; clear it, or choose that fitting"), "{}", said(fit.as_ref()));
    // Along a pipe: past its end is said here.
    answered(&mut fit, &[("where", row(1)), ("sta", typed_in("9999"))]);
    assert!(said(fit.as_ref()).starts_with("Not applied: Distance along the pipe: 9999 m is past the end of the pipe ("), "{}", said(fit.as_ref()));
    let gate = types.iter().position(|t| t == "Gate valve").unwrap();
    let (line, errors) = applied(&p, &mut fit, &[("where", row(1)), ("pipe", row(0)), ("sta", typed_in("10")), ("type", row(gate)), ("angle", typed_in(""))]);
    assert!(line == "RD_WATERFIT Water_1 PIPE=P1 STA=10 TYPE=gate" && errors.is_empty(), "{line}: {errors:?}");
    let mut fit = first(&p, "RD_WATERFIT");
    let (line, errors) = applied(&p, &mut fit, &[("node", row(1)), ("type", row(bend)), ("angle", typed_in("45"))]);
    assert!(line == "RD_WATERFIT Water_1 AT=S2 TYPE=bend ANGLE=45" && errors.is_empty(), "{line}: {errors:?}");
    discard(&p);
}

/// C: Edit Parcels deletes a segment and moves a segment's end by picking;
/// Edit Feature Line has every edit in its list; Conflict Check resets its
/// rules from its list; Delete Surfaces takes a grading's own surface with
/// its grading.
#[test]
fn the_edits_that_were_typed_only_are_in_their_dialogs() {
    use super::dialog_rules::control_options;
    let fixture = Fixture::new("h4-controls2");
    let p = fixture.copy("h4-controls2-1");
    // --- Edit Parcels ---
    let mut parcels = first(&p, "RD_PARCELEDIT");
    assert!(matches!(answered(&mut parcels, &[("what", row(4))]), CommandStep::NeedPoint));
    assert!(parcels.modal_dialog().is_none());
    assert_eq!(parcels.prompt(), "RD_PARCELEDIT  Pick a point on the segment to delete:");
    let step = parcels.on_point([120.5, -10.0, 0.0]);
    assert!(matches!(&step, CommandStep::Dispatch(line) if line == "RD_PARCELEDIT SITE=RW DELSEG AT=120.5,-10"), "{step:?}");
    let mut parcels = first(&p, "RD_PARCELEDIT");
    answered(&mut parcels, &[("what", row(5))]);
    assert_eq!(parcels.prompt(), "RD_PARCELEDIT  Pick the segment end to move:");
    assert!(matches!(parcels.on_point([0.0, 10.0, 0.0]), CommandStep::NeedPoint));
    assert_eq!(parcels.prompt(), "RD_PARCELEDIT  Pick where it goes:");
    assert_eq!(parcels.on_cursor_move([3.0, 14.0, 0.0]).len(), 1, "a line from the end to the cursor");
    let step = parcels.on_point([0.0, 12.0, 0.0]);
    let (line, errors) = sent(&p, &step);
    assert!(line == "RD_PARCELEDIT SITE=RW MOVE FROM=0,10 TO=0,12" && !errors.iter().any(|e| e.contains("Unknown") || e.contains("needs")), "{line}: {errors:?}");
    // An Enter at the pick ends with nothing changed.
    let mut parcels = first(&p, "RD_PARCELEDIT");
    answered(&mut parcels, &[("what", row(4))]);
    assert!(matches!(parcels.on_enter(), CommandStep::Done));

    // --- Edit Feature Line ---
    let mut edit = first(&p, "RD_FEATEDIT");
    let actions = control_options(&edit.modal_dialog().unwrap(), "action");
    assert_eq!(actions[6..], ["Insert an elevation point", "Delete a point", "Set the grade between two points", "Fillet a corner", "Break in two at a station", "Trim to a station range", "Join another feature line"]);
    // A station off the line is said in the dialog (tried on a copy first).
    answered(&mut edit, &[("action", row(6))]);
    answered(&mut edit, &[("at", typed_in("9999"))]);
    assert!(said(edit.as_ref()).starts_with("Not applied: station 9999.000 is not inside feature line 'Kerb'"), "{}", said(edit.as_ref()));
    let (line, errors) = applied(&p, &mut edit, &[("at", typed_in("15")), ("z", typed_in("10.5"))]);
    assert!(line == "RD_FEATEDIT Kerb INSERT=15:10.5" && errors.is_empty(), "{line}: {errors:?}");
    // Delete a point: chosen from the line's points, the new one among them.
    let mut edit = first(&p, "RD_FEATEDIT");
    answered(&mut edit, &[("action", row(7))]);
    let points = control_options(&edit.modal_dialog().unwrap(), "pt");
    let at = points.iter().position(|r| r.contains("elevation point at 15.000, elevation 10.500")).unwrap_or_else(|| panic!("{points:?}"));
    let (line, errors) = applied(&p, &mut edit, &[("pt", row(at))]);
    assert!(line == format!("RD_FEATEDIT Kerb DELETE={}", at + 1) && errors.is_empty(), "{line}: {errors:?}");
    // A grade between two points, a trim, and a join with no other line.
    let mut edit = first(&p, "RD_FEATEDIT");
    answered(&mut edit, &[("action", row(8))]);
    answered(&mut edit, &[("pa", row(0)), ("pb", row(0)), ("g", typed_in("1"))]);
    assert!(said(edit.as_ref()).starts_with("Not applied: To point: choose another point than From point"), "{}", said(edit.as_ref()));
    let (line, errors) = applied(&p, &mut edit, &[("pa", row(0)), ("pb", row(2)), ("g", typed_in("1"))]);
    assert!(line == "RD_FEATEDIT Kerb GRADE=1-3:1" && errors.is_empty(), "{line}: {errors:?}");
    let mut edit = first(&p, "RD_FEATEDIT");
    answered(&mut edit, &[("action", row(12))]);
    assert_eq!(control_options(&edit.modal_dialog().unwrap(), "other"), ["(no other feature line)"]);
    answered(&mut edit, &[]);
    assert!(said(edit.as_ref()).starts_with("Not applied: the project has no other feature line to join"), "{}", said(edit.as_ref()));

    // --- Conflict Check ---
    let mut conflicts = first(&p, "RD_CONFLICTS");
    let mut def = conflicts.modal_dialog().unwrap();
    assert!(notes(&def).contains("To change them, choose 'Edit the clearance rules' under Then."), "{}", notes(&def));
    let mut values = untouched(&def);
    assert_eq!(change(conflicts.as_mut(), &mut def, &mut values, "action", 2), "dialog");
    assert_eq!(def.submit_label, "Reset", "the button says what it does");
    let (line, errors) = sent(&p, &conflicts.on_dialog_response(DialogResponse::Submitted(values)));
    assert!(line == "RD_CONFLICTS RULES RESET" && errors.is_empty(), "{line}: {errors:?}");

    // --- Delete Surfaces ---
    let mut delete = first(&p, "RD_SURFDELETE");
    let def = delete.modal_dialog().unwrap();
    let (id, label) = controls(&def).into_iter().find_map(|c| match c { DialogControl::Checkbox { id, label, .. } if label.starts_with("Grading 1") => Some((id.clone(), label.clone())), _ => None }).expect("the grading's surface");
    assert_eq!(label, "Grading 1 (the surface of grading 'Grading 1': the grading is deleted with it)");
    assert!(matches!(answered(&mut delete, &[(id.as_str(), DialogValue::Bool(true))]), CommandStep::NeedPoint));
    assert!(said(delete.as_ref()).starts_with("Delete 1 surface from the project?"), "{}", said(delete.as_ref()));
    let (line, errors) = applied(&p, &mut delete, &[]);
    assert!(line == "RD_FEATDELETE GRADING=Grading_1" && errors.is_empty(), "{line}: {errors:?}");
    assert!(!p.surfaces().iter().any(|s| s.name == "Grading 1") && civil_engine::featgrade::all(&p.dir).is_empty(), "the grading and its surface are gone");
    discard(&p);
}

/// C: Aerial Imagery takes a source's key in the dialog, and stores it on
/// this computer; River Model has the n change points as a column and a
/// table each for culverts and weirs.
#[test]
fn a_key_and_a_river_s_structures_are_fields_of_their_dialogs() {
    use super::dialog_rules::control_options;
    use crate::imagery::Keys;
    let fixture = Fixture::new("h4-controls3");
    let p = fixture.copy("h4-controls3-1");
    let mut host = TestHost::new();
    with_config(&p, || dispatch(&mut host, "RD_COORDSYS EPSG=2956"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    // Everything that reads or writes the keys runs on a config of its own.
    with_config(&p, || {
        let mut host = TestHost::new();
        dispatch(&mut host, "RD_IMAGERY");
        let mut d = host.started.pop().expect("the dialog");
        let def = d.modal_dialog().unwrap();
        let sources = control_options(&def, "source");
        let needs = sources.iter().position(|s| s.ends_with("(needs a key: type it below)")).unwrap_or_else(|| panic!("{sources:?}"));
        assert!(!sources.iter().any(|s| s.contains("RD_")), "{sources:?}");
        // No key typed and none set: said, with the field to type it in.
        answered(&mut d, &[("source", row(needs))]);
        assert!(said(d.as_ref()).contains("needs a key: type it in 'Key of the source'"), "{}", said(d.as_ref()));
        // A key typed for a source that takes none is not dropped silently.
        let free = sources.iter().position(|s| s.starts_with("Sentinel-2")).unwrap();
        answered(&mut d, &[("source", row(free)), ("key", typed_in("ABC"))]);
        assert!(said(d.as_ref()).starts_with("Not fetched: Key of the source: the chosen source takes no key"), "{}", said(d.as_ref()));
        assert!(Keys::load().names().is_empty(), "a refused dialog stores nothing");
        // Typed: stored on this computer, and the fetch goes on. The key is
        // not on the line, and the field is blank when the dialog opens again.
        let step = answered(&mut d, &[("source", row(needs)), ("key", typed_in("SECRET-123"))]);
        assert!(matches!(&step, CommandStep::Dispatch(line) if line.starts_with("RD_IMAGERY SOURCE=") && !line.contains("SECRET")), "{step:?}");
        assert_eq!(Keys::load().names().len(), 1);
        assert!(!Keys::path().starts_with(&p.dir));
        let mut host = TestHost::new();
        dispatch(&mut host, "RD_IMAGERY");
        let def = host.started.pop().unwrap().modal_dialog().unwrap();
        assert_eq!(untouched(&def).get("key"), Some(&typed_in("")));
        assert!(control_options(&def, "source")[needs].ends_with("(key set)"));
    });

    // --- River Model ---
    let mut river = first(&p, "RD_RIVER");
    answered(&mut river, &[]);
    answered(&mut river, &[]);
    let page3 = river.modal_dialog().unwrap();
    let table = |def: &DialogDef, id: &str| controls(def).into_iter().find_map(|c| match c { DialogControl::Table { id: i, headers, rows, .. } if i == id => Some((headers.clone(), rows.clone())), _ => None }).unwrap_or_else(|| panic!("no table {id}"));
    let (headers, mut rows) = table(&page3, "banks");
    assert_eq!(headers.last().map(String::as_str), Some("n change points (offset:n, …)"));
    rows[0][6] = "-12:0.08, 4:2".into();
    answered(&mut river, &[("banks", DialogValue::Table(rows.clone()))]);
    assert!(said(river.as_ref()).contains("n change points '-12:0.08,4:2': n between 0 and 1"), "{}", said(river.as_ref()));
    rows[0][6] = "-12:0.08, 4:0.06".into();
    answered(&mut river, &[("banks", DialogValue::Table(rows))]);
    answered(&mut river, &[]);
    answered(&mut river, &[]);
    let page6 = river.modal_dialog().unwrap();
    assert!(!shown(&page6).iter().any(|t| t.contains("RD_") || keyed(t)), "{:?}", shown(&page6));
    assert_eq!(table(&page6, "culverts").0.len(), 15);
    assert_eq!(table(&page6, "weirs").0.len(), 8);
    let culvert: Vec<String> = ["Pipe A", "0+110", "1200", "", "", "2"].map(String::from).to_vec();
    let weir: Vec<String> = ["", "0+210", "12", "6", "broad"].map(String::from).to_vec();
    let step = answered(&mut river, &[("culverts", DialogValue::Table(vec![culvert])), ("weirs", DialogValue::Table(vec![weir]))]);
    assert!(matches!(&step, CommandStep::Dispatch(_)), "{step:?}: {}", river.modal_dialog().map(|d| notes(&d)).unwrap_or_default());
    let (_, model) = civil_engine::hydraulics::river::load_river(&p.dir, "River 1").unwrap();
    assert_eq!(model.structures.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Pipe A", "Weir 1"]);
    assert_eq!(model.setting(0.0).map(|x| x.n_changes.clone()), Some(vec![[-12.0, 0.08], [4.0, 0.06]]));
    // The saved river opens with its structures in their columns.
    let mut again = first(&p, "RD_RIVER");
    answered(&mut again, &[("river", row(1))]);
    for _ in 0..4 {
        answered(&mut again, &[]);
    }
    let page6 = again.modal_dialog().unwrap();
    assert_eq!(table(&page6, "culverts").1[0][..6], ["Pipe A", "0+110.00", "1200", "", "", "2"]);
    assert_eq!(table(&page6, "weirs").1[0][..5], ["Weir 1", "0+210.00", "12", "6", "broad"]);
    discard(&p);
}
