// SPDX-License-Identifier: LGPL-2.1-or-later
//! Save history: the files a save changes are recorded before the write,
//! Restore puts a whole save back, and each alignment keeps its last 20.

use std::collections::BTreeMap;
use std::path::Path;

use civil_engine::alignment::build::{self, Pi};
use civil_engine::alignment::{Alignment, AlignmentData, OffsetOf};
use civil_engine::history::{self, RestoreAction, RestoreChange, SaveManifest};
use civil_engine::pi_table as pitable;
use civil_engine::profile::{ProfileData, ProfileLink, Pvi, Source, SuperimposeLink};
use civil_engine::project::Project;
use civil_engine::surface::{Definition, SurfaceData, SurfaceStyle, Tin};
use civil_engine::Point;

mod common;

use common::temp;

/// A straight alignment from (northing, easting) `from` to `to`.
fn line(name: &str, from: (f64, f64), to: (f64, f64)) -> AlignmentData {
    let pis = vec![Pi::new(Point::new(from.0, from.1), None), Pi::new(Point::new(to.0, to.1), None)];
    AlignmentData { name: Some(name.into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
}

/// The plane z = 100 + 0.02 × northing over the 0..200 m square, stored as
/// the surface `Ground`.
fn write_ground(p: &Project) {
    let tin = Tin {
        vertices: vec![[0.0, 0.0, 100.0], [0.0, 200.0, 100.0], [200.0, 200.0, 104.0], [200.0, 0.0, 104.0]],
        triangles: vec![[0, 1, 2], [0, 2, 3]],
    };
    let s = SurfaceData {
        name: "Ground".into(),
        desc: None,
        definition: Definition::Tin,
        style: SurfaceStyle::default(),
        edits: Vec::new(),
        boundaries: Vec::new(),
        base: None,
        tin,
    };
    let dir = p.dir.join("surface");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Ground.json"), serde_json::to_string(&s).unwrap()).unwrap();
}

fn design(name: &str, alignment: &str, pvis: &[(f64, f64)]) -> ProfileData {
    ProfileData {
        name: name.into(),
        alignment: alignment.into(),
        source: Source::Layout,
        pvis: pvis.iter().map(|&(s, z)| Pvi::new(s, z)).collect(),
        ..Default::default()
    }
}

fn surface_profile(name: &str, alignment: &str, surface: &str, offset: f64, pvis: &[(f64, f64)]) -> ProfileData {
    ProfileData {
        name: name.into(),
        alignment: alignment.into(),
        source: Source::Surface { surface: surface.into(), offset },
        pvis: pvis.iter().map(|&(s, z)| Pvi::new(s, z)).collect(),
        ..Default::default()
    }
}

/// A project with everything an alignment save rewrites: offsets of
/// offsets, a ground profile and an offset profile following it, a design
/// profile and its offset, and a superimposed profile on another alignment.
fn project(tag: &str) -> Project {
    let p = temp(tag);
    write_ground(&p);
    p.save_alignment(&line("Main", (10.0, 100.0), (190.0, 100.0))).unwrap();
    p.save_alignment(&line("Other", (10.0, 110.0), (190.0, 110.0))).unwrap();

    let mut off = line("Main Offset", (10.0, 105.0), (190.0, 105.0));
    off.offset_of = Some(OffsetOf { parent: "Main".into(), offset: 5.0, ..Default::default() });
    p.save_alignment(&off).unwrap();
    let mut deep = line("Main Offset Deeper", (10.0, 110.0), (190.0, 110.0));
    deep.offset_of = Some(OffsetOf { parent: "Main Offset".into(), offset: 5.0, ..Default::default() });
    p.save_alignment(&deep).unwrap();

    let mut eg = surface_profile("EG", "Main", "Ground", 0.0, &[(0.0, 0.0), (180.0, 0.0)]);
    eg.desc = Some("Existing ground".into());
    p.save_profile(&eg).unwrap();
    let mut up = design("EG Up", "Main", &[(0.0, 2.0), (180.0, 2.0)]);
    up.offset_of = Some(ProfileLink { parent: "EG".into(), dz: 2.0 });
    p.save_profile(&up).unwrap();
    p.save_profile(&design("FG", "Main", &[(0.0, 105.0), (180.0, 105.0)])).unwrap();
    let mut fg_dup = design("FG Dup", "Main", &[(0.0, 106.0), (180.0, 106.0)]);
    fg_dup.offset_of = Some(ProfileLink { parent: "FG".into(), dz: 1.0 });
    p.save_profile(&fg_dup).unwrap();

    p.save_profile(&design("BP", "Other", &[(0.0, 50.0), (180.0, 50.0)])).unwrap();
    let mut sup = design("EG on Other", "Other", &[]);
    sup.superimposed_of = Some(SuperimposeLink { profile: "EG".into(), alignment: "Main".into() });
    p.write_profile(&sup).unwrap();
    p
}

/// Every file under the project folder, as path → bytes. `history/` is the
/// version history's own storage, not project data, so project scans leave
/// it out.
fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            let rel = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            if rel == "history" || rel.starts_with("history/") {
                continue;
            }
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                out.insert(rel, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// The files that differ between two trees, and whether each existed in
/// `before`.
fn differences(before: &BTreeMap<String, Vec<u8>>, after: &BTreeMap<String, Vec<u8>>) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    for (path, bytes) in after {
        match before.get(path) {
            Some(old) if old == bytes => {}
            Some(_) => out.push((path.clone(), true)),
            None => out.push((path.clone(), false)),
        }
    }
    for path in before.keys() {
        if !after.contains_key(path) {
            out.push((path.clone(), true));
        }
    }
    out
}

/// Every difference the save made is in its manifest, with the right
/// existence.
fn assert_recorded(save: &SaveManifest, before: &BTreeMap<String, Vec<u8>>, after: &BTreeMap<String, Vec<u8>>) {
    let changed = differences(before, after);
    assert!(!changed.is_empty());
    for (path, existed) in &changed {
        let file = save
            .files
            .iter()
            .find(|f| &f.path == path)
            .unwrap_or_else(|| panic!("{path} changed but is not in the save: {:?}", save.files));
        assert_eq!(file.existed, *existed, "{path}");
    }
}

#[test]
fn a_save_records_every_change_and_restore_gives_the_folder_back() {
    let p = project("roundtrip");
    let before = tree(&p.dir);
    let new = line("Main", (10.0, 100.0), (130.0, 100.0));
    let applied = history::apply(&p, "Main", &new, "Alignment save").unwrap();
    let save = applied.save;
    let after = tree(&p.dir);
    assert_recorded(&save, &before, &after);

    // The manifest names the save and every alignment the files belong to.
    assert_eq!(save.label, "Alignment save");
    assert!(!save.time.is_empty(), "the save has a time");
    for name in ["Main", "Main Offset", "Main Offset Deeper", "Other"] {
        assert!(save.alignments.iter().any(|a| a == name), "{name} missing: {:?}", save.alignments);
    }

    // The preview lists exactly the changed files and writes nothing.
    let preview = history::preview_restore(&p, &save.id).unwrap();
    assert_eq!(tree(&p.dir), after, "the preview wrote something");
    let mut listed: Vec<(String, RestoreAction)> =
        preview.changes.iter().map(|c| (c.path.clone(), c.action)).collect();
    listed.sort();
    let mut changed: Vec<(String, RestoreAction)> = differences(&before, &after)
        .into_iter()
        .map(|(path, existed)| (path, if existed { RestoreAction::Write } else { RestoreAction::Remove }))
        .collect();
    changed.sort();
    assert_eq!(listed, changed);

    // Restore gives the folder back byte for byte, history aside.
    let restored = history::restore(&p, &save.id).unwrap();
    assert_eq!(tree(&p.dir), before, "Restore did not put the project back");
    assert_eq!(history::saves(&p)[0].id, restored.save.id);
    assert_eq!(restored.save.label, "Restore of Alignment save");

    // Restore is itself a save: restoring it returns to the saved state.
    history::restore(&p, &restored.save.id).unwrap();
    assert_eq!(tree(&p.dir), after, "Restoring the restore is not an undo");
}

#[test]
fn a_save_a_command_drew_is_marked_drawn_in_its_manifest() {
    let p = temp("drawn");
    p.save_alignment(&line("Main", (0.0, 0.0), (100.0, 0.0))).unwrap();
    let drawn = history::apply_drawn(&p, "Main", &line("Main", (0.0, 0.0), (200.0, 0.0)), "Add line to alignment").unwrap();
    assert!(drawn.save.drawn, "the command drew the save itself");
    let plain = history::apply(&p, "Main", &line("Main", (0.0, 0.0), (100.0, 0.0)), "Editor save").unwrap();
    assert!(!plain.save.drawn, "an editor save leaves the drawing to the watcher");

    // The mark is in manifest.json: a later load reads it back.
    let loaded = history::saves(&p);
    let by_id = |id: &str| loaded.iter().find(|s| s.id == id).unwrap();
    assert!(by_id(&drawn.save.id).drawn);
    assert!(!by_id(&plain.save.id).drawn);
}

#[test]
fn restoring_a_save_the_project_already_matches_refuses_and_records_nothing() {
    let p = project("no-change");
    let new = line("Main", (10.0, 100.0), (130.0, 100.0));
    let save = history::apply(&p, "Main", &new, "Alignment save").unwrap().save;

    // Restoring it once puts the saved copies back...
    history::restore(&p, &save.id).unwrap();
    let after_first = tree(&p.dir);
    let count = history::saves(&p).len();

    // ...so the same save now has nothing to change.
    let err = history::restore(&p, &save.id).unwrap_err();
    assert!(err.contains("Nothing to restore"), "{err}");
    assert_eq!(tree(&p.dir), after_first, "a refused restore wrote a project file");
    assert_eq!(history::saves(&p).len(), count, "a refused restore recorded an entry");
}

#[test]
fn a_file_the_save_creates_is_recorded_absent_and_restore_removes_it() {
    let p = temp("new-file");
    p.save_alignment(&line("Main", (0.0, 0.0), (100.0, 0.0))).unwrap();
    let before = tree(&p.dir);

    let fg = design("FG", "Main", &[(0.0, 100.0), (100.0, 101.0)]);
    let applied = history::apply_profile(&p, &fg, "Profile save").unwrap();
    let save = applied.save;
    let after = tree(&p.dir);
    assert_recorded(&save, &before, &after);

    let file = save.files.iter().find(|f| f.path == "profile/Main/FG.json").expect("the new profile is recorded");
    assert!(!file.existed, "a file the save created is recorded as absent");
    let stored = p.dir.join("profile").join("Main").join("FG.json");
    assert!(stored.is_file(), "the save wrote the profile");

    let preview = history::preview_restore(&p, &save.id).unwrap();
    assert_eq!(
        preview.changes,
        vec![RestoreChange { path: "profile/Main/FG.json".into(), action: RestoreAction::Remove }]
    );

    history::restore(&p, &save.id).unwrap();
    assert!(!stored.exists(), "Restore removes a file the save created");
    assert_eq!(tree(&p.dir), before);
}

#[test]
fn one_save_writes_the_alignment_and_the_profile_and_restore_puts_both_back() {
    let p = project("both-parts");
    let before = tree(&p.dir);

    // One Save moves Main's end and edits the offset profile 'FG Dup',
    // which the alignment's own rebuild would otherwise rewrite from FG.
    let new_alignment = line("Main", (10.0, 100.0), (130.0, 100.0));
    let mut new_profile = design("FG Dup", "Main", &[(0.0, 120.0), (180.0, 120.0)]);
    new_profile.offset_of = Some(ProfileLink { parent: "FG".into(), dz: 2.0 });
    let applied = history::apply_both(
        &p,
        Some(("Main", &new_alignment)),
        Some(&new_profile),
        "Editor Save (alignment and profile)",
    )
    .unwrap();
    let save = applied.save;
    let after = tree(&p.dir);
    assert_recorded(&save, &before, &after);

    // Both parts were written, and they share one history entry.
    assert!(applied.applied.alignment.is_some(), "the alignment part ran");
    assert!(applied.applied.profile.is_some(), "the profile part ran");
    assert_eq!(history::saves(&p).len(), 1, "the save is one entry");
    for path in ["align/Main.json", "profile/Main/FG Dup.json"] {
        assert!(save.files.iter().any(|f| f.path == path), "{path} missing: {:?}", save.files);
    }

    // The profile edit won over the alignment save's rebuild of it: the
    // stored profile is the edited, detached one, not FG's offset.
    let stored = p.profiles("Main").into_iter().find(|q| q.name == "FG Dup").unwrap();
    assert!(stored.offset_of.is_none(), "the alignment's rebuild ran after the profile write");
    assert_eq!(stored.pvis[0].elevation, 120.0);

    // One Restore puts both files back byte for byte.
    history::restore(&p, &save.id).unwrap();
    assert_eq!(tree(&p.dir), before, "Restore did not put both parts back");
    let restored = history::saves(&p)[0].clone();
    assert!(restored.label.starts_with("Restore of Editor Save"), "{}", restored.label);
    for path in ["align/Main.json", "profile/Main/FG Dup.json"] {
        assert!(restored.files.iter().any(|f| f.path == path), "the restore's entry misses {path}");
    }
}

#[test]
fn each_alignment_keeps_the_last_twenty_and_a_shared_save_stays_while_any_has_it() {
    let p = temp("prune");
    p.save_alignment(&line("A", (0.0, 0.0), (100.0, 0.0))).unwrap();
    let mut b = line("B", (0.0, 5.0), (100.0, 5.0));
    b.offset_of = Some(OffsetOf { parent: "A".into(), offset: 5.0, ..Default::default() });
    p.save_alignment(&b).unwrap();
    p.save_alignment(&line("C", (0.0, 50.0), (100.0, 50.0))).unwrap();

    let c = || line("C", (0.0, 50.0), (100.0, 50.0));
    let a = || line("A", (0.0, 0.0), (100.0, 0.0));
    let b = || {
        let mut b = line("B", (0.0, 5.0), (100.0, 5.0));
        b.offset_of = Some(OffsetOf { parent: "A".into(), offset: 5.0, ..Default::default() });
        b
    };
    let count = |list: &[SaveManifest], label: &str| list.iter().filter(|s| s.label == label).count();

    // C-only saves: its last 20 stay.
    for _ in 0..25 {
        history::apply(&p, "C", &c(), "C").unwrap();
    }
    assert_eq!(history::saves(&p).len(), 20);

    // Saving A rebuilds its offset B, so one save touches both.
    for _ in 0..5 {
        history::apply(&p, "A", &a(), "both").unwrap();
    }
    let list = history::saves(&p);
    assert_eq!(list.len(), 25, "20 C saves plus the 5 shared ones");
    assert_eq!(count(&list, "both"), 5);

    // B-only saves push the shared ones out of B's last 20, but A still
    // keeps them, so they stay.
    for _ in 0..20 {
        history::apply(&p, "B", &b(), "B").unwrap();
    }
    let list = history::saves(&p);
    assert_eq!(list.len(), 45, "20 C, 5 shared kept by A, 20 B");
    assert_eq!(count(&list, "both"), 5);

    // A's 20 new saves push the shared ones out of A's last 20 too; neither
    // alignment keeps them now, so they go.
    for _ in 0..20 {
        history::apply(&p, "A", &a(), "A again").unwrap();
    }
    let list = history::saves(&p);
    assert_eq!(list.len(), 40, "20 C and A's last 20");
    assert_eq!(count(&list, "both"), 0, "a save no alignment keeps is pruned");
    assert_eq!(count(&list, "B"), 0);
    assert_eq!(count(&list, "C"), 20);
    assert_eq!(count(&list, "A again"), 20);
}

#[test]
fn a_finished_save_is_marked_after_its_writes() {
    let p = project("marker");
    let new = line("Main", (10.0, 100.0), (130.0, 100.0));
    let save = history::apply(&p, "Main", &new, "Alignment save").unwrap().save;
    assert!(history::finished(&p, &save.id), "an applied save is marked finished");

    let fg = design("FG 2", "Main", &[(0.0, 105.0), (130.0, 105.0)]);
    let save = history::apply_profile(&p, &fg, "Profile save").unwrap().save;
    assert!(history::finished(&p, &save.id), "an applied profile save is marked finished");

    let restored = history::restore(&p, &save.id).unwrap();
    assert!(history::finished(&p, &restored.save.id), "Restore's own save is marked finished");
}

#[cfg(unix)]
#[test]
fn a_save_that_fails_after_its_entry_exists_is_marked_finished() {
    use std::os::unix::fs::PermissionsExt;

    let p = project("marker-failed");
    // The save can read the alignment folder (the review and the copies do)
    // but not write into it: it fails once its history entry is in place.
    let dir = p.dir.join("align");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    // Root writes regardless; then the failure can't be staged.
    if std::fs::OpenOptions::new().write(true).open(dir.join("Main.json")).is_ok() {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        eprintln!("skipped: running as root, a read-only folder does not stop the write");
        return;
    }
    let new = line("Main", (10.0, 100.0), (130.0, 100.0));
    let err = history::apply(&p, "Main", &new, "Alignment save").unwrap_err();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!err.is_empty());

    let saves = history::saves(&p);
    assert_eq!(saves.len(), 1, "the failed save keeps its entry");
    assert!(history::finished(&p, &saves[0].id), "a failed save is marked: its files may have changed");
}

#[test]
fn a_failed_copy_stops_the_save_with_nothing_written() {
    let p = project("copy-fails");
    let before = tree(&p.dir);
    // A file where the history folder should be makes every copy fail.
    let history = p.dir.join("history");
    std::fs::write(&history, b"not a folder").unwrap();

    let new = line("Main", (10.0, 100.0), (130.0, 100.0));
    let err = history::apply(&p, "Main", &new, "Alignment save").unwrap_err();
    assert!(err.contains("Cannot create"), "{err}");
    assert_eq!(tree(&p.dir), before, "a failed copy wrote a project file");

    let fg = design("FG", "Main", &[(0.0, 105.0), (130.0, 105.0)]);
    let err = history::apply_profile(&p, &fg, "Profile save").unwrap_err();
    assert!(err.contains("Cannot create"), "{err}");
    assert_eq!(tree(&p.dir), before, "a failed copy wrote a project file");
}

fn write_corridor(p: &Project, name: &str, alignment: &str, profile: &str) {
    let c = civil_engine::corridor::CorridorData {
        name: name.into(),
        alignment: alignment.into(),
        profile: profile.into(),
        assembly: "Assembly".into(),
        surface: None,
        start: None,
        end: None,
        frequency: 10.0,
        targets: Vec::new(),
        elevation_targets: Vec::new(),
        regions: Vec::new(),
        slots: Default::default(),
        curve_frequency: None,
    };
    let dir = p.dir.join("corridor");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{name}.json")), serde_json::to_string(&c).unwrap()).unwrap();
}

#[test]
fn restore_marks_the_corridors_that_use_what_it_changed() {
    use civil_engine::corridor_state;
    let p = project("restore-marks");
    write_corridor(&p, "Main Road", "Main", "FG");
    write_corridor(&p, "Other Road", "Other", "BP");
    let new = line("Main", (10.0, 100.0), (130.0, 100.0));
    let save = history::apply(&p, "Main", &new, "Alignment save").unwrap().save;
    // The save itself marked the corridor; a rebuild would clear it.
    corridor_state::clear_out_of_date(&p.dir, "Main Road").unwrap();
    corridor_state::set_rebuild_after_save(&p.dir, "Other Road", false).unwrap();

    history::restore(&p, &save.id).unwrap();
    let state = corridor_state::read(&p.dir, "Main Road");
    assert_eq!(state.out_of_date.as_deref(), Some("Restore of Alignment save"));
    assert!(state.rebuild_after_save, "a corridor with no state defaults to ticked");
    assert_eq!(corridor_state::read(&p.dir, "Other Road").out_of_date, None, "an unrelated corridor stays up to date");
}

/// A corridor that was out of date already keeps its older reason through
/// a Restore (hunt 5, answer 3e): what failed first is still what to fix.
#[test]
fn restore_keeps_a_corridors_older_out_of_date_reason() {
    use civil_engine::corridor_state;
    let p = project("restore-keeps-reason");
    write_corridor(&p, "Main Road", "Main", "FG");
    let new = line("Main", (10.0, 100.0), (130.0, 100.0));
    let save = history::apply(&p, "Main", &new, "Alignment save").unwrap().save;
    corridor_state::mark_out_of_date(&p.dir, "Main Road", "Rebuild failed: no surface 'EG'").unwrap();

    history::restore(&p, &save.id).unwrap();
    assert_eq!(corridor_state::read(&p.dir, "Main Road").out_of_date.as_deref(), Some("Rebuild failed: no surface 'EG'"));
    // A newer cause that is not a Restore still replaces it.
    corridor_state::mark_out_of_date(&p.dir, "Main Road", "Alignment 'Main' was saved").unwrap();
    assert_eq!(corridor_state::read(&p.dir, "Main Road").out_of_date.as_deref(), Some("Alignment 'Main' was saved"));
}

#[test]
fn restoring_a_profile_save_marks_the_corridors_on_that_profile_only() {
    use civil_engine::corridor_state;
    let p = project("restore-marks-profile");
    write_corridor(&p, "On FG", "Main", "FG");
    write_corridor(&p, "On BP", "Other", "BP");
    let edited = design("BP", "Other", &[(0.0, 60.0), (180.0, 60.0)]);
    let save = history::apply_profile(&p, &edited, "Profile save").unwrap().save;
    for n in ["On FG", "On BP"] {
        corridor_state::clear_out_of_date(&p.dir, n).unwrap();
    }
    history::restore(&p, &save.id).unwrap();
    assert_eq!(corridor_state::read(&p.dir, "On BP").out_of_date.as_deref(), Some("Restore of Profile save"));
    assert_eq!(corridor_state::read(&p.dir, "On FG").out_of_date, None);
}

/// The editor's Save writes the alignment and rebuilds its offsets; the PI
/// tables of both are kept in step, so the next grip drag or PI tool on
/// either is not blocked as an unapplied table, and Restore puts them back.
#[test]
fn an_editor_save_keeps_the_pi_tables_of_an_alignment_and_its_offsets_in_step() {
    let p = project("editor-tables");
    // Both have a table of their own, as RD_ALIGNEDIT leaves one.
    for name in ["Main", "Main Offset"] {
        let a = Alignment::new(&p.alignment_stored(name).unwrap()).unwrap();
        pitable::write(&p.pi_table_path(name), &build::to_pi_table_with_stations(&a).unwrap()).unwrap();
    }
    let before: Vec<(String, Vec<u8>, Vec<u8>)> = ["Main", "Main Offset"]
        .iter()
        .map(|n| (n.to_string(), std::fs::read(p.alignment_path(n)).unwrap(), std::fs::read(p.pi_table_path(n)).unwrap()))
        .collect();

    // The editor's Save (an alignment and a profile would go in one entry).
    let new = line("Main", (10.0, 100.0), (130.0, 100.0));
    let recorded = history::apply_both(&p, Some(("Main", &new)), None, "Editor Save").unwrap();
    let applied = recorded.applied.alignment.as_ref().expect("the alignment part");
    for name in ["Main", "Main Offset"] {
        let a = Alignment::new(&p.alignment_stored(name).unwrap()).unwrap();
        let table = pitable::read(&p.pi_table_path(name)).unwrap();
        assert_eq!(pitable::unchanged(&a, &table), Some(true), "{name}'s table follows the save");
        assert!(applied.tables.rewritten.iter().any(|n| n == name), "{name} not reported: {:?}", applied.tables.rewritten);
    }
    assert!(applied.tables.left.is_empty(), "{:?}", applied.tables.left);

    // Restore puts the alignment, the offset and both tables back.
    history::restore(&p, &recorded.save.id).unwrap();
    for (name, alignment, table) in before {
        assert_eq!(std::fs::read(p.alignment_path(&name)).unwrap(), alignment, "{name} not restored");
        assert_eq!(std::fs::read(p.pi_table_path(&name)).unwrap(), table, "{name}'s table not restored");
    }
}

/// A table holding changes not applied yet is the user's: the save leaves
/// the alignment's and the offset's alone, and reports both by name.
#[test]
fn a_save_leaves_pi_tables_with_changes_not_applied_yet_alone() {
    let p = project("table-edits");
    for name in ["Main", "Main Offset"] {
        let a = Alignment::new(&p.alignment_stored(name).unwrap()).unwrap();
        let mut rows = build::to_pi_table_with_stations(&a).unwrap();
        rows[1].0.point.e += 3.0;
        pitable::write(&p.pi_table_path(name), &rows).unwrap();
    }
    let before: Vec<Vec<u8>> = ["Main", "Main Offset"].iter().map(|n| std::fs::read(p.pi_table_path(n)).unwrap()).collect();

    let new = line("Main", (10.0, 100.0), (130.0, 100.0));
    let applied = history::apply(&p, "Main", &new, "Editor save").unwrap().applied;

    assert!(applied.tables.rewritten.is_empty(), "{:?}", applied.tables.rewritten);
    for (name, bytes) in ["Main", "Main Offset"].iter().zip(&before) {
        assert_eq!(&std::fs::read(p.pi_table_path(name)).unwrap(), bytes, "{name}'s edited table was overwritten");
        assert!(applied.tables.left.iter().any(|n| n == name), "{name} not reported: {:?}", applied.tables.left);
    }
}
