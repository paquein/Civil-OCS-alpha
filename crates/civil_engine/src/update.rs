// SPDX-License-Identifier: GPL-3.0-or-later
//! The one update model (Civil 3D's: objects go out of date, and each
//! rebuilds by itself or waits for Rebuild).
//!
//! What depends on what is read by [`crate::dependents`]. This module adds
//! the policy and the report:
//!
//! - **policy**: a change marks every dependent out of date first, so a
//!   failed rebuild never hides the fact; then the ones set to rebuild
//!   automatically ([`crate::surface_state::SurfaceState::auto_rebuild`],
//!   [`crate::corridor_state::CorridorState::rebuild_after_save`]) are the
//!   ones to rebuild now, and the rest stay marked ([`Split`]);
//! - **report**: whoever executes the rebuilds (the plugin, in a command or
//!   on its worker) records what it did in a [`Summary`], and
//!   [`Summary::line`] is the one line every edit ends with, in one format:
//!   `Updated: surface EG, profile EG (Main), corridor Main Road (+1 surface),
//!   34 section views; out of date: corridor Side Road (rebuild after save
//!   off); failed: …`.
//!
//! Headless: reads and writes the state files, never the drawing.

use std::path::Path;

use crate::{corridor_state, surface_state};

/// A kind of project object the summary names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Surface,
    Grading,
    Profile,
    ProfileView,
    Corridor,
    /// Section views, counted ("34 section views") rather than named.
    SectionViews,
    /// Volume tables drawn in the drawing, counted.
    VolumeTables,
    /// Mass haul views (`RD_MASSHAUL`), named.
    MassHaul,
    /// View frame groups (`RD_VIEWFRAMES`), named.
    ViewFrames,
    /// Sample line groups redrawn, counted.
    SampleLines,
    Alignment,
    Offset,
    /// Intersections (`RD_INTERSECTION`), named.
    Intersection,
    /// Cul-de-sacs (`RD_CULDESAC`), named.
    CulDeSac,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Kind::Surface => "surface",
            Kind::Grading => "grading",
            Kind::Profile => "profile",
            Kind::ProfileView => "profile view",
            Kind::Corridor => "corridor",
            Kind::SectionViews => "section view",
            Kind::VolumeTables => "volume table",
            Kind::MassHaul => "mass haul view",
            Kind::ViewFrames => "view frame group",
            Kind::SampleLines => "sample line group",
            Kind::Alignment => "alignment",
            Kind::Offset => "offset",
            Kind::Intersection => "intersection",
            Kind::CulDeSac => "cul-de-sac",
        }
    }

    /// Kinds that are counted in the line, not named.
    fn counted(self) -> bool {
        matches!(self, Kind::SectionViews | Kind::VolumeTables | Kind::SampleLines)
    }
}

/// One named thing in the summary, with why for the ones not updated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub kind: Kind,
    /// The name as the user knows it; may carry a detail in parentheses
    /// (`Main Road (+1 surface)`).
    pub name: String,
    /// Why it is out of date or failed; empty for an updated item.
    pub why: String,
}

/// What an edit updated, left out of date, or failed to rebuild.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub updated: Vec<Item>,
    pub out_of_date: Vec<Item>,
    pub failed: Vec<Item>,
}

impl Summary {
    /// Record `name` of `kind` as updated. A counted kind adds one to its
    /// count; a named kind recorded twice is listed once.
    pub fn updated(&mut self, kind: Kind, name: impl Into<String>) {
        let name = name.into();
        if !kind.counted() && self.updated.iter().any(|i| i.kind == kind && i.name.eq_ignore_ascii_case(&name)) {
            return;
        }
        self.updated.push(Item { kind, name, why: String::new() });
    }

    /// Record `name` of `kind` as left out of date, with why.
    pub fn out_of_date(&mut self, kind: Kind, name: impl Into<String>, why: impl Into<String>) {
        let (name, why) = (name.into(), why.into());
        if self.out_of_date.iter().any(|i| i.kind == kind && i.name.eq_ignore_ascii_case(&name)) {
            return;
        }
        self.out_of_date.push(Item { kind, name, why });
    }

    /// Record `name` of `kind` as failed to rebuild, with why. It is out of
    /// date too, but listed once, under failed.
    pub fn failed(&mut self, kind: Kind, name: impl Into<String>, why: impl Into<String>) {
        let (name, why) = (name.into(), why.into());
        self.out_of_date.retain(|i| !(i.kind == kind && i.name.eq_ignore_ascii_case(&name)));
        if self.failed.iter().any(|i| i.kind == kind && i.name.eq_ignore_ascii_case(&name)) {
            return;
        }
        self.failed.push(Item { kind, name, why });
    }

    /// Take `other`'s records into this one.
    pub fn merge(&mut self, other: Summary) {
        for i in other.updated {
            self.updated(i.kind, i.name);
        }
        for i in other.out_of_date {
            self.out_of_date(i.kind, i.name, i.why);
        }
        for i in other.failed {
            self.failed(i.kind, i.name, i.why);
        }
    }

    /// Whether nothing was recorded.
    pub fn is_empty(&self) -> bool {
        self.updated.is_empty() && self.out_of_date.is_empty() && self.failed.is_empty()
    }

    /// How many of a counted kind were updated.
    pub fn count(&self, kind: Kind) -> usize {
        self.updated.iter().filter(|i| i.kind == kind).count()
    }

    /// The one line: `Updated: …; out of date: …; failed: ….` Named kinds
    /// list each name after the kind's word, in the order recorded; counted
    /// kinds say how many. Empty: `Nothing to update.`
    pub fn line(&self) -> String {
        if self.is_empty() {
            return "Nothing to update.".into();
        }
        let mut parts: Vec<String> = Vec::new();
        if !self.updated.is_empty() {
            parts.push(format!("Updated: {}", self.updated_text()));
        }
        if !self.out_of_date.is_empty() {
            parts.push(format!("out of date: {}", with_why(&self.out_of_date)));
        }
        if !self.failed.is_empty() {
            parts.push(format!("failed: {}", with_why(&self.failed)));
        }
        let mut line = parts.join("; ");
        if line.starts_with("out") {
            line.replace_range(0..1, "O");
        }
        line.push('.');
        line
    }

    fn updated_text(&self) -> String {
        let mut words: Vec<String> = Vec::new();
        let mut counted: Vec<Kind> = Vec::new();
        for i in &self.updated {
            if i.kind.counted() {
                if !counted.contains(&i.kind) {
                    counted.push(i.kind);
                    let n = self.count(i.kind);
                    words.push(format!("{n} {}{}", i.kind.word(), if n == 1 { "" } else { "s" }));
                }
            } else {
                words.push(format!("{} {}", i.kind.word(), i.name));
            }
        }
        words.join(", ")
    }
}

fn with_why(items: &[Item]) -> String {
    items
        .iter()
        .map(|i| if i.why.is_empty() { format!("{} {}", i.kind.word(), i.name) } else { format!("{} {} ({})", i.kind.word(), i.name, i.why) })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The project's file that holds the master switch.
const PROJECT_FILE: &str = "project.json";
/// Its key: `false` is paused; missing is on (projects made before it).
const AUTO_KEY: &str = "auto_rebuild";

/// The project's master switch (F2, user 2026-11-19): `false` when paused,
/// so every change only marks its dependents out of date. A project with
/// no setting (or a file that can't be read) is on.
pub fn auto_rebuild_on(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join(PROJECT_FILE))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get(AUTO_KEY).and_then(serde_json::Value::as_bool))
        .unwrap_or(true)
}

/// Set the master switch in the project's file, keeping everything else
/// in it; on is the default and is not written.
pub fn set_auto_rebuild(dir: &Path, on: bool) -> std::result::Result<(), String> {
    let path = dir.join(PROJECT_FILE);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let mut v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let obj = v.as_object_mut().ok_or_else(|| format!("{} is not a project file", path.display()))?;
    if on {
        obj.remove(AUTO_KEY);
    } else {
        obj.insert(AUTO_KEY.into(), serde_json::Value::Bool(false));
    }
    let out = serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?;
    crate::project::write_atomic(&path, out.as_bytes())
}

/// Surface `name` rebuilds by itself now: the project isn't paused and its
/// own auto rebuild is on.
pub fn surface_rebuilds(dir: &Path, name: &str) -> bool {
    auto_rebuild_on(dir) && surface_state::read(dir, name).auto_rebuild
}

/// Corridor `name` rebuilds by itself now: the project isn't paused and
/// its own rebuild after save is on.
pub fn corridor_rebuilds(dir: &Path, name: &str) -> bool {
    auto_rebuild_on(dir) && corridor_state::read(dir, name).rebuild_after_save
}

/// Why a dependent waits: the project is paused, or its own setting.
fn waiting_why(dir: &Path, own: &str, reason: &str) -> String {
    if auto_rebuild_on(dir) {
        format!("{own}: {reason}")
    } else {
        format!("auto rebuild paused: {reason}")
    }
}

/// Which of a change's dependents rebuild now and which only stay marked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Split {
    /// To rebuild now, in the order given. Each is marked out of date until
    /// its rebuild clears the mark.
    pub rebuild: Vec<String>,
    /// Left marked, with why (the setting is off); each with the mark's
    /// reason.
    pub waiting: Vec<(String, String)>,
}

/// Surfaces named by a point change (`crate::surface::surfaces_using`):
/// every one is marked out of date for `reason`; those set to rebuild
/// automatically are returned to rebuild, the rest wait.
pub fn surfaces_after_points(dir: &Path, surfaces: &[String], reason: &str) -> Split {
    let mut split = Split::default();
    for name in surfaces {
        let _ = surface_state::mark_out_of_date(dir, name, reason);
        if surface_rebuilds(dir, name) {
            split.rebuild.push(name.clone());
        } else {
            split.waiting.push((name.clone(), waiting_why(dir, "auto rebuild off", reason)));
        }
    }
    split
}

/// Corridors a change touches: every one is marked out of date for
/// `reason`; those set to rebuild after a save are returned to rebuild, the
/// rest wait.
pub fn corridors_after(dir: &Path, corridors: &[String], reason: &str) -> Split {
    let mut split = Split::default();
    for name in corridors {
        let _ = corridor_state::mark_out_of_date(dir, name, reason);
        if corridor_rebuilds(dir, name) {
            split.rebuild.push(name.clone());
        } else {
            split.waiting.push((name.clone(), waiting_why(dir, "rebuild after save off", reason)));
        }
    }
    split
}

/// Read `on`/`off` (also yes/no, true/false, 1/0), as `AUTOREBUILD=` takes.
pub fn parse_on_off(v: &str) -> Result<bool, String> {
    match v.trim().to_ascii_lowercase().as_str() {
        "on" | "yes" | "true" | "1" => Ok(true),
        "off" | "no" | "false" | "0" => Ok(false),
        other => Err(format!("AUTOREBUILD takes on or off (got '{other}')")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn the_line_names_the_named_kinds_counts_the_counted_and_says_why() {
        let mut s = Summary::default();
        assert_eq!(s.line(), "Nothing to update.");
        s.updated(Kind::Surface, "EG");
        s.updated(Kind::Profile, "EG (Main)");
        s.updated(Kind::Corridor, "Main Road (+1 surface)");
        s.updated(Kind::Corridor, "main road (+1 surface)");
        for _ in 0..34 {
            s.updated(Kind::SectionViews, "Main/SL");
        }
        s.updated(Kind::VolumeTables, "Main/SL");
        s.out_of_date(Kind::Corridor, "Side Road", "rebuild after save off: Surface 'EG' was rebuilt");
        assert_eq!(
            s.line(),
            "Updated: surface EG, profile EG (Main), corridor Main Road (+1 surface), 34 section views, 1 volume table; out of date: corridor Side Road (rebuild after save off: Surface 'EG' was rebuilt)."
        );
        // A failure moves the item out of "out of date" and is listed once.
        s.failed(Kind::Corridor, "Side Road", "no profile");
        s.failed(Kind::Corridor, "Side Road", "no profile");
        assert_eq!(s.out_of_date, vec![]);
        assert!(s.line().ends_with("; failed: corridor Side Road (no profile)."), "{}", s.line());
        // Only marks: the line starts with a capital.
        let mut m = Summary::default();
        m.out_of_date(Kind::Surface, "EG", "auto rebuild off");
        assert_eq!(m.line(), "Out of date: surface EG (auto rebuild off).");
    }

    #[test]
    fn merge_keeps_each_name_once() {
        let mut a = Summary::default();
        a.updated(Kind::Surface, "EG");
        let mut b = Summary::default();
        b.updated(Kind::Surface, "EG");
        b.updated(Kind::SectionViews, "x");
        b.out_of_date(Kind::Corridor, "C", "off");
        a.merge(b);
        assert_eq!(a.updated.len(), 2);
        assert_eq!(a.count(Kind::SectionViews), 1);
        assert_eq!(a.out_of_date.len(), 1);
    }

    #[test]
    fn a_point_change_marks_every_surface_and_splits_them_by_the_setting() {
        let t = TempDir::new("update-split");
        surface_state::set_auto_rebuild(t.path(), "Manual", false).unwrap();
        let split = surfaces_after_points(t.path(), &["EG".into(), "Manual".into()], "Points changed");
        assert_eq!(split.rebuild, vec!["EG".to_string()]);
        assert_eq!(split.waiting, vec![("Manual".to_string(), "auto rebuild off: Points changed".to_string())]);
        // Both are marked: a rebuild that fails keeps the mark.
        let marked: Vec<String> = surface_state::out_of_date(t.path()).into_iter().map(|s| s.name).collect();
        assert_eq!(marked, vec!["EG".to_string(), "Manual".to_string()]);
    }

    #[test]
    fn a_corridor_change_splits_by_rebuild_after_save() {
        let t = TempDir::new("update-split-corr");
        corridor_state::set_rebuild_after_save(t.path(), "Side", false).unwrap();
        let split = corridors_after(t.path(), &["Main".into(), "Side".into()], "Surface 'EG' was rebuilt");
        assert_eq!(split.rebuild, vec!["Main".to_string()]);
        assert_eq!(split.waiting[0].0, "Side");
        assert!(split.waiting[0].1.starts_with("rebuild after save off"));
        assert_eq!(corridor_state::out_of_date(t.path()).len(), 2);
    }

    #[test]
    fn a_paused_project_marks_and_rebuilds_nothing() {
        let t = TempDir::new("update-paused");
        std::fs::write(t.path().join("project.json"), r#"{"name":"Job","units":"metric"}"#).unwrap();
        assert!(auto_rebuild_on(t.path()), "no setting: on");
        set_auto_rebuild(t.path(), false).unwrap();
        assert!(!auto_rebuild_on(t.path()));
        let text = std::fs::read_to_string(t.path().join("project.json")).unwrap();
        assert!(text.contains("\"name\": \"Job\"") && text.contains("\"auto_rebuild\": false"), "{text}");
        let split = surfaces_after_points(t.path(), &["EG".into()], "Points changed");
        assert!(split.rebuild.is_empty());
        assert_eq!(split.waiting, vec![("EG".to_string(), "auto rebuild paused: Points changed".to_string())]);
        let split = corridors_after(t.path(), &["Main".into()], "Alignment 'A' was saved");
        assert!(split.rebuild.is_empty());
        assert_eq!(split.waiting[0].1, "auto rebuild paused: Alignment 'A' was saved");
        assert_eq!(surface_state::out_of_date(t.path()).len() + corridor_state::out_of_date(t.path()).len(), 2, "both marked");
        assert!(!surface_rebuilds(t.path(), "EG") && !corridor_rebuilds(t.path(), "Main"));
        // Back on: the default is not written, and the own settings rule again.
        set_auto_rebuild(t.path(), true).unwrap();
        let text = std::fs::read_to_string(t.path().join("project.json")).unwrap();
        assert!(!text.contains("auto_rebuild"), "{text}");
        assert!(surface_rebuilds(t.path(), "EG"));
        corridor_state::set_rebuild_after_save(t.path(), "Main", false).unwrap();
        assert!(!corridor_rebuilds(t.path(), "Main"));
        // No project file: on, and setting it says why it can't.
        let bare = TempDir::new("update-paused-bare");
        assert!(auto_rebuild_on(bare.path()));
        assert!(set_auto_rebuild(bare.path(), false).unwrap_err().contains("Cannot read"));
    }

    #[test]
    fn on_off_reads_the_usual_words() {
        assert_eq!(parse_on_off("ON"), Ok(true));
        assert_eq!(parse_on_off("no"), Ok(false));
        assert!(parse_on_off("maybe").unwrap_err().contains("on or off"));
    }
}
