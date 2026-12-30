// SPDX-License-Identifier: GPL-3.0-or-later
//! Natural neighbour interpolation and Smooth Surface (Civil 3D's Edits >
//! Smooth Surface, natural neighbour). Road has no such command, so these
//! are independent checks.

use civil_engine::points::{parse_points, PointFormat, PointStore};
use civil_engine::surface::{Breakline, Definition, NaturalNeighbour, SmoothMethod, SurfaceData, SurfaceEdit, Tin};
use civil_engine::Point;

/// An n × n grid 10 m apart from (n0, e0), jittered inside so the
/// triangulation is unique, with z from `f(n, e)`.
fn grid(size: usize, n0: f64, e0: f64, f: impl Fn(f64, f64) -> f64) -> Vec<(Point, f64)> {
    let mut v = Vec::new();
    for i in 0..size {
        for j in 0..size {
            let jit = if i == 0 || j == 0 || i == size - 1 || j == size - 1 { 0.0 } else { ((i * 7 + j * 13) % 5) as f64 * 0.37 };
            let (n, e) = (n0 + i as f64 * 10.0 + jit, e0 + j as f64 * 10.0 - jit / 2.0);
            v.push((Point::new(n, e), f(n - n0, e - e0)));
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

/// Spots spread over (n0, e0) + 0..span, deterministic.
fn spots(n0: f64, e0: f64, span: f64) -> Vec<Point> {
    (0..400).map(|k| { let (a, b) = ((k * 37 % 101) as f64 / 101.0, (k * 61 % 103) as f64 / 103.0); Point::new(n0 + a * span, e0 + b * span) }).collect()
}

#[test]
fn plane_is_reproduced_exactly() {
    for (n0, e0, tol) in [(0.0, 0.0, 1e-9), (5_000_000.0, 300_000.0, 1e-6)] {
        let nn = NaturalNeighbour::new(&tin(&grid(8, n0, e0, plane))).unwrap();
        for p in spots(n0, e0, 70.0) {
            let z = nn.z(p).unwrap();
            assert!((z - plane(p.n - n0, p.e - e0)).abs() < tol, "{p:?}: {z}");
        }
        assert!(nn.z(Point::new(n0 - 1.0, e0 + 5.0)).is_none());
    }
}

#[test]
fn data_points_are_honoured_and_bounds_kept() {
    let pts = grid(9, 0.0, 0.0, bumpy);
    let t = tin(&pts);
    let nn = NaturalNeighbour::new(&t).unwrap();
    for (p, z) in &pts {
        assert!((nn.z(*p).unwrap() - z).abs() < 1e-9);
    }
    let (lo, hi) = pts.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), (_, z)| (a.min(*z), b.max(*z)));
    let mut differs = 0;
    for p in spots(0.0, 0.0, 80.0) {
        let z = nn.z(p).unwrap();
        assert!(z >= lo - 1e-9 && z <= hi + 1e-9, "{p:?}: {z}");
        // Smoother than the triangles' planes: not the linear value.
        if (z - t.elevation_at(p).unwrap()).abs() > 1e-4 {
            differs += 1;
        }
    }
    assert!(differs > 300, "{differs}");
}

#[test]
fn grid_smooth_adds_interpolated_points() {
    let pts = grid(6, 0.0, 0.0, plane);
    let mut t = tin(&pts);
    let area = t.area();
    // A 7 m grid from (0, 0): nodes 0..49, those on the border are skipped.
    let added = t.smooth_natural(SmoothMethod::Grid { dx: 7.0, dy: 7.0 }, None, &[]).unwrap();
    assert_eq!(added, 7 * 7);
    assert_eq!(t.vertices.len(), 36 + 49);
    assert!((t.area() - area).abs() < 1e-6);
    for v in &t.vertices {
        assert!((v[2] - plane(v[0], v[1])).abs() < 1e-9);
    }
    // Different spacings in the two directions.
    let mut t = tin(&pts);
    assert_eq!(t.smooth_natural(SmoothMethod::Grid { dx: 7.0, dy: 25.0 }, None, &[]).unwrap(), 7);
}

#[test]
fn centroids_and_region() {
    let pts = grid(6, 0.0, 0.0, bumpy);
    let mut t = tin(&pts);
    let n = t.triangles.len();
    let (lo, hi) = pts.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), (_, z)| (a.min(*z), b.max(*z)));
    assert_eq!(t.smooth_natural(SmoothMethod::Centroids, None, &[]).unwrap(), n);
    assert_eq!(t.vertices.len(), 36 + n);
    assert!(t.vertices.iter().all(|v| v[2] >= lo - 1e-9 && v[2] <= hi + 1e-9));
    // Only inside the polygon.
    let mut t = tin(&pts);
    let region = vec![Point::new(12.0, 12.0), Point::new(12.0, 38.0), Point::new(38.0, 38.0), Point::new(38.0, 12.0)];
    let added = t.smooth_natural(SmoothMethod::Grid { dx: 2.0, dy: 2.0 }, Some(&region), &[]).unwrap();
    assert!((12 * 12..=14 * 14).contains(&added), "{added}");
    for v in &t.vertices[36..] {
        assert!((12.0..=38.0).contains(&v[0]) && (12.0..=38.0).contains(&v[1]), "{v:?}");
    }
    // A region off the surface adds nothing.
    let mut t = tin(&pts);
    let before = t.clone();
    let off = vec![Point::new(100.0, 100.0), Point::new(100.0, 110.0), Point::new(110.0, 110.0)];
    assert_eq!(t.smooth_natural(SmoothMethod::Centroids, Some(&off), &[]).unwrap(), 0);
    assert_eq!(t, before);
}

#[test]
fn concave_surface_keeps_its_border() {
    // An L shape: the grid without its north-east quarter.
    let pts: Vec<_> = grid(7, 0.0, 0.0, bumpy).into_iter().filter(|(p, _)| p.n < 31.0 || p.e < 31.0).collect();
    let mut t = Tin::build(&pts, &[], 15.0, 180.0).unwrap().0;
    let area = t.area();
    let added = t.smooth_natural(SmoothMethod::Grid { dx: 3.0, dy: 3.0 }, None, &[]).unwrap();
    assert!(added > 100);
    assert!((t.area() - area).abs() < 1e-6, "{} vs {area}", t.area());
    assert!(t.elevation_at(Point::new(50.0, 50.0)).is_none());
}

#[test]
fn breaklines_stay_and_edit_replays() {
    let pts = grid(6, 0.0, 0.0, bumpy);
    let mut text = String::new();
    for (k, (p, z)) in pts.iter().enumerate() {
        text += &format!("{},{},{},{}\n", k + 1, p.n, p.e, z);
    }
    let mut store = PointStore::default();
    store.add(parse_points(&text, &PointFormat::parse("PNEZ").unwrap()).unwrap().0, None);
    let line = vec![[25.0, 5.0, 101.0], [26.0, 25.0, 102.0], [24.0, 45.0, 101.5]];
    let def = Definition::Points { groups: vec!["*".into()], breaklines: vec![Breakline::Standard(line.clone())], contours: vec![], objects: vec![], max_length: 500.0, max_angle: 180.0 };
    let (mut s, _, _) = SurfaceData::build("EG", def.clone(), &store).unwrap();
    let edit = SurfaceEdit::NaturalSmooth { method: SmoothMethod::Grid { dx: 2.5, dy: 2.5 }, region: None };
    s.edit(edit.clone()).unwrap();
    let idx = |v: &[f64; 3]| s.tin.vertices.iter().position(|w| (w[0] - v[0]).abs() < 1e-9 && (w[1] - v[1]).abs() < 1e-9).unwrap() as u32;
    for w in line.windows(2) {
        let (a, b) = (idx(&w[0]), idx(&w[1]));
        assert!(s.tin.triangles.iter().any(|t| t.contains(&a) && t.contains(&b)), "{w:?}");
    }
    let (mut r, _, _) = SurfaceData::build("EG", def, &store).unwrap();
    assert!(r.replay(s.edits.clone()).is_empty());
    assert_eq!(r.tin, s.tin);
}

#[test]
fn bad_input_is_refused() {
    let mut t = tin(&grid(4, 0.0, 0.0, plane));
    let before = t.clone();
    assert!(t.smooth_natural(SmoothMethod::Grid { dx: 0.0, dy: 1.0 }, None, &[]).is_err());
    assert!(t.smooth_natural(SmoothMethod::Grid { dx: 1.0, dy: f64::NAN }, None, &[]).is_err());
    assert!(t.smooth_natural(SmoothMethod::Grid { dx: 0.001, dy: 0.001 }, None, &[]).is_err());
    assert!(t.smooth_natural(SmoothMethod::Centroids, Some(&[Point::new(0.0, 0.0), Point::new(1.0, 1.0)]), &[]).is_err());
    assert_eq!(t, before);
}

#[test]
fn serde_and_text() {
    let tri = vec![Point::new(0.0, 0.0), Point::new(0.0, 2.0), Point::new(1.0, 2.0)];
    let cases = [
        (
            SurfaceEdit::NaturalSmooth { method: SmoothMethod::Grid { dx: 2.0, dy: 3.0 }, region: None },
            r#"{"type":"NaturalSmooth","method":{"type":"Grid","dx":2.0,"dy":3.0}}"#,
            "smooth (natural neighbour, grid 2 × 3 m)",
        ),
        (
            SurfaceEdit::NaturalSmooth { method: SmoothMethod::Centroids, region: Some(tri) },
            r#"{"type":"NaturalSmooth","method":{"type":"Centroids"},"region":[[0.0,0.0],[0.0,2.0],[1.0,2.0]]}"#,
            "smooth (natural neighbour, triangle centroids, inside a 3-vertex polygon)",
        ),
    ];
    for (e, json, text) in cases {
        assert_eq!(serde_json::to_string(&e).unwrap(), json);
        assert_eq!(serde_json::from_str::<SurfaceEdit>(json).unwrap(), e);
        assert_eq!(e.to_string(), text);
    }
    // The Laplacian smooth stored by earlier versions still loads.
    let old: SurfaceEdit = serde_json::from_str(r#"{"type":"Smooth","iterations":2,"lambda":0.6307}"#).unwrap();
    assert_eq!(old, SurfaceEdit::Smooth { iterations: 2, lambda: 0.6307 });
}
