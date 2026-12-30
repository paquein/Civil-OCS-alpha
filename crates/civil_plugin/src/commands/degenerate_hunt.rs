// SPDX-License-Identifier: GPL-3.0-or-later
//! Bug hunt 51: no panic on empty or degenerate project data.
//!
//! A panic kills the plugin and every later command is "Unknown". A project
//! file edited by hand, cut short or written by an older version can hold an
//! empty list (no PIs, no PVIs, no triangles, no components), a single item,
//! or a doubled item (a zero-length element). This sweep takes the dialogs
//! hunt's full project and, for every array in every project file in turn,
//! makes a copy with that array emptied, cut to its first item, or with the
//! first item doubled. Every registered command then runs bare on the copy
//! and, when it opens a dialog, is answered with the defaults and with blanks;
//! the line an OK dispatches is run too. Any panic is a failure, listed with
//! the file, the array, the damage and the command.

use super::dialogs_hunt::{blanked, defaults, dispatch, opened, project, registered};
use super::profiles_hunt::{with_config, TestHost};
use super::*;
use crate::project::Project;
use ocs_plugin_api::dialog::DialogResponse;
use serde_json::Value;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

thread_local! {
    static WATCH: RefCell<bool> = const { RefCell::new(false) };
}
static CAUGHT: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Remember where each panic on a watching thread happened.
fn install_hook() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let old = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if WATCH.with(|w| *w.borrow()) {
                let place = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
                let msg = info.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| info.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
                CAUGHT.lock().unwrap_or_else(|e| e.into_inner()).push(format!("{place}: {msg}"));
            } else {
                old(info);
            }
        }));
    });
}

/// Run `f`; the place of the panic when it panics.
fn guarded(f: impl FnOnce()) -> Option<String> {
    install_hook();
    WATCH.with(|w| *w.borrow_mut() = true);
    CAUGHT.lock().unwrap_or_else(|e| e.into_inner()).clear();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    WATCH.with(|w| *w.borrow_mut() = false);
    r.err().map(|_| CAUGHT.lock().unwrap_or_else(|e| e.into_inner()).first().cloned().unwrap_or_else(|| "panic".into()))
}

#[derive(Clone, Copy, Debug)]
enum Damage {
    Empty,
    One,
    Doubled,
}

/// Every `.json` file under `dir`, relative.
fn json_files(dir: &Path, base: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            json_files(&p, base, out);
        } else if p.extension().is_some_and(|x| x == "json") {
            out.push(p.strip_prefix(base).unwrap().to_path_buf());
        }
    }
}

/// Paths (keys and indices) of every array worth damaging: not a point
/// (an array of three or fewer numbers).
fn arrays(v: &Value, path: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    match v {
        Value::Array(a) => {
            let point = a.len() <= 3 && a.iter().all(|x| x.is_number());
            if !point && !a.is_empty() && path.len() < 5 {
                out.push(path.clone());
            }
            if path.len() < 4 {
                for (i, x) in a.iter().take(2).enumerate() {
                    path.push(i.to_string());
                    arrays(x, path, out);
                    path.pop();
                }
            }
        }
        Value::Object(m) => {
            for (k, x) in m {
                path.push(k.clone());
                arrays(x, path, out);
                path.pop();
            }
        }
        _ => {}
    }
}

fn at<'a>(v: &'a mut Value, path: &[String]) -> &'a mut Value {
    let mut cur = v;
    for k in path {
        cur = match cur {
            Value::Array(a) => &mut a[k.parse::<usize>().unwrap()],
            Value::Object(m) => m.get_mut(k).unwrap(),
            _ => unreachable!(),
        };
    }
    cur
}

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

/// A copy of `p` with one array damaged.
fn variant(p: &Project, tag: &str, file: &Path, path: &[String], damage: Damage) -> Project {
    let root = civil_engine::test_support::TempDir::new(tag);
    let dir = root.path().join(&p.name);
    copy_dir(&p.dir, &dir);
    let f = dir.join(file);
    let mut v: Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
    if let Value::Array(a) = at(&mut v, path) {
        match damage {
            Damage::Empty => a.clear(),
            Damage::One => a.truncate(1),
            Damage::Doubled => {
                let first = a[0].clone();
                a.insert(0, first);
            }
        }
    }
    std::fs::write(&f, serde_json::to_vec_pretty(&v).unwrap()).unwrap();
    Project::open(root.path(), &p.name).unwrap()
}

/// The dialogs hunt's project plus what typed commands make: a curved
/// alignment with superelevation and rail cant, labels, sample lines,
/// section views, surface labels.
fn rich_project(tag: &str) -> Project {
    use civil_engine::alignment::build::{from_pis, Pi};
    let p = project(tag);
    let mut curvy = Pi::new(civil_engine::Point::new(200.0, 0.0), Some(80.0));
    curvy.spiral_in = 30.0;
    curvy.spiral_out = 30.0;
    let pis = [Pi::new(civil_engine::Point::new(0.0, 0.0), None), curvy, Pi::new(civil_engine::Point::new(200.0, 200.0), None)];
    p.save_alignment(&civil_engine::alignment::data::AlignmentData { name: Some("Curvy".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    for line in [
        "RD_SUPERELEV Curvy",
        "RD_RAILCANT Curvy",
        "RD_ALIGNLABELS ALIGN=Curvy",
        "RD_STAOFFLABEL Curvy AT=50,10;120,-4",
        "RD_SURFLABEL EG SPOT AT=10,10;50,60",
        "RD_SAMPLELINES NAME=SL INC=25 LEFT=20 RIGHT=20 Main Road",
        "RD_SAMPLELINES NAME=SC INC=25 LEFT=20 RIGHT=20 Curvy",
        "RD_SECTIONVIEWS Main Road GROUP=SL",
        "RD_PROFVIEWSTYLE Main Road TITLE=Test",
        "RD_VOLUMES Main Road GROUP=SL CORRIDOR=Main Corr SURF=EG",
        "RD_CORRIDOR Curvy PROFILE=Design ASSEMBLY=Road NAME=Curvy Corr",
    ] {
        let mut host = TestHost::new();
        with_config(&p, || dispatch(&mut host, line));
    }
    p
}

#[test]
fn the_rich_project_has_the_files_the_sweep_needs() {
    let p = rich_project("hunt51-rich");
    let mut files = Vec::new();
    json_files(&p.dir, &p.dir, &mut files);
    files.sort();
    eprintln!("{}", files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join("\n"));
    super::dialogs_hunt::discard(&p);
}

/// Run every registered command bare on `p`, and each dialog it opens
/// answered with the defaults and with blanks.
fn exercise(p: &Project, label: &str, commands: &std::collections::BTreeSet<String>, failures: &mut Vec<String>) {
    for cmd in commands {
        *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = (format!("{label}: {cmd}"), Some(std::time::Instant::now()));
        if let Some(at) = guarded(|| {
            let mut host = TestHost::new();
            with_config(p, || dispatch(&mut host, cmd));
        }) {
            failures.push(format!("{label}: {cmd} bare: {at}"));
            continue;
        }
        for (mode, blank) in [("defaults", false), ("blank", true)] {
            let mut started = Vec::new();
            if guarded(|| started = opened(p, cmd)).is_some() {
                continue;
            }
            for mut c in started {
                let Some(def) = c.modal_dialog() else { continue };
                let mut line = None;
                if let Some(at) = guarded(|| {
                    let values = if blank { blanked(&def) } else { defaults(&def) };
                    if let CommandStep::Dispatch(l) = c.on_dialog_response(DialogResponse::Submitted(values)) {
                        line = Some(l);
                    }
                }) {
                    failures.push(format!("{label}: {cmd} dialog OK ({mode}): {at}"));
                    continue;
                }
                if let Some(l) = line {
                    if let Some(at) = guarded(|| {
                        let mut host = TestHost::new();
                        with_config(p, || dispatch(&mut host, &l));
                    }) {
                        failures.push(format!("{label}: {cmd} dialog OK ({mode}) then `{l}`: {at}"));
                    }
                }
            }
        }
    }
}

/// What is running and since when; the watchdog reports a case that hangs.
static CURRENT: Mutex<(String, Option<std::time::Instant>)> = Mutex::new((String::new(), None));

fn start_watchdog() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::thread::spawn(|| loop {
            std::thread::sleep(std::time::Duration::from_secs(2));
            let (what, since) = CURRENT.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if !what.is_empty() && since.is_some_and(|s| s.elapsed().as_secs() > 30) {
                eprintln!("HANG (30 s): {what}");
                std::process::exit(99);
            }
        });
    });
}

#[test]
fn no_command_panics_on_a_damaged_project() {
    start_watchdog();
    let base = rich_project("hunt51-base");
    let mut files = Vec::new();
    json_files(&base.dir, &base.dir, &mut files);
    // Not the copies the version history keeps (`history/<id>/files/…`):
    // since every command that changes the project is a save, the rich
    // project's set-up lines leave a copy of each file they wrote. Only
    // Take Back a Save reads a copy, and it writes it back byte for
    // byte; damaging them would run the whole sweep again for each copy.
    // The saves' manifests stay in the sweep.
    files.retain(|f| {
        let parts: Vec<_> = f.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        !(parts.first().is_some_and(|p| p == "history") && parts.get(2).is_some_and(|p| p == "files"))
    });
    files.sort();
    let commands = registered();
    let mut failures: Vec<String> = Vec::new();
    let mut cases = 0;
    let only = std::env::var("H51_ONLY").ok();
    for file in &files {
        let v: Value = match serde_json::from_slice(&std::fs::read(base.dir.join(file)).unwrap()) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let mut paths = Vec::new();
        arrays(&v, &mut Vec::new(), &mut paths);
        for path in paths {
            for damage in [Damage::Empty, Damage::One, Damage::Doubled] {
                let label = format!("{} /{} {:?}", file.display(), path.join("/"), damage);
                if only.as_deref().is_some_and(|o| !label.contains(o)) {
                    continue;
                }
                cases += 1;
                let p = variant(&base, "hunt51-var", file, &path, damage);
                exercise(&p, &label, &commands, &mut failures);
                super::dialogs_hunt::discard(&p);
            }
        }
    }
    // Nothing is running any more: without this the watchdog reads the
    // last command's start as a hang while the test winds down (about
    // 30 s on a busy machine) or while other tests of the binary go on.
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = (String::new(), None);
    super::dialogs_hunt::discard(&base);
    eprintln!("hunt 51: {cases} damaged copies, {} commands each", commands.len());
    failures.sort();
    failures.dedup();
    assert!(failures.is_empty(), "{} panics:\n{}", failures.len(), failures.join("\n"));
}

/// Paths of every number, not inside a point (an array of three numbers).
fn numbers(v: &Value, path: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    match v {
        Value::Number(_) => out.push(path.clone()),
        Value::Array(a) => {
            if a.len() <= 3 && a.iter().all(|x| x.is_number()) {
                return;
            }
            if path.len() < 5 {
                for (i, x) in a.iter().take(2).enumerate() {
                    path.push(i.to_string());
                    numbers(x, path, out);
                    path.pop();
                }
            }
        }
        Value::Object(m) => {
            for (k, x) in m {
                path.push(k.clone());
                numbers(x, path, out);
                path.pop();
            }
        }
        _ => {}
    }
}

/// Every number in every file set to 0, then to -1, one at a time: a zero
/// radius, step, spacing or width, a negative one. A hang counts too.
/// Slow (minutes), so run on demand: `cargo test -- --ignored zero_and_negative`.
#[test]
#[ignore]
fn no_command_panics_or_hangs_on_a_zero_or_negative_number() {
    start_watchdog();
    let base = rich_project("hunt51-num");
    let mut files = Vec::new();
    json_files(&base.dir, &base.dir, &mut files);
    files.sort();
    let commands = registered();
    let mut failures: Vec<String> = Vec::new();
    let only = std::env::var("H51_ONLY").ok();
    let mut cases = 0;
    for file in &files {
        let Ok(v) = serde_json::from_slice::<Value>(&std::fs::read(base.dir.join(file)).unwrap()) else { continue };
        let mut paths = Vec::new();
        numbers(&v, &mut Vec::new(), &mut paths);
        for path in paths {
            for value in [0.0, -1.0] {
                let label = format!("{} /{} = {}", file.display(), path.join("/"), value);
                if only.as_deref().is_some_and(|o| !label.contains(o)) {
                    continue;
                }
                cases += 1;
                let root = civil_engine::test_support::TempDir::new("hunt51-numvar");
                let dir = root.path().join(&base.name);
                copy_dir(&base.dir, &dir);
                let f = dir.join(file);
                let mut doc: Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
                *at(&mut doc, &path) = serde_json::json!(value);
                std::fs::write(&f, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
                let p = Project::open(root.path(), &base.name).unwrap();
                exercise(&p, &label, &commands, &mut failures);
                super::dialogs_hunt::discard(&p);
            }
        }
    }
    super::dialogs_hunt::discard(&base);
    eprintln!("hunt 51: {cases} number variants");
    failures.sort();
    failures.dedup();
    assert!(failures.is_empty(), "{} panics:\n{}", failures.len(), failures.join("\n"));
}

/// Odd typed arguments on every command: empty values, zero and negative
/// steps, a range backwards, a list with nothing in it, a missing handle.
#[test]
fn no_command_panics_or_hangs_on_odd_arguments() {
    start_watchdog();
    let base = rich_project("hunt51-args");
    let args = [
        " ", "zzq", "=", "A=", "AT=", "AT=;", "AT=1", "AT=1,2;3", "AT=nan,nan", "LIST", "DEL=", "DEL=*", "DEL=0", "STEP=0", "INC=0", "INC=-5",
        "FREQ=0", "LEFT=0 RIGHT=0", "NAME=", "Main Road FROM=5 TO=1", "Main Road FROM=1e308 TO=-1e308", "SPEED=0", "#zz", "#0", "Curvy INC=0",
        "Main Road STEP=0", "Main Road OFFSET=0", "Main Road FREQ=1e-9", "Main Road INC=1e-9", "EG ALL", "EG DEL=*", "Main Road PROFILE= ASSEMBLY=",
    ];
    let mut failures = Vec::new();
    for cmd in registered() {
        // Its own copy: a delete or a rename must not change what the next
        // command sees.
        let root = civil_engine::test_support::TempDir::new("hunt51-argcopy");
        copy_dir(&base.dir, &root.path().join(&base.name));
        let p = Project::open(root.path(), &base.name).unwrap();
        for a in args {
            let line = format!("{cmd} {a}");
            *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = (line.clone(), Some(std::time::Instant::now()));
            // A command that wrote to the project would change what the next
            // one sees; that is what a user does too.
            if let Some(at) = guarded(|| {
                let mut host = TestHost::new();
                with_config(&p, || dispatch(&mut host, &line));
            }) {
                failures.push(format!("`{line}`: {at}"));
            }
        }
        super::dialogs_hunt::discard(&p);
    }
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = (String::new(), None);
    super::dialogs_hunt::discard(&base);
    failures.sort();
    assert!(failures.is_empty(), "{} panics:\n{}", failures.len(), failures.join("\n"));
}
