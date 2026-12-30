// SPDX-License-Identifier: GPL-3.0-or-later
//! Drawing objects added to a surface (Civil 3D's Add Drawing Objects; Road
//! has none): independent checks.

use civil_engine::points::PointStore;
use civil_engine::surface::{text_elevation, Definition, DrawingObjects, ObjectKind, SurfaceData};
use civil_engine::Point;

#[test]
fn text_reads_as_an_elevation() {
    for (t, z) in [
        ("101.25", 101.25),
        ("  99 ", 99.0),
        ("-3.5", -3.5),
        ("1e2", 100.0),
        // Multiline text formatting is removed first.
        (r"{\fArial|b0|i0|c0|p34;\H2.5;102.75}", 102.75),
        (r"\C1;100.5", 100.5),
        (r"\A1;{\W0.8;98.1}", 98.1),
        (r"100.0\P", 100.0),
    ] {
        assert_eq!(text_elevation(t), Some(z), "{t:?}");
    }
    for t in ["", "  ", "EL 100", "100.0 m", "abc", "1/2", r"\S1/2;", "inf", "NaN", "100.0\\P101.0", "12,5"] {
        assert_eq!(text_elevation(t), None, "{t:?}");
    }
}

fn objects_def(objects: Vec<DrawingObjects>) -> Definition {
    Definition::Points { groups: vec![], breaklines: vec![], contours: vec![], objects, max_length: 500.0, max_angle: 180.0 }
}

#[test]
fn objects_build_a_surface_without_points() {
    // A plane z = 100 + n/10 from three kinds of objects, no COGO points.
    let z = |n: f64| 100.0 + n / 10.0;
    let def = objects_def(vec![
        DrawingObjects { kind: ObjectKind::Points, points: vec![[0.0, 0.0, z(0.0)], [0.0, 50.0, z(0.0)]], edges: vec![], source: None },
        DrawingObjects { kind: ObjectKind::Blocks, points: vec![[50.0, 0.0, z(50.0)]], edges: vec![], source: None },
        DrawingObjects { kind: ObjectKind::Text, points: vec![[50.0, 50.0, z(50.0)], [25.0, 25.0, z(25.0)]], edges: vec![], source: None },
    ]);
    let (s, rep, no_z) = SurfaceData::build("OBJ", def, &PointStore::default()).unwrap();
    assert_eq!((no_z, rep.duplicates), (0, 0));
    assert_eq!(s.tin.vertices.len(), 5);
    for (n, e) in [(10.0, 10.0), (40.0, 30.0), (25.0, 25.0)] {
        assert!((s.tin.elevation_at(Point::new(n, e)).unwrap() - z(n)).abs() < 1e-9);
    }
}

#[test]
fn objects_join_the_point_groups() {
    use civil_engine::points::CogoPoint;
    let mut store = PointStore::default();
    for (k, (n, e)) in [(0.0, 0.0), (0.0, 10.0), (10.0, 0.0)].into_iter().enumerate() {
        store.points.push(CogoPoint { number: k as u32 + 1, northing: n, easting: e, elevation: Some(5.0), name: None, desc: String::new(), layer: None });
    }
    let def = Definition::Points {
        groups: vec!["*".into()],
        breaklines: vec![],
        contours: vec![],
        // One at a COGO point's place: dropped as a duplicate.
        objects: vec![DrawingObjects { kind: ObjectKind::Points, points: vec![[10.0, 10.0, 7.0], [0.0, 0.0, 9.0]], edges: vec![], source: None }],
        max_length: 500.0,
        max_angle: 180.0,
    };
    let (s, rep, _) = SurfaceData::build("MIX", def, &store).unwrap();
    assert_eq!(s.tin.vertices.len(), 4);
    assert_eq!(rep.duplicates, 1);
    assert!(s.tin.vertices.contains(&[10.0, 10.0, 7.0]));
}

#[test]
fn objects_are_optional_in_saved_definitions() {
    // A definition saved before drawing objects existed.
    let d: Definition = serde_json::from_str(r#"{"type":"Points","groups":["*"],"maxLength":500.0,"maxAngle":180.0}"#).unwrap();
    assert!(matches!(&d, Definition::Points { objects, .. } if objects.is_empty()));
    assert!(!serde_json::to_string(&d).unwrap().contains("objects"));
    let d = objects_def(vec![DrawingObjects { kind: ObjectKind::Text, points: vec![[1.0, 2.0, 3.0]], edges: vec![], source: None }]);
    let js = serde_json::to_string(&d).unwrap();
    assert!(js.contains(r#""kind":"text""#), "{js}");
    assert_eq!(serde_json::from_str::<Definition>(&js).unwrap(), d);
}

#[test]
fn faces_give_each_corner_once_and_their_sides() {
    // Two triangles sharing a side; the second has its third corner
    // repeated as the fourth (a 3D face drawn as a triangle).
    let (a, b, c, d) = ([0.0, 0.0, 1.0], [0.0, 10.0, 2.0], [10.0, 0.0, 3.0], [10.0, 10.0, 4.0]);
    let faces = vec![vec![a, b, c], vec![b, d, c, c]];
    let o = DrawingObjects::from_faces(ObjectKind::Faces, &faces, true);
    assert_eq!(o.points, vec![a, b, c, d]);
    // a-b, b-c, c-a, b-d, d-c: the shared side and the c-c "side" once/never.
    assert_eq!(o.edges, vec![[0, 1], [1, 2], [2, 0], [1, 3], [3, 2]]);
    let off = DrawingObjects::from_faces(ObjectKind::Faces, &faces, false);
    assert_eq!((off.points.len(), off.edges.len()), (4, 0));
}

/// A rhombus whose Delaunay diagonal is the short one, C-D; faces along
/// the long one, A-B.
fn rhombus(keep_edges: bool) -> (SurfaceData, [u32; 2]) {
    let (a, b, c, d) = ([0.0, 0.0, 10.0], [0.0, 10.0, 10.0], [3.0, 5.0, 12.0], [-3.0, 5.0, 8.0]);
    let o = DrawingObjects::from_faces(ObjectKind::Meshes, &[vec![a, b, c], vec![b, a, d]], keep_edges);
    let (s, _, _) = SurfaceData::build("RH", objects_def(vec![o]), &PointStore::default()).unwrap();
    let at = |p: [f64; 3]| s.tin.vertices.iter().position(|v| *v == p).unwrap() as u32;
    let ab = [at(a), at(b)];
    (s, ab)
}

fn has_edge(s: &SurfaceData, [i, j]: [u32; 2]) -> bool {
    s.tin.triangles.iter().any(|t| t.contains(&i) && t.contains(&j))
}

#[test]
fn kept_edges_are_triangle_edges() {
    let (s, ab) = rhombus(true);
    assert_eq!(s.tin.triangles.len(), 2);
    assert!(has_edge(&s, ab), "{:?}", s.tin.triangles);
    // Halfway from A-B to C the surface is on face A,B,C (z 11).
    assert!((s.tin.elevation_at(Point::new(1.5, 5.0)).unwrap() - 11.0).abs() < 1e-9);
    let (s, ab) = rhombus(false);
    assert!(!has_edge(&s, ab), "Delaunay picks C-D without kept edges");
}

#[test]
fn crossing_edges_are_refused_by_place() {
    // A-B and C-D from two faces cross at (0, 5).
    let (a, b, c, d) = ([0.0, 0.0, 1.0], [0.0, 10.0, 1.0], [3.0, 5.0, 1.0], [-3.0, 5.0, 1.0]);
    let (e, f) = ([5.0, 0.0, 1.0], [-5.0, 10.0, 1.0]);
    let o = DrawingObjects::from_faces(ObjectKind::Faces, &[vec![a, b, e], vec![c, d, f]], true);
    let msg = SurfaceData::build("X", objects_def(vec![o]), &PointStore::default()).unwrap_err().to_string();
    assert!(msg.contains("crosses another one") && msg.contains("(N, E)"), "{msg}");
    // Without the edges the same faces build.
    let o = DrawingObjects::from_faces(ObjectKind::Faces, &[vec![a, b, e], vec![c, d, f]], false);
    assert!(SurfaceData::build("X", objects_def(vec![o]), &PointStore::default()).is_ok());
}

#[test]
fn sets_saved_before_faces_load() {
    // A set saved by WS4 part 1: no edges.
    let js = r#"{"type":"Points","groups":["*"],"objects":[{"kind":"points","points":[[1.0,2.0,3.0]]}],"maxLength":500.0,"maxAngle":180.0}"#;
    let d: Definition = serde_json::from_str(js).unwrap();
    let Definition::Points { objects, .. } = &d else { panic!() };
    assert_eq!(objects[0], DrawingObjects { kind: ObjectKind::Points, points: vec![[1.0, 2.0, 3.0]], edges: vec![], source: None });
    assert!(!serde_json::to_string(&d).unwrap().contains("edges"));
    let o = DrawingObjects::from_faces(ObjectKind::Meshes, &[vec![[0.0, 0.0, 1.0], [0.0, 1.0, 1.0], [1.0, 0.0, 1.0]]], true);
    let d = objects_def(vec![o]);
    let js = serde_json::to_string(&d).unwrap();
    assert!(js.contains(r#""kind":"meshes""#) && js.contains(r#""edges":[[0,1],[1,2],[2,0]]"#), "{js}");
    assert_eq!(serde_json::from_str::<Definition>(&js).unwrap(), d);
}
