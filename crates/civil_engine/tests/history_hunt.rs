// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunt 18: project history and files. See `docs/history-hunt.md`.
//!
//! Each test asks whether a save, a Restore or a damaged entry keeps the
//! project's files and the history honest: nothing written when a save is
//! refused, a damaged entry refused before any write, a failed write
//! recoverable by restoring the restore, and a copy of the user's Cad_Test
//! project going there and back byte for byte.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use civil_engine::alignment::build::{self, Pi};
use civil_engine::alignment::{AlignmentData, OffsetOf};
use civil_engine::history::{self, RestoreAction, RestoreChange};
use civil_engine::profile::{ProfileData, ProfileLink, Pvi, Source};
use civil_engine::project::Project;
use civil_engine::surface::{Definition, SurfaceData, SurfaceStyle, Tin};
use civil_engine::test_support::TempDir;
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

    // The drainage factors the editor's tab saves; a rename must take them.
    std::fs::create_dir_all(p.dir.join("drainage")).unwrap();
    std::fs::write(p.drainage_path("Main"), r#"{"text9":0.002,"text10":5.0}"#).unwrap();
    p.save_profile(&design("BP", "Other", &[(0.0, 50.0), (180.0, 50.0)])).unwrap();
    let mut sup = design("EG on Other", "Other", &[]);
    sup.superimposed_of = Some(civil_engine::profile::SuperimposeLink { profile: "EG".into(), alignment: "Main".into() });
    p.write_profile(&sup).unwrap();
    p
}

/// Every file under the project folder, as path → bytes, `history/` aside.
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

/// Write a crafted entry `id` under the project's history with `manifest`.
fn craft(p: &Project, id: &str, manifest: &str) {
    let dir = p.dir.join("history").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("manifest.json"), manifest).unwrap();
}

/// A corrupt manifest is left out of the list and refused by a Restore
/// before anything is written; so are an entry with no manifest, a file
/// where an entry folder belongs, and an id that names a path.
#[test]
fn a_corrupt_or_missing_manifest_is_skipped_and_refused() {
    let p = temp("hunt-corrupt");
    p.save_alignment(&line("Main", (0.0, 0.0), (100.0, 0.0))).unwrap();
    let good = history::apply(&p, "Main", &line("Main", (0.0, 0.0), (120.0, 0.0)), "Good").unwrap().save;
    craft(&p, "save-broken", "{ this is not json");
    std::fs::create_dir_all(p.dir.join("history").join("save-empty")).unwrap();
    std::fs::write(p.dir.join("history").join("save-plain-file"), b"not an entry").unwrap();
    craft(&p, "save-id-missing", r#"{"time":"2026-01-01T00:00:00Z","label":"x","files":[]}"#);

    let listed = history::saves(&p);
    assert_eq!(listed.len(), 1, "only the good save is a save: {:?}", listed.iter().map(|s| &s.id).collect::<Vec<_>>());
    assert_eq!(listed[0].id, good.id);

    let before = tree(&p.dir);
    let entries = history::saves(&p).len();
    for bad in ["save-broken", "save-empty", "save-plain-file"] {
        let e = history::restore(&p, bad).unwrap_err();
        assert!(e.contains(bad) || e.contains("manifest.json"), "{bad}: {e}");
        assert!(history::preview_restore(&p, bad).is_err(), "{bad} preview");
    }
    for id in ["../align/Main", ".staging-x", "", "a/b", "a\\b"] {
        assert!(
            history::restore(&p, id).unwrap_err().contains("not a save id"),
            "{id:?} must not name a save"
        );
    }
    assert_eq!(tree(&p.dir), before, "a refused Restore wrote a project file");
    assert_eq!(history::saves(&p).len(), entries, "a refused Restore recorded an entry");
    assert!(!history::finished(&p, "save-broken"));
}

/// A save whose entry has lost a copy is refused before it records or
/// writes anything, even when several files would change.
#[test]
fn a_missing_or_damaged_snapshot_refuses_the_restore_with_nothing_written() {
    let p = project("hunt-snapshot");
    let before = tree(&p.dir);
    let save = history::apply(&p, "Main", &line("Main", (10.0, 100.0), (130.0, 100.0)), "Save").unwrap().save;
    let after = tree(&p.dir);
    assert_ne!(before, after, "the save changed files");

    // The copy of one file is gone; the alignment and several profiles
    // would also have to come back.
    let entry = p.dir.join("history").join(&save.id);
    let snapshot = entry.join("files").join("profile").join("Main").join("EG.json");
    assert!(snapshot.is_file(), "the save keeps the profile it re-sampled");
    std::fs::remove_file(&snapshot).unwrap();
    let e = history::restore(&p, &save.id).unwrap_err();
    assert!(e.contains("missing its copy"), "{e}");
    let e = history::preview_restore(&p, &save.id).unwrap_err();
    assert!(e.contains("missing its copy"), "{e}");
    assert_eq!(tree(&p.dir), after, "a damaged entry wrote a project file");
    assert_eq!(history::saves(&p).len(), 1, "a damaged entry recorded a save");

    // A copy replaced by a folder is refused the same way.
    std::fs::create_dir_all(&snapshot).unwrap();
    let e = history::restore(&p, &save.id).unwrap_err();
    assert!(e.contains("missing its copy"), "{e}");
    assert_eq!(tree(&p.dir), after);
}

/// A manifest that points outside the project, at an absolute path, or at a
/// path with an empty, `.` or `..` part is refused before any write; a file
/// beside the project is not touched.
#[test]
fn a_manifest_path_outside_the_project_is_refused() {
    let root = TempDir::new("engine-hunt-escape-holder");
    let dir = root.path().join("P");
    std::fs::create_dir_all(&dir).unwrap();
    let p = Project::new("P", &dir);
    p.save_alignment(&line("Main", (0.0, 0.0), (100.0, 0.0))).unwrap();
    let good = history::apply(&p, "Main", &line("Main", (0.0, 0.0), (120.0, 0.0)), "Good").unwrap().save;
    let outside = root.path().join("outside.json");
    std::fs::write(&outside, b"keep me").unwrap();
    let outside_before = std::fs::read(&outside).unwrap();
    let before = tree(&dir);

    let manifest = |path: &str| {
        format!(
            r#"{{"id":"x","time":"2026-01-01T00:00:00Z","label":"bad","alignments":["Main"],"files":[{{"path":"{path}","existed":true}}]}}"#
        )
    };
    for (id, path) in [
        ("save-dotdot", "../outside.json"),
        ("save-absolute", "/etc/hostname"),
        ("save-empty-part", "align//Main.json"),
        ("save-dot-part", "./align/Main.json"),
        // JSON needs a doubled backslash to carry one.
        ("save-backslash", "align\\\\Main.json"),
    ] {
        craft(&p, id, &manifest(path));
        let e = history::restore(&p, id).unwrap_err();
        assert!(e.contains("not a project file path"), "{id}: {e}");
    }
    assert_eq!(std::fs::read(&outside).unwrap(), outside_before, "a file beside the project changed");
    assert_eq!(tree(&dir), before, "a refused path wrote a project file");
    let ids: Vec<String> = history::saves(&p).into_iter().map(|s| s.id).collect();
    assert!(ids.contains(&good.id), "the good save is still listed: {ids:?}");
}

/// A project file that has gone missing since the save is written back from
/// the entry, parent folders and all, and the project is as it was.
#[test]
fn restore_writes_back_a_project_file_that_has_gone_missing() {
    let p = temp("hunt-missing-target");
    p.save_alignment(&line("Main", (0.0, 0.0), (100.0, 0.0))).unwrap();
    let before = tree(&p.dir);
    let save = history::apply(&p, "Main", &line("Main", (0.0, 0.0), (200.0, 0.0)), "Save").unwrap().save;
    std::fs::remove_file(p.alignment_path("Main")).unwrap();
    std::fs::remove_dir_all(p.dir.join("profile")).unwrap_or_default();

    let preview = history::preview_restore(&p, &save.id).unwrap();
    assert!(
        preview.changes.contains(&RestoreChange { path: "align/Main.json".into(), action: RestoreAction::Write }),
        "{:?}",
        preview.changes
    );
    history::restore(&p, &save.id).unwrap();
    assert_eq!(tree(&p.dir), before, "Restore put the missing file and profiles back");
}

/// The editor's rename (and RD_ALIGNRENAME, through the same
/// `rename_alignment`) moves the working alignment to the new name (hunt 5,
/// answer 3a: `working.json` kept the old one).
#[test]
fn a_rename_moves_the_working_alignment() {
    let p = project("hunt-rename-working");
    std::fs::write(p.dir.join("working.json"), r#"{"alignment":"Main"}"#).unwrap();
    history::apply_rename_alignment(&p, "Main", "Trunk", "Rename").unwrap();
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(p.dir.join("working.json")).unwrap()).unwrap();
    assert_eq!(v["alignment"], "Trunk");
}

/// A rename is undone by its Restore: every file of the old name comes back,
/// the new name's files go, and the restore's own entry carries the pair the
/// other way round so a watcher moves the drawing back.
#[test]
fn restoring_a_rename_puts_every_file_back_and_records_the_pair_reversed() {
    let p = project("hunt-rename");
    let before = tree(&p.dir);
    let rename = history::apply_rename_alignment(&p, "Main", "Trunk", "Rename").unwrap();
    assert!(p.alignment("Trunk").is_ok());
    assert!(p.alignment("Main").is_err());
    assert!(p.drainage_path("Trunk").is_file(), "the drainage factors follow the alignment");
    assert!(!p.drainage_path("Main").exists(), "and are not left under the old name");
    assert_ne!(tree(&p.dir), before);

    let restored = history::restore(&p, &rename.save.id).unwrap();
    assert_eq!(tree(&p.dir), before, "Restore did not put every renamed file back");
    assert_eq!(restored.save.renamed, vec![["Trunk".to_owned(), "Main".to_owned()]]);
    // A rename has no deleted alignment to erase.
    assert!(restored.save.deleted.is_empty());

    // Restoring the restore renames again, and the pair is the other way.
    history::restore(&p, &restored.save.id).unwrap();
    assert!(p.alignment("Trunk").is_ok());
    assert_eq!(history::saves(&p)[0].renamed, vec![["Main".to_owned(), "Trunk".to_owned()]]);
}

/// An alignment whose profile folder holds deleted profiles (`deleted/`)
/// renamed: they go with it (no folder is left under the old name), so the
/// rename back is not refused; the rename's Restore puts them back too.
#[test]
fn a_rename_takes_the_deleted_profiles_along() {
    let p = project("hunt-rename-bin");
    p.delete_profile("Main", "FG Dup").unwrap();
    assert!(p.dir.join("profile/Main/deleted/FG Dup.json").is_file());
    let before = tree(&p.dir);
    let rename = history::apply_rename_alignment(&p, "Main", "Trunk", "Rename").unwrap();
    assert!(p.dir.join("profile/Trunk/deleted/FG Dup.json").is_file(), "the deleted profile follows");
    assert!(!p.dir.join("profile/Main").exists(), "nothing is left under the old name");
    let restored = history::restore(&p, &rename.save.id).unwrap();
    assert_eq!(tree(&p.dir), before, "Restore did not put the deleted profile back");
    // Renamed and back by hand.
    history::restore(&p, &restored.save.id).unwrap();
    history::apply_rename_alignment(&p, "Trunk", "Main", "Rename back").unwrap();
    assert!(p.dir.join("profile/Main/deleted/FG Dup.json").is_file());
    // A folder an older rename left holding only `deleted/` is no block.
    std::fs::create_dir_all(p.dir.join("profile/Spur/deleted")).unwrap();
    std::fs::write(p.dir.join("profile/Spur/deleted/Old.json"), "{}").unwrap();
    history::apply_rename_alignment(&p, "Main", "Spur", "Onto a leftover").unwrap();
    assert!(p.dir.join("profile/Spur/deleted/Old.json").is_file() && p.dir.join("profile/Spur/deleted/FG Dup.json").is_file());
    assert!(p.profiles("Spur").iter().any(|q| q.name == "FG"));
}

/// A surface or corridor deleted and then brought back by version history
/// is not offered as deleted any more: the copy the delete moved to
/// `deleted/` is stale, and the Restore command would refuse it.
#[test]
fn a_surface_or_corridor_brought_back_by_version_history_is_not_listed_as_deleted() {
    let p = temp("hunt-restore-bin");
    std::fs::create_dir_all(p.dir.join("surface").join("labels")).unwrap();
    std::fs::write(
        p.surface_path("Ground"),
        r#"{"name":"Ground","definition":{"type":"Tin"},"tin":{"vertices":[],"triangles":[]}}"#,
    )
    .unwrap();
    std::fs::write(p.surface_labels_path("Ground"), "[]").unwrap();
    let delete = history::apply_surface_delete(&p, "Ground", "RD_SURFDELETE").unwrap();
    assert_eq!(history::deleted_surfaces(&p).len(), 1, "the delete is listed");
    history::restore(&p, &delete.save.id).unwrap();
    assert!(p.surface_stored("Ground").is_ok(), "the surface is back");
    assert!(
        history::deleted_surfaces(&p).is_empty(),
        "a surface the project has is still offered as deleted: {:?}",
        history::deleted_surfaces(&p).iter().map(|d| &d.name).collect::<Vec<_>>()
    );

    std::fs::create_dir_all(p.dir.join("corridor")).unwrap();
    std::fs::write(
        p.corridor_path("C"),
        r#"{"name":"C","alignment":"Main","profile":"FG","assembly":"Road","frequency":10.0}"#,
    )
    .unwrap();
    let delete = history::apply_corridor_delete(&p, "C", "RD_CORRDELETE").unwrap();
    assert_eq!(history::deleted_corridors(&p).len(), 1, "the delete is listed");
    history::restore(&p, &delete.save.id).unwrap();
    assert!(p.corridor_stored("C").is_ok(), "the corridor is back");
    assert!(
        history::deleted_corridors(&p).is_empty(),
        "a corridor the project has is still offered as deleted"
    );
}

/// A save that cannot build its review writes no file and records no entry,
/// for either part of an apply_both.
#[test]
fn an_apply_both_that_cannot_build_its_review_records_and_writes_nothing() {
    let p = project("hunt-both-refused");
    let before = tree(&p.dir);
    let e = history::apply_both(&p, None, None, "Nothing").unwrap_err();
    assert!(e.contains("no alignment and no profile"), "{e}");

    // A good alignment part with a profile whose alignment is gone: the
    // profile review fails, so the alignment is not written either. (An
    // alignment name the project does not have is a new alignment, which a
    // Save may add: that is not a refusal.)
    let main = line("Main", (10.0, 100.0), (130.0, 100.0));
    let pr = design("FG Gone", "Gone", &[(0.0, 1.0), (100.0, 1.0)]);
    let e = history::apply_both(&p, Some(("Main", &main)), Some(&pr), "Bad profile").unwrap_err();
    assert!(e.contains("not in the project"), "{e}");

    assert_eq!(tree(&p.dir), before, "a refused save wrote a project file");
    assert!(history::saves(&p).is_empty(), "a refused save recorded an entry");
}

#[cfg(unix)]
fn set_read_only(path: &Path, read_only: bool) {
    use std::os::unix::fs::PermissionsExt;
    let dir = path.is_dir();
    let mode = match (dir, read_only) {
        (true, true) => 0o555,
        (true, false) => 0o755,
        (false, true) => 0o444,
        (false, false) => 0o644,
    };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// A read-only folder really stops a file being created in it (false for
/// root).
#[cfg(unix)]
fn writes_are_blocked(dir: &Path) -> bool {
    let probe = dir.join(".write-probe");
    let blocked = std::fs::write(&probe, b"x").is_err();
    let _ = std::fs::remove_file(probe);
    blocked
}

/// A read-only file really stops a write (false for root).
#[cfg(unix)]
fn file_writes_are_blocked(path: &Path) -> bool {
    std::fs::OpenOptions::new().write(true).open(path).is_err()
}

/// When the alignment part is written and the profile part then fails, the
/// save keeps its finished entry and Restore puts the alignment back; the
/// profile file was never written.
#[cfg(unix)]
#[test]
fn a_failed_profile_part_keeps_the_entry_and_restore_undoes_the_alignment() {
    let p = project("hunt-both-half");
    let before = tree(&p.dir);
    let profile_dir = p.dir.join("profile").join("Main");
    set_read_only(&profile_dir, true);
    if !writes_are_blocked(&profile_dir) {
        set_read_only(&profile_dir, false);
        eprintln!("skipped: running as root, a read-only folder does not stop the write");
        return;
    }
    let main = line("Main", (10.0, 100.0), (130.0, 100.0));
    let new_profile = design("New FG", "Main", &[(0.0, 120.0), (180.0, 120.0)]);
    let e = history::apply_both(&p, Some(("Main", &main)), Some(&new_profile), "Half save").unwrap_err();
    set_read_only(&profile_dir, false);
    assert!(!e.is_empty());

    // The alignment part ran; the profile part did not write its file.
    assert_ne!(std::fs::read(p.alignment_path("Main")).unwrap(), before["align/Main.json"]);
    assert!(!profile_dir.join("New FG.json").exists(), "the failed save wrote the profile");
    let saves = history::saves(&p);
    assert_eq!(saves.len(), 1, "the half-done save keeps its entry");
    assert!(history::finished(&p, &saves[0].id), "its files may have changed, so it is marked");

    // Restore puts the folder back exactly as the save found it.
    history::restore(&p, &saves[0].id).unwrap();
    assert_eq!(tree(&p.dir), before, "Restore did not undo the half-done save");
}

/// A Restore that fails partway keeps its own entry marked finished, and
/// restoring that entry undoes what the failed Restore had already written.
#[cfg(unix)]
#[test]
fn a_partial_restore_write_is_undone_by_restoring_the_restore() {
    let p = project("hunt-restore-half");
    let before = tree(&p.dir);
    let save = history::apply(&p, "Main", &line("Main", (10.0, 100.0), (130.0, 100.0)), "Save").unwrap().save;
    let after = tree(&p.dir);
    assert_ne!(before, after);

    // The alignment files are written first, then the copy of one profile
    // fails: that profile's file is read-only.
    let eg = p.dir.join("profile").join("Main").join("EG.json");
    set_read_only(&eg, true);
    if !file_writes_are_blocked(&eg) {
        set_read_only(&eg, false);
        eprintln!("skipped: running as root, a read-only file does not stop the write");
        return;
    }
    let e = history::restore(&p, &save.id).unwrap_err();
    set_read_only(&eg, false);
    assert!(e.contains("Cannot write"), "{e}");

    let saves = history::saves(&p);
    assert_eq!(saves.len(), 2, "the Save and the failed Restore");
    let restore_entry = &saves[0];
    assert!(restore_entry.label.starts_with("Restore of Save"), "{}", restore_entry.label);
    assert!(history::finished(&p, &restore_entry.id), "the failed Restore is marked: its files may have changed");

    // Restoring the failed Restore puts back everything the Restore had
    // already written, which is the state right after the Save.
    history::restore(&p, &restore_entry.id).unwrap();
    assert_eq!(tree(&p.dir), after, "restoring the restore did not undo the partial restore");
}

/// The user's Cad_Test project, copied to a temporary folder: every save's
/// preview writes nothing, one Restore changes exactly what its preview
/// listed, and restoring that Restore returns the copy byte for byte. The
/// original is never written.
#[test]
fn a_copy_of_cad_test_previews_and_restores_without_touching_the_original() {
    let source = std::env::var_os("CIVIL_CAD_TEST")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("CivilProjects").join("Cad_Test")));
    let Some(source) = source.filter(|d| d.join("history").is_dir()) else {
        eprintln!("skipped: no Cad_Test project");
        return;
    };

    let root = TempDir::new("engine-hunt-cadtest");
    let dest = root.path().join("Cad_Test");
    copy_tree(&source, &dest);
    let original = tree(&source);
    let p = Project::new("Cad_Test", &dest);

    let listed = history::saves(&p);
    assert!(!listed.is_empty(), "the copy keeps Cad_Test's history");
    let before = tree(&dest);
    for save in &listed {
        history::preview_restore(&p, &save.id).unwrap_or_else(|e| panic!("{}: {e}", save.id));
    }
    assert_eq!(tree(&dest), before, "a preview wrote a project file");

    // The oldest save the project is not already at: restoring it changes
    // exactly what the preview listed.
    let (save, preview) = listed
        .iter()
        .find_map(|save| history::preview_restore(&p, &save.id).ok().filter(|q| !q.changes.is_empty()).map(|q| (save.clone(), q)))
        .expect("some save is not the project's current state");
    let restored = history::restore(&p, &save.id).unwrap();
    assert_eq!(restored.changes, preview.changes, "Restore changed what its preview listed");
    let after = tree(&dest);
    let mut changed: Vec<(String, RestoreAction)> = Vec::new();
    for (path, bytes) in &after {
        match before.get(path) {
            Some(old) if old == bytes => {}
            Some(_) => changed.push((path.clone(), RestoreAction::Write)),
            None => changed.push((path.clone(), RestoreAction::Write)),
        }
    }
    for path in before.keys() {
        if !after.contains_key(path) {
            changed.push((path.clone(), RestoreAction::Remove));
        }
    }
    let listed_changes: Vec<(String, RestoreAction)> =
        preview.changes.iter().map(|c| (c.path.clone(), c.action)).collect();
    changed.sort();
    let mut listed_changes = listed_changes;
    listed_changes.sort();
    assert_eq!(changed, listed_changes, "the folder changed by more than the preview listed");

    // Restoring the Restore returns to the copy exactly.
    history::restore(&p, &restored.save.id).unwrap();
    assert_eq!(tree(&dest), before, "the copy did not come back byte for byte");
    assert_eq!(tree(&source), original, "the user's Cad_Test was touched");
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let path = entry.path();
        let target = to.join(entry.file_name());
        if path.is_dir() {
            copy_tree(&path, &target);
        } else {
            std::fs::copy(&path, &target).unwrap();
        }
    }
}

/// Workflow hunt 2 (Campbell): a view frame group and a corridor's RME
/// capture name their alignment, and the group names the profile its
/// sheets show. Renaming the alignment or that profile left both behind, so
/// Create Sheets and Create View Frames refused (`No alignment named
/// 'Main'`) and Export to RME sent the old alignment name. They follow the
/// rename now, and its Restore puts them back.
#[test]
fn view_frames_and_rme_captures_follow_a_rename_and_its_restore() {
    let p = project("hunt2-rename-frames");
    let frames = p.dir.join("viewframes.json");
    std::fs::write(&frames, r#"[{"name":"VF1","alignment":"main","profile":"fg","scale":500.0,"sheet":[841.0,594.0]},{"name":"VF2","alignment":"Other","profile":"FG","scale":500.0,"sheet":[841.0,594.0]}]"#).unwrap();
    let capture = p.dir.join("rme/corridors/Road.json");
    std::fs::create_dir_all(capture.parent().unwrap()).unwrap();
    std::fs::write(&capture, r#"{"version":1,"corridor":"Road","alignment":"Main","regions":[]}"#).unwrap();
    let read = |path: &Path| -> serde_json::Value { serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap() };
    let before = tree(&p.dir);

    let rename = history::apply_rename_alignment(&p, "Main", "Trunk", "Rename").unwrap();
    let v = read(&frames);
    assert_eq!((v[0]["alignment"].as_str(), v[1]["alignment"].as_str()), (Some("Trunk"), Some("Other")), "{v}");
    assert_eq!(read(&capture)["alignment"].as_str(), Some("Trunk"));

    // The profile the group's sheets show; another alignment's is left.
    let renamed = history::apply_rename_profile(&p, "Trunk", "FG", "Design", "Rename profile").unwrap();
    let v = read(&frames);
    assert_eq!((v[0]["profile"].as_str(), v[1]["profile"].as_str()), (Some("Design"), Some("FG")), "{v}");

    // Each Restore puts its file back.
    history::restore(&p, &renamed.save.id).unwrap();
    assert_eq!(read(&frames)[0]["profile"].as_str(), Some("fg"));
    history::restore(&p, &rename.save.id).unwrap();
    assert_eq!(tree(&p.dir), before, "Restore did not put the view frames and the capture back");
}

/// Hunt 2, round 2: intersections, cul-de-sacs, pipe networks, river models
/// (and their results) and the parcels of a right of way name an alignment
/// (some its profile too). A rename left the old name in all of them, so
/// their next rebuild or redraw refused with `No alignment named '<old>'`.
/// They follow the rename, an up-to-date junction stays up to date (its
/// stamp covers the roads' names), and the rename's Restore puts every file
/// back.
#[test]
fn junctions_networks_rivers_and_rights_of_way_follow_a_rename_and_its_restore() {
    let p = project("hunt2-rename-follow");
    let write = |rel: &str, text: &str| {
        let path = p.dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    };
    let read = |path: &Path| -> serde_json::Value { serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap() };
    let edges = r#"{"left":3.5,"right":3.5}"#;
    let x1 = write(
        "intersections/X1.json",
        &format!(
            r#"{{"name":"X1","primary":"main","primary_profile":"fg","secondary":"Other","secondary_profile":"BP","radius":8.0,"primary_edges":{edges},"secondary_edges":{edges},"station":50.0,"surface":"Ground","inputs":"old stamp",
            "returns":[{{"quadrant":[1,1],"alignment":"X1 - NE","profile":"Return","corridor":"X1 - NE","sta_primary":40.0,"sta_secondary":10.0,"edge":"Main"}},{{"quadrant":[1,-1],"alignment":"Main","profile":"FG","sta_primary":60.0,"sta_secondary":10.0}}],
            "offsets":["Main","Main Offset"],
            "primary_corridor":{{"corridor":"Road","assembly":"A","profile":"FG"}},
            "secondary_corridor":{{"corridor":"Side","assembly":"A","profile":"FG"}},"tie_profile":"FG"}}"#
        ),
    );
    let x2 = write(
        "intersections/X2.json",
        &format!(r#"{{"name":"X2","primary":"Other","primary_profile":"BP","secondary":"Main","secondary_profile":"FG","radius":8.0,"primary_edges":{edges},"secondary_edges":{edges},"station":20.0,"tie_profile":"FG","inputs":"never built"}}"#),
    );
    let bulb = write(
        "culdesacs/End.json",
        &format!(r#"{{"name":"End","alignment":"Main","profile":"FG","radius":12.0,"return_radius":8.0,"edges":{edges},"fall":-0.07,"loop_alignment":"End - Loop","loop_profile":"FG","road_corridor":{{"corridor":"Road","assembly":"A","profile":"FG"}}}}"#),
    );
    let net = write("hydraulics/pipes/Storm.json", r#"{"surface":"Ground","alignment":"MAIN","structures":[],"pipes":[]}"#);
    let river = write("hydraulics/rivers/Creek.json", r#"{"alignment":"Main","group":"SL-1","surface":"Ground"}"#);
    let results = write("hydraulics/rivers/Creek.results.json", r#"{"river":"Creek","alignment":"Main","group":"SL-1","surface":"Ground"}"#);
    let site = write(
        "parcels/Site 1/site.json",
        r#"{"name":"Site 1","segments":[],"parcels":[{"number":1,"seed":[0.0,0.0],"kind":"row","alignment":"Main"},{"number":2,"seed":[5.0,5.0],"kind":"row","alignment":"Other"},{"number":3,"seed":[9.0,9.0]}]}"#,
    );
    // X1 is up to date; X2's stamp is not its inputs'.
    p.restamp_junctions(&(vec!["X1".into()], vec![]));
    let junction = |name: &str| p.intersections().into_iter().find(|x| x.name == name).unwrap();
    assert_eq!(p.intersection_out_of_date(&junction("X1")), None);
    assert!(p.intersection_out_of_date(&junction("X2")).is_some());
    let before = tree(&p.dir);

    let rename = history::apply_rename_alignment(&p, "Main", "Trunk", "Rename").unwrap();
    let v = read(&x1);
    assert_eq!((v["primary"].as_str(), v["secondary"].as_str()), (Some("Trunk"), Some("Other")), "{v}");
    assert_eq!((v["returns"][0]["alignment"].as_str(), v["returns"][0]["edge"].as_str(), v["returns"][1]["alignment"].as_str()), (Some("X1 - NE"), Some("Trunk"), Some("Trunk")), "{v}");
    assert_eq!(v["offsets"], serde_json::json!(["Trunk", "Main Offset"]));
    assert_eq!(read(&x2)["secondary"].as_str(), Some("Trunk"));
    let v = read(&bulb);
    assert_eq!((v["alignment"].as_str(), v["loop_alignment"].as_str()), (Some("Trunk"), Some("End - Loop")), "{v}");
    assert_eq!(read(&net)["alignment"].as_str(), Some("Trunk"));
    assert_eq!((read(&river)["alignment"].as_str(), read(&results)["alignment"].as_str()), (Some("Trunk"), Some("Trunk")));
    let v = read(&site);
    assert_eq!((v["parcels"][0]["alignment"].as_str(), v["parcels"][1]["alignment"].as_str(), v["parcels"][2].get("alignment")), (Some("Trunk"), Some("Other"), None), "{v}");
    // The rename alone made nothing out of date, and mended nothing.
    assert_eq!(p.intersection_out_of_date(&junction("X1")), None, "an up-to-date intersection reads out of date after a rename");
    assert!(p.intersection_out_of_date(&junction("X2")).is_some());

    // The profile: where the road it is on uses it. X1's secondary is
    // `Other`, so its `FG` (secondary corridor, tied profile) is another.
    let renamed = history::apply_rename_profile(&p, "Trunk", "FG", "Design", "Rename profile").unwrap();
    let v = read(&x1);
    assert_eq!((v["primary_profile"].as_str(), v["secondary_profile"].as_str(), v["tie_profile"].as_str()), (Some("Design"), Some("BP"), Some("FG")), "{v}");
    assert_eq!((v["primary_corridor"]["profile"].as_str(), v["secondary_corridor"]["profile"].as_str()), (Some("Design"), Some("FG")), "{v}");
    assert_eq!((v["returns"][0]["profile"].as_str(), v["returns"][1]["profile"].as_str()), (Some("Return"), Some("Design")), "{v}");
    let v = read(&x2);
    assert_eq!((v["secondary_profile"].as_str(), v["tie_profile"].as_str()), (Some("Design"), Some("Design")), "{v}");
    let v = read(&bulb);
    assert_eq!((v["profile"].as_str(), v["loop_profile"].as_str(), v["road_corridor"]["profile"].as_str()), (Some("Design"), Some("FG"), Some("Design")), "{v}");
    assert_eq!(p.intersection_out_of_date(&junction("X1")), None, "an up-to-date intersection reads out of date after a profile rename");

    // Each Restore puts its files back.
    history::restore(&p, &renamed.save.id).unwrap();
    assert_eq!(read(&x1)["primary_profile"].as_str(), Some("fg"));
    history::restore(&p, &rename.save.id).unwrap();
    assert_eq!(tree(&p.dir), before, "Restore did not put the junctions, networks, river model and site back");
}
