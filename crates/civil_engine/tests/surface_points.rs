// SPDX-License-Identifier: GPL-3.0-or-later
//! Points from a surface (RD_POINTSURF): grid, polygon clip, polyline
//! vertices + every m, off-surface points skipped. Expected values by hand.

use civil_engine::alignment::build::Segment;
use civil_engine::surface::{along_segments, drape_points, grid_points, Tin};
use civil_engine::Point;

/// 100 m square (n, e in 0..100), plane z = 10 + 0.1 n + 0.2 e.
fn square_tin() -> Tin {
    let z = |n: f64, e: f64| 10.0 + 0.1 * n + 0.2 * e;
    let v = |n: f64, e: f64| [n, e, z(n, e)];
    Tin { vertices: vec![v(0.0, 0.0), v(0.0, 100.0), v(100.0, 100.0), v(100.0, 0.0)], triangles: vec![[0, 1, 2], [0, 2, 3]] }
}

fn square(lo: f64, hi: f64) -> Vec<Point> {
    vec![Point::new(lo, lo), Point::new(lo, hi), Point::new(hi, hi), Point::new(hi, lo)]
}

fn close(a: Point, b: Point) -> bool {
    a.distance(b) < 1e-9
}

#[test]
fn grid_count_in_square() {
    let g = grid_points(&square(0.0, 100.0), 10.0, 10.0, 0.0, false).unwrap();
    assert_eq!(g.len(), 121);
    assert!(g.iter().any(|p| close(*p, Point::new(0.0, 0.0))));
    assert!(g.iter().any(|p| close(*p, Point::new(100.0, 100.0))));
    // dx along easting, dy along northing.
    let g = grid_points(&square(0.0, 100.0), 20.0, 25.0, 0.0, false).unwrap();
    assert_eq!(g.len(), 6 * 5);
    assert!(g.iter().any(|p| close(*p, Point::new(75.0, 100.0))));
    // All on the surface, z from its plane.
    let (on, off) = drape_points(&square_tin(), &g);
    assert_eq!((on.len(), off), (30, 0));
    for [n, e, z] in on {
        assert!((z - (10.0 + 0.1 * n + 0.2 * e)).abs() < 1e-9);
    }
}

#[test]
fn rotated_grid() {
    // 45°: lines through the SW corner (0,0); points at i·(a, a) + j·(-a, a), a = 10/√2.
    let g = grid_points(&square(0.0, 100.0), 10.0, 10.0, 45.0, false).unwrap();
    let a = 10.0 / 2f64.sqrt();
    for p in &g {
        assert!(p.n >= -1e-9 && p.n <= 100.0 + 1e-9 && p.e >= -1e-9 && p.e <= 100.0 + 1e-9);
        // n + e and n - e are multiples of 2a... (u = (e + n)/√2, v = (n - e)/√2, both multiples of 10).
        let (u, v) = ((p.e + p.n) / 2f64.sqrt(), (p.n - p.e) / 2f64.sqrt());
        assert!((u / 10.0 - (u / 10.0).round()).abs() < 1e-9 && (v / 10.0 - (v / 10.0).round()).abs() < 1e-9);
    }
    assert!(g.iter().any(|p| close(*p, Point::new(a, a))));
    assert!(g.iter().any(|p| close(*p, Point::new(2.0 * a, 0.0))));
    // Count: lattice points (i, j) with 0 ≤ (i - j)a ≤ 100 and 0 ≤ (i + j)a ≤ 100.
    let k = (100.0 / a).floor() as i64;
    let want = (0..=k).flat_map(|s| (0..=k).map(move |d| (s, d))).filter(|(s, d)| (s + d) % 2 == 0).count();
    assert_eq!(g.len(), want);
    // 90° is the plain grid again, same 121 points.
    assert_eq!(grid_points(&square(0.0, 100.0), 10.0, 10.0, 90.0, false).unwrap().len(), 121);
}

#[test]
fn polygon_clip() {
    // Triangle (0,0), (0,100), (100,0) in (n, e): keeps n + e <= 100 (edges
    // included), and the grid runs through its SW corner.
    let tri = vec![Point::new(0.0, 0.0), Point::new(0.0, 100.0), Point::new(100.0, 0.0)];
    let g = grid_points(&tri, 10.0, 10.0, 0.0, true).unwrap();
    assert!(g.iter().all(|p| p.n + p.e < 100.0 + 1e-9 && p.n > -1e-9 && p.e > -1e-9));
    assert_eq!(g.len(), 66);
    assert!(g.iter().any(|p| close(*p, Point::new(40.0, 60.0))));
    assert!(!g.iter().any(|p| close(*p, Point::new(60.0, 50.0))));
    // A square inset by 5: the grid runs through (5, 5), so 5, 15, …, 95 → 10 x 10.
    assert_eq!(grid_points(&square(5.0, 95.0), 10.0, 10.0, 0.0, true).unwrap().len(), 100);
    // An L-shaped polygon (concave): the notch 50..100 x 50..100 is left out.
    let l = vec![Point::new(0.0, 0.0), Point::new(0.0, 100.0), Point::new(50.0, 100.0), Point::new(50.0, 50.0), Point::new(100.0, 50.0), Point::new(100.0, 0.0)];
    let g = grid_points(&l, 10.0, 10.0, 0.0, true).unwrap();
    assert_eq!(g.len(), 121 - 25);
    assert!(!g.iter().any(|p| p.n > 50.0 + 1e-9 && p.e > 50.0 + 1e-9));
}

#[test]
fn grid_refusals() {
    assert!(grid_points(&square(0.0, 100.0), 0.0, 10.0, 0.0, false).is_err());
    assert!(grid_points(&square(0.0, 100.0), 10.0, -1.0, 0.0, false).is_err());
    assert!(grid_points(&square(0.0, 1.0e5), 0.1, 0.1, 0.0, false).unwrap_err().0.contains("most"));
    assert!(grid_points(&square(0.0, 100.0)[..2], 10.0, 10.0, 0.0, false).is_err());
}

fn seg(a: (f64, f64), b: (f64, f64), bulge: f64) -> Segment {
    Segment { start: Point::new(a.0, a.1), end: Point::new(b.0, b.1), bulge }
}

#[test]
fn polyline_vertices_and_every() {
    // L-shape: (0,0) → (0,25) east 25 m → (30,25) north 30 m.
    let segs = [seg((0.0, 0.0), (0.0, 25.0), 0.0), seg((0.0, 25.0), (30.0, 25.0), 0.0)];
    let v = along_segments(&segs, None).unwrap();
    assert_eq!(v.len(), 3);
    let p = along_segments(&segs, Some(10.0)).unwrap();
    // 0, 10, 20, vertex 25, 30 → (5,25), 40 → (15,25), 50 → (25,25), end 55.
    let want = [(0.0, 0.0), (0.0, 10.0), (0.0, 20.0), (0.0, 25.0), (5.0, 25.0), (15.0, 25.0), (25.0, 25.0), (30.0, 25.0)];
    assert_eq!(p.len(), want.len());
    for (a, b) in p.iter().zip(want) {
        assert!(close(*a, Point::new(b.0, b.1)), "{a:?} vs {b:?}");
    }
    // A multiple landing on a vertex isn't doubled.
    let p = along_segments(&segs, Some(5.0)).unwrap();
    assert_eq!(p.len(), 12);
    // Closed square: the closing vertex isn't repeated.
    let sq = [seg((0.0, 0.0), (0.0, 10.0), 0.0), seg((0.0, 10.0), (10.0, 10.0), 0.0), seg((10.0, 10.0), (10.0, 0.0), 0.0), seg((10.0, 0.0), (0.0, 0.0), 0.0)];
    assert_eq!(along_segments(&sq, None).unwrap().len(), 4);
    assert_eq!(along_segments(&sq, Some(5.0)).unwrap().len(), 8);
    assert!(along_segments(&[], None).is_err());
    assert!(along_segments(&segs, Some(0.0)).is_err());
}

#[test]
fn polyline_arc_followed() {
    // Half circle radius 10 centred on (0,0), from (0,-10) to (0,10) in (n, e),
    // counter-clockwise in CAD (bulge 1): passes through n = -10 at e = 0.
    let segs = [seg((0.0, -10.0), (0.0, 10.0), 1.0)];
    let len = std::f64::consts::PI * 10.0;
    let p = along_segments(&segs, Some(len / 2.0)).unwrap();
    assert_eq!(p.len(), 3);
    assert!(close(p[1], Point::new(-10.0, 0.0)), "{:?}", p[1]);
    // Every point on the circle.
    for q in along_segments(&segs, Some(1.0)).unwrap() {
        assert!(((q.n * q.n + q.e * q.e).sqrt() - 10.0).abs() < 1e-9);
    }
}

#[test]
fn outside_skipped() {
    let pts = [Point::new(50.0, 50.0), Point::new(-1.0, 50.0), Point::new(50.0, 150.0), Point::new(0.0, 0.0)];
    let (on, off) = drape_points(&square_tin(), &pts);
    assert_eq!(off, 2);
    assert_eq!(on.len(), 2);
    assert!((on[0][2] - 25.0).abs() < 1e-9);
    // A grid bigger than the surface: only the 121 on it are draped.
    let g = grid_points(&square(-50.0, 150.0), 10.0, 10.0, 0.0, false).unwrap();
    assert_eq!(g.len(), 21 * 21);
    let (on, off) = drape_points(&square_tin(), &g);
    assert_eq!(on.len(), 121);
    assert_eq!(off, 441 - 121);
    assert_eq!(drape_points(&Tin::default(), &g).1, 441);
}
