// SPDX-License-Identifier: GPL-3.0-or-later
//! Civil 3D's catchment: the triangles whose water ends at one low point.

use civil_engine::surface::{catchment, Tin, WaterDropStop};
use civil_engine::Point;

fn p(n: f64, e: f64) -> Point {
    Point::new(n, e)
}

/// An n×n grid of `step` metre cells from `origin`, each cell split along
/// alternating diagonals, elevations from `f`.
fn grid(n: usize, origin: (f64, f64), step: f64, f: impl Fn(f64, f64) -> f64) -> Tin {
    let mut vertices = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            let (nn, ee) = (origin.0 + i as f64 * step, origin.1 + j as f64 * step);
            vertices.push([nn, ee, f(nn, ee)]);
        }
    }
    let id = |i: usize, j: usize| (j * (n + 1) + i) as u32;
    let mut triangles = Vec::new();
    for j in 0..n {
        for i in 0..n {
            let (a, b, c, d) = (id(i, j), id(i + 1, j), id(i + 1, j + 1), id(i, j + 1));
            if (i + j) % 2 == 0 {
                triangles.push([a, b, c]);
                triangles.push([a, c, d]);
            } else {
                triangles.push([a, b, d]);
                triangles.push([b, c, d]);
            }
        }
    }
    Tin { vertices, triangles }
}

/// A pit of eight facets: the centre at 0 m, an inner ring at `r1` (10 m
/// high) and an outer ring at `r2` (0 m). The inner triangles drain to the
/// centre; the outer band runs off the surface.
fn bowl(r1: f64, r2: f64) -> Tin {
    use std::f64::consts::TAU;
    let ring = |r: f64, z: f64, k: usize| {
        let a = TAU * k as f64 / 8.0;
        [r * a.cos(), r * a.sin(), z]
    };
    let mut vertices = vec![[0.0, 0.0, 0.0]];
    for k in 0..8 {
        vertices.push(ring(r1, 10.0, k));
    }
    for k in 0..8 {
        vertices.push(ring(r2, 0.0, k));
    }
    let inner = |k: usize| 1 + k as u32;
    let outer = |k: usize| 9 + k as u32;
    let mut triangles = Vec::new();
    for k in 0..8 {
        let j = (k + 1) % 8;
        triangles.push([0, inner(k), inner(j)]);
        triangles.push([inner(k), outer(k), outer(j)]);
        triangles.push([inner(k), outer(j), inner(j)]);
    }
    Tin { vertices, triangles }
}

#[test]
fn a_bowl_catches_the_triangles_that_drain_to_its_centre() {
    use std::f64::consts::TAU;
    let tin = bowl(10.0, 20.0);
    let c = catchment(&tin, p(0.0, 0.0)).unwrap();
    assert_eq!(c.drop.stop, WaterDropStop::LowPoint);
    assert_eq!(c.drop.path.last(), Some(&[0.0, 0.0, 0.0]), "{:?}", c.drop.path);
    assert_eq!(c.drop.stop_vertex, Some(0), "the pit's centre vertex");
    // The eight inner triangles, in index order, and only they.
    assert_eq!(c.triangles, [0, 3, 6, 9, 12, 15, 18, 21]);
    // An octagon of radius 10: 8 · ½ · 10² · sin 45°.
    let want = 4.0 * 100.0 * (TAU / 8.0).sin();
    assert!((c.area - want).abs() < 1e-9, "{} vs {want}", c.area);
    assert_eq!(c.outlines.len(), 1);
    let ring = &c.outlines[0];
    assert_eq!(ring.len(), 9, "eight ring vertices, the first repeated");
    assert_eq!(ring.first(), ring.last());
    for (k, q) in ring[..8].iter().enumerate() {
        let a = TAU * k as f64 / 8.0;
        assert!((q[0] - 10.0 * a.cos()).abs() < 1e-9 && (q[1] - 10.0 * a.sin()).abs() < 1e-9 && (q[2] - 10.0).abs() < 1e-9, "{q:?}");
    }
}

#[test]
fn a_drop_that_leaves_the_surface_catches_nothing() {
    let tin = bowl(10.0, 20.0);
    let c = catchment(&tin, p(16.0, 0.0)).unwrap(); // on the outer band, running off
    assert_eq!(c.drop.stop, WaterDropStop::SurfaceEdge);
    assert!(c.triangles.is_empty());
    assert!(c.outlines.is_empty());
    assert_eq!(c.area, 0.0);
}

/// Two pits at local (10, 30) and (50, 30), on a 60 m square grid: the
/// surface falls to whichever is nearer, with a ridge between.
fn two_basins(origin: (f64, f64)) -> Tin {
    grid(6, origin, 10.0, |n, e| {
        let (x, y) = (n - origin.0, e - origin.1);
        ((x - 10.0).powi(2) + (y - 30.0).powi(2)).min((x - 50.0).powi(2) + (y - 30.0).powi(2))
    })
}

#[test]
fn two_basins_split_the_surface_between_their_low_points() {
    let tin = two_basins((0.0, 0.0));
    let a = catchment(&tin, p(10.0, 30.0)).unwrap();
    let b = catchment(&tin, p(50.0, 30.0)).unwrap();
    assert_eq!(a.drop.stop, WaterDropStop::LowPoint);
    assert_eq!(a.drop.path.last(), Some(&[10.0, 30.0, 0.0]));
    assert_eq!(a.drop.stop_vertex, Some(22), "the grid's (1, 3) vertex");
    assert_eq!(b.drop.stop, WaterDropStop::LowPoint);
    assert_eq!(b.drop.path.last(), Some(&[50.0, 30.0, 0.0]));
    assert_eq!(b.drop.stop_vertex, Some(26), "the grid's (5, 3) vertex");
    assert!(!a.triangles.is_empty() && !b.triangles.is_empty());
    // Every triangle belongs to exactly one basin.
    let mut all: Vec<usize> = a.triangles.iter().chain(&b.triangles).copied().collect();
    all.sort_unstable();
    assert_eq!(all, (0..tin.triangles.len()).collect::<Vec<_>>(), "a partition");
    assert_eq!(all.len(), a.triangles.len() + b.triangles.len(), "disjoint");
    // Together they are the whole 60 m square.
    assert!((a.area + b.area - 3600.0).abs() < 1e-6, "{} + {}", a.area, b.area);
    // Each basin has a closed outline on its own side of the ridge at n = 30.
    for (c, side, dir) in [(&a, 30.0, 1.0), (&b, 30.0, -1.0)] {
        assert!(!c.outlines.is_empty());
        for ring in &c.outlines {
            assert_eq!(ring.first(), ring.last(), "closed");
            assert!(ring.len() >= 4, "a ring of at least a triangle: {ring:?}");
            for q in ring {
                assert!(dir * (q[0] - side) <= 1e-9, "{q:?} is across the ridge");
            }
        }
    }
}

/// [`two_basins`] with a base elevation: its low points sit at `base` metres,
/// which need not be a round number.
fn two_basins_at(origin: (f64, f64), base: f64) -> Tin {
    grid(6, origin, 10.0, |n, e| {
        let (x, y) = (n - origin.0, e - origin.1);
        base + ((x - 10.0).powi(2) + (y - 30.0).powi(2)).min((x - 50.0).powi(2) + (y - 30.0).powi(2))
    })
}

#[test]
fn a_pick_on_the_low_vertex_catches_the_same_triangles_as_one_beside_it() {
    let origin = (4_817_263.0, 512_834.0);
    let base = 123.456_789;
    let tin = two_basins_at(origin, base);
    let on = catchment(&tin, p(origin.0 + 10.0, origin.1 + 30.0)).unwrap(); // exactly the low vertex
    let beside = catchment(&tin, p(origin.0 + 12.0, origin.1 + 31.0)).unwrap(); // same basin
    assert_eq!(on.drop.stop, WaterDropStop::LowPoint);
    assert_eq!(beside.drop.stop, WaterDropStop::LowPoint);
    assert_eq!(on.drop.stop_vertex, beside.drop.stop_vertex, "the same low vertex");
    assert_eq!(on.triangles, beside.triangles, "a pick on the low vertex catches the same triangles");
    assert_eq!(on.area, beside.area);
}

#[test]
fn a_pick_a_hair_off_the_low_vertex_catches_the_same_triangles() {
    let origin = (4_817_263.0, 512_834.0);
    let tin = two_basins_at(origin, 123.456_789);
    // A typed or snapped UTM coordinate a few nanometres off the low vertex:
    // still the vertex as far as the pick's tolerance goes.
    let at = p(origin.0 + 10.0 + 5e-9, origin.1 + 30.0);
    let on = catchment(&tin, at).unwrap();
    let beside = catchment(&tin, p(origin.0 + 12.0, origin.1 + 31.0)).unwrap();
    assert_eq!(on.drop.stop, WaterDropStop::LowPoint);
    assert_eq!(on.drop.stop_vertex, Some(22), "the low vertex, not the pick");
    assert_eq!(on.drop.stop_vertex, beside.drop.stop_vertex);
    assert_eq!(on.triangles, beside.triangles, "a pick a hair off the low vertex catches the same triangles");
    assert_eq!(on.area, beside.area);
}

#[test]
fn catchments_are_the_same_at_utm_coordinates() {
    let origin = (4_817_263.0, 512_834.0);
    let local = two_basins((0.0, 0.0));
    let utm = two_basins(origin);
    let a = catchment(&local, p(10.0, 30.0)).unwrap();
    let ua = catchment(&utm, p(origin.0 + 10.0, origin.1 + 30.0)).unwrap();
    assert_eq!(ua.drop.stop, WaterDropStop::LowPoint);
    // Same triangles, same area, and the outline is the local one shifted.
    assert_eq!(ua.triangles, a.triangles);
    assert!((ua.area - a.area).abs() < 1e-6);
    assert_eq!(ua.outlines.len(), a.outlines.len());
    for (u, l) in ua.outlines.iter().zip(&a.outlines) {
        assert_eq!(u.len(), l.len());
        for (q, w) in u.iter().zip(l) {
            assert!((q[0] - origin.0 - w[0]).abs() < 1e-6, "{q:?} vs {w:?}");
            assert!((q[1] - origin.1 - w[1]).abs() < 1e-6, "{q:?} vs {w:?}");
            assert!((q[2] - w[2]).abs() < 1e-9, "{q:?} vs {w:?}");
        }
    }
}

/// Timing probe on a 100k-triangle surface (release: `cargo test --release
/// -p civil_engine --test catchment -- --ignored --nocapture`).
#[test]
#[ignore = "timing probe: 100k triangles, run in release with --ignored"]
fn a_100k_triangle_catchment() {
    let n = 224; // 2 · 224² = 100,352 triangles
    let c = n as f64 * 5.0;
    let tin = grid(n, (0.0, 0.0), 10.0, |x, y| ((x - c).powi(2) + (y - c).powi(2)).sqrt());
    assert_eq!(tin.triangles.len(), 2 * n * n);
    let t = std::time::Instant::now();
    let catch = catchment(&tin, p(c, c)).unwrap();
    let elapsed = t.elapsed();
    println!("100k catchment: {} triangles, {:.0} m², {elapsed:?}", catch.triangles.len(), catch.area);
    assert_eq!(catch.drop.stop, WaterDropStop::LowPoint);
}
