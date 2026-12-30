// SPDX-License-Identifier: GPL-3.0-or-later
//! What a corridor remembers about the saves that touched it: whether it
//! rebuilds after a save, and whether it is out of date.
//!
//! Kept beside the corridor's own file, not in it: `corridor-state/<name>.json`
//! under the project folder. A corridor with no file here rebuilds after a
//! save and is up to date.
//!
//! A save that touches a corridor's alignment, profile or targets marks the
//! corridor out of date ([`mark_out_of_date`], called by
//! [`crate::save_review::apply`]), whether or not it will rebuild. The mark is
//! cleared only by a rebuild ([`clear_out_of_date`]): the OCS history watcher
//! rebuilds the ticked ones while a drawing is open; with OCS closed, or a
//! rebuild failed, or the tick off, the mark stays and the Civil-OCS panel
//! shows it. Nothing is lost silently.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::names::file_stem;

/// One corridor's state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CorridorState {
    /// The corridor's name, in its spelling.
    #[serde(default)]
    pub name: String,
    /// Rebuild the corridor after a save that touches it. On by default.
    #[serde(default = "yes")]
    pub rebuild_after_save: bool,
    /// Why the corridor is out of date, or `None` when it is up to date.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_of_date: Option<String>,
}

fn yes() -> bool {
    true
}

impl CorridorState {
    fn new(name: &str) -> Self {
        Self { name: name.to_owned(), rebuild_after_save: true, out_of_date: None }
    }
}

fn path(dir: &Path, name: &str) -> PathBuf {
    dir.join("corridor-state").join(format!("{}.json", file_stem(name)))
}

/// The state of corridor `name` in project folder `dir`; the default when it
/// has no file or the file can't be read.
pub fn read(dir: &Path, name: &str) -> CorridorState {
    crate::damaged::read::<CorridorState>(&path(dir, name))
        .map(|s| CorridorState { name: name.to_owned(), ..s })
        .unwrap_or_else(|| CorridorState::new(name))
}

fn write(dir: &Path, s: &CorridorState) -> Result<(), String> {
    let p = path(dir, &s.name);
    // The default state needs no file.
    if s.rebuild_after_save && s.out_of_date.is_none() {
        return match crate::history::remove_file(&p) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("Cannot write {}: {e}", p.display())),
        };
    }
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("Cannot create {}: {e}", d.display()))?;
    }
    let text = crate::finite::json(s, true, &p.display().to_string())?;
    crate::project::write_atomic(&p, text)
}

/// Move corridor `old`'s state to the name `new`. A default state has no
/// file, so there is nothing to move.
pub fn rename(dir: &Path, old: &str, new: &str) -> Result<(), String> {
    let from = path(dir, old);
    if !from.exists() {
        return Ok(());
    }
    let s = CorridorState { name: new.to_owned(), ..read(dir, old) };
    write(dir, &s)?;
    if from != path(dir, new) {
        match crate::history::remove_file(&from) {
            Ok(()) => {}
            // A change of case on a case-insensitive disk wrote it in place.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Cannot remove {}: {e}", from.display())),
        }
    }
    Ok(())
}

/// Set corridor `name`'s "Rebuild after save" tick.
pub fn set_rebuild_after_save(dir: &Path, name: &str, on: bool) -> Result<(), String> {
    let mut s = read(dir, name);
    if s.rebuild_after_save == on {
        return Ok(());
    }
    s.rebuild_after_save = on;
    write(dir, &s)
}

/// Mark corridor `name` out of date for `reason`. Keeps an earlier reason's
/// place: the newest reason replaces it.
pub fn mark_out_of_date(dir: &Path, name: &str, reason: &str) -> Result<(), String> {
    let mut s = read(dir, name);
    if s.out_of_date.as_deref() == Some(reason) {
        return Ok(());
    }
    s.out_of_date = Some(reason.to_owned());
    write(dir, &s)
}

/// Mark corridor `name` out of date for `reason` unless it already is: the
/// older reason stays. For a Restore, which adds nothing the user has to
/// fix: what made the corridor out of date first is still what to look at
/// (hunt 5: `Restore of <save>` replaced `Rebuild failed: <why>`).
pub fn mark_out_of_date_keeping(dir: &Path, name: &str, reason: &str) -> Result<(), String> {
    let mut s = read(dir, name);
    if s.out_of_date.is_some() {
        return Ok(());
    }
    s.out_of_date = Some(reason.to_owned());
    write(dir, &s)
}

/// Mark corridor `name` up to date: a rebuild just succeeded.
pub fn clear_out_of_date(dir: &Path, name: &str) -> Result<(), String> {
    let mut s = read(dir, name);
    if s.out_of_date.is_none() {
        return Ok(());
    }
    s.out_of_date = None;
    write(dir, &s)
}

/// Every corridor with a state file that says it is out of date, by name.
pub fn out_of_date(dir: &Path) -> Vec<CorridorState> {
    let mut out: Vec<CorridorState> = crate::names::sorted_paths(&dir.join("corridor-state"))
        .into_iter()
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| serde_json::from_str::<CorridorState>(&std::fs::read_to_string(p).ok()?).ok())
        .filter(|s| s.out_of_date.is_some() && !s.name.is_empty())
        .collect();
    out.sort_by_key(|s| s.name.to_lowercase());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn names_that_tie_ignoring_case_come_back_in_file_name_order_every_time() {
        // 40 files, names that tie when lowercased; the reason says which
        // file each came from. Filesystem order is not name order here.
        let t = TempDir::new("cstate-tie");
        let folder = t.path().join("corridor-state");
        std::fs::create_dir_all(&folder).unwrap();
        for i in 0..40 {
            let name = if i % 2 == 0 { "Main" } else { "main" };
            let state = format!(r#"{{"name":"{name}","outOfDate":"f{i:02}"}}"#);
            std::fs::write(folder.join(format!("f{i:02}.json")), state).unwrap();
        }
        let reasons: Vec<String> = out_of_date(t.path()).into_iter().map(|s| s.out_of_date.unwrap()).collect();
        let want: Vec<String> = (0..40).map(|i| format!("f{i:02}")).collect();
        assert_eq!(reasons, want);
    }

    #[test]
    fn a_corridor_with_no_file_rebuilds_and_is_up_to_date() {
        let t = TempDir::new("cstate-default");
        let s = read(t.path(), "Main Road");
        assert!(s.rebuild_after_save);
        assert_eq!(s.out_of_date, None);
        assert!(out_of_date(t.path()).is_empty());
    }

    #[test]
    fn the_tick_and_the_mark_persist_and_clear() {
        let t = TempDir::new("cstate-roundtrip");
        set_rebuild_after_save(t.path(), "Main Road", false).unwrap();
        mark_out_of_date(t.path(), "Main Road", "Alignment 'Main' was saved").unwrap();
        let s = read(t.path(), "Main Road");
        assert!(!s.rebuild_after_save, "the tick is kept");
        assert_eq!(s.out_of_date.as_deref(), Some("Alignment 'Main' was saved"));
        assert_eq!(out_of_date(t.path()).len(), 1);
        assert_eq!(out_of_date(t.path())[0].name, "Main Road");

        clear_out_of_date(t.path(), "Main Road").unwrap();
        let s = read(t.path(), "Main Road");
        assert!(!s.rebuild_after_save, "a rebuild keeps the tick");
        assert_eq!(s.out_of_date, None);
        assert!(out_of_date(t.path()).is_empty());

        // Back to the default: no file left.
        set_rebuild_after_save(t.path(), "Main Road", true).unwrap();
        assert!(!path(t.path(), "Main Road").exists());
    }
}
