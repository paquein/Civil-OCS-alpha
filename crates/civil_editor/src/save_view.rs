// SPDX-License-Identifier: GPL-3.0-only
//! The alignment window's Save review: the text the shared dialog shows for
//! an edited alignment, and the decision that writes only on Save. The
//! dialog and notice themselves are in [`crate::save_dialog`], so a profile
//! window can use them unchanged.

use civil_engine::alignment::AlignmentData;
use civil_engine::edit_session::{ElementChange, TOLERANCE};
use civil_engine::format::format_station;
use civil_engine::history::{self, BothApplied, Recorded};
use civil_engine::profile::ProfileData;
use civil_engine::project::{OffsetRebuild, Project};
use civil_engine::save_review::{NamedOnAlignment, ProfileSaveApplied, ProfileSaveReview, SaveApplied, SaveReview};

use crate::save_dialog::{Notice, ReviewLine, SaveDialog};

/// The review's headings, shared with the profile review. A heading with
/// nothing under it is not drawn.
pub const CHANGES: &str = "Changes";
pub const ALSO_UPDATED: &str = "Also updated";
pub const LEFT: &str = "Left as it is";

/// What the review's buttons decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Save,
    Cancel,
}

/// The review of saving `changes` over `name`, built from the engine's
/// `SaveReview` and the session's changed-element list. Nothing is written.
pub fn dialog(project_dir: &std::path::Path, name: &str, changes: &[ElementChange], review: &SaveReview) -> SaveDialog {
    // No intro: the title asks, and the buttons answer (B7).
    let mut dialog = SaveDialog::new(format!("Save '{name}'?"), "");
    dialog.section(CHANGES, change_lines(changes));
    dialog.section("Kinks", kink_lines(review));
    dialog.section(ALSO_UPDATED, follow_lines(review));
    dialog.section(LEFT, left_lines(review, None));
    dialog.set_corridors(project_dir, &review.corridors);
    dialog
}

/// The review of one Save that writes the alignment, then the design
/// profile: both parts are listed in the order the save writes them, so the
/// one Save in Both (and a Save with hidden-view edits) says everything it
/// will do. Nothing is written.
pub fn both_dialog(
    project_dir: &std::path::Path,
    name: &str,
    profile: &str,
    changes: &[ElementChange],
    review: &SaveReview,
    pvi_changes: &[civil_engine::profile_edit_session::PviChange],
    profile_review: &ProfileSaveReview,
) -> SaveDialog {
    let mut dialog = SaveDialog::new(format!("Save '{name}' and profile '{profile}'?"), "");
    dialog.section("Alignment changes", change_lines(changes));
    dialog.section("Alignment kinks", kink_lines(review));
    dialog.section("Alignment: also updated", follow_lines(review));
    dialog.section("Alignment: left as it is", left_lines(review, Some((name, profile))));
    dialog.section("Profile changes", crate::profile_save_view::change_lines(pvi_changes));
    dialog.section(
        "Profile: detached links",
        crate::profile_save_view::detached_lines(name, profile, &profile_review.detached),
    );
    dialog.section("Profile: also updated", crate::profile_save_view::follow_lines(profile_review));
    dialog.section("Profile: left as it is", crate::profile_save_view::left_lines(profile_review, false));
    // One tick per corridor, even when it uses both the alignment and the
    // profile: the corridors are rebuilt once, after both writes.
    let mut corridors = review.corridors.clone();
    for c in &profile_review.corridors {
        if !corridors.iter().any(|q| q.name.eq_ignore_ascii_case(&c.name)) {
            corridors.push(c.clone());
        }
    }
    dialog.set_corridors(project_dir, &corridors);
    dialog
}

/// The changed-element lines of a review, numbered like the element table's
/// `#` column.
pub(crate) fn change_lines(changes: &[ElementChange]) -> Vec<ReviewLine> {
    if changes.is_empty() {
        vec![ReviewLine::plain("No geometry changes over 1 mm.")]
    } else {
        changes.iter().map(|c| ReviewLine::plain(change_line(c))).collect()
    }
}

/// The kinks the saved alignment has afterwards, already largest first.
pub(crate) fn kink_lines(review: &SaveReview) -> Vec<ReviewLine> {
    review
        .kinks
        .iter()
        .map(|k| {
            ReviewLine::warning(format!(
                "Joint at station {}: it turns {:.2}°.",
                format_station(k.station, 2),
                k.angle
            ))
        })
        .collect()
}

/// What the save updates with the alignment: offsets, re-sampled ground
/// and rebuilt profiles. Empty when nothing follows it, and the review then
/// has no "Also updated" heading (it used to say "Nothing else in the
/// project follows this alignment" right above the corridor that does).
pub(crate) fn follow_lines(review: &SaveReview) -> Vec<ReviewLine> {
    let mut follows = Vec::new();
    for a in &review.offset_alignments {
        follows.push(ReviewLine::plain(format!("Alignment '{a}': rebuilt as an offset of the edited alignment.")));
    }
    for p in &review.resample {
        follows.push(ReviewLine::plain(format!(
            "Profile '{}' on '{}': sampled again from surface '{}' (offset {:.2} m).",
            p.name, p.alignment, p.surface, p.offset
        )));
    }
    for p in &review.offset_profiles {
        follows.push(ReviewLine::plain(format!("Profile '{}' on '{}': rebuilt from its parent profile.", p.name, p.alignment)));
    }
    for p in &review.superimposed {
        follows.push(ReviewLine::plain(format!(
            "Profile '{}' on '{}': carried from '{}' on '{}'.",
            p.name, p.alignment, p.from.profile, p.from.alignment
        )));
    }
    follows
}

/// What the save leaves as it is, with the reason. `written` is the design
/// profile the same Save writes afterwards, as (alignment, profile): it is
/// not "kept as it is", so the combined review leaves its line out.
pub(crate) fn left_lines(review: &SaveReview, written: Option<(&str, &str)>) -> Vec<ReviewLine> {
    let mut left = Vec::new();
    for p in &review.missing_surfaces {
        left.push(ReviewLine::warning(format!(
            "Profile '{}' on '{}': not re-sampled, surface '{}' is not in the project.",
            p.name, p.alignment, p.surface
        )));
    }
    for p in &review.design_profiles {
        let written_here = written.is_some_and(|(alignment, profile)| {
            p.alignment.eq_ignore_ascii_case(alignment) && p.name.eq_ignore_ascii_case(profile)
        });
        if written_here {
            continue;
        }
        left.push(ReviewLine::warning(format!("Design profile '{}' on '{}': kept as it is.", p.name, p.alignment)));
    }
    for s in &review.sample_lines {
        left.push(ReviewLine::warning(format!("Sample line group '{}' on '{}': kept as it is.", s.name, s.alignment)));
    }
    left
}

/// One changed-element line, numbered like the element table's `#` column.
/// The engine's own `Display` is zero-based (it is its element index); the
/// window shows rows from one, so add one here.
fn change_line(change: &ElementChange) -> String {
    match change {
        ElementChange::Changed(d) => {
            let mut parts = Vec::new();
            if d.original_kind != d.rebuilt_kind {
                parts.push(format!("type {} -> {}", d.original_kind, d.rebuilt_kind));
            }
            if d.length_change.abs() > TOLERANCE {
                let how = if d.length_change < 0.0 { "shorter" } else { "longer" };
                parts.push(format!("{:.4} m {how}", d.length_change.abs()));
            }
            if let (Some(a), Some(b)) = (d.original_radius, d.rebuilt_radius) {
                if (a - b).abs() > TOLERANCE {
                    parts.push(format!("radius {a:.4} -> {b:.4}"));
                }
            }
            // A shortened or lengthened line moves its end by exactly the
            // length change: saying so twice only confuses.
            if d.offset > TOLERANCE && (d.offset - d.length_change.abs()).abs() > 1e-3 {
                parts.push(format!("furthest point moves {:.4} m", d.offset));
            }
            format!("element {} ({}): {}", d.original + 1, d.original_kind, parts.join(", "))
        }
        ElementChange::Lost { original, kind } => {
            format!("element {} ({kind}): missing from the rebuild", original + 1)
        }
        ElementChange::Added { rebuilt, kind, length } => {
            format!("new element {} ({kind} {length:.3} m)", rebuilt + 1)
        }
    }
}

/// The save's label in the project's version history.
pub const HISTORY_LABEL: &str = "Editor Save";

/// The label of a Save that writes the alignment and the design profile as
/// one history entry.
pub const BOTH_HISTORY_LABEL: &str = "Editor Save (alignment and profile)";

/// Carry out the review's decision. [`Decision::Cancel`] writes nothing;
/// [`Decision::Save`] writes through [`history::apply_both`], so the
/// editor's saves are version history entries (the OCS watcher follows
/// them). When `profile` is given the same Save writes it too, in the same
/// history entry, after the alignment. The `Some` outcome holds the
/// recorded save, the alignment part and what it re-sampled and skipped.
pub fn decide(
    project: &Project,
    name: &str,
    data: &AlignmentData,
    profile: Option<&ProfileData>,
    decision: Decision,
) -> Result<Option<Recorded<BothApplied>>, String> {
    match decision {
        Decision::Cancel => Ok(None),
        Decision::Save => {
            let label = if profile.is_some() { BOTH_HISTORY_LABEL } else { HISTORY_LABEL };
            history::apply_both(project, Some((name, data)), profile, label).map(Some)
        }
    }
}

/// The tools-panel notice after a save: what was written, and every profile
/// or offset the save left as it was.
pub fn notice(name: &str, applied: &SaveApplied) -> Notice {
    let mut lines = vec![ReviewLine::plain(format!("Saved '{name}'."))];
    if !applied.resampled.is_empty() {
        lines.push(ReviewLine::plain(format!(
            "Re-sampled {}.",
            civil_engine::format::plural(applied.resampled.len(), "existing-ground profile")
        )));
    }
    for skipped in &applied.skipped {
        lines.push(ReviewLine::warning(format!(
            "Not re-sampled: profile '{}' on '{}': {}",
            skipped.name, skipped.alignment, skipped.reason
        )));
    }
    failed_offsets(&applied.offsets, &mut lines);
    for name in &applied.tables.left {
        lines.push(ReviewLine::warning(format!(
            "PI table of '{name}': changes not applied yet, so it was left as it is. Apply them in OCS ({}) or delete the table first.",
            crate::ocs_path::APPLY_PI_TABLE.path()
        )));
    }
    for (name, reason) in &applied.tables.failed {
        lines.push(ReviewLine::warning(format!("PI table of '{name}' was not updated: {reason}")));
    }
    lines.extend(corridor_notice_lines(&applied.review.corridors));
    Notice::new(lines)
}

/// The tools-panel notice after a Save that wrote both: the alignment's
/// lines, then the profile's.
pub fn both_notice(
    name: &str,
    profile: &str,
    alignment: &SaveApplied,
    profile_applied: &ProfileSaveApplied,
) -> Notice {
    let mut lines = notice(name, alignment).lines;
    lines.extend(crate::profile_save_view::notice(name, profile, profile_applied).lines);
    // Both parts list the same corridor when it uses the alignment and the
    // profile: say it once.
    let mut seen = std::collections::HashSet::new();
    lines.retain(|l| seen.insert(l.text.clone()));
    Notice::new(lines)
}

/// The notice lines for the corridors a save made out of date. The ticks
/// decide whether OCS rebuilds them; either way they stay marked until it
/// has.
pub fn corridor_notice_lines(corridors: &[NamedOnAlignment]) -> Vec<ReviewLine> {
    corridors
        .iter()
        .map(|c| {
            ReviewLine::warning(format!(
                "Corridor '{}' on '{}': out of date. OCS rebuilds it if it is open and the corridor is ticked; otherwise it stays marked in the Project Browser until rebuilt.",
                c.name, c.alignment
            ))
        })
        .collect()
}

fn failed_offsets(tree: &[OffsetRebuild], lines: &mut Vec<ReviewLine>) {
    for child in tree {
        if let Err(reason) = &child.result {
            lines.push(ReviewLine::warning(format!(
                "Offset alignment '{}' was not rebuilt: {reason}",
                child.name
            )));
        }
        failed_offsets(&child.children, lines);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use civil_engine::alignment::build::{self, Pi};
    use civil_engine::alignment::{Alignment, Element};
    use civil_engine::edit_session::{EditSession, ElementDifference, RebuildMode};
    use civil_engine::save_review::{Kink, NamedOnAlignment, SuperimposedProfile, SurfaceProfile};
    use civil_engine::profile::SuperimposeLink;
    use civil_engine::Point;
    use crate::edit_view;

    /// A fresh project folder for one test, removed when the test's thread
    /// ends even if it panics.
    fn temp(tag: &str) -> Project {
        let root = civil_engine::test_support::TempDir::new(&format!("editor-save-{tag}"));
        Project::new("P", root.path())
    }

    fn curve_data() -> AlignmentData {
        let pis = [
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(0.0, 100.0), Some(50.0)),
            Pi::new(Point::new(100.0, 100.0), None),
        ];
        AlignmentData { name: Some("Main".into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
    }

    fn stored_radius(project: &Project) -> f64 {
        let a = Alignment::new(&project.alignment("Main").unwrap()).unwrap();
        let Element::Curve(c) = &a.elements[1] else { panic!("the stored curve") };
        c.radius
    }

    #[test]
    fn cancel_writes_nothing_and_save_writes_the_edit() {
        let project = temp("decide");
        let opened = curve_data();
        project.save_alignment(&opened).unwrap();
        let mut session = EditSession::open(&opened).expect("the alignment opens");
        session.set_radius(1, Some(75.0)).expect("the radius edit applies");
        let data = session.data().expect("the edit stores");

        // Cancel: the file is byte for byte what it was.
        let path = project.alignment_path("Main");
        let before = std::fs::read(&path).unwrap();
        assert!(decide(&project, "Main", &data, None, Decision::Cancel).unwrap().is_none());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!((stored_radius(&project) - 50.0).abs() < 1e-9);

        // Save: only now does the radius reach the file.
        let recorded = decide(&project, "Main", &data, None, Decision::Save).unwrap().expect("the save runs");
        let applied = recorded.applied.alignment.expect("the alignment part");
        assert!(applied.replaced);
        assert!((stored_radius(&project) - 75.0).abs() < 1e-9, "{}", stored_radius(&project));
        // The save wrote the stored form only, with no `kind` the file lacked.
        assert_eq!(project.alignment("Main").unwrap().kind, None);

        // The editor's Save is a version history entry the OCS watcher can
        // see, not just a plain save_review write.
        let saves = history::saves(&project);
        assert_eq!(saves.len(), 1, "one save recorded");
        assert_eq!(saves[0].label, HISTORY_LABEL);
        assert!(
            saves[0].files.iter().any(|f| f.path.ends_with("Main.json") && f.existed),
            "the alignment file is in the save: {:?}",
            saves[0].files
        );

        // Reopening from the saved file starts a fresh session: nothing to
        // undo, nothing to save.
        let saved = project.alignment("Main").unwrap();
        let reopened = edit_view::reopen(&saved, RebuildMode::Full).expect("the saved alignment reopens");
        assert!(!reopened.can_undo() && !reopened.can_redo(), "nothing left to undo past the save");
        assert!(reopened.changed_elements().is_empty(), "nothing left to save");
        assert_eq!(reopened.alignment().elements.len(), 3);
    }

    /// A corridor `name` on `alignment`, written as the plugin does.
    fn write_corridor(project: &Project, name: &str, alignment: &str) {
        let dir = project.dir.join("corridor");
        std::fs::create_dir_all(&dir).unwrap();
        let c = civil_engine::corridor::CorridorData {
            name: name.into(),
            alignment: alignment.into(),
            profile: "FG".into(),
            assembly: "Road".into(),
            surface: None,
            start: None,
            end: None,
            frequency: 10.0,
            targets: vec![],
            elevation_targets: vec![],
            regions: vec![],
            slots: Default::default(),
            curve_frequency: None,
        };
        std::fs::write(dir.join(format!("{name}.json")), serde_json::to_string(&c).unwrap()).unwrap();
    }

    #[test]
    fn save_stores_the_corridor_ticks_and_marks_the_corridors_out_of_date() {
        use civil_engine::corridor_state;
        let project = temp("corridor-ticks");
        let opened = curve_data();
        project.save_alignment(&opened).unwrap();
        write_corridor(&project, "Main Road", "Main");
        write_corridor(&project, "Side Road", "Main");
        let mut session = EditSession::open(&opened).expect("the alignment opens");
        session.set_radius(1, Some(75.0)).expect("the radius edit applies");
        let data = session.data().expect("the edit stores");

        let review = SaveReview::build(&project, "Main", &data).unwrap();
        let mut dialog = dialog(&project.dir, "Main", &session.changed_elements(), &review);
        assert_eq!(dialog.corridors.iter().map(|c| (c.name.as_str(), c.rebuild)).collect::<Vec<_>>(), [("Main Road", true), ("Side Road", true)], "ticked by default");
        // The user unticks one, then Save.
        dialog.corridors[1].rebuild = false;
        dialog.store_corridor_ticks(&project.dir).unwrap();
        let recorded = decide(&project, "Main", &data, None, Decision::Save).unwrap().expect("the save runs");

        for name in ["Main Road", "Side Road"] {
            let state = corridor_state::read(&project.dir, name);
            assert!(state.out_of_date.as_deref().is_some_and(|r| r.contains("Alignment 'Main' was saved")), "{name}: {state:?}");
        }
        assert!(corridor_state::read(&project.dir, "Main Road").rebuild_after_save);
        assert!(!corridor_state::read(&project.dir, "Side Road").rebuild_after_save, "the unticked box is kept");
        // The tools-panel notice says the corridors are out of date.
        let notice = notice("Main", recorded.applied.alignment.as_ref().expect("the alignment was written"));
        assert!(notice.lines.iter().any(|l| l.text.contains("Corridor 'Side Road'") && l.text.contains("out of date")), "{:?}", notice.lines);
        // The save is in the history for the OCS watcher to find.
        assert_eq!(history::saves(&project).len(), 1);

        // A cancelled review stores nothing and marks nothing.
        let project = temp("corridor-ticks-cancel");
        project.save_alignment(&opened).unwrap();
        write_corridor(&project, "Main Road", "Main");
        assert!(decide(&project, "Main", &data, None, Decision::Cancel).unwrap().is_none());
        assert_eq!(corridor_state::read(&project.dir, "Main Road").out_of_date, None);
    }

    #[test]
    fn the_combined_review_has_one_tick_per_corridor_and_one_mark_after_both_writes() {
        use civil_engine::corridor_state;
        use civil_engine::profile::{ProfileData, Pvi, Source};
        use civil_engine::save_review::ProfileSaveReview;
        let project = temp("corridor-both");
        let opened = curve_data();
        project.save_alignment(&opened).unwrap();
        let fg = ProfileData {
            name: "FG".into(),
            alignment: "Main".into(),
            source: Source::Layout,
            pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(100.0, 12.0)],
            ..Default::default()
        };
        project.save_profile(&fg).unwrap();
        // One corridor uses the alignment and the profile; one is on the
        // same alignment with the same profile name.
        write_corridor(&project, "Main Road", "Main");
        let mut session = EditSession::open(&opened).expect("the alignment opens");
        session.set_radius(1, Some(75.0)).expect("the radius edit applies");
        let data = session.data().expect("the edit stores");
        let edited = ProfileData { pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(100.0, 15.0)], ..fg };

        let review = SaveReview::build(&project, "Main", &data).unwrap();
        let profile_review = ProfileSaveReview::build(&project, &edited).unwrap();
        assert_eq!(review.corridors.len(), 1);
        assert_eq!(profile_review.corridors.len(), 1, "the corridor is in both reviews");
        let mut dialog = both_dialog(&project.dir, "Main", "FG", &session.changed_elements(), &review, &[], &profile_review);
        assert_eq!(dialog.corridors.len(), 1, "one tick for the corridor, not two");
        dialog.corridors[0].rebuild = false;
        dialog.store_corridor_ticks(&project.dir).unwrap();

        let recorded = decide(&project, "Main", &data, Some(&edited), Decision::Save).unwrap().expect("the save runs");
        assert!(recorded.applied.alignment.is_some() && recorded.applied.profile.is_some());
        let state = corridor_state::read(&project.dir, "Main Road");
        assert!(state.out_of_date.is_some(), "marked after both writes: {state:?}");
        assert!(!state.rebuild_after_save, "the one tick is kept");
        assert_eq!(corridor_state::out_of_date(&project.dir).len(), 1, "one mark");
        assert_eq!(history::saves(&project).len(), 1, "one history entry, so the watcher scans once");
        let notice = both_notice(
            "Main",
            "FG",
            recorded.applied.alignment.as_ref().unwrap(),
            recorded.applied.profile.as_ref().unwrap(),
        );
        assert_eq!(notice.lines.iter().filter(|l| l.text.contains("Corridor 'Main Road'")).count(), 1, "{:?}", notice.lines);
    }

    #[test]
    fn a_shortened_line_is_worded_as_shorter() {
        let line = |length_change: f64, offset: f64| {
            change_line(&ElementChange::Changed(ElementDifference {
                original: 0,
                rebuilt: 0,
                offset,
                length_change,
                original_kind: "Line",
                rebuilt_kind: "Line",
                original_radius: None,
                rebuilt_radius: None,
            }))
        };
        // The end moving as far as the length changed is said once.
        assert_eq!(line(-165.6854, 165.6854), "element 1 (Line): 165.6854 m shorter");
        assert_eq!(line(2.0, 2.0), "element 1 (Line): 2.0000 m longer");
        // A larger movement is a different fact and is kept.
        assert_eq!(line(-1.0, 3.5), "element 1 (Line): 1.0000 m shorter, furthest point moves 3.5000 m");
    }

    #[test]
    fn the_dialog_lists_changes_kinks_and_what_is_left_as_it_is() {
        let review = SaveReview {
            kinks: vec![Kink { station: 300.0, angle: 20.0 }, Kink { station: 100.0, angle: 10.0 }],
            resample: vec![SurfaceProfile {
                alignment: "Main".into(),
                name: "EG".into(),
                surface: "Ground".into(),
                offset: 0.0,
            }],
            missing_surfaces: vec![SurfaceProfile {
                alignment: "Main".into(),
                name: "Old EG".into(),
                surface: "Gone".into(),
                offset: 0.0,
            }],
            offset_profiles: vec![NamedOnAlignment { alignment: "Main".into(), name: "EG Up".into() }],
            superimposed: vec![SuperimposedProfile {
                alignment: "Other".into(),
                name: "EG on Other".into(),
                from: SuperimposeLink { profile: "EG".into(), alignment: "Main".into() },
            }],
            offset_alignments: vec!["Main Offset".into()],
            design_profiles: vec![NamedOnAlignment { alignment: "Main".into(), name: "FG".into() }],
            corridors: vec![NamedOnAlignment { alignment: "Main".into(), name: "Main Road".into() }],
            sample_lines: vec![NamedOnAlignment { alignment: "Main".into(), name: "SL".into() }],
        };
        let changes = vec![
            ElementChange::Changed(ElementDifference {
                original: 2,
                rebuilt: 2,
                offset: 1.3335,
                length_change: 2.0154,
                original_kind: "Curve",
                rebuilt_kind: "Curve",
                original_radius: Some(6.029834),
                rebuilt_radius: Some(7.2358),
            }),
            ElementChange::Lost { original: 4, kind: "Curve" },
        ];
        let tmp = civil_engine::test_support::TempDir::new("save-view-dialog");
        let dialog = dialog(tmp.path(), "Main", &changes, &review);

        assert_eq!(dialog.title, "Save 'Main'?");
        assert_eq!(dialog.intro, "", "no intro: the title asks and the buttons answer");
        assert_eq!(dialog.headings(), ["Changes", "Kinks", "Also updated", "Left as it is"]);
        assert_eq!(dialog.corridors[0].label(), "Rebuild corridor 'Main Road' after the save");
        let section = |title: &str| dialog.sections.iter().find(|s| s.title == title).unwrap();
        // Numbered as the element table numbers rows (one-based), not the
        // engine's zero-based index.
        let changes = &section(CHANGES).lines;
        assert!(changes[0].text.contains("element 3 (Curve)"), "{}", changes[0].text);
        assert!(changes[0].text.contains("radius 6.0298 -> 7.2358"), "{}", changes[0].text);
        assert!(changes[0].text.contains("furthest point moves 1.3335 m") && changes[0].text.contains("2.0154 m longer"), "{}", changes[0].text);
        assert!(changes[1].text.contains("element 5 (Curve)"), "{}", changes[1].text);
        // Largest first, with the joint station and the angle.
        let kinks = &section("Kinks").lines;
        assert_eq!(kinks.len(), 2);
        assert!(kinks[0].text.contains("0+300.00") && kinks[0].text.contains("20.00°"), "{}", kinks[0].text);
        assert!(kinks[1].text.contains("0+100.00") && kinks[1].text.contains("10.00°"), "{}", kinks[1].text);
        assert!(kinks.iter().all(|k| k.tone == crate::save_dialog::Tone::Warning));
        let follows: Vec<&str> = section(ALSO_UPDATED).lines.iter().map(|l| l.text.as_str()).collect();
        assert!(follows.iter().any(|l| l.contains("Main Offset")), "{follows:?}");
        assert!(follows.iter().any(|l| l.contains("'EG' on 'Main'") && l.contains("Ground")), "{follows:?}");
        assert!(follows.iter().any(|l| l.contains("'EG on Other'")), "{follows:?}");
        let left: Vec<&str> = section(LEFT).lines.iter().map(|l| l.text.as_str()).collect();
        assert!(left.iter().any(|l| l.contains("'Old EG'") && l.contains("not in the project")), "{left:?}");
        assert!(left.iter().any(|l| l.contains("Design profile 'FG'")), "{left:?}");
        assert!(!left.iter().any(|l| l.contains("Corridor 'Main Road'")), "corridors are ticked, not listed: {left:?}");
        assert_eq!(dialog.corridors.len(), 1);
        assert!(dialog.corridors[0].rebuild, "ticked by default");
        assert!(left.iter().any(|l| l.contains("Sample line group 'SL'")), "{left:?}");
    }
}
