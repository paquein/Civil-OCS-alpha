// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunt 25: names and cross-file integrity. See `docs/names-hunt.md`.

use civil_engine::alignment::build::{self, Pi};
use civil_engine::alignment::AlignmentData;
use civil_engine::profile::{ProfileData, Pvi, Source};
use civil_engine::Point;

mod common;

use common::temp;

fn line(name: &str, e: f64) -> AlignmentData {
    let pis = vec![Pi::new(Point::new(0.0, e), None), Pi::new(Point::new(100.0, e), None)];
    AlignmentData { name: Some(name.into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
}

fn design(name: &str, alignment: &str) -> ProfileData {
    ProfileData { name: name.into(), alignment: alignment.into(), source: Source::Layout, pvis: vec![Pvi::new(0.0, 1.0), Pvi::new(50.0, 2.0)], ..Default::default() }
}

/// `A/B` and `A_B` are two names for one file: saving the second must not
/// overwrite the first.
#[test]
fn second_alignment_on_the_same_file_is_refused() {
    let p = temp("names-align-collide");
    p.save_alignment(&line("A/B", 0.0)).unwrap();
    let e = p.save_alignment(&line("A_B", 50.0)).unwrap_err();
    assert!(e.contains("A/B"), "{e}");
    let kept = std::fs::read_to_string(p.alignment_path("A/B")).unwrap();
    assert!(kept.contains("\"A/B\""), "{kept}");
    // The same name, and a change of case, still save.
    assert!(p.save_alignment(&line("A/B", 10.0)).unwrap());
    p.save_alignment(&line("a/b", 10.0)).unwrap();
}

#[test]
fn second_profile_on_the_same_file_is_refused() {
    let p = temp("names-profile-collide");
    p.save_alignment(&line("Main", 0.0)).unwrap();
    p.write_profile(&design("F/G", "Main")).unwrap();
    let e = p.write_profile(&design("F_G", "Main")).unwrap_err();
    assert!(e.contains("F/G"), "{e}");
    assert_eq!(p.profiles("Main").len(), 1);
    assert!(p.write_profile(&design("F/G", "Main")).unwrap());
}

/// Restoring a deleted `A_B` while the live `A/B` holds the same file name
/// must not overwrite it.
#[test]
fn restore_over_a_shared_file_is_refused() {
    let p = temp("names-restore-collide");
    for (dir, live) in [("surface", "live surface"), ("corridor", "live corridor")] {
        let bin = p.dir.join(dir).join("deleted");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(p.dir.join(dir).join("A_B.json"), live).unwrap();
        std::fs::write(bin.join("A_B.json"), "deleted").unwrap();
    }
    let e = p.restore_surface("A_B").unwrap_err();
    assert!(e.contains("already exists"), "{e}");
    let e = p.restore_corridor("A_B").unwrap_err();
    assert!(e.contains("already exists"), "{e}");
    assert_eq!(std::fs::read_to_string(p.dir.join("surface/A_B.json")).unwrap(), "live surface");
    assert_eq!(std::fs::read_to_string(p.dir.join("corridor/A_B.json")).unwrap(), "live corridor");
    assert!(p.dir.join("surface/deleted/A_B.json").exists());
    assert!(p.dir.join("corridor/deleted/A_B.json").exists());
}

/// The labels of a deleted surface land on a live file: refuse before the
/// main file moves, so nothing is half restored.
#[test]
fn surface_restore_checks_labels_before_moving() {
    let p = temp("names-restore-labels");
    let bin = p.dir.join("surface").join("deleted");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("S.json"), "deleted").unwrap();
    std::fs::write(bin.join("S.labels.json"), "deleted labels").unwrap();
    std::fs::create_dir_all(p.dir.join("surface/labels")).unwrap();
    std::fs::write(p.dir.join("surface/labels/S.json"), "live labels").unwrap();
    assert!(p.restore_surface("S").is_err());
    assert!(bin.join("S.json").exists());
    assert!(!p.dir.join("surface/S.json").exists());
    assert_eq!(std::fs::read_to_string(p.dir.join("surface/labels/S.json")).unwrap(), "live labels");
}

/// A stale labels file with no labels in the bin does not stop a restore.
#[test]
fn surface_restore_ignores_stale_labels_alone() {
    let p = temp("names-restore-stale");
    let bin = p.dir.join("surface").join("deleted");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("S.json"), "deleted").unwrap();
    std::fs::create_dir_all(p.dir.join("surface/labels")).unwrap();
    std::fs::write(p.dir.join("surface/labels/S.json"), "stale").unwrap();
    p.restore_surface("S").unwrap();
    assert!(p.dir.join("surface/S.json").exists());
}

/// A profile rename between names sharing one file works at engine level.
#[test]
fn profile_rename_within_one_file_works() {
    let p = temp("names-profile-rename");
    p.save_alignment(&line("Main", 0.0)).unwrap();
    p.write_profile(&design("F/G", "Main")).unwrap();
    p.rename_profile("Main", "F/G", "F_G").unwrap();
    let names: Vec<_> = p.profiles("Main").into_iter().map(|q| q.name).collect();
    assert_eq!(names, ["F_G"]);
}
