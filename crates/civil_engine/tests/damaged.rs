// SPDX-License-Identifier: LGPL-2.1-or-later
//! Damaged project files: a panic in a loader kills the plugin process, so
//! every one must skip a broken file or return an error, never index out of
//! bounds, divide by zero or loop on a NaN. The cases here are the ones a
//! hand-edited or half-written file actually has: empty, truncated, wrong
//! types, empty tables, `nan`/`inf` in a text table, and a TIN whose
//! triangles name vertices that aren't there.

use civil_engine::alignment::build::{self, Pi};
use civil_engine::alignment::{Alignment, AlignmentData, Increments};
use civil_engine::pi_table as pitable;
use civil_engine::profile::{ProfileData, Pvi, Source};
use civil_engine::surface::{Definition, SurfaceData, SurfaceStyle, Tin};
use civil_engine::Point;

mod common;
use common::temp;

/// Write a project file, making its folder.
fn put(path: std::path::PathBuf, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn line(name: &str) -> AlignmentData {
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)];
    AlignmentData { name: Some(name.into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
}

fn profile(name: &str, alignment: &str) -> ProfileData {
    ProfileData {
        name: name.into(),
        alignment: alignment.into(),
        source: Source::Layout,
        pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 101.0)],
        ..Default::default()
    }
}

fn triangle_surface(name: &str) -> SurfaceData {
    SurfaceData {
        name: name.into(),
        desc: None,
        definition: Definition::Tin,
        style: SurfaceStyle::default(),
        edits: Vec::new(),
        boundaries: Vec::new(),
        base: None,
        tin: Tin { vertices: vec![[0.0, 0.0, 10.0], [100.0, 0.0, 11.0], [0.0, 100.0, 12.0]], triangles: vec![[0, 1, 2]] },
    }
}

#[test]
fn damaged_alignment_files_are_skipped_and_bad_geometry_is_an_error() {
    let p = temp("damaged-align");
    put(p.alignment_path("Good"), &serde_json::to_string(&line("Good")).unwrap());
    // A file that parses but has no elements: listed, refused by `Alignment::new`.
    put(p.alignment_path("NoGeom"), r#"{"name":"NoGeom"}"#);
    let damaged = [
        ("Empty", ""),
        ("Truncated", r#"{"name":"Truncated","CoordGeom":[{"Type":"Line","Start":[0,0],"#),
        ("WrongTypes", r#"{"name":5}"#),
        ("NotObject", "[1,2,3]"),
        ("BadGeom", r#"{"name":"BadGeom","CoordGeom":{}}"#),
        ("MissingEnd", r#"{"name":"MissingEnd","CoordGeom":[{"Type":"Line","Start":[0,0]}]}"#),
        ("NullGeom", r#"{"name":"NullGeom","CoordGeom":[null]}"#),
    ];
    for (name, text) in damaged {
        put(p.alignment_path(name), text);
    }
    let names: Vec<String> = p.alignments().into_iter().filter_map(|a| a.name).collect();
    assert_eq!(names, ["Good", "NoGeom"], "only the files that parse are listed");
    for (name, _) in damaged {
        assert!(p.alignment(name).is_err(), "'{name}' must not load");
    }
    let no_geom = p.alignment("NoGeom").unwrap();
    let e = Alignment::new(&no_geom).expect_err("an alignment without elements is refused");
    assert!(e.to_string().contains("no elements"), "{e}");
}

#[test]
fn a_damaged_profile_is_skipped_and_an_empty_one_is_an_error() {
    let p = temp("damaged-profile");
    let dir = p.dir.join("profile").join("A");
    put(dir.join("Good.json"), &serde_json::to_string(&profile("Good", "A")).unwrap());
    // Files that parse but can't build: too few PVIs, one PVI, duplicate
    // stations, a NaN-looking value (not JSON: `NaN` is not a JSON number).
    let damaged = [
        ("Empty", ""),
        ("Truncated", r#"{"name":"Truncated","alignment":"A","pvis":[{"station":0,"elev"#),
        ("WrongTypes", r#"{"name":"WrongTypes","pvis":"none"}"#),
        ("NoPvis", r#"{"name":"NoPvis","alignment":"A","pvis":[]}"#),
        ("OnePvi", r#"{"name":"OnePvi","alignment":"A","pvis":[{"station":0,"elevation":1}]}"#),
        ("StationText", r#"{"name":"StationText","alignment":"A","pvis":[{"station":"a","elevation":1},{"station":2,"elevation":1}]}"#),
        ("SameStation", r#"{"name":"SameStation","alignment":"A","pvis":[{"station":0,"elevation":1},{"station":0,"elevation":2}]}"#),
    ];
    for (name, text) in damaged {
        put(dir.join(format!("{name}.json")), text);
    }
    let all = p.profiles("A");
    let names: Vec<&str> = all.iter().map(|q| q.name.as_str()).collect();
    assert!(names.contains(&"Good"), "{names:?}");
    assert!(!names.contains(&"Empty") && !names.contains(&"Truncated") && !names.contains(&"WrongTypes"), "unparseable files are skipped: {names:?}");
    for q in &all {
        // Every profile that did load either builds or refuses; nothing panics.
        if q.name != "Good" {
            assert!(q.profile().is_err(), "'{}' has no buildable PVIs", q.name);
        }
    }
    assert!(all.iter().find(|q| q.name == "Good").unwrap().profile().is_ok());
}

#[test]
fn damaged_point_files_are_an_error_or_skipped() {
    let p = temp("damaged-points");
    let path = p.dir.join("points.json");
    // No file: an empty store with the built-in group.
    let store = p.points().unwrap();
    assert!(store.points.is_empty());
    assert!(store.groups.last().is_some_and(|g| g.is_all_points()));
    let damaged = [
        ("", "empty file"),
        ("{", "truncated"),
        ("[1,2,3]", "wrong root"),
        (r#"{"points":{}}"#, "wrong field type"),
        (r#"{"points":[{"number":1,"northing":1e400,"easting":0}]}"#, "number out of range"),
        (r#"{"points":[{"number":"one","northing":0,"easting":0}]}"#, "wrong number type"),
    ];
    for (text, what) in damaged {
        std::fs::write(&path, text).unwrap();
        assert!(p.points().is_err(), "{what} must be an error");
    }
    // A finite but huge elevation is a valid number and must load.
    std::fs::write(&path, r#"{"points":[{"number":1,"northing":0,"easting":0,"elevation":1e308}]}"#).unwrap();
    assert_eq!(p.points().unwrap().points.len(), 1);
}

#[test]
fn damaged_surface_files_are_skipped() {
    let p = temp("damaged-surface");
    let dir = p.dir.join("surface");
    std::fs::create_dir_all(&dir).unwrap();
    let good = triangle_surface("Good");
    std::fs::write(dir.join("Good.json"), serde_json::to_string(&good).unwrap()).unwrap();
    let damaged = [
        ("Empty", ""),
        ("Truncated", r#"{"name":"Truncated","definition":{"type":"Tin"},"tin":{"vertices":[[0,0,0]"#),
        ("WrongTypes", r#"{"name":5}"#),
        ("NoTin", r#"{"name":"NoTin","definition":{"type":"Tin"}}"#),
        // A triangle naming a vertex that isn't there: every Tin method
        // indexes `vertices` with it, so it must be refused at load.
        ("BadIndex", r#"{"name":"BadIndex","definition":{"type":"Tin"},"tin":{"vertices":[[0,0,0],[1,0,0],[0,1,0]],"triangles":[[0,1,7]]}}"#),
        ("EmptyVertices", r#"{"name":"EmptyVertices","definition":{"type":"Tin"},"tin":{"vertices":[],"triangles":[[0,0,0]]}}"#),
        ("BadVertex", r#"{"name":"BadVertex","definition":{"type":"Tin"},"tin":{"vertices":[[0,0],[1,0,0],[0,1,0]],"triangles":[[0,1,2]]}}"#),
        ("BadBase", r#"{"name":"BadBase","definition":{"type":"Tin"},"tin":{"vertices":[[0,0,0],[1,0,0],[0,1,0]],"triangles":[[0,1,2]]},"base":{"vertices":[],"triangles":[[0,1,2]]}}"#),
        // A grid whose node count overflows usize: `to_tin` multiplies them.
        ("HugeGrid", r#"{"name":"HugeGrid","definition":{"type":"Grid","grid":{"ncols":18446744073709551615,"nrows":2,"x0":0,"y0":0,"dx":1,"dy":1,"step":1,"z":[]}}}"#),
    ];
    for (name, text) in damaged {
        std::fs::write(dir.join(format!("{name}.json")), text).unwrap();
    }
    let all = p.surfaces();
    let names: Vec<&str> = all.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Good"], "only the sound surface loads: {names:?}");
    assert!(!all.iter().any(|s| damaged.iter().any(|(name, _)| s.name == *name)), "no damaged file may load");
    // The sound one still answers every query a command makes.
    let tin = &all[0].tin;
    assert!(tin.elevation_at(Point::new(10.0, 10.0)).is_some());
    assert_eq!(tin.triangles.len(), 1);
    assert!(tin.check().is_ok());
}

#[test]
fn damaged_pi_tables_are_errors() {
    let p = temp("damaged-pitable");
    let path = p.pi_table_path("A");
    let damaged = [
        ("", "empty file"),
        ("PI,Station,Northing,Easting,Radius,SpiralIn,SpiralOut\n", "header only"),
        ("1,0+000,0,0,,,\n", "one PI"),
        ("PI,Northing,Easting\n1,0,0\n2,x,0\n", "not a number"),
        // `nan` and `inf` parse as f64; they are not coordinates.
        ("PI,Northing,Easting\n1,0,0\n2,nan,0\n", "NaN coordinate"),
        ("PI,Northing,Easting\n1,0,0\n2,inf,0\n", "infinite coordinate"),
        ("PI,Northing,Easting\n1,0,0\n2,1e400,0\n", "out of range"),
        ("PI,Northing,Easting\n1,0,0\n2,1,0\n3,-1,0\n", "three sound PIs"),
    ];
    for (text, what) in damaged {
        put(path.clone(), text);
        let got = pitable::read(&path);
        if what == "three sound PIs" {
            assert!(got.is_ok(), "{what}: {got:?}");
        } else {
            assert!(got.is_err(), "{what} must be an error, got {got:?}");
        }
    }
}

/// An unreadable superelevation file is told apart from no file: the window
/// shows the defaults as a guess only with a message, and the writer refuses
/// to overwrite it. `load_super_file` keeps its old "readable file or none".
#[test]
fn an_unreadable_super_file_is_not_no_super_file() {
    let p = temp("damaged-super");
    assert!(p.read_super_file("A").unwrap().is_none(), "no file is Ok(None)");
    for text in ["", "{", r#"{"settings":"up"},"#, "null"] {
        put(p.super_path("A"), text);
        let e = p.read_super_file("A").unwrap_err();
        assert!(e.contains("super/A.json"), "{text:?}: {e}");
        assert!(p.load_super_file("A").is_none());
    }
    let f = civil_engine::superelevation::SuperFile::default();
    put(p.super_path("A"), &serde_json::to_string(&f).unwrap());
    assert_eq!(p.read_super_file("A").unwrap(), Some(f));
}

/// A station increment small enough to make billions of stations (a typo
/// in INC=, or a damaged sample-line file) is refused before it builds
/// them, and a NaN or infinite one is refused too.
#[test]
fn tiny_station_increments_are_an_error_not_a_hang() {
    let a = Alignment::new(&line("A")).unwrap();
    for step in [1e-9, 1e-300, f64::INFINITY, f64::NAN, 0.0, -1.0] {
        assert!(a.generate_stations(None, None, Increments::all(step), false).is_err(), "step {step}");
    }
    assert_eq!(a.generate_stations(None, None, Increments::all(25.0), false).unwrap(), [0.0, 25.0, 50.0, 75.0, 100.0]);
}
