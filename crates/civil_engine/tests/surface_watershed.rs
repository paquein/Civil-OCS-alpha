// SPDX-License-Identifier: GPL-3.0-or-later
//! Watersheds (Civil 3D; Road has none): independent checks on shaped grids.

use civil_engine::surface::{Tin, WatershedKind};

/// An n×n cell grid from x0,y0 with 1 m cells, each cell split along
/// alternating diagonals, elevations from `f`.
fn grid(n: usize, x0: f64, y0: f64, mut f: impl FnMut(f64, f64) -> f64) -> Tin {
    let mut vertices = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            let (x, y) = (x0 + i as f64, y0 + j as f64);
            vertices.push([x, y, f(x, y)]);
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

fn centroid(t: &Tin, k: usize) -> [f64; 2] {
    let p = t.triangles[k].map(|i| t.vertices[i as usize]);
    [(p[0][0] + p[1][0] + p[2][0]) / 3.0, (p[0][1] + p[1][1] + p[2][1]) / 3.0]
}

#[test]
fn plane_drains_to_one_border_segment() {
    let t = grid(6, 0.0, 0.0, |x, _| x);
    let w = t.watersheds();
    assert_eq!(w.basins.len(), 1);
    let b = &w.basins[0];
    assert_eq!(b.kind, WatershedKind::BoundarySegment);
    assert_eq!(b.triangles, t.triangles.len());
    // The whole low border x = 0, in order.
    assert_eq!(b.outlet.len(), 7);
    assert!(b.outlet.iter().all(|p| p[0] == 0.0));
    let ys: Vec<f64> = b.outlet.iter().map(|p| p[1]).collect();
    assert!(ys.windows(2).all(|w| (w[1] - w[0]).abs() == 1.0));
}

#[test]
fn roof_has_two_basins() {
    let t = grid(8, -4.0, 0.0, |x, _| -x.abs());
    let w = t.watersheds();
    assert_eq!(w.basins.len(), 2);
    for b in &w.basins {
        assert_eq!(b.kind, WatershedKind::BoundarySegment);
        let x = b.outlet[0][0];
        assert!(x == -4.0 || x == 4.0);
        assert!(b.outlet.iter().all(|p| p[0] == x));
    }
    // Each side of the ridge drains to its own border.
    for k in 0..t.triangles.len() {
        let side = centroid(&t, k)[0].signum();
        assert_eq!(w.basins[w.triangle_basin[k]].outlet[0][0].signum(), side);
    }
}

#[test]
fn pit_is_one_depression() {
    let t = grid(8, -4.0, -4.0, |x, y| x.hypot(y));
    let w = t.watersheds();
    assert_eq!(w.basins.len(), 1);
    assert_eq!(w.basins[0].kind, WatershedKind::Depression);
    assert_eq!(w.basins[0].outlet, vec![[0.0, 0.0, 0.0]]);
}

#[test]
fn flat_bottom_is_one_flat_area() {
    let t = grid(10, -5.0, -5.0, |x, y| (x.abs().max(y.abs()) - 2.0).max(0.0));
    let w = t.watersheds();
    assert_eq!(w.basins.len(), 1);
    let b = &w.basins[0];
    assert_eq!(b.kind, WatershedKind::FlatArea);
    assert_eq!(b.triangles, t.triangles.len());
    // The 5×5 vertices of the flat square.
    assert_eq!(b.outlet.len(), 25);
    assert!(b.outlet.iter().all(|p| p[2] == 0.0));
}

#[test]
fn valley_channel_drains_to_its_border_point() {
    // V across y, falling along +x: the channel y = 0 leaves at (8, 0).
    let t = grid(8, 0.0, -4.0, |x, y| y.abs() - 0.1 * x);
    let w = t.watersheds();
    let main = w.basins.iter().position(|b| b.kind == WatershedKind::BoundaryPoint).expect("a boundary point basin");
    let b = &w.basins[main];
    assert_eq!(b.outlet.len(), 1);
    assert_eq!([b.outlet[0][0], b.outlet[0][1]], [8.0, 0.0]);
    // Triangles on both sides of the channel, away from the low border, go there.
    for k in 0..t.triangles.len() {
        if centroid(&t, k)[0] < 6.0 {
            assert_eq!(w.triangle_basin[k], main, "triangle {k} at {:?}", centroid(&t, k));
        }
    }
    // Anything else drains across the low border x = 8.
    for (i, b) in w.basins.iter().enumerate() {
        if i != main {
            assert_eq!(b.kind, WatershedKind::BoundarySegment);
            assert!(b.outlet.iter().all(|p| p[0] == 8.0));
        }
    }
}

#[test]
fn flat_only_tin_is_one_flat_area() {
    let t = grid(4, 0.0, 0.0, |_, _| 3.0);
    let w = t.watersheds();
    assert_eq!(w.basins.len(), 1);
    assert_eq!(w.basins[0].kind, WatershedKind::FlatArea);
    assert_eq!(w.basins[0].triangles, 32);
    assert_eq!(w.triangle_basin, vec![0; 32]);
}

#[test]
fn ridge_reaching_the_border_splits_the_segment() {
    // Falls to x = 0, with a ridge along y = 0 down to (0, 0).
    let t = grid(6, 0.0, -3.0, |x, y| 0.2 * x - y.abs());
    let w = t.watersheds();
    let segs: Vec<_> = w.basins.iter().filter(|b| b.kind == WatershedKind::BoundarySegment).collect();
    assert!(segs.len() >= 2, "{:?}", w.basins);
    // No segment crosses the ridge point.
    for b in segs {
        assert!(b.outlet.iter().all(|p| p[1] >= 0.0) || b.outlet.iter().all(|p| p[1] <= 0.0), "{:?}", b.outlet);
    }
}

#[test]
fn empty_and_random_tins_terminate() {
    assert!(Tin::default().watersheds().basins.is_empty());
    // A rough surface: every triangle still gets a basin.
    let mut s = 12345u64;
    let t = grid(20, 0.0, 0.0, |_, _| {
        s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((s >> 33) % 7) as f64
    });
    let w = t.watersheds();
    assert_eq!(w.triangle_basin.len(), t.triangles.len());
    assert_eq!(w.basins.iter().map(|b| b.triangles).sum::<usize>(), t.triangles.len());
    assert!(w.triangle_basin.iter().all(|&b| b < w.basins.len()));
}

#[test]
fn diagonal_planes_are_one_border_segment() {
    // Centroid rays here hit vertices exactly; they must pass through.
    for f in [|x: f64, y: f64| x + y, |x: f64, y: f64| 2.0 * x + y] {
        let t = grid(6, 0.0, 0.0, f);
        let w = t.watersheds();
        assert_eq!(w.basins.len(), 1, "{:?}", w.basins);
        assert_eq!(w.basins[0].kind, WatershedKind::BoundarySegment);
        assert_eq!(w.basins[0].triangles, t.triangles.len());
    }
}

#[test]
fn two_valleys_on_a_level_border_are_separate_points() {
    // Valleys along y = ±3 falling to the level border x = 0.
    let t = grid(12, 0.0, -6.0, |x, y| x * (1.0 + (y.abs() - 3.0).abs()));
    let w = t.watersheds();
    let pts: Vec<_> = w.basins.iter().filter(|b| b.kind == WatershedKind::BoundaryPoint).collect();
    assert_eq!(pts.len(), 2, "{:?}", w.basins);
    let mut at: Vec<[f64; 2]> = pts
        .iter()
        .map(|b| {
            assert_eq!(b.outlet.len(), 1);
            [b.outlet[0][0], b.outlet[0][1]]
        })
        .collect();
    at.sort_by(|a, b| a[1].total_cmp(&b[1]));
    assert_eq!(at, vec![[0.0, -3.0], [0.0, 3.0]]);
}

#[test]
fn vertex_loop_through_drifting_level_groups_ends() {
    // Level groups chained within the flat tolerance let a vertex step
    // back up into its own group (u -> n -> u); this used to panic.
    let s = 0.9e-6;
    let vertices = vec![
        [0., 0., 100.], [10., 0., 100.], [10., 10., 100.], [0., 10., 100.], [5., 9., 100.],
        [3., 5., 0.0], [4., 3.5, s], [6., 3.5, 2. * s], [7., 5., 3. * s], [6.5, 5.3, 1.5 * s],
    ];
    let triangles = vec![
        [5, 8, 9], [8, 4, 9], [4, 5, 9], [5, 6, 8], [6, 7, 8], [0, 1, 6], [1, 7, 6],
        [1, 8, 7], [1, 2, 8], [2, 4, 8], [2, 3, 4], [3, 5, 4], [3, 0, 5], [0, 6, 5],
    ];
    let t = Tin { vertices, triangles };
    let w = t.watersheds();
    assert_eq!(w.triangle_basin.len(), t.triangles.len());
    assert_eq!(w.basins.iter().map(|b| b.triangles).sum::<usize>(), t.triangles.len());
    assert!(w.basins.iter().all(|b| b.kind == WatershedKind::Depression || b.kind == WatershedKind::FlatArea), "{:?}", w.basins);
}

#[test]
fn outlets_are_the_same_on_every_call() {
    // A pyramid on a level border: one closed border run, drained whole.
    let t = grid(8, -4.0, -4.0, |x, y| 4.0 - x.abs().max(y.abs()));
    let first = format!("{:?}", t.watersheds());
    for _ in 0..50 {
        assert_eq!(format!("{:?}", t.watersheds()), first);
    }
}

/// Every BoundarySegment outlet walks the border: consecutive points share
/// a border edge (no chord across the surface). Returns the segment count.
fn assert_outlets_follow_border(t: &Tin) -> usize {
    use std::collections::HashMap;
    let mut count: HashMap<(u32, u32), usize> = HashMap::new();
    for tr in &t.triangles {
        for j in 0..3 {
            let (a, b) = (tr[j], tr[(j + 1) % 3]);
            *count.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    let idx = |p: [f64; 3]| t.vertices.iter().position(|v| v[0] == p[0] && v[1] == p[1]).unwrap() as u32;
    let w = t.watersheds();
    let segs: Vec<_> = w.basins.iter().filter(|b| b.kind == WatershedKind::BoundarySegment).collect();
    for b in &segs {
        assert!(b.outlet.len() >= 2, "{:?}", b);
        for p in b.outlet.windows(2) {
            let (a, c) = (idx(p[0]), idx(p[1]));
            assert_eq!(count.get(&(a.min(c), a.max(c))), Some(&1), "outlet jumps {:?} -> {:?}", p[0], p[1]);
        }
    }
    segs.len()
}

#[test]
fn segment_outlets_follow_the_border() {
    let deg = |d: f64| {
        let (s, c) = d.to_radians().sin_cos();
        grid(30, 0.0, 0.0, move |x, y| c * x + s * y)
    };
    assert_eq!(assert_outlets_follow_border(&grid(30, 0.0, 0.0, |x, y| x + y)), 1);
    assert_eq!(assert_outlets_follow_border(&deg(30.0)), 1);
    assert_eq!(assert_outlets_follow_border(&deg(210.0)), 1);

    // Jittered interior on a 30 deg plane.
    let mut t = deg(30.0);
    let mut seed = 12345u64;
    let mut rnd = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as f64 / (1u64 << 31) as f64 - 0.5
    };
    let (s, c) = 30f64.to_radians().sin_cos();
    for v in &mut t.vertices {
        if v[0] > 0.0 && v[0] < 30.0 && v[1] > 0.0 && v[1] < 30.0 {
            v[0] += 0.6 * rnd();
            v[1] += 0.6 * rnd();
            v[2] = c * v[0] + s * v[1];
        }
    }
    assert!(assert_outlets_follow_border(&t) >= 1);
}

#[test]
fn level_border_hill_with_gaps_has_one_walked_outlet() {
    // A pyramid on a level border with two pits by opposite sides: the
    // border next to the pits is not drained, leaving two gaps.
    let t = grid(12, -6.0, -6.0, |x, y| {
        let r = x.abs().max(y.abs());
        if r >= 6.0 {
            0.0
        } else {
            6.0 - r - 4.0 * (-((x.abs() - 5.0).powi(2) + y * y)).exp()
        }
    });
    assert_eq!(assert_outlets_follow_border(&t), 1);
    let w = t.watersheds();
    let seg = w.basins.iter().find(|b| b.kind == WatershedKind::BoundarySegment).unwrap();
    // Not the whole ring: the outlet stops short at the longest gap.
    assert!(seg.outlet.first() != seg.outlet.last(), "{:?}", seg.outlet);
    assert!(w.basins.iter().filter(|b| b.kind == WatershedKind::Depression).count() >= 2, "{:?}", w.basins);
}

/// Jittered planes in every direction are one border segment. The jitter
/// stays within ±0.2 m per axis so no triangle folds over: two vertices
/// moving toward each other by at most 2·0.2·√2 < 0.707 m (the closest a
/// grid vertex sits to an opposite diagonal). A folded TIN (overlapping
/// triangles, e.g. from ±0.3 m jitter) can draw a false channel, and the
/// watersheds assume a proper triangulation, as Delaunay builds.
#[test]
fn jittered_planes_are_one_basin_in_every_direction() {
    for d in (0..360).step_by(7) {
        let (s, c) = (d as f64).to_radians().sin_cos();
        let mut t = grid(25, 0.0, 0.0, |x, y| c * x + s * y);
        let mut seed = 987654321u64 + d as u64;
        let mut rnd = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as f64 / (1u64 << 31) as f64 - 0.5
        };
        for v in &mut t.vertices {
            if v[0] > 0.0 && v[0] < 25.0 && v[1] > 0.0 && v[1] < 25.0 {
                v[0] += 0.4 * rnd();
                v[1] += 0.4 * rnd();
                v[2] = c * v[0] + s * v[1];
            }
        }
        for tr in &t.triangles {
            let p = tr.map(|i| t.vertices[i as usize]);
            let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[1][1] - p[0][1]) * (p[2][0] - p[0][0]);
            assert!(area > 0.0, "{d} deg: folded triangle");
        }
        let w = t.watersheds();
        assert_eq!(w.basins.len(), 1, "{d} deg: {:?}", w.basins.iter().map(|b| (b.kind, b.triangles)).collect::<Vec<_>>());
        assert_eq!(w.basins[0].kind, WatershedKind::BoundarySegment, "{d} deg");
        assert_outlets_follow_border(&t);
    }
}

/// Each consecutive pair of `line` is a TIN edge with its two triangles in
/// different basins.
fn assert_divide(t: &Tin, w: &civil_engine::surface::Watersheds, line: &[[f64; 3]]) {
    let id = |p: [f64; 3]| t.vertices.iter().position(|v| *v == p).unwrap() as u32;
    assert!(line.len() >= 2);
    for s in line.windows(2) {
        let (a, b) = (id(s[0]), id(s[1]));
        let ts: Vec<usize> = (0..t.triangles.len()).filter(|&k| t.triangles[k].contains(&a) && t.triangles[k].contains(&b)).collect();
        assert_eq!(ts.len(), 2, "{s:?} is not an inner edge");
        assert_ne!(w.triangle_basin[ts[0]], w.triangle_basin[ts[1]], "{s:?}");
    }
}

#[test]
fn roof_divide_is_the_ridge() {
    let t = grid(8, -4.0, 0.0, |x, _| -x.abs());
    let w = t.watersheds();
    let d = w.divides(&t);
    assert_eq!(d.len(), 1, "{d:?}");
    assert_divide(&t, &w, &d[0]);
    // The whole ridge x = 0, end to end.
    assert_eq!(d[0].len(), 9);
    assert!(d[0].iter().all(|p| p[0] == 0.0));
    let mut ys: Vec<f64> = d[0].iter().map(|p| p[1]).collect();
    ys.sort_by(f64::total_cmp);
    assert_eq!(ys, (0..=8).map(|y| y as f64).collect::<Vec<_>>());
    // Same on every call.
    assert_eq!(w.divides(&t), d);
}

#[test]
fn two_valleys_are_divided_along_the_middle_ridge() {
    let t = grid(12, 0.0, -6.0, |x, y| x * (1.0 + (y.abs() - 3.0).abs()));
    let w = t.watersheds();
    let d = w.divides(&t);
    assert!(!d.is_empty());
    for l in &d {
        assert_divide(&t, &w, l);
    }
    // The valleys meet along the ridge y = 0 out to the high border x = 12.
    // Near the level border both sides of the ridge drain straight across
    // it (one border segment), so the ridge divide stops where that
    // basin's divides join it: the lines break at that junction.
    let pts: Vec<usize> = (0..w.basins.len()).filter(|&b| w.basins[b].kind == WatershedKind::BoundaryPoint).collect();
    assert_eq!(pts.len(), 2);
    let ridge: Vec<_> = d.iter().filter(|l| l.iter().all(|p| p[1] == 0.0)).collect();
    assert_eq!(ridge.len(), 1, "{d:?}");
    let xs: Vec<f64> = ridge[0].iter().map(|p| p[0]).collect();
    assert!(xs.contains(&12.0) && xs.iter().all(|&x| x > 0.0), "{xs:?}");
    let junction = [if xs[0] == 12.0 { xs[xs.len() - 1] } else { xs[0] }, 0.0];
    let at_junction = d.iter().filter(|l| [l[0], l[l.len() - 1]].iter().any(|p| [p[0], p[1]] == junction)).count();
    assert_eq!(at_junction, 3, "{d:?}");
}

#[test]
fn flat_area_outline_is_its_rim() {
    let t = grid(10, -5.0, -5.0, |x, y| (x.abs().max(y.abs()) - 2.0).max(0.0));
    let w = t.watersheds();
    let o = w.flat_outline(&t, 0);
    assert_eq!(o.len(), 1, "{o:?}");
    let r = &o[0];
    // Closed round the 4×4 m square: 16 edges.
    assert_eq!(r.len(), 17);
    assert_eq!(r.first(), r.last());
    assert!(r.iter().all(|p| p[2] == 0.0 && p[0].abs().max(p[1].abs()) == 2.0));
    // One basin only: nothing to divide; another kind has no outline.
    assert!(w.divides(&t).is_empty());
    let roof = grid(8, -4.0, 0.0, |x, _| -x.abs());
    assert!(roof.watersheds().flat_outline(&roof, 0).is_empty());
}
