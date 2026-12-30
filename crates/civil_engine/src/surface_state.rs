// SPDX-License-Identifier: GPL-3.0-or-later
//! What a surface remembers about the point changes that touched it:
//! whether it rebuilds by itself when its points change, and whether it is
//! out of date. The surface side of [`crate::corridor_state`], kept the same
//! way: `surface-state/<name>.json` under the project folder, and a surface
//! with no file rebuilds automatically and is up to date.
//!
//! A point command that touches a surface's points marks the surface out of
//! date ([`mark_out_of_date`]), whether or not it will rebuild. The mark is
//! cleared only by a rebuild ([`clear_out_of_date`]): the plugin rebuilds
//! the ones set to rebuild automatically in the same command, and the rest
//! stay marked until `RD_REBUILD` or `RD_SURFREBUILD`, so the Civil-OCS
//! panel shows them. Nothing is lost silently.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::names::file_stem;

/// One surface's state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceState {
    /// The surface's name, in its spelling.
    #[serde(default)]
    pub name: String,
    /// Rebuild the surface when its points change. On by default.
    #[serde(default = "yes")]
    pub auto_rebuild: bool,
    /// Why the surface is out of date, or `None` when it is up to date.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_of_date: Option<String>,
}

fn yes() -> bool {
    true
}

impl SurfaceState {
    fn new(name: &str) -> Self {
        Self { name: name.to_owned(), auto_rebuild: true, out_of_date: None }
    }
}

const DIR: &str = "surface-state";

fn path(dir: &Path, name: &str) -> PathBuf {
    dir.join(DIR).join(format!("{}.json", file_stem(name)))
}

/// The state of surface `name` in project folder `dir`; the default when it
/// has no file or the file can't be read.
pub fn read(dir: &Path, name: &str) -> SurfaceState {
    crate::damaged::read::<SurfaceState>(&path(dir, name))
        .map(|s| SurfaceState { name: name.to_owned(), ..s })
        .unwrap_or_else(|| SurfaceState::new(name))
}

fn write(dir: &Path, s: &SurfaceState) -> Result<(), String> {
    let p = path(dir, &s.name);
    // The default state needs no file.
    if s.auto_rebuild && s.out_of_date.is_none() {
        return remove(dir, &s.name);
    }
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("Cannot create {}: {e}", d.display()))?;
    }
    let text = crate::finite::json(s, true, &p.display().to_string())?;
    crate::project::write_atomic(&p, text)
}

/// Drop surface `name`'s state file (a deleted surface, or one back at the
/// default). No file is fine.
pub fn remove(dir: &Path, name: &str) -> Result<(), String> {
    let p = path(dir, name);
    match crate::history::remove_file(&p) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Cannot remove {}: {e}", p.display())),
    }
}

/// Move surface `old`'s state to the name `new`. A default state has no
/// file, so there is nothing to move.
pub fn rename(dir: &Path, old: &str, new: &str) -> Result<(), String> {
    let from = path(dir, old);
    if !from.exists() {
        return Ok(());
    }
    let s = SurfaceState { name: new.to_owned(), ..read(dir, old) };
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

/// Set whether surface `name` rebuilds by itself when its points change.
pub fn set_auto_rebuild(dir: &Path, name: &str, on: bool) -> Result<(), String> {
    let mut s = read(dir, name);
    if s.auto_rebuild == on {
        return Ok(());
    }
    s.auto_rebuild = on;
    write(dir, &s)
}

/// Mark surface `name` out of date for `reason`. The newest reason replaces
/// an earlier one.
pub fn mark_out_of_date(dir: &Path, name: &str, reason: &str) -> Result<(), String> {
    let mut s = read(dir, name);
    if s.out_of_date.as_deref() == Some(reason) {
        return Ok(());
    }
    s.out_of_date = Some(reason.to_owned());
    write(dir, &s)
}

/// Mark surface `name` up to date: a rebuild just succeeded.
pub fn clear_out_of_date(dir: &Path, name: &str) -> Result<(), String> {
    let mut s = read(dir, name);
    if s.out_of_date.is_none() {
        return Ok(());
    }
    s.out_of_date = None;
    write(dir, &s)
}

/// Every surface with a state file that says it is out of date, by name.
pub fn out_of_date(dir: &Path) -> Vec<SurfaceState> {
    let mut out: Vec<SurfaceState> = crate::names::sorted_paths(&dir.join(DIR))
        .into_iter()
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| serde_json::from_str::<SurfaceState>(&std::fs::read_to_string(p).ok()?).ok())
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
    fn a_surface_with_no_file_rebuilds_by_itself_and_is_up_to_date() {
        let t = TempDir::new("sstate-default");
        let s = read(t.path(), "EG");
        assert!(s.auto_rebuild);
        assert_eq!(s.out_of_date, None);
        assert!(out_of_date(t.path()).is_empty());
    }

    #[test]
    fn the_setting_and_the_mark_persist_clear_and_rename() {
        let t = TempDir::new("sstate-roundtrip");
        set_auto_rebuild(t.path(), "EG", false).unwrap();
        mark_out_of_date(t.path(), "EG", "Points changed").unwrap();
        let s = read(t.path(), "EG");
        assert!(!s.auto_rebuild, "the setting is kept");
        assert_eq!(s.out_of_date.as_deref(), Some("Points changed"));
        assert_eq!(out_of_date(t.path()).len(), 1);
        assert_eq!(out_of_date(t.path())[0].name, "EG");

        rename(t.path(), "EG", "Ground").unwrap();
        assert!(!path(t.path(), "EG").exists());
        assert_eq!(read(t.path(), "Ground").out_of_date.as_deref(), Some("Points changed"));
        assert!(!read(t.path(), "Ground").auto_rebuild);

        clear_out_of_date(t.path(), "Ground").unwrap();
        let s = read(t.path(), "Ground");
        assert!(!s.auto_rebuild, "a rebuild keeps the setting");
        assert_eq!(s.out_of_date, None);
        assert!(out_of_date(t.path()).is_empty());

        // Back to the default: no file left.
        set_auto_rebuild(t.path(), "Ground", true).unwrap();
        assert!(!path(t.path(), "Ground").exists());
        remove(t.path(), "Ground").unwrap();
    }
}
