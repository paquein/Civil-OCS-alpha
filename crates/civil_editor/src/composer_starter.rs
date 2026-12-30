// SPDX-License-Identifier: GPL-3.0-only
//! The composer's starter library (plan question 6, #1493).
//!
//! A first install has no library folder, so the composer would open on an
//! empty list. When the folder does not exist, the composer creates it with
//! the starter library ([`civil_engine::starter`]): Lane, Curb, Shoulder and
//! Daylight subassemblies, the Sample and Basic Road assemblies and the
//! starter `codes.json`: ordinary files the user can open, edit and delete.
//!
//! An existing folder is the user's. Only a missing folder is seeded, so a
//! starter deleted from an existing folder never comes back, and every file
//! is written with `create_new`, so no file is ever overwritten.

use std::io::Write;
use std::path::Path;

use civil_engine::starter;

/// The sample assembly under the library folder. An assembly is not a
/// subassembly, so it sits in its own folder and the Subassembly tab's
/// list stays clear of it.
#[cfg(test)]
const SAMPLE_ASSEMBLY: &str = "assemblies/Sample.json";
#[cfg(test)]
const BASIC_ROAD_ASSEMBLY: &str = "assemblies/Basic Road.json";

/// Create `folder` with the starter library when it does not exist.
///
/// Returns whether the folder was made. An existing folder is left exactly
/// as it is: a starter the user edited or deleted is never put back, and no
/// file in it is overwritten.
pub(crate) fn seed_library(folder: &Path) -> Result<bool, String> {
    match std::fs::metadata(folder) {
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("Cannot read the library folder {}: {error}", folder.display())),
    }
    std::fs::create_dir_all(folder)
        .map_err(|error| format!("Cannot create the library folder {}: {error}", folder.display()))?;
    for (relative, text) in starter::files()? {
        let path = folder.join(&relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("Cannot create {}: {error}", parent.display()))?;
        }
        // `create_new` never overwrites: a file another window wrote first
        // is kept as it is.
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                file.write_all(text.as_bytes())
                    .map_err(|error| format!("Cannot write {}: {error}", path.display()))?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(format!("Cannot write {}: {error}", path.display())),
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    use civil_engine::corridor::ORIGIN;
    use civil_engine::subassembly::{AssemblyFile, CodeWarning, Entity, PCodeLibrary, Subassembly};
    use civil_engine::test_support::TempDir;

    /// A folder that does not exist: a first install's library.
    fn missing(dir: &TempDir) -> std::path::PathBuf {
        dir.join("civil-library")
    }

    #[test]
    fn a_missing_folder_is_created_with_the_starter_library() {
        let dir = TempDir::new("starter-create");
        let folder = missing(&dir);
        assert!(!folder.exists(), "the test starts from a missing folder");

        assert_eq!(seed_library(&folder), Ok(true));

        for file in ["Lane.json", "Curb.json", "Shoulder.json", "Daylight.json", SAMPLE_ASSEMBLY, BASIC_ROAD_ASSEMBLY, PCodeLibrary::FILE_NAME] {
            assert!(folder.join(file).is_file(), "{file} was written");
        }
        // The starters are files the window can open, not just JSON.
        let lane = Subassembly::load(&folder.join("Lane.json")).unwrap();
        assert_eq!(lane.name, "Lane");
        let curb = Subassembly::load(&folder.join("Curb.json")).unwrap();
        assert_eq!(curb.name, "Curb");
        let sample = AssemblyFile::load(&folder.join(SAMPLE_ASSEMBLY)).unwrap();
        assert_eq!(sample.pieces.len(), 2);
        let codes = PCodeLibrary::load(&PCodeLibrary::path(&folder)).unwrap();
        assert_eq!(codes, PCodeLibrary::default());

        // A second run sees the folder and writes nothing more.
        assert_eq!(seed_library(&folder), Ok(false));
    }

    #[test]
    fn the_starter_subassemblies_open_without_code_warnings() {
        let dir = TempDir::new("starter-warnings");
        let folder = missing(&dir);
        seed_library(&folder).unwrap();
        let codes = PCodeLibrary::default();
        for file in ["Lane.json", "Curb.json", "Shoulder.json", "Daylight.json"] {
            let sub = Subassembly::load(&folder.join(file)).unwrap();
            let warnings: Vec<CodeWarning> = sub.code_warnings(&codes);
            assert!(warnings.is_empty(), "{file} warns: {warnings:?}");
            // And its bones place every point in the window, except the
            // daylight, which needs the ground the window has not got.
            let bones = sub.bones().unwrap();
            let want: Vec<String> = if file == "Daylight.json" { vec!["Daylight".into()] } else { Vec::new() };
            assert_eq!(bones.unplaced, want, "{file}: unplaced points");
        }
    }

    #[test]
    fn the_sample_assembly_resolves_against_the_starter_subassemblies() {
        let dir = TempDir::new("starter-assembly");
        let folder = missing(&dir);
        seed_library(&folder).unwrap();
        let lane = Subassembly::load(&folder.join("Lane.json")).unwrap();
        let curb = Subassembly::load(&folder.join("Curb.json")).unwrap();
        let sample = AssemblyFile::load(&folder.join(SAMPLE_ASSEMBLY)).unwrap();
        let assembly = sample.resolve_with(&[lane, curb], &PCodeLibrary::default()).unwrap();
        // One lane and one curb on each side.
        assert_eq!(assembly.components.len(), 4);
        let curb_first = &assembly.components[2];
        assert_eq!(curb_first.name, "Curb #2");
        assert_eq!(curb_first.points[0].from.as_deref(), Some("EOP_R"));
    }

    #[test]
    fn basic_road_resolves_with_a_lane_shoulder_and_daylight_each_side() {
        let dir = TempDir::new("starter-basic-road");
        let folder = missing(&dir);
        seed_library(&folder).unwrap();
        let subs: Vec<Subassembly> = ["Lane", "Shoulder", "Daylight"]
            .iter()
            .map(|n| Subassembly::load(&folder.join(format!("{n}.json"))).unwrap())
            .collect();
        let file = AssemblyFile::load(&folder.join(BASIC_ROAD_ASSEMBLY)).unwrap();
        let assembly = file.resolve_with(&subs, &PCodeLibrary::default()).unwrap();
        assert_eq!(assembly.components.len(), 6);
        assert!(assembly.finds_ground(), "Basic Road daylights");
        // On flat ground 1 m below grade, both sides fall at 3:1 to it.
        let ground = |_x: f64| Some(-1.0);
        let placed = assembly.place(Some(&ground)).unwrap();
        let (x, y) = placed.get("ShoulderEdge_R").unwrap();
        assert!((x - 5.0).abs() < 1e-9 && (y - (-0.07 - 0.06)).abs() < 1e-9, "{x} {y}");
        let (x, y) = placed.get("Daylight_R").unwrap();
        assert!((y + 1.0).abs() < 1e-6 && (x - (5.0 + 3.0 * 0.87)).abs() < 1e-6, "{x} {y}");
        let (x, _) = placed.get("Daylight_L").unwrap();
        assert!((x + 5.0 + 3.0 * 0.87).abs() < 1e-6, "{x}");
    }

    #[test]
    fn an_existing_folder_is_not_overwritten() {
        let dir = TempDir::new("starter-existing");
        // An existing folder with the user's own Lane, and codes they edited.
        std::fs::write(dir.join("Lane.json"), b"the user's lane").unwrap();
        let mut codes = PCodeLibrary::default();
        codes.add_point(civil_engine::subassembly::PCode { name: "ETW".to_owned(), side: true }).unwrap();
        codes.save(&PCodeLibrary::path(dir.path())).unwrap();

        assert_eq!(seed_library(dir.path()), Ok(false));

        assert_eq!(std::fs::read_to_string(dir.join("Lane.json")).unwrap(), "the user's lane");
        let kept = PCodeLibrary::load(&PCodeLibrary::path(dir.path())).unwrap();
        assert!(kept.find_point("ETW").is_some(), "the user's code stayed");
        // The seed wrote none of its other files either.
        assert!(!dir.join("Curb.json").exists());
        assert!(!dir.join(SAMPLE_ASSEMBLY).exists());
    }

    #[test]
    fn a_starter_deleted_from_an_existing_folder_does_not_come_back() {
        let dir = TempDir::new("starter-deleted");
        let folder = missing(&dir);
        seed_library(&folder).unwrap();
        std::fs::remove_file(folder.join("Lane.json")).unwrap();
        std::fs::remove_file(folder.join(SAMPLE_ASSEMBLY)).unwrap();

        // The folder exists, so it is the user's: seeding does nothing and
        // neither deleted file is written again.
        assert_eq!(seed_library(&folder), Ok(false));
        assert!(!folder.join("Lane.json").exists());
        assert!(!folder.join(SAMPLE_ASSEMBLY).exists());
        assert!(folder.join("Curb.json").is_file(), "the rest of the library is untouched");
    }

    #[test]
    fn the_starter_shapes_are_the_drawn_geometry() {
        let dir = TempDir::new("starter-geometry");
        let folder = missing(&dir);
        seed_library(&folder).unwrap();
        let lane = Subassembly::load(&folder.join("Lane.json")).unwrap();
        assert_eq!(
            lane.geometry,
            vec![Entity::Polyline {
                vertices: vec![[0.0, 0.0], [3.5, -0.07], [3.5, -0.14]],
                closed: false,
            }]
        );
        // The lane's bones are where the drawn polyline is.
        let bones = lane.bones().unwrap();
        assert_eq!(bones.get("P1"), Some((3.5, -0.07)));
        assert_eq!(bones.get("PavementBottom"), Some((3.5, -0.14)));
        assert_eq!(bones.get(ORIGIN), Some((0.0, 0.0)));

        // The curb's too: up the face, across the top, down the back.
        let curb = Subassembly::load(&folder.join("Curb.json")).unwrap();
        assert_eq!(
            curb.geometry,
            vec![Entity::Polyline {
                vertices: vec![[0.0, 0.0], [0.0, 0.15], [0.15, 0.15], [0.15, 0.0]],
                closed: false,
            }]
        );
        let bones = curb.bones().unwrap();
        assert_eq!(bones.get("CurbTopFront"), Some((0.0, 0.15)));
        assert_eq!(bones.get("CurbTopBack"), Some((0.15, 0.15)));
        assert_eq!(bones.get("CurbBackBottom"), Some((0.15, 0.0)));
        assert_eq!(bones.get(ORIGIN), Some((0.0, 0.0)));
    }

    #[test]
    fn only_the_lane_edge_keeps_the_eop_code() {
        // A code is a shared line name, so every point on it gets the next
        // number on one side (EOP_R, EOP_R2...). The starter's other points
        // are named lines instead: one EOP per side, the rest descriptive.
        let dir = TempDir::new("starter-codes");
        let folder = missing(&dir);
        seed_library(&folder).unwrap();
        let codes = PCodeLibrary::default();
        let lane = Subassembly::load(&folder.join("Lane.json")).unwrap();
        let curb = Subassembly::load(&folder.join("Curb.json")).unwrap();
        for (sub, eop, named) in [
            (&lane, vec!["P1"], vec!["PavementBottom"]),
            (
                &curb,
                Vec::new(),
                vec!["CurbTopFront", "CurbTopBack", "CurbBackBottom"],
            ),
        ] {
            let coded: Vec<&str> =
                sub.points.iter().filter(|p| p.code() == Some("EOP")).map(|p| p.name.as_str()).collect();
            assert_eq!(coded, eop, "{}: EOP points", sub.name);
            for name in named {
                let p = sub.points.iter().find(|p| p.name == name).expect("the named point exists");
                assert!(p.line_by_name, "{} {name} is a line by name", sub.name);
                assert!(p.codes.is_empty(), "{} {name} needs no code", sub.name);
            }
            assert!(sub.code_warnings(&codes).is_empty(), "{}: no warnings", sub.name);
        }
    }

    #[test]
    fn the_sample_places_in_a_corridor_section_with_named_lines_on_both_sides() {
        let dir = TempDir::new("starter-place");
        let folder = missing(&dir);
        seed_library(&folder).unwrap();
        let lane = Subassembly::load(&folder.join("Lane.json")).unwrap();
        let curb = Subassembly::load(&folder.join("Curb.json")).unwrap();
        let sample = AssemblyFile::load(&folder.join(SAMPLE_ASSEMBLY)).unwrap();
        let assembly = sample.resolve_with(&[lane, curb], &PCodeLibrary::default()).unwrap();
        let placed = assembly.place(None).unwrap();
        let at = |name: &str| {
            let (x, y) = placed.get(name).unwrap_or_else(|| panic!("{name} was placed"));
            // Floating point: the rules multiply and subtract.
            ((x * 1e6).round() / 1e6, (y * 1e6).round() / 1e6)
        };

        // The right side: the lane falls 2 %, the curb stands on the edge.
        assert_eq!(at("EOP_R"), (3.5, -0.07));
        assert_eq!(at("PavementBottom_R"), (3.5, -0.14));
        assert_eq!(at("CurbTopFront_R"), (3.5, 0.08));
        assert_eq!(at("CurbTopBack_R"), (3.65, 0.08));
        assert_eq!(at("CurbBackBottom_R"), (3.65, -0.07));
        // The left side is the same section mirrored about the centreline.
        assert_eq!(at("EOP_L"), (-3.5, -0.07));
        assert_eq!(at("PavementBottom_L"), (-3.5, -0.14));
        assert_eq!(at("CurbTopFront_L"), (-3.5, 0.08));
        assert_eq!(at("CurbTopBack_L"), (-3.65, 0.08));
        assert_eq!(at("CurbBackBottom_L"), (-3.65, -0.07));

        // Only the lane edge carries the shared code: no EOP_R2, EOP_L3...
        let mut eop: Vec<&str> =
            placed.points.iter().map(|p| p.0.as_str()).filter(|name| name.starts_with("EOP")).collect();
        eop.sort_unstable();
        assert_eq!(eop, ["EOP_L", "EOP_R"]);
    }
}
