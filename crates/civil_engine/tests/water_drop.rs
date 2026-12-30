// SPDX-License-Identifier: GPL-3.0-or-later
//! Civil 3D's Water Drop on hand-computed TINs: a plane, a valley and a pit.

use civil_engine::surface::{water_drop, Tin, WaterDropStop};
use civil_engine::Point;

fn p(n: f64, e: f64) -> Point {
    Point::new(n, e)
}

#[track_caller]
fn near(got: [f64; 3], want: (f64, f64, f64)) {
    assert!((got[0] - want.0).abs() < 1e-7 && (got[1] - want.1).abs() < 1e-7 && (got[2] - want.2).abs() < 1e-7, "{got:?} vs {want:?}");
}

/// A 100 m square on the plane z = 0.1 n + 0.2 e, split on the diagonal.
fn plane() -> Tin {
    Tin {
        vertices: vec![[0.0, 0.0, 0.0], [0.0, 100.0, 20.0], [100.0, 100.0, 30.0], [100.0, 0.0, 10.0]],
        triangles: vec![[0, 1, 2], [0, 2, 3]],
    }
}

#[test]
fn a_plane_path_runs_straight_down_to_the_edge() {
    let d = water_drop(&plane(), p(60.0, 40.0)).unwrap();
    assert_eq!(d.stop, WaterDropStop::SurfaceEdge);
    near(d.path[0], (60.0, 40.0, 14.0));
    // Downhill is (-0.1, -0.2): from (60, 40) the path leaves at e = 0, n = 40.
    near(*d.path.last().unwrap(), (40.0, 0.0, 4.0));
    assert_eq!(d.path.len(), 2, "a plane needs no bends: {:?}", d.path);
    assert!((d.length() - 44.721_359_55).abs() < 1e-6, "{}", d.length());
    assert!((d.drop() - 10.0).abs() < 1e-9, "{}", d.drop());
}

/// Two planes meeting along the valley B–C (north to south at e = 50), which
/// falls from 10 m to 0 m; both sides rise away from it.
fn valley() -> Tin {
    Tin {
        vertices: vec![
            [0.0, 0.0, 30.0],
            [0.0, 50.0, 10.0],
            [100.0, 50.0, 0.0],
            [100.0, 0.0, 20.0],
            [0.0, 100.0, 30.0],
            [100.0, 100.0, 20.0],
        ],
        triangles: vec![[0, 1, 2], [0, 2, 3], [1, 4, 5], [1, 5, 2]],
    }
}

#[test]
fn a_valley_takes_the_path_along_its_edge() {
    // On the west plane z = 30 - 0.1 n - 0.4 e at (50, 30) = 13 m; downhill
    // (0.1, 0.4) reaches the valley edge at (55, 50) = 4.5 m, where the east
    // plane drains back, so the water runs down the edge to C (100, 50, 0).
    let d = water_drop(&valley(), p(50.0, 30.0)).unwrap();
    assert_eq!(d.stop, WaterDropStop::SurfaceEdge);
    near(d.path[0], (50.0, 30.0, 13.0));
    near(d.path[1], (55.0, 50.0, 4.5));
    near(*d.path.last().unwrap(), (100.0, 50.0, 0.0));
    assert_eq!(d.path.len(), 3, "one crossing and the channel: {:?}", d.path);
    assert!((d.drop() - 13.0).abs() < 1e-9, "{}", d.drop());
    assert!((d.length() - 65.615_528_17).abs() < 1e-6, "{}", d.length());
}

#[test]
fn a_pit_stops_the_path_at_its_low_point() {
    // A level rim at 10 m around a centre vertex at 0 m.
    let tin = Tin {
        vertices: vec![[0.0, 0.0, 10.0], [0.0, 100.0, 10.0], [100.0, 100.0, 10.0], [100.0, 0.0, 10.0], [50.0, 50.0, 0.0]],
        triangles: vec![[0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4]],
    };
    let d = water_drop(&tin, p(25.0, 50.0)).unwrap();
    assert_eq!(d.stop, WaterDropStop::LowPoint);
    near(d.path[0], (25.0, 50.0, 5.0));
    near(*d.path.last().unwrap(), (50.0, 50.0, 0.0));
    assert!((d.drop() - 5.0).abs() < 1e-9);
}

#[test]
fn level_ground_stops_the_path() {
    let tin = Tin {
        vertices: vec![[0.0, 0.0, 5.0], [0.0, 100.0, 5.0], [100.0, 100.0, 5.0], [100.0, 0.0, 5.0]],
        triangles: vec![[0, 1, 2], [0, 2, 3]],
    };
    let d = water_drop(&tin, p(50.0, 50.0)).unwrap();
    assert_eq!(d.stop, WaterDropStop::Flat);
    assert_eq!(d.path, [[50.0, 50.0, 5.0]], "no descent to follow");
    assert_eq!(d.length(), 0.0);
    assert_eq!(d.drop(), 0.0);
}

#[test]
fn a_start_off_the_surface_is_refused() {
    let e = water_drop(&plane(), p(200.0, 200.0)).unwrap_err();
    assert!(e.to_string().contains("not on the surface"), "{e}");
}

/// An octagon of triangles around a centre at (50, 50), on the plane
/// z = 0.1 n + 0.2 e.
fn fan() -> Tin {
    let (cn, ce) = (50.0, 50.0);
    let ring = |deg: f64| {
        let a = deg.to_radians();
        let (n, e) = (cn + 40.0 * a.cos(), ce + 40.0 * a.sin());
        [n, e, 0.1 * n + 0.2 * e]
    };
    let mut vertices = vec![[cn, ce, 15.0]];
    for k in 0..8 {
        vertices.push(ring(k as f64 * 45.0));
    }
    let triangles = (0..8).map(|k| [0, 1 + k, 1 + (k + 1) % 8]).collect();
    Tin { vertices, triangles }
}

#[test]
fn a_plane_fan_through_a_vertex_stays_straight() {
    // From (60, 70) the downhill (-1, -2) runs exactly through the centre
    // (50, 50): the path must stay on that line, across the vertex.
    let d = water_drop(&fan(), p(60.0, 70.0)).unwrap();
    assert_eq!(d.stop, WaterDropStop::SurfaceEdge);
    // Every point is on the start–centre line, beyond it past the centre.
    let dir = (-1.0, -2.0);
    for q in &d.path {
        let v = (q[0] - 60.0, q[1] - 70.0);
        assert!((v.0 * dir.1 - v.1 * dir.0).abs() < 1e-6, "off the line: {q:?} in {:?}", d.path);
    }
    assert!(d.path.iter().any(|q| (q[0] - 50.0).abs() < 1e-9 && (q[1] - 50.0).abs() < 1e-9), "through the centre: {:?}", d.path);
    let last = *d.path.last().unwrap();
    assert!((last[0] - 50.0).hypot(last[1] - 50.0) > 20.0, "past the centre on the far slope: {last:?}");
}

#[test]
fn a_start_on_a_vertex_follows_the_vertex_rule() {
    // A pick exactly on the fan's centre is on eight triangles at once; the
    // vertex rule must take the face the plane's descent enters and carry on
    // straight down (-1, -2), not jump to one triangle's lowest vertex.
    let d = water_drop(&fan(), p(50.0, 50.0)).unwrap();
    assert_eq!(d.stop, WaterDropStop::SurfaceEdge);
    let dir = (-1.0, -2.0);
    for q in &d.path {
        let v = (q[0] - 50.0, q[1] - 50.0);
        assert!((v.0 * dir.1 - v.1 * dir.0).abs() < 1e-6, "off the line: {q:?} in {:?}", d.path);
    }
    // It leaves through the ring, not at the centre.
    let last = *d.path.last().unwrap();
    assert!((last[0] - 50.0).hypot(last[1] - 50.0) > 30.0, "ran out through the fan: {last:?}");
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

#[test]
fn a_plane_at_utm_coordinates_stays_straight() {
    // A 1 m grid on z = 0.1 n + 0.3 e: every triangle shares the plane, so
    // every drop must run straight along (-1, -3), whatever the coordinates.
    // At a false origin rounding put old crossings a hair behind their edge,
    // which read as valleys and bent the path by up to 210 m.
    let dir = (-1.0, -3.0);
    let mut starts = Vec::new();
    for j in 0..12 {
        for i in 0..12 {
            // Four points strictly inside the two triangles of each cell,
            // away from its edges and diagonal.
            starts.push((i as f64 + 0.25, j as f64 + 0.5));
            starts.push((i as f64 + 0.75, j as f64 + 0.5));
            starts.push((i as f64 + 0.5, j as f64 + 0.25));
            starts.push((i as f64 + 0.5, j as f64 + 0.75));
        }
    }
    for (n0, e0) in [(0.0, 0.0), (10_000.0, 20_000.0), (4_817_263.0, 512_834.0)] {
        let tin = grid(12, (n0, e0), 1.0, |n, e| 0.1 * n + 0.3 * e);
        for &(dn, de) in &starts {
            let start = (n0 + dn, e0 + de);
            let d = water_drop(&tin, p(start.0, start.1)).unwrap();
            assert_eq!(d.stop, WaterDropStop::SurfaceEdge, "at {start:?}");
            for q in &d.path {
                let v = (q[0] - start.0, q[1] - start.1);
                let off = (v.0 * dir.1 - v.1 * dir.0).abs() / (dir.0 * dir.0 + dir.1 * dir.1).sqrt();
                assert!(off < 1e-3, "at {start:?}: {q:?} is {off} m off the line in {:?}", d.path);
            }
        }
    }
}

#[test]
fn a_start_on_an_edge_follows_the_flow_into_the_next_triangle() {
    // 10 m grid on z = 0.3 n + 0.11 e. (25, 25) lies on the diagonal of the
    // cell from (20, 20) to (30, 30); the descent (-0.3, -0.11) leaves the
    // lower-right triangle through that very edge, so the drop must cross
    // into the upper-left one and leave the cell at (20, 23.17) — not jump
    // to the found triangle's lowest vertex (20, 20).
    let tin = grid(3, (0.0, 0.0), 10.0, |n, e| 0.3 * n + 0.11 * e);
    let d = water_drop(&tin, p(25.0, 25.0)).unwrap();
    assert_eq!(d.stop, WaterDropStop::SurfaceEdge);
    near(d.path[0], (25.0, 25.0, 10.25));
    near(d.path[1], (20.0, 25.0 - 5.0 * 0.11 / 0.3, 6.0 + (25.0 - 5.0 * 0.11 / 0.3) * 0.11));
    // The whole path is the start–exit line, through the intermediate cells.
    let dir = (-0.3, -0.11);
    for q in &d.path {
        let v = (q[0] - 25.0, q[1] - 25.0);
        let off = (v.0 * dir.1 - v.1 * dir.0).abs() / (dir.0 * dir.0 + dir.1 * dir.1).sqrt();
        assert!(off < 1e-6, "{q:?} is {off} m off the line in {:?}", d.path);
    }
    near(*d.path.last().unwrap(), (0.0, 25.0 - 25.0 * 0.11 / 0.3, (25.0 - 25.0 * 0.11 / 0.3) * 0.11));
}

#[test]
fn a_valley_ending_on_a_steep_face_leaves_the_edge() {
    // The valley B–C drains south to C. Past C a steeper face (grade 0.2)
    // covers the whole angle between its edges (grade 0.141 each), so the
    // water leaves the channel and runs down the face, ending on its edge.
    let tin = Tin {
        vertices: vec![
            [0.0, 0.0, 30.0],
            [0.0, 50.0, 10.0],
            [100.0, 50.0, 0.0],
            [100.0, 100.0, 20.0],
            [150.0, 0.0, -10.0],
            [150.0, 100.0, -10.0],
        ],
        triangles: vec![[0, 1, 2], [1, 2, 3], [2, 4, 5]],
    };
    let d = water_drop(&tin, p(50.0, 30.0)).unwrap();
    assert_eq!(d.stop, WaterDropStop::SurfaceEdge);
    near(d.path[0], (50.0, 30.0, 13.0));
    near(d.path[1], (55.0, 50.0, 4.5));
    assert!(
        d.path.iter().any(|q| (q[0] - 100.0).abs() < 1e-9 && (q[1] - 50.0).abs() < 1e-9 && q[2].abs() < 1e-9),
        "the valley's end: {:?}",
        d.path
    );
    // It ends on the face's outer edge, not at one of its vertices.
    near(*d.path.last().unwrap(), (150.0, 50.0, -10.0));
}
