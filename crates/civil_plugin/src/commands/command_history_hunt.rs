// SPDX-License-Identifier: GPL-3.0-or-later
//! Version history for every command that changes project data (user,
//! 2026-12-02). Hunt 3 found that Create Surface, the pipe and water
//! networks, parcels, traverses, river models, the placed views and tables
//! and more made no save: nothing to restore after them.
//!
//! The history is now kept where the files are written
//! (`civil_engine::history::command`), so these tests hold three things:
//!
//! 1. [`every_scripted_command_that_changes_the_project_is_one_restorable_save`]
//!    runs a job line by line. A line that changed a project file must
//!    have made exactly one save, holding every file it changed, under a
//!    plain name, and `RD_RESTORE LAST` must put the project back byte for
//!    byte. A line that changed nothing must have made none.
//! 2. [`every_command_is_scripted_or_listed`]: every registered command is
//!    in that script, or on one of two commented lists: the commands that
//!    write no project data, and the writers the script cannot run here.
//! 3. [`no_writer_goes_past_the_history`]: outside the tests, no source
//!    file writes, removes or renames a file with a bare `std::fs` call,
//!    except in the files listed there with the reason.

use super::dialogs_hunt::{discard, dispatch, project, registered};
use super::profiles_hunt::{with_config, TestHost};
use crate::project::Project;
use civil_engine::history;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Every project data file (what the history keeps) and its bytes.
fn data(p: &Project) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = e.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else if let Ok(bytes) = std::fs::read(&path) {
                let rel = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                if history::command::is_project_data(&rel) {
                    out.insert(rel, bytes);
                }
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(&p.dir, &p.dir, &mut out);
    out
}

/// The files that differ between two [`data`] states.
fn differing(a: &BTreeMap<String, Vec<u8>>, b: &BTreeMap<String, Vec<u8>>) -> BTreeSet<String> {
    a.keys().chain(b.keys()).filter(|k| a.get(*k) != b.get(*k)).cloned().collect()
}

include!("command_history_script.rs");

/// The verb of a script line.
fn verb(line: &str) -> &str {
    line.split_whitespace().next().unwrap_or_default()
}

#[test]
fn every_scripted_command_that_changes_the_project_is_one_restorable_save() {
    let p = project("command-history");
    let mut host = TestHost::new();
    let mut problems: Vec<String> = Vec::new();
    let mut wrote: BTreeSet<&str> = BTreeSet::new();
    let show = std::env::var_os("CIVIL_HISTORY_SHOW").is_some();
    for line in SCRIPT {
        let before = data(&p);
        // By id, not by count: the history keeps the last 20 saves of a
        // set of files, so the count stops growing.
        let saves: BTreeSet<String> = history::save_ids(&p.core()).into_iter().collect();
        host.errors.clear();
        with_config(&p, || dispatch(&mut host, line));
        if !host.errors.is_empty() {
            problems.push(format!("{line}: refused, the script is out of date: {:?}", host.errors));
            continue;
        }
        let after = data(&p);
        let changed = differing(&before, &after);
        let all = history::saves(&p.core());
        let made = all.iter().filter(|s| !saves.contains(&s.id)).count();
        if show {
            eprintln!("{line}\n    changed {changed:?}\n    saves {:?}", all.iter().take(made).map(|s| &s.label).collect::<Vec<_>>());
        }
        if changed.is_empty() {
            if made != 0 {
                problems.push(format!("{line}: changed no project file but made the save '{}' {:?}", all[0].label, all[0].files));
            }
            continue;
        }
        wrote.insert(verb(line));
        if made != 1 {
            problems.push(format!("{line}: changed {changed:?} and made {made} saves, not one: {:?}", all.iter().take(made).map(|s| &s.label).collect::<Vec<_>>()));
            continue;
        }
        let save = &all[0];
        let held: BTreeSet<&str> = save.files.iter().map(|f| f.path.as_str()).collect();
        let missing: Vec<&String> = changed.iter().filter(|c| !held.contains(c.as_str())).collect();
        if !missing.is_empty() {
            problems.push(format!("{line}: the save '{}' does not hold {missing:?}", save.label));
        }
        // As the Restore list shows it (a command's own save may carry
        // the command, which the list reads as its button).
        let label = super::undo_cmd(&save.label);
        if label.contains("RD_") || label == "Command" || label == "Save" {
            problems.push(format!("{line}: the save is labelled '{}', not as its button reads", save.label));
        }
        // Restore puts the project back, and restoring the restore brings
        // the command's change again.
        host.errors.clear();
        with_config(&p, || dispatch(&mut host, "RD_RESTORE LAST"));
        let back = differing(&before, &data(&p));
        if !host.errors.is_empty() || !back.is_empty() {
            problems.push(format!("{line}: Restore left {back:?} changed {:?}", host.errors));
        }
        host.errors.clear();
        with_config(&p, || dispatch(&mut host, "RD_RESTORE LAST"));
        let again = differing(&after, &data(&p));
        if !host.errors.is_empty() || !again.is_empty() {
            problems.push(format!("{line}: restoring the Restore left {again:?} other than the command made them {:?}", host.errors));
        }
    }
    // What the user named (hunt 3, open decision 1) is all in the walk.
    for named in NAMED_BY_THE_USER {
        if !wrote.contains(named) {
            problems.push(format!("{named}: the script has no line of it that changes the project"));
        }
    }
    // A command of the walk either changed the project on some line, or
    // is on the list of those that write no project data; never both.
    let walked: BTreeSet<&str> = SCRIPT.iter().map(|l| verb(l)).collect();
    for cmd in &walked {
        let pure = WRITE_NOTHING.contains(cmd) || cmd.starts_with("RD_RPT");
        if pure && wrote.contains(cmd) {
            problems.push(format!("{cmd} is listed as writing no project data, and a line of it did"));
        }
        if !pure && !wrote.contains(cmd) {
            problems.push(format!("{cmd}: no line of it changed the project; give it one that does, or list it in WRITE_NOTHING"));
        }
    }
    for cmd in WRITE_NOTHING {
        if !walked.contains(cmd) {
            problems.push(format!("{cmd} is listed as writing no project data and the walk has no line of it to show that"));
        }
    }
    discard(&p);
    assert!(problems.is_empty(), "{} problems:\n{}", problems.len(), problems.join("\n"));
}

#[test]
fn every_command_is_scripted_or_listed() {
    let scripted: BTreeSet<&str> = SCRIPT.iter().map(|l| verb(l)).collect();
    let mut loose = Vec::new();
    for cmd in registered() {
        // Take Back a Save is run after every line of the walk.
        let places = [scripted.contains(cmd.as_str()) || cmd == "RD_RESTORE", WRITE_NOTHING.contains(&cmd.as_str()) || cmd.starts_with("RD_RPT"), NOT_WALKED.iter().any(|(c, _)| *c == cmd)];
        if places.iter().filter(|x| **x).count() == 0 {
            loose.push(cmd);
        }
    }
    assert!(loose.is_empty(), "neither in the script nor on a list: {}", loose.join(" "));
    let all = registered();
    for c in WRITE_NOTHING.iter().chain(NOT_WALKED.iter().map(|(c, _)| c)) {
        assert!(all.contains(*c), "{c} is on a list and is no command");
    }
}

/// Source files that may call `std::fs` to write, remove or rename
/// directly, and why the history need not see it.
const BARE_WRITERS: &[(&str, &str)] = &[
    ("civil_engine/src/history.rs", "the history itself"),
    ("civil_engine/src/history/command.rs", "the history itself"),
    ("civil_engine/src/project.rs", "write_atomic's own temporary file"),
    ("civil_engine/src/section_live.rs", "the live channel to the editor window (.civil-live/)"),
    ("civil_engine/src/region_live.rs", "the live channel to the editor window (.civil-live/)"),
    ("civil_engine/src/composer_import.rs", "request and reply files between the plugin and the Composer"),
    ("civil_engine/src/damaged.rs", "the copy kept of a damaged file"),
    ("civil_engine/src/test_support.rs", "test fixtures"),
];

#[test]
fn no_writer_goes_past_the_history() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
    fn sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let path = e.path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|x| x == "rs") {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    sources(&crates.join("civil_engine/src"), &mut files);
    sources(&crates.join("civil_plugin/src"), &mut files);
    let mut found = Vec::new();
    let mut hooked = 0;
    for f in files {
        let rel = f.strip_prefix(&crates).unwrap().to_string_lossy().replace('\\', "/");
        let name = f.file_name().unwrap().to_string_lossy().to_string();
        if name.ends_with("_hunt.rs") || name.ends_with("_tests.rs") || name.starts_with("tests") || name.starts_with("copies_hunt") || name.ends_with("_e2e.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap();
        hooked += ["history::write(", "history::remove_file(", "history::rename(", "history::about_to_write("].iter().map(|c| text.matches(c).count()).sum::<usize>();
        if BARE_WRITERS.iter().any(|(b, _)| *b == rel) {
            continue;
        }
        // The file's own tests (fixtures) start at its test module.
        let code = text.split("#[cfg(test)]\nmod ").next().unwrap().split("#[cfg(test)]\npub(crate) mod ").next().unwrap();
        for (n, line) in code.lines().enumerate() {
            let l = line.trim_start();
            if l.starts_with("//") {
                continue;
            }
            let bare = ["fs::write(", "fs::remove_file(", "fs::rename(", "fs::remove_dir_all(", "fs::copy(", "File::create("].iter().any(|c| l.contains(c));
            // A writer outside the project folder says so on its line.
            if bare && !l.contains("// not project data") {
                found.push(format!("{rel}:{}: {}", n + 1, l));
            }
        }
    }
    assert!(found.is_empty(), "{} bare writes: use civil_engine::project::write_atomic or civil_engine::history::{{remove_file, rename}}, so Restore can take the change back, or end the line with `// not project data: <what it is>`:\n{}", found.len(), found.join("\n"));
    assert!(hooked >= 60, "only {hooked} history-aware writers found: the scan lost its call sites");
}
