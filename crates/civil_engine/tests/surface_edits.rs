// SPDX-License-Identifier: LGPL-2.1-or-later
//! Surface edits Raise, SetElev and DeleteInPolygon (Civil 3D's Raise/Lower
//! Surface, Modify Point elevation and Delete Points in a polygon). Road has
//! no such commands, so these are independent checks.

use civil_engine::points::{parse_points, PointFormat, PointStore};
use civil_engine::surface::{Definition, SurfaceData, SurfaceEdit, Tin};
use civil_engine::Point;
use std::collections::BTreeSet;

/// A 5 × 5 grid 10 m apart (N, E 0..40), jittered so the Delaunay
/// triangulation is unique; z = 100 + n/10 + e/5.
fn points() -> Vec<(Point, f64)> {
    let mut v = Vec::new();
    for i in 0..5 {
        for j in 0..5 {
            let jit = ((i * 7 + j * 13) % 5) as f64 * 0.13;
            let (n, e) = (i as f64 * 10.0 + jit, j as f64 * 10.0 - jit / 2.0);
            v.push((Point::new(n, e), 100.0 + n / 10.0 + e / 5.0));
        }
    }
    v
}

fn tin(pts: &[(Point, f64)]) -> Tin {
    Tin::build(pts, &[], 500.0, 180.0).unwrap().0
}

/// The triangles as sets of corner coordinates (mm), whatever the numbering.
fn shape(t: &Tin) -> BTreeSet<Vec<(i64, i64)>> {
    t.triangles
        .iter()
        .map(|tr| {
            let mut c: Vec<(i64, i64)> = tr.iter().map(|&i| { let v = t.vertices[i as usize]; ((v[0] * 1000.0).round() as i64, (v[1] * 1000.0).round() as i64) }).collect();
            c.sort();
            c
        })
        .collect()
}

fn square(n0: f64, e0: f64, n1: f64, e1: f64) -> Vec<Point> {
    vec![Point::new(n0, e0), Point::new(n0, e1), Point::new(n1, e1), Point::new(n1, e0)]
}

#[test]
fn raise_moves_every_point() {
    let mut t = tin(&points());
    let before = t.clone();
    t.apply(&SurfaceEdit::Raise { dz: 2.5 }).unwrap();
    assert_eq!(t.triangles, before.triangles);
    for (a, b) in t.vertices.iter().zip(&before.vertices) {
        assert_eq!((a[0], a[1]), (b[0], b[1]));
        assert!((a[2] - b[2] - 2.5).abs() < 1e-12);
    }
    t.apply(&SurfaceEdit::Raise { dz: -2.5 }).unwrap();
    for (a, b) in t.vertices.iter().zip(&before.vertices) {
        assert!((a[2] - b[2]).abs() < 1e-9);
    }
    assert!(t.apply(&SurfaceEdit::Raise { dz: f64::NAN }).is_err());
}

#[test]
fn set_elev_takes_the_nearest_point_within_a_metre() {
    let pts = points();
    let mut t = tin(&pts);
    let (p, _) = pts[12]; // the middle one
    t.apply(&SurfaceEdit::SetElev { n: p.n + 0.4, e: p.e - 0.5, z: 123.0 }).unwrap();
    assert!((t.elevation_at(p).unwrap() - 123.0).abs() < 1e-9);
    // Only that one changed.
    let changed = t.vertices.iter().zip(&tin(&pts).vertices).filter(|(a, b)| a[2] != b[2]).count();
    assert_eq!(changed, 1);
    // Halfway between grid points (≈ 7 m from any): refused, nothing changed.
    let before = t.clone();
    let e = t.apply(&SurfaceEdit::SetElev { n: 15.0, e: 15.0, z: 1.0 }).unwrap_err();
    assert!(e.to_string().contains("within 1 m"), "{e}");
    assert_eq!(t, before);
    assert!(t.apply(&SurfaceEdit::SetElev { n: p.n, e: p.e, z: f64::INFINITY }).is_err());
}

#[test]
fn delete_in_polygon_inside_is_delaunay_of_the_rest() {
    let pts = points();
    let mut t = tin(&pts);
    // Covers the 3 × 3 inner points round N, E 20.
    let poly = square(5.0, 5.0, 35.0, 35.0);
    let inside = |p: &Point| p.n > 5.0 && p.n < 35.0 && p.e > 5.0 && p.e < 35.0;
    assert_eq!(t.delete_in_polygon(&poly).unwrap(), 9);
    let rest: Vec<_> = pts.iter().filter(|(p, _)| !inside(p)).cloned().collect();
    assert_eq!(rest.len(), 16);
    assert_eq!(t.vertices.len(), 16);
    assert_eq!(shape(&t), shape(&tin(&rest)));
}

#[test]
fn delete_in_polygon_on_the_edge_opens_the_surface() {
    let pts = points();
    let mut t = tin(&pts);
    let n = t.triangles.len();
    // The middle point of the south edge (N ≈ 0, E ≈ 20) only.
    let gone = t.delete_in_polygon(&square(-2.0, 18.0, 2.0, 22.0)).unwrap();
    assert_eq!(gone, 1);
    assert!(t.triangles.len() < n);
    assert!(t.elevation_at(Point::new(0.3, 20.0)).is_none());
}

#[test]
fn delete_in_polygon_refusals_change_nothing() {
    let mut t = tin(&points());
    let before = t.clone();
    let e = t.delete_in_polygon(&square(14.0, 14.0, 16.0, 16.0)).unwrap_err();
    assert!(e.to_string().contains("no surface point"), "{e}");
    assert!(t.delete_in_polygon(&square(-10.0, -10.0, 50.0, 50.0)).is_err());
    assert!(t.delete_in_polygon(&[Point::new(0.0, 0.0), Point::new(1.0, 1.0)]).is_err());
    assert_eq!(t, before);
}

#[test]
fn edits_apply_in_order_and_replay() {
    let mut text = String::new();
    for (k, (p, z)) in points().iter().enumerate() {
        text += &format!("{},{},{},{}\n", k + 1, p.n, p.e, z);
    }
    let mut store = PointStore::default();
    store.add(parse_points(&text, &PointFormat::parse("PNEZ").unwrap()).unwrap().0, None);
    let def = Definition::Points { groups: vec!["*".into()], breaklines: vec![], contours: vec![], objects: vec![], max_length: 500.0, max_angle: 180.0 };
    let (mut s, _, _) = SurfaceData::build("EG", def.clone(), &store).unwrap();
    // Add a point, set it, raise everything, then delete round a corner.
    s.edit(SurfaceEdit::AddPoint { n: 15.0, e: 15.0, z: 50.0 }).unwrap();
    s.edit(SurfaceEdit::SetElev { n: 15.2, e: 15.0, z: 110.0 }).unwrap();
    s.edit(SurfaceEdit::Raise { dz: 1.0 }).unwrap();
    s.edit(SurfaceEdit::DeleteInPolygon { poly: square(25.0, 25.0, 50.0, 50.0) }).unwrap();
    assert!((s.tin.elevation_at(Point::new(15.0, 15.0)).unwrap() - 111.0).abs() < 1e-9);
    assert!(s.tin.elevation_at(Point::new(39.0, 39.0)).is_none());
    // A failed edit is not recorded.
    assert!(s.edit(SurfaceEdit::SetElev { n: 100.0, e: 100.0, z: 1.0 }).is_err());
    assert_eq!(s.edits.len(), 4);
    // A rebuild replays them to the same TIN.
    let (mut r, _, _) = SurfaceData::build("EG", def.clone(), &store).unwrap();
    assert!(r.replay(s.edits.clone()).is_empty());
    assert_eq!(r.tin, s.tin);
    // The order matters: raising first leaves the set point at 110.
    let (mut o, _, _) = SurfaceData::build("EG", def, &store).unwrap();
    let mut swapped = s.edits.clone();
    swapped.swap(1, 2);
    assert!(o.replay(swapped).is_empty());
    assert!((o.tin.elevation_at(Point::new(15.0, 15.0)).unwrap() - 110.0).abs() < 1e-9);
    // The surface with its edits round-trips through JSON.
    let j = serde_json::to_string(&s).unwrap();
    assert_eq!(serde_json::from_str::<SurfaceData>(&j).unwrap(), s);
}

#[test]
fn serde_and_text() {
    let cases = [
        (SurfaceEdit::Raise { dz: -1.5 }, r#"{"type":"Raise","dz":-1.5}"#, "raise by -1.500"),
        (SurfaceEdit::SetElev { n: 1.0, e: 2.0, z: 3.5 }, r#"{"type":"SetElev","n":1.0,"e":2.0,"z":3.5}"#, "set point near N 1.000 E 2.000 to Z 3.500"),
        (
            SurfaceEdit::DeleteInPolygon { poly: square(0.0, 0.0, 1.0, 2.0) },
            r#"{"type":"DeleteInPolygon","poly":[[0.0,0.0],[0.0,2.0],[1.0,2.0],[1.0,0.0]]}"#,
            "delete points inside a 4-vertex polygon",
        ),
    ];
    for (e, json, text) in cases {
        assert_eq!(serde_json::to_string(&e).unwrap(), json);
        assert_eq!(serde_json::from_str::<SurfaceEdit>(json).unwrap(), e);
        assert_eq!(e.to_string(), text);
    }
}
