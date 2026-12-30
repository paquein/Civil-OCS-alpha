// SPDX-License-Identifier: GPL-3.0-only
//! The profile window's Save review: the text the shared dialog shows for an
//! edited design profile, and the decision that writes only on Save. The
//! dialog and notice themselves are in [`crate::save_dialog`], so the plan
//! and profile windows show the same window. The conflict check and the
//! Restore list's profile saves are pure helpers here, for the same reason:
//! the wiring reads the profile's stored file and the project's history
//! through them rather than repeating the paths.

use civil_engine::alignment::AlignmentData;
use civil_engine::format::format_station;
use civil_engine::history::{self, BothApplied, Recorded, SaveManifest};
use civil_engine::names::file_stem;
use civil_engine::profile::ProfileData;
use civil_engine::profile_edit::SAME_STATION;
use civil_engine::profile_edit_session::PviChange;
use civil_engine::project::{ProfileDetached, Project};
use civil_engine::save_review::{ProfileSaveApplied, ProfileSaveReview};

use crate::save_dialog::{Notice, ReviewLine, SaveDialog};
use crate::save_view::{ALSO_UPDATED, CHANGES, LEFT};

/// What the review's buttons decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Save,
    Cancel,
}

/// The review of saving `profile` on `alignment`, built from the engine's
/// `ProfileSaveReview` and the session's changed-PVI list. Nothing is
/// written.
pub fn dialog(project_dir: &std::path::Path, alignment: &str, profile: &str, changes: &[PviChange], review: &ProfileSaveReview) -> SaveDialog {
    // No intro, and the alignment is not repeated in the title: the
    // window's title bar names it (B7).
    let mut dialog = SaveDialog::new(format!("Save profile '{profile}'?"), "");

    let change_lines = change_lines(changes);
    dialog.section(CHANGES, change_lines);

    // A link the edit drops makes the profile a profile of its own: say so
    // before Save, since the save can't put the link back.
    dialog.section("Detached links", detached_lines(alignment, profile, &review.detached));
    dialog.section(ALSO_UPDATED, follow_lines(review));
    dialog.section(LEFT, left_lines(review, false));
    dialog.set_corridors(project_dir, &review.corridors);
    dialog
}

/// The changed-PVI lines of a review, numbered like the profile window's
/// PVI table.
pub(crate) fn change_lines(changes: &[PviChange]) -> Vec<ReviewLine> {
    if changes.is_empty() {
        vec![ReviewLine::plain("No PVI changes.")]
    } else {
        changes.iter().map(|c| ReviewLine::plain(change_line(c))).collect()
    }
}

/// One changed-PVI line, numbered like the profile window's PVI table. The
/// engine's own `Display` is zero-based (it is its PVI index); the table
/// shows rows from one, so add one here, as the alignment review does for
/// elements. Stations use the displayed form (`0+020.00`) that HELP and the
/// PVI table use, not plain metres; elevations stay in metres.
fn change_line(change: &PviChange) -> String {
    let station = |s: f64| format_station(s, 2);
    match change {
        PviChange::Changed(d) => {
            let mut parts = Vec::new();
            if (d.after.station - d.before.station).abs() > SAME_STATION {
                parts.push(format!("station {} -> {}", station(d.before.station), station(d.after.station)));
            }
            if (d.after.elevation - d.before.elevation).abs() > 1e-9 {
                parts.push(format!("elevation {:.3} -> {:.3}", d.before.elevation, d.after.elevation));
            }
            if d.before.curve != d.after.curve {
                parts.push("curve changed".into());
            }
            format!("PVI {} (station {}): {}", d.saved + 1, station(d.before.station), parts.join(", "))
        }
        PviChange::Removed { saved, pvi } => format!("PVI {} (station {}): removed", saved + 1, station(pvi.station)),
        PviChange::Added { current, pvi } => format!("new PVI {} (station {})", current + 1, station(pvi.station)),
    }
}

/// What the save updates with the profile: rebuilt offsets and carried
/// superimposed profiles. Empty when nothing follows it; the review then
/// has no "Also updated" heading.
pub(crate) fn follow_lines(review: &ProfileSaveReview) -> Vec<ReviewLine> {
    let mut follows = Vec::new();
    for p in &review.offset_profiles {
        follows.push(ReviewLine::plain(format!("Profile '{}' on '{}': rebuilt from this profile.", p.name, p.alignment)));
    }
    for p in &review.superimposed {
        follows.push(ReviewLine::plain(format!(
            "Profile '{}' on '{}': carried from '{}' on '{}'.",
            p.name, p.alignment, p.from.profile, p.from.alignment
        )));
    }
    follows
}

/// The links the save drops, as warnings: an offset or superimposed profile
/// edited in the window becomes a profile of its own.
pub(crate) fn detached_lines(alignment: &str, profile: &str, detached: &ProfileDetached) -> Vec<ReviewLine> {
    let mut lines = Vec::new();
    if let Some(link) = &detached.offset_of {
        lines.push(ReviewLine::warning(format!(
            "Profile '{profile}' on '{alignment}': no longer an offset of '{}' (offset {:+.2} m); it becomes a profile of its own.",
            link.parent, link.dz
        )));
    }
    if let Some(link) = &detached.superimposed_of {
        lines.push(ReviewLine::warning(format!(
            "Profile '{profile}' on '{alignment}': no longer carried from '{}' on '{}'; it becomes a profile of its own.",
            link.profile, link.alignment
        )));
    }
    lines
}

/// The sample line groups the save leaves as they are, and, with
/// `corridors`, the corridors it made out of date (the dialog lists those
/// with their ticks instead).
pub(crate) fn left_lines(review: &ProfileSaveReview, corridors: bool) -> Vec<ReviewLine> {
    let mut lines = Vec::new();
    if corridors {
        lines.extend(crate::save_view::corridor_notice_lines(&review.corridors));
    }
    for s in &review.sample_lines {
        lines.push(ReviewLine::warning(format!("Sample line group '{}' on '{}': kept as it is.", s.name, s.alignment)));
    }
    lines
}

/// The save's label in the project's version history.
pub const HISTORY_LABEL: &str = "Editor Profile Save";

/// Carry out the review's decision. [`Decision::Cancel`] writes nothing;
/// [`Decision::Save`] writes through [`history::apply_both`], so the
/// window's saves are version history entries (the OCS watcher follows
/// them). The `Some` outcome holds the recorded save and what it detached.
pub fn decide(
    project: &Project,
    data: &ProfileData,
    decision: Decision,
) -> Result<Option<Recorded<BothApplied>>, String> {
    match decision {
        Decision::Cancel => Ok(None),
        Decision::Save => history::apply_both(project, None, Some(data), HISTORY_LABEL).map(Some),
    }
}

/// [`decide`], with the plan's unsaved edits written in the same Save and
/// the same history entry, before the profile.
pub fn decide_with_alignment(
    project: &Project,
    alignment: &str,
    plan: &AlignmentData,
    data: &ProfileData,
    decision: Decision,
) -> Result<Option<Recorded<BothApplied>>, String> {
    match decision {
        Decision::Cancel => Ok(None),
        Decision::Save => history::apply_both(
            project,
            Some((alignment, plan)),
            Some(data),
            crate::save_view::BOTH_HISTORY_LABEL,
        )
        .map(Some),
    }
}

/// The tools-panel notice after a save: what was written, what it detached
/// and what it left as it was.
pub fn notice(alignment: &str, profile: &str, applied: &ProfileSaveApplied) -> Notice {
    let mut lines = vec![ReviewLine::plain(format!("Saved profile '{profile}' on '{alignment}'."))];
    lines.extend(detached_lines(alignment, profile, &applied.detached));
    lines.extend(left_lines(&applied.review, true));
    Notice::new(lines)
}

/// The line that closes the notice of a profile Save on an alignment that
/// has no corridor yet (B5): the design profile was the last thing the
/// corridor waited for, and its button is in OCS, not in this window.
/// `None` once the alignment has a corridor (the notice then says what
/// happens to it).
pub fn next_line(has_corridor: bool) -> Option<ReviewLine> {
    (!has_corridor).then(|| ReviewLine::plain(crate::ocs_path::CREATE_CORRIDOR.next_line()))
}

/// `profile`'s file path inside the project, as a save manifest records it
/// (the engine's `history` writes the same `profile/<alignment>/<name>.json`
/// layout).
fn profile_relative_path(alignment: &str, profile: &str) -> String {
    format!("profile/{}/{}.json", file_stem(alignment), file_stem(profile))
}

/// `alignment`'s and `profile`'s names as the project stores them, so a name
/// typed in another case (or with `_` for a space) finds the right file; the
/// names as given when they can't be found.
fn stored_names(project: &Project, alignment: &str, profile: &str) -> (String, String) {
    let alignment = project.alignment(alignment).ok().and_then(|a| a.name).unwrap_or_else(|| alignment.to_owned());
    let profile = project.profile_name(&alignment, profile);
    (alignment, profile)
}

/// The stored profile's file as the window compares it: `Some(bytes)` when
/// it can be read, `None` when it is missing or unreadable. The window keeps
/// this at open and after every Save, so an outside change is noticed by
/// content, not by mtime.
pub fn stored_file(project: &Project, alignment: &str, profile: &str) -> Option<Vec<u8>> {
    let (alignment, profile) = stored_names(project, alignment, profile);
    std::fs::read(project.dir.join(profile_relative_path(&alignment, &profile))).ok()
}

/// Whether the stored profile no longer holds what the window last read or
/// wrote. `baseline` is [`stored_file`]'s bytes at that time; as with the
/// alignment window's check, two unreadable states are not a change.
pub fn stored_file_changed(project: &Project, alignment: &str, profile: &str, baseline: Option<&[u8]>) -> bool {
    stored_file(project, alignment, profile).as_deref() != baseline
}

/// This profile's saves, newest first: every save whose manifest names its
/// stored file, so a profile save and an alignment save that re-samples the
/// profile both count. The alignment filter is the alignment window's
/// ([`crate::restore_view::saves_for`]), shared so the two Restore lists
/// agree on which saves belong to the alignment.
pub fn saves_for(project: &Project, alignment: &str, profile: &str) -> Vec<SaveManifest> {
    let (alignment, profile) = stored_names(project, alignment, profile);
    let file = profile_relative_path(&alignment, &profile);
    crate::restore_view::saves_for(project, &alignment)
        .into_iter()
        .filter(|save| save.files.iter().any(|f| f.path == file))
        .collect()
}

/// Every save that touched one of `alignment`'s profile files, newest
/// first: what Restore lists when no design profile is shown (for example
/// after the last one was deleted), so a deleted profile can come back.
pub fn saves_touching_profiles(project: &Project, alignment: &str) -> Vec<SaveManifest> {
    let alignment = project.alignment(alignment).ok().and_then(|a| a.name).unwrap_or_else(|| alignment.to_owned());
    let prefix = format!("profile/{}/", file_stem(&alignment));
    crate::restore_view::saves_for(project, &alignment)
        .into_iter()
        .filter(|save| save.files.iter().any(|f| f.path.starts_with(&prefix)))
        .collect()
}

/// The shown profile's saves plus every save that touched a profile file of
/// `alignment` which no longer exists, newest first: with two design
/// profiles, a deleted one can still come back while the other is shown.
pub fn saves_for_shown_or_deleted(project: &Project, alignment: &str, profile: &str) -> Vec<SaveManifest> {
    let shown: Vec<String> = saves_for(project, alignment, profile).into_iter().map(|s| s.id).collect();
    let name = project.alignment(alignment).ok().and_then(|a| a.name).unwrap_or_else(|| alignment.to_owned());
    let prefix = format!("profile/{}/", file_stem(&name));
    saves_touching_profiles(project, alignment)
        .into_iter()
        .filter(|save| {
            shown.contains(&save.id)
                || save.files.iter().any(|f| f.path.starts_with(&prefix) && !project.dir.join(&f.path).exists())
        })
        .collect()
}

/// Whether `saves` holds one that is not the shown profile's own, so the
/// Restore window must not call the whole list "this profile's saves".
pub fn lists_other_profiles(project: &Project, alignment: &str, profile: &str, saves: &[SaveManifest]) -> bool {
    let own = saves_for(project, alignment, profile);
    saves.iter().any(|save| !own.iter().any(|o| o.id == save.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    use civil_engine::alignment::build::{self, Pi};
    use civil_engine::alignment::AlignmentData;
    use civil_engine::profile::{Pvi, ProfileLink, SuperimposeLink, VCurve};
    use civil_engine::profile_edit_session::ProfileEditSession;
    use civil_engine::save_review::{NamedOnAlignment, SuperimposedProfile};
    use civil_engine::Point;

    /// A fresh project folder for one test, removed when the test's thread
    /// ends even if it panics.
    fn temp(tag: &str) -> Project {
        let root = civil_engine::test_support::TempDir::new(&format!("editor-profile-save-{tag}"));
        Project::new("P", root.path())
    }

    fn alignment(name: &str) -> AlignmentData {
        let pis = [
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(0.0, 100.0), Some(50.0)),
            Pi::new(Point::new(100.0, 100.0), None),
        ];
        AlignmentData { name: Some(name.into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
    }

    fn profile(name: &str, alignment: &str) -> ProfileData {
        ProfileData {
            name: name.into(),
            alignment: alignment.into(),
            pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 100.5), Pvi::new(200.0, 102.0)],
            ..Default::default()
        }
    }

    fn stored_elevation(project: &Project) -> f64 {
        project.profiles("Main").into_iter().find(|p| p.name == "FG").unwrap().pvis[1].elevation
    }

    #[test]
    fn cancel_writes_nothing_and_save_writes_the_edit() {
        let project = temp("decide");
        project.save_alignment(&alignment("Main")).unwrap();
        let opened = profile("FG", "Main");
        project.save_profile(&opened).unwrap();
        let mut session = ProfileEditSession::open(&opened).expect("the profile opens");
        session.move_pvi(1, 100.0, 101.0).expect("the PVI moves");
        let data = session.data();
        let changes = session.changed_pvis();
        assert_eq!(changes.len(), 1, "one PVI moved: {changes:?}");

        // Cancel: the file is byte for byte what it was.
        let path = project.dir.join("profile/Main/FG.json");
        let before = std::fs::read(&path).unwrap();
        assert!(decide(&project, &data, Decision::Cancel).unwrap().is_none());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!((stored_elevation(&project) - 100.5).abs() < 1e-9);

        // Save: only now does the edit reach the file.
        let recorded = decide(&project, &data, Decision::Save).unwrap().expect("the save runs");
        assert!(recorded.applied.profile.expect("the profile part").replaced);
        assert!((stored_elevation(&project) - 101.0).abs() < 1e-9, "{}", stored_elevation(&project));

        // The window's Save is a version history entry that names the
        // profile's file, so the profile window's Restore list finds it.
        let saves = history::saves(&project);
        assert_eq!(saves.len(), 1, "one save recorded");
        assert_eq!(saves[0].label, HISTORY_LABEL);
        assert!(
            saves[0].files.iter().any(|f| f.path == "profile/Main/FG.json" && f.existed),
            "the profile file is in the save: {:?}",
            saves[0].files
        );
        assert_eq!(saves_for(&project, "Main", "FG").len(), 1);

        // Reopening from the saved file starts a fresh session.
        let saved = project.profiles("Main").into_iter().find(|p| p.name == "FG").unwrap();
        let reopened = ProfileEditSession::open(&saved).unwrap();
        assert!(!reopened.can_undo() && !reopened.can_redo(), "nothing left to undo past the save");
        assert!(reopened.changed_pvis().is_empty(), "nothing left to save");
    }

    #[test]
    fn the_dialog_lists_pvi_changes_links_followers_and_what_is_left_as_it_is() {
        let review = ProfileSaveReview {
            detached: ProfileDetached {
                offset_of: Some(ProfileLink { parent: "EG".into(), dz: 0.5 }),
                superimposed_of: Some(SuperimposeLink { profile: "PVI".into(), alignment: "Main".into() }),
            },
            offset_profiles: vec![NamedOnAlignment { alignment: "Main".into(), name: "EG Up".into() }],
            superimposed: vec![SuperimposedProfile {
                alignment: "Other".into(),
                name: "EG on Other".into(),
                from: SuperimposeLink { profile: "FG".into(), alignment: "Main".into() },
            }],
            corridors: vec![NamedOnAlignment { alignment: "Main".into(), name: "Main Road".into() }],
            sample_lines: vec![NamedOnAlignment { alignment: "Main".into(), name: "SL".into() }],
        };
        let changes = vec![
            PviChange::Changed(civil_engine::profile_edit_session::PviDifference {
                saved: 2,
                current: 2,
                before: Pvi::new(100.0, 100.0),
                after: Pvi { station: 110.0, elevation: 100.5, curve: Some(VCurve::Parabola { length: Some(30.0), k: None }) },
            }),
            PviChange::Removed { saved: 4, pvi: Pvi::new(300.0, 99.0) },
            PviChange::Added { current: 3, pvi: Pvi::new(150.0, 101.0) },
        ];
        let tmp = civil_engine::test_support::TempDir::new("psv-dialog");
        let dialog = dialog(tmp.path(), "Main", "FG", &changes, &review);

        assert_eq!(dialog.title, "Save profile 'FG'?");
        let section = |title: &str| dialog.sections.iter().find(|s| s.title == title).unwrap();
        // Numbered as the PVI table numbers rows (one-based), not the
        // engine's zero-based index; stations in the displayed form HELP and
        // the table use.
        let changes = &section(CHANGES).lines;
        assert!(changes[0].text.contains("PVI 3 (station 0+100.00)"), "{}", changes[0].text);
        assert!(changes[0].text.contains("station 0+100.00 -> 0+110.00"), "{}", changes[0].text);
        assert!(changes[0].text.contains("elevation 100.000 -> 100.500"), "{}", changes[0].text);
        assert!(changes[0].text.contains("curve changed"), "{}", changes[0].text);
        assert!(changes[1].text.contains("PVI 5 (station 0+300.00): removed"), "{}", changes[1].text);
        assert!(changes[2].text.contains("new PVI 4 (station 0+150.00)"), "{}", changes[2].text);

        let detached = &section("Detached links").lines;
        assert!(detached.iter().any(|l| l.text.contains("no longer an offset of 'EG'") && l.text.contains("+0.50 m")), "{detached:?}");
        assert!(detached.iter().any(|l| l.text.contains("no longer carried from 'PVI' on 'Main'")), "{detached:?}");
        assert!(detached.iter().all(|l| l.tone == crate::save_dialog::Tone::Warning));

        let follows: Vec<&str> = section(ALSO_UPDATED).lines.iter().map(|l| l.text.as_str()).collect();
        assert!(follows.iter().any(|l| l.contains("'EG Up' on 'Main': rebuilt from this profile")), "{follows:?}");
        assert!(follows.iter().any(|l| l.contains("'EG on Other' on 'Other'") && l.contains("'FG' on 'Main'")), "{follows:?}");

        let left: Vec<(&str, crate::save_dialog::Tone)> =
            section(LEFT).lines.iter().map(|l| (l.text.as_str(), l.tone)).collect();
        assert!(!left.iter().any(|(l, _)| l.contains("Corridor 'Main Road'")), "corridors are ticked, not listed: {left:?}");
        assert_eq!(dialog.corridors.len(), 1, "the corridor has its tick");
        assert_eq!(dialog.corridors[0].name, "Main Road");
        assert!(left.iter().any(|(l, _)| l.contains("Sample line group 'SL'")), "{left:?}");
        assert!(left.iter().all(|(_, tone)| *tone == crate::save_dialog::Tone::Warning), "warned: {left:?}");
    }

    #[test]
    fn an_edit_with_no_changes_still_says_so() {
        let review = ProfileSaveReview {
            detached: ProfileDetached { offset_of: None, superimposed_of: None },
            offset_profiles: Vec::new(),
            superimposed: Vec::new(),
            corridors: Vec::new(),
            sample_lines: Vec::new(),
        };
        let tmp = civil_engine::test_support::TempDir::new("psv-dialog2");
        let dialog = dialog(tmp.path(), "Main", "FG", &[], &review);
        let section = |title: &str| dialog.sections.iter().find(|s| s.title == title).unwrap();
        assert_eq!(section(CHANGES).lines[0].text, "No PVI changes.");
        assert!(section("Detached links").lines.is_empty(), "no link is dropped");
        assert!(section(ALSO_UPDATED).lines.is_empty(), "nothing follows: no line");
        assert_eq!(dialog.headings(), ["Changes"], "only the heading that has lines is shown");
        assert!(section(LEFT).lines.is_empty());
    }

    #[test]
    fn the_notice_names_the_profile_and_what_the_save_left_alone() {
        let applied = ProfileSaveApplied {
            review: ProfileSaveReview {
                detached: ProfileDetached { offset_of: None, superimposed_of: None },
                offset_profiles: Vec::new(),
                superimposed: Vec::new(),
                corridors: vec![NamedOnAlignment { alignment: "Main".into(), name: "Main Road".into() }],
                sample_lines: vec![NamedOnAlignment { alignment: "Main".into(), name: "SL".into() }],
            },
            detached: ProfileDetached {
                offset_of: Some(ProfileLink { parent: "EG".into(), dz: 0.0 }),
                superimposed_of: None,
            },
            replaced: true,
        };
        let notice = notice("Main", "FG", &applied);
        assert_eq!(notice.lines[0].text, "Saved profile 'FG' on 'Main'.");
        // B5: with no corridor on the alignment yet, the notice closes with
        // the step that follows; with one, it has nothing to add.
        assert_eq!(next_line(false).map(|l| l.text), Some("Next: Create Corridor (OCS: Road Design › Corridors).".to_owned()));
        assert_eq!(next_line(true), None);
        assert!(notice.lines[1].text.contains("no longer an offset of 'EG'"), "{:?}", notice.lines);
        assert!(notice.lines[2].text.contains("Corridor 'Main Road'"), "{:?}", notice.lines);
        assert!(notice.lines[3].text.contains("Sample line group 'SL'"), "{:?}", notice.lines);
    }

    #[test]
    fn the_conflict_helper_compares_the_profiles_stored_file() {
        let project = temp("conflict");
        project.save_alignment(&alignment("Main")).unwrap();
        project.save_profile(&profile("FG", "Main")).unwrap();

        let baseline = stored_file(&project, "Main", "FG");
        assert_eq!(baseline, Some(std::fs::read(project.dir.join("profile/Main/FG.json")).unwrap()));
        assert!(!stored_file_changed(&project, "Main", "FG", baseline.as_deref()));

        // Someone rewrites the profile outside the window: the content the
        // window read at open is no longer what is stored.
        let mut changed = profile("FG", "Main");
        changed.pvis[1].elevation = 105.0;
        project.save_profile(&changed).unwrap();
        assert!(stored_file_changed(&project, "Main", "FG", baseline.as_deref()));

        // A vanished file is a change from bytes; missing to missing is not.
        std::fs::remove_file(project.dir.join("profile/Main/FG.json")).unwrap();
        assert!(stored_file_changed(&project, "Main", "FG", baseline.as_deref()));
        assert!(!stored_file_changed(&project, "Main", "FG", None));
        assert_eq!(stored_file(&project, "Main", "FG"), None);
    }

    #[test]
    fn saves_for_lists_this_profiles_saves_newest_first() {
        let project = temp("saves");
        project.save_alignment(&alignment("Main")).unwrap();
        project.save_alignment(&alignment("Side")).unwrap();
        let eg = profile("EG", "Main");
        project.save_profile(&eg).unwrap();
        project.save_profile(&profile("FG", "Main")).unwrap();
        project.save_profile(&profile("Side EG", "Side")).unwrap();

        let first = history::apply_profile(&project, &eg, "First profile save").unwrap().save;
        let second = history::apply_profile(&project, &eg, "Second profile save").unwrap().save;
        history::apply_profile(&project, &profile("FG", "Main"), "Another profile").unwrap();
        history::apply_profile(&project, &profile("Side EG", "Side"), "Elsewhere").unwrap();

        let saves = saves_for(&project, "Main", "EG");
        let labels: Vec<&str> = saves.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(labels, ["Second profile save", "First profile save"], "newest first, this profile only");
        assert_eq!(saves[0].id, second.id);
        assert_eq!(saves[1].id, first.id);
        // A name matches ignoring only case, as the project's names do.
        assert_eq!(saves_for(&project, "main", "eg").len(), 2);
        assert!(saves_for(&project, "Main", "Missing").is_empty());
    }
}
