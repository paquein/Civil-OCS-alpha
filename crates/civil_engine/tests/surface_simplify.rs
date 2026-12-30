// SPDX-License-Identifier: GPL-3.0-or-later
//! Simplify Surface by point removal (Civil 3D's Edits > Simplify Surface).
//! Road has no such command, so these are independent checks.

use civil_engine::points::{parse_points, PointFormat, PointStore};
use civil_engine::surface::{Breakline, Definition, SurfaceData, SurfaceEdit, Tin};
use civil_engine::Point;
use std::collections::BTreeSet;

/// An n × n grid 10 m apart, jittered so the triangulation is unique,
/// with z from `f(n, e)`.
fn grid(size: usize, f: impl Fn(f64, f64) -> f64) -> Vec<(Point, f64)> {
    let mut v = Vec::new();
    for i in 0..size {
        for j in 0..size {
            let jit = if i == 0 || j == 0 || i == size - 1 || j == size - 1 { 0.0 } else { ((i * 7 + j * 13) % 5) as f64 * 0.13 };
            let (n, e) = (i as f64 * 10.0 + jit, j as f64 * 10.0 - jit / 2.0);
            v.push((Point::new(n, e), f(n, e)));
        }
    }
    v
}

fn plane(n: f64, e: f64) -> f64 {
    100.0 + n / 10.0 + e / 5.0
}

fn bumpy(n: f64, e: f64) -> f64 {
    100.0 + (n / 7.0).sin() * 2.0 + (e / 11.0).cos() * 1.5 + n * e / 2000.0
}

fn tin(pts: &[(Point, f64)]) -> Tin {
    Tin::build(pts, &[], 500.0, 180.0).unwrap().0
}

fn keys(t: &Tin) -> BTreeSet<(i64, i64)> {
    t.vertices.iter().map(|v| ((v[0] * 1000.0).round() as i64, (v[1] * 1000.0).round() as i64)).collect()
}

fn key(p: Point) -> (i64, i64) {
    ((p.n * 1000.0).round() as i64, (p.e * 1000.0).round() as i64)
}

fn on_border(p: Point, size: usize) -> bool {
    let m = (size - 1) as f64 * 10.0;
    p.n.abs() < 1e-9 || p.e.abs() < 1e-9 || (p.n - m).abs() < 1e-9 || (p.e - m).abs() < 1e-9
}

#[test]
fn plane_keeps_only_the_border() {
    let pts = grid(6, plane);
    let mut t = tin(&pts);
    let area = t.area();
    let removed = t.simplify(0.001, None, None, &[]).unwrap();
    assert_eq!(removed, 16);
    assert_eq!(t.vertices.len(), 20);
    assert!(t.vertices.iter().all(|v| on_border(Point::new(v[0], v[1]), 6)));
    assert!((t.area() - area).abs() < 1e-6);
    for (p, z) in &pts {
        assert!((t.elevation_at(*p).unwrap() - z).abs() < 1e-9);
    }
}

#[test]
fn max_dz_holds_at_every_removed_point() {
    let pts = grid(10, bumpy);
    let mut last = 0;
    for max_dz in [0.1, 0.3, 1.0] {
        let mut t = tin(&pts);
        let removed = t.simplify(max_dz, None, None, &[]).unwrap();
        assert!(removed > last, "max_dz {max_dz}: {removed}");
        last = removed;
        assert_eq!(t.vertices.len(), pts.len() - removed);
        let kept = keys(&t);
        let mut worst: f64 = 0.0;
        for (p, z) in pts.iter().filter(|(p, _)| !kept.contains(&key(*p))) {
            worst = worst.max((t.elevation_at(*p).unwrap() - z).abs());
        }
        assert!(worst <= max_dz + 1e-9, "max_dz {max_dz}: {worst}");
    }
    // A zero tolerance on a curved surface removes nothing.
    let mut t = tin(&pts);
    let before = t.clone();
    assert_eq!(t.simplify(0.0, None, None, &[]).unwrap(), 0);
    assert_eq!(t, before);
}

#[test]
fn keep_is_a_floor() {
    // 64 points, 28 on the border: keeping 75% (48) removes 16 of 36.
    let mut t = tin(&grid(8, plane));
    assert_eq!(t.simplify(1.0, Some(75.0), None, &[]).unwrap(), 16);
    assert_eq!(t.vertices.len(), 48);
    // 100% keeps everything; 0% is no floor.
    let mut t = tin(&grid(8, plane));
    assert_eq!(t.simplify(1.0, Some(100.0), None, &[]).unwrap(), 0);
    assert_eq!(t.simplify(1.0, Some(0.0), None, &[]).unwrap(), 36);
}

#[test]
fn region_limits_the_removal() {
    let pts = grid(8, plane);
    let mut t = tin(&pts);
    // Covers the interior points with n, e in 15..45 (3 × 3 of them).
    let region = vec![Point::new(15.0, 15.0), Point::new(15.0, 45.0), Point::new(45.0, 45.0), Point::new(45.0, 15.0)];
    assert_eq!(t.simplify(1.0, None, Some(&region), &[]).unwrap(), 9);
    let kept = keys(&t);
    for (p, _) in &pts {
        let inside = (15.0..45.0).contains(&p.n) && (15.0..45.0).contains(&p.e);
        assert_eq!(kept.contains(&key(*p)), !inside, "{p:?}");
    }
    // KEEP counts the region's points: 50% of 9 leaves 5.
    let mut t = tin(&pts);
    assert_eq!(t.simplify(1.0, Some(50.0), Some(&region), &[]).unwrap(), 4);
}

#[test]
fn breakline_vertices_stay() {
    let pts = grid(6, plane);
    let mut text = String::new();
    for (k, (p, z)) in pts.iter().enumerate() {
        text += &format!("{},{},{},{}\n", k + 1, p.n, p.e, z);
    }
    let mut store = PointStore::default();
    store.add(parse_points(&text, &PointFormat::parse("PNEZ").unwrap()).unwrap().0, None);
    // A breakline across the middle, on the plane, with its own vertices.
    let line = vec![[25.0, 5.0, plane(25.0, 5.0)], [25.0, 25.0, plane(25.0, 25.0)], [25.0, 45.0, plane(25.0, 45.0)]];
    let def = Definition::Points { groups: vec!["*".into()], breaklines: vec![Breakline::Standard(line.clone())], contours: vec![], objects: vec![], max_length: 500.0, max_angle: 180.0 };
    let (mut s, _, _) = SurfaceData::build("EG", def.clone(), &store).unwrap();
    let edit = SurfaceEdit::Simplify { max_dz: 0.01, keep: None, region: None };
    s.edit(edit.clone()).unwrap();
    let kept = keys(&s.tin);
    for v in &line {
        assert!(kept.contains(&key(Point::new(v[0], v[1]))), "{v:?}");
    }
    // Everything else inside went: 20 border + 3 on the line.
    assert_eq!(s.tin.vertices.len(), 23);
    // The breakline's edges are still edges.
    let idx = |v: &[f64; 3]| s.tin.vertices.iter().position(|w| (w[0] - v[0]).abs() < 1e-9 && (w[1] - v[1]).abs() < 1e-9).unwrap() as u32;
    for w in line.windows(2) {
        let (a, b) = (idx(&w[0]), idx(&w[1]));
        assert!(s.tin.triangles.iter().any(|t| t.contains(&a) && t.contains(&b)));
    }
    // Without the lines (a bare TIN), the middle vertex can go too.
    let (r, _, _) = SurfaceData::build("EG", def.clone(), &store).unwrap();
    let mut bare = r.tin.clone();
    bare.apply(&edit).unwrap();
    assert!(bare.vertices.len() < 23);
    // A rebuild replays to the same TIN, and the order with other edits
    // matters: raising a point first keeps it.
    let (mut r, _, _) = SurfaceData::build("EG", def.clone(), &store).unwrap();
    assert!(r.replay(s.edits.clone()).is_empty());
    assert_eq!(r.tin, s.tin);
    let (mut o, _, _) = SurfaceData::build("EG", def, &store).unwrap();
    o.edit(SurfaceEdit::SetElev { n: 10.0, e: 10.0, z: 120.0 }).unwrap();
    o.edit(edit).unwrap();
    assert!(o.tin.vertices.iter().any(|v| (v[2] - 120.0).abs() < 1e-9));
    assert!(o.tin.vertices.len() > 23);
}

#[test]
fn bad_input_is_refused() {
    let mut t = tin(&grid(4, plane));
    let before = t.clone();
    assert!(t.simplify(-1.0, None, None, &[]).is_err());
    assert!(t.simplify(f64::NAN, None, None, &[]).is_err());
    assert!(t.simplify(1.0, Some(101.0), None, &[]).is_err());
    assert!(t.simplify(1.0, Some(-1.0), None, &[]).is_err());
    assert!(t.simplify(1.0, None, Some(&[Point::new(0.0, 0.0), Point::new(1.0, 1.0)]), &[]).is_err());
    assert_eq!(t, before);
}

#[test]
fn serde_and_text() {
    let sq = vec![Point::new(0.0, 0.0), Point::new(0.0, 2.0), Point::new(1.0, 2.0)];
    let cases = [
        (SurfaceEdit::Simplify { max_dz: 0.05, keep: None, region: None }, r#"{"type":"Simplify","maxDz":0.05}"#, "simplify (max change 0.050 m)"),
        (
            SurfaceEdit::Simplify { max_dz: 0.1, keep: Some(25.0), region: Some(sq) },
            r#"{"type":"Simplify","maxDz":0.1,"keep":25.0,"region":[[0.0,0.0],[0.0,2.0],[1.0,2.0]]}"#,
            "simplify (max change 0.100 m, keep 25% of the points, inside a 3-vertex polygon)",
        ),
    ];
    for (e, json, text) in cases {
        assert_eq!(serde_json::to_string(&e).unwrap(), json);
        assert_eq!(serde_json::from_str::<SurfaceEdit>(json).unwrap(), e);
        assert_eq!(e.to_string(), text);
    }
}
