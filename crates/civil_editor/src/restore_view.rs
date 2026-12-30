// SPDX-License-Identifier: GPL-3.0-only
//! The alignment window's Restore list: which saves name this alignment,
//! how a save reads in the list and what going back to before it would
//! change, and the notice a Restore leaves. A save holds the files as they
//! were before it was written, so restoring it returns to that state.
//! Nothing here writes; [`civil_engine::history::restore`] does, and only
//! when the user presses Restore.

#[cfg(test)]
use chrono::FixedOffset;
use civil_engine::history::{self, RestoreAction, RestoreApplied, RestoreChange, SaveManifest};
use civil_engine::project::Project;

use crate::save_dialog::{Notice, ReviewLine};

/// The project's point files, with what each holds in plain words. A point
/// command's save (`Points: Import Points`, 3c0da2e) names no alignment,
/// only these files.
const POINT_FILES: [(&str, &str); 2] = [("points.json", "points and point groups"), ("desckeys.json", "description keys")];

/// What a point save holds, in plain words: `points and point groups`,
/// `description keys`, or both. `None` for a save that wrote no point file.
pub fn point_save_what(save: &SaveManifest) -> Option<&'static str> {
    let has = |file: &str| save.files.iter().any(|f| f.path == file);
    match (has(POINT_FILES[0].0), has(POINT_FILES[1].0)) {
        (true, true) => Some("points, point groups and description keys"),
        (true, false) => Some(POINT_FILES[0].1),
        (false, true) => Some(POINT_FILES[1].1),
        (false, false) => None,
    }
}

/// This alignment's saves and the project's point saves, newest first. A
/// save that touches several alignments (an edited alignment's offsets,
/// say) counts for each of them. The point, point group and description
/// key saves belong to the whole project, so every alignment's list has
/// them, as the plugin's `RD_RESTORE LIST` does: this window is the only
/// Restore list the editor has. (A profile's list filters these by the
/// profile's file, so it has none.)
pub fn saves_for(project: &Project, name: &str) -> Vec<SaveManifest> {
    history::saves(project)
        .into_iter()
        .filter(|save| save.alignments.iter().any(|a| a.eq_ignore_ascii_case(name)) || point_save_what(save).is_some())
        .collect()
}

/// The line the alignment's Restore list adds to its intro when it holds
/// point saves, so a row that is not the alignment's is no surprise.
pub fn point_saves_note(saves: &[SaveManifest]) -> Option<&'static str> {
    saves.iter().any(|s| point_save_what(s).is_some()).then_some(
        "The project's point saves (points, point groups and description keys) are listed too: restoring one leaves this alignment as it is, and an open drawing redraws its points.",
    )
}

/// One row's label: the save's own, and for a point save what it holds
/// (`Points: Import Points  ·  points and point groups`).
fn row_label(save: &SaveManifest) -> String {
    match point_save_what(save) {
        Some(what) => format!("{}  ·  {what}", save.label),
        None => save.label.clone(),
    }
}

/// A save's time as the list shows it: the manifest's RFC 3339 UTC time
/// (`2026-11-02T23:04:51Z`) in the machine's local time. A time the list
/// cannot read is shown exactly as the manifest holds it.
pub fn time_label(time: &str) -> String {
    civil_engine::format::local_time(time)
}

/// [`time_label`] at a fixed offset, so tests do not depend on the
/// machine's time zone.
#[cfg(test)]
fn time_label_in(time: &str, offset: FixedOffset) -> String {
    civil_engine::format::time_at(time, offset.local_minus_utc())
}

/// One row of the list: the time, then the save's label ([`row_label`]).
pub fn save_row(save: &SaveManifest) -> String {
    format!("{}  ·  {}", time_label(&save.time), row_label(save))
}

/// [`save_row`] at a fixed offset, for the tests.
#[cfg(test)]
fn save_row_in(save: &SaveManifest, offset: FixedOffset) -> String {
    format!("{}  ·  {}", time_label_in(&save.time, offset), row_label(save))
}

/// What going back to before a save changes, as the preview lists it. An
/// empty preview says so: Restore would refuse it.
pub fn change_lines(changes: &[RestoreChange]) -> Vec<ReviewLine> {
    if changes.is_empty() {
        return vec![ReviewLine::warning(
            "Nothing: the project is already as it was before this save.",
        )];
    }
    changes
        .iter()
        .map(|change| {
            // A point file is named by what it holds too.
            let what = POINT_FILES.iter().find(|(file, _)| *file == change.path).map(|(_, what)| format!(", the {what}")).unwrap_or_default();
            match change.action {
                RestoreAction::Write => ReviewLine::plain(format!("Write {}{what}", change.path)),
                RestoreAction::Remove => ReviewLine::warning(format!("Remove {}{what} (it did not exist when the save was made)", change.path)),
            }
        })
        .collect()
}

/// The tools-panel notice after a Restore: where the files went back to and
/// how many files that took.
pub fn notice(applied: &RestoreApplied) -> Notice {
    let writes = applied.changes.iter().filter(|c| c.action == RestoreAction::Write).count();
    let removes = applied.changes.len() - writes;
    let mut parts = Vec::new();
    if writes > 0 {
        parts.push(format!("{} written", civil_engine::format::plural(writes, "file")));
    }
    if removes > 0 {
        parts.push(format!("{removes} removed"));
    }
    let mut lines = vec![ReviewLine::plain(format!(
        "Back to before '{}'. A save holds the files as they were before it was written.",
        applied.restored.label
    ))];
    if !parts.is_empty() {
        lines.push(ReviewLine::plain(format!(
            "{}. The restore recorded itself as a save, so restoring that undoes it.",
            parts.join(", ")
        )));
    }
    // An assembly rename took the library's file with it.
    if let Some(library) = &applied.library {
        lines.push(if library.problem.is_some() { ReviewLine::warning(library.sentence()) } else { ReviewLine::plain(library.sentence()) });
    }
    Notice::new(lines)
}

#[cfg(test)]
mod tests {
    use civil_engine::alignment::build::{self, Pi};
    use civil_engine::alignment::AlignmentData;
    use civil_engine::Point;

    use super::*;

    /// A fresh project folder for one test, removed when the test's thread
    /// ends even if it panics.
    fn temp(tag: &str) -> Project {
        let root = civil_engine::test_support::TempDir::new(&format!("editor-restore-{tag}"));
        Project::new("P", root.path())
    }

    fn data(name: &str) -> AlignmentData {
        let pis = [
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(0.0, 100.0), Some(50.0)),
            Pi::new(Point::new(100.0, 100.0), None),
        ];
        AlignmentData {
            name: Some(name.into()),
            coord_geom: build::from_pis(&pis).unwrap(),
            ..Default::default()
        }
    }

    fn manifest(label: &str) -> SaveManifest {
        SaveManifest {
            id: format!("20261102-{label}"),
            time: "2026-11-02T23:04:51Z".into(),
            label: label.into(),
            alignments: vec!["Main".into()],
            files: Vec::new(),
            deleted: Vec::new(),
            renamed: Vec::new(),
            view_alignments: Vec::new(),
            surfaces: Vec::new(),
            corridors: Vec::new(),
            networks: Vec::new(),
            drawn: false,
        }
    }

    #[test]
    fn saves_are_this_alignments_newest_first_and_skip_other_alignments() {
        let project = temp("list");
        let main = data("Main");
        project.save_alignment(&main).unwrap();
        let other = data("Other");
        project.save_alignment(&other).unwrap();

        let first = history::apply(&project, "Main", &main, "First").unwrap().save;
        let second = history::apply(&project, "Main", &main, "Second").unwrap().save;
        history::apply(&project, "Other", &other, "Elsewhere").unwrap();

        let saves = saves_for(&project, "Main");
        assert_eq!(saves.len(), 2, "only Main's saves: {:?}", saves.iter().map(|s| &s.label).collect::<Vec<_>>());
        assert_eq!(saves[0].id, second.id, "newest first");
        assert_eq!(saves[1].id, first.id);
        // A name matches ignoring only case, as the project's names do.
        assert_eq!(saves_for(&project, "main").len(), 2);
        assert!(saves_for(&project, "Missing").is_empty());
    }

    /// Point, point group and description key saves name no alignment
    /// (3c0da2e); the list has them, says what each holds, and restoring
    /// one puts the file back.
    #[test]
    fn point_saves_are_listed_with_what_they_hold_and_restore() {
        let project = temp("points");
        let main = data("Main");
        project.save_alignment(&main).unwrap();
        history::apply(&project, "Main", &main, "Editor Save").unwrap();
        let points = project.dir.join("points.json");
        let keys = project.dir.join("desckeys.json");
        std::fs::write(&points, "{\"old\":1}").unwrap();
        history::apply_files(&project, &[points.clone()], "Points: Import Points", || std::fs::write(&points, "{\"new\":2}").map_err(|e| e.to_string())).unwrap();
        history::apply_files(&project, &[keys.clone()], "Points: Description Keys", || std::fs::write(&keys, "[]").map_err(|e| e.to_string())).unwrap();
        history::apply_files(&project, &[project.dir.join("sectionviews.json")], "Section views", || Ok(())).unwrap();

        let saves = saves_for(&project, "Main");
        let labels: Vec<&str> = saves.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(labels, ["Points: Description Keys", "Points: Import Points", "Editor Save"], "newest first; a save of neither is left out");
        assert_eq!(point_save_what(&saves[0]), Some("description keys"));
        assert_eq!(point_save_what(&saves[1]), Some("points and point groups"));
        assert_eq!(point_save_what(&saves[2]), None);
        let utc = FixedOffset::east_opt(0).unwrap();
        assert!(save_row_in(&saves[1], utc).ends_with("  ·  Points: Import Points  ·  points and point groups"), "{}", save_row_in(&saves[1], utc));
        assert!(point_saves_note(&saves).unwrap().contains("points, point groups and description keys"));
        assert!(point_saves_note(&saves[2..]).is_none());

        // The preview names the file by what it holds; Restore puts it back.
        let preview = history::preview_restore(&project, &saves[1].id).unwrap();
        assert_eq!(change_lines(&preview.changes)[0].text, "Write points.json, the points and point groups");
        let applied = history::restore(&project, &saves[1].id).unwrap();
        assert_eq!(std::fs::read_to_string(&points).unwrap(), "{\"old\":1}");
        assert!(notice(&applied).lines[0].text.starts_with("Back to before 'Points: Import Points'."));
        // The restore is a point save too, so the list shows it and it can be undone.
        assert_eq!(saves_for(&project, "Main")[0].label, "Restore of Points: Import Points");
        // The keys file did not exist before its save: restoring removes it.
        let preview = history::preview_restore(&project, &saves[0].id).unwrap();
        assert_eq!(change_lines(&preview.changes)[0].text, "Remove desckeys.json, the description keys (it did not exist when the save was made)");
        history::restore(&project, &saves[0].id).unwrap();
        assert!(!keys.exists());
    }

    #[test]
    fn a_row_shows_the_local_time_then_the_label() {
        let save = manifest("Editor Save");
        let utc = FixedOffset::east_opt(0).unwrap();
        let central = FixedOffset::east_opt(-6 * 3600).unwrap();
        assert_eq!(time_label_in("2026-11-02T23:04:51Z", utc), "2026-11-02 23:04:51");
        assert_eq!(
            time_label_in("2026-11-02T23:04:51Z", central),
            "2026-11-02 17:04:51",
            "the manifest stays UTC; the list shows local time"
        );
        assert_eq!(save_row_in(&save, central), "2026-11-02 17:04:51  ·  Editor Save");
        // A time the list cannot read is shown as the manifest holds it.
        assert_eq!(time_label_in("2026-11-02 23:04", utc), "2026-11-02 23:04");
    }

    #[test]
    fn the_preview_lists_writes_and_removals_and_says_when_nothing_changes() {
        let changes = vec![
            RestoreChange { path: "align/Main.json".into(), action: RestoreAction::Write },
            RestoreChange { path: "align/Temp.json".into(), action: RestoreAction::Remove },
        ];
        let lines = change_lines(&changes);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "Write align/Main.json");
        assert!(lines[1].text.starts_with("Remove align/Temp.json"), "{}", lines[1].text);
        assert!(lines[1].text.contains("did not exist"), "{}", lines[1].text);

        let empty = change_lines(&[]);
        assert_eq!(empty.len(), 1);
        assert!(empty[0].text.contains("already as it was before this save"), "{}", empty[0].text);
    }

    #[test]
    fn the_notice_names_the_save_and_counts_the_files() {
        let applied = RestoreApplied {
            save: manifest("Restore of Editor Save"),
            restored: manifest("Editor Save"),
            changes: vec![
                RestoreChange { path: "align/Main.json".into(), action: RestoreAction::Write },
                RestoreChange { path: "align/Temp.json".into(), action: RestoreAction::Remove },
            ],
            library: None,
        };
        let notice = notice(&applied);
        assert_eq!(
            notice.lines[0].text,
            "Back to before 'Editor Save'. A save holds the files as they were before it was written."
        );
        assert!(!notice.lines[0].text.contains("Restored"), "{:?}", notice.lines);
        assert!(notice.lines[1].text.contains("1 file written"), "{:?}", notice.lines);
        assert!(notice.lines[1].text.contains("1 removed"), "{:?}", notice.lines);
        assert!(notice.lines[1].text.contains("restoring that undoes it"), "{:?}", notice.lines);
    }
}
