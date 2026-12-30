// SPDX-License-Identifier: LGPL-2.1-or-later
//! Point groups on an existing surface (Road's Terrain › Add Cluster, which
//! just sets the terrain's cluster list and recomputes; Civil 3D's
//! Definition › Point Groups). No formula to port, so independent checks.

use civil_engine::points::{CogoPoint, PointGroup, PointStore};
use civil_engine::surface::{Definition, SurfaceData, SurfaceEdit, DEFAULT_MAX_ANGLE, DEFAULT_MAX_LENGTH};

fn pt(number: u32, n: f64, e: f64, z: f64) -> CogoPoint {
    CogoPoint { number, name: None, northing: n, easting: e, elevation: Some(z), desc: String::new(), layer: None }
}

/// "West": a 3 × 3 grid (1–9); "East": a 3 × 3 grid next to it (11–19).
fn store() -> PointStore {
    let mut points = Vec::new();
    for i in 0..3 {
        for j in 0..3 {
            points.push(pt(1 + i * 3 + j, i as f64 * 10.0, j as f64 * 10.0, 100.0 + i as f64));
            points.push(pt(11 + i * 3 + j, i as f64 * 10.0, 30.0 + j as f64 * 10.0, 100.0 + j as f64));
        }
    }
    let group = |name: &str, nums: std::ops::RangeInclusive<u32>| PointGroup { name: name.into(), points: nums.collect(), ..Default::default() };
    PointStore { points, groups: vec![group("West", 1..=9), group("East", 11..=19)], ..Default::default() }
}

fn surface(groups: &[&str], store: &PointStore) -> SurfaceData {
    let def = Definition::Points {
        groups: groups.iter().map(|g| g.to_string()).collect(),
        breaklines: vec![],
        contours: vec![],
        objects: vec![], max_length: DEFAULT_MAX_LENGTH,
        max_angle: DEFAULT_MAX_ANGLE,
    };
    SurfaceData::build("EG", def, store).unwrap().0
}

fn groups(s: &SurfaceData) -> Vec<String> {
    s.point_groups().unwrap().to_vec()
}

#[test]
fn add_a_group_and_rebuild() {
    let st = store();
    let s0 = surface(&["West"], &st);
    assert_eq!((s0.tin.vertices.len(), s0.tin.triangles.len()), (9, 8));
    let mut s = s0.clone();
    s.add_point_groups(&["east".into()], &st).unwrap(); // any case; stored as the group's name
    assert_eq!(groups(&s), ["West", "East"]);
    let (r, _, no_z, warnings) = s.rebuilt(&st).unwrap();
    assert_eq!((no_z, warnings.len()), (0, 0));
    assert_eq!((r.tin.vertices.len(), r.tin.triangles.len()), (18, 20)); // a 3 × 6 grid: 2 × 2 × 5 triangles
    assert_eq!(groups(&r), ["West", "East"]);
}

#[test]
fn remove_a_group_and_rebuild() {
    let st = store();
    let mut s = surface(&["West", "East"], &st);
    assert_eq!(s.tin.vertices.len(), 18);
    assert_eq!(s.remove_point_group("EAST").unwrap(), "East");
    let (r, ..) = s.rebuilt(&st).unwrap();
    assert_eq!((r.tin.vertices.len(), r.tin.triangles.len()), (9, 8));
    assert_eq!(groups(&r), ["West"]);
}

#[test]
fn rebuild_keeps_style_and_edits() {
    let st = store();
    let mut s = surface(&["West"], &st);
    s.desc = Some("existing ground".into());
    s.style.minor_interval = 0.25;
    s.edit(SurfaceEdit::AddPoint { n: 5.0, e: 5.0, z: 120.0 }).unwrap();
    s.add_point_groups(&["East".into()], &st).unwrap();
    let (r, ..) = s.rebuilt(&st).unwrap();
    assert_eq!(r.edits, s.edits);
    assert_eq!(r.desc.as_deref(), Some("existing ground"));
    assert_eq!(r.style.minor_interval, 0.25);
    assert_eq!(r.tin.vertices.len(), 19);
    assert!(r.tin.vertices.iter().any(|v| v == &[5.0, 5.0, 120.0]));
}

#[test]
fn refusals_change_nothing() {
    let st = store();
    let s0 = surface(&["West"], &st);
    let mut s = s0.clone();
    let e = s.add_point_groups(&["North".into()], &st).unwrap_err().to_string();
    assert!(e.contains("no point group named 'North'") && e.contains("West, East"), "{e}");
    let e = s.add_point_groups(&["west".into()], &st).unwrap_err().to_string();
    assert!(e.contains("already has group 'West'"), "{e}");
    // A bad group later in the list leaves the good one out too.
    assert!(s.add_point_groups(&["East".into(), "Nope".into()], &st).is_err());
    let e = s.remove_point_group("East").unwrap_err().to_string();
    assert!(e.contains("has no group 'East'") && e.contains("group 'West'"), "{e}");
    let e = s.remove_point_group("West").unwrap_err().to_string();
    assert!(e.contains("only point group"), "{e}");
    assert_eq!(s, s0);

    let mut all = surface(&["*"], &st);
    let e = all.add_point_groups(&["East".into()], &st).unwrap_err().to_string();
    assert!(e.contains("already uses all points"), "{e}");
    s.add_point_groups(&["*".into()], &st).unwrap();
    assert_eq!(groups(&s), ["West", "*"]);
    assert_eq!(s.remove_point_group("West").unwrap(), "West");
    assert_eq!(groups(&s), ["*"]);

    let mut tin = SurfaceData { definition: Definition::Tin, ..s0.clone() };
    assert!(tin.add_point_groups(&["East".into()], &st).unwrap_err().to_string().contains("imported as a TIN"));
    assert!(tin.remove_point_group("West").unwrap_err().to_string().contains("imported as a TIN"));
    let corr = SurfaceData { definition: Definition::Corridor { corridor: "C1".into(), code: None, boundary: None, overhang: None }, ..s0 };
    assert!(corr.point_groups().unwrap_err().to_string().contains("corridor 'C1'"));
}

/// A corridor surface file from before per-link-code surfaces has no
/// `code`: it loads as the top, and a top surface still writes without one.
#[test]
fn an_old_corridor_definition_loads_as_the_top() {
    let old: Definition = serde_json::from_str(r#"{"type":"Corridor","corridor":"C1"}"#).unwrap();
    assert_eq!(old, Definition::Corridor { corridor: "C1".into(), code: None, boundary: None, overhang: None });
    assert_eq!(serde_json::to_string(&old).unwrap(), r#"{"type":"Corridor","corridor":"C1"}"#);
    let datum: Definition = serde_json::from_str(r#"{"type":"Corridor","corridor":"C1","code":"DATUM"}"#).unwrap();
    assert_eq!(datum, Definition::Corridor { corridor: "C1".into(), code: Some("DATUM".into()), boundary: None, overhang: None });
}
