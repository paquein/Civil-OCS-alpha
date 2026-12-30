// SPDX-License-Identifier: LGPL-2.1-or-later
//! Surface smoothing (Road's Smooth Terrain, Z only). Road calls FreeCAD's
//! `Mesh.smooth()`, whose formula is MeshCore `LaplaceSmoothing::Umbrella`
//! (src/Mod/Mesh/App/Core/Smoothing.cpp). FreeCAD isn't available to dump
//! golden values, so: hand-computed cases, plus a direct transcription of
//! the C++ (moving X, Y and Z) whose Z must match ours.

use civil_engine::surface::{SurfaceEdit, Tin, DEFAULT_MAX_ANGLE, DEFAULT_MAX_LENGTH, SMOOTH_LAMBDA};
use civil_engine::Point;
use std::collections::BTreeSet;

/// A centre vertex (z = 10) with a ring of four (z 0, 0, 0, 4).
fn fan() -> Tin {
    Tin {
        vertices: vec![[0.0, 0.0, 10.0], [0.0, 10.0, 0.0], [10.0, 0.0, 0.0], [0.0, -10.0, 0.0], [-10.0, 0.0, 4.0]],
        triangles: vec![[0, 1, 2], [0, 2, 3], [0, 3, 4], [0, 4, 1]],
    }
}

#[test]
fn one_pass_by_hand() {
    let mut t = fan();
    assert_eq!(t.smooth(1, SMOOTH_LAMBDA).unwrap(), 1);
    // mean of the ring = 1; 10 + 0.6307 × (1 − 10) = 4.3237
    assert!((t.vertices[0][2] - 4.3237).abs() < 1e-12, "{}", t.vertices[0][2]);
    // The ring is the border: unchanged. Plan positions never move.
    assert_eq!(&t.vertices[1..], &fan().vertices[1..]);
    assert_eq!((t.vertices[0][0], t.vertices[0][1]), (0.0, 0.0));
}

#[test]
fn two_passes_and_lambda_by_hand() {
    let mut t = fan();
    t.smooth(2, SMOOTH_LAMBDA).unwrap();
    let z1 = 10.0 + 0.6307 * (1.0 - 10.0);
    let z2 = z1 + 0.6307 * (1.0 - z1);
    assert!((t.vertices[0][2] - z2).abs() < 1e-12);
    let mut t = fan();
    t.smooth(1, 1.0).unwrap();
    assert!((t.vertices[0][2] - 1.0).abs() < 1e-12, "lambda 1 lands on the mean");
}

#[test]
fn in_place_order_by_hand() {
    // Two interior vertices, 0 at (0,0) and 1 at (0,10), inside a ring of six.
    // Vertex 1 already sees vertex 0's new elevation (FreeCAD updates in place).
    let v = vec![
        [0.0, 0.0, 6.0],   // 0 inner
        [0.0, 10.0, 0.0],  // 1 inner
        [-10.0, -5.0, 0.0], // 2
        [-10.0, 15.0, 0.0], // 3
        [0.0, 20.0, 0.0],  // 4
        [10.0, 15.0, 0.0], // 5
        [10.0, -5.0, 0.0], // 6
        [0.0, -10.0, 0.0], // 7
    ];
    let tri = vec![[0, 2, 1], [1, 2, 3], [1, 3, 4], [1, 4, 5], [1, 5, 0], [0, 5, 6], [0, 6, 7], [0, 7, 2]];
    let mut t = Tin { vertices: v, triangles: tri };
    assert_eq!(t.smooth(1, 0.5).unwrap(), 2);
    // Vertex 0: neighbours 1,2,5,6,7 (all 0) → 6 + 0.5 × (0 − 6) = 3.
    assert!((t.vertices[0][2] - 3.0).abs() < 1e-12);
    // Vertex 1: neighbours 0 (now 3),2,3,4,5 → 0 + 0.5 × 3/5 = 0.3.
    assert!((t.vertices[1][2] - 0.3).abs() < 1e-12);
}

#[test]
fn bad_options_are_refused() {
    let mut t = fan();
    assert!(t.smooth(1, 0.0).is_err());
    assert!(t.smooth(1, f64::NAN).is_err());
    assert!(t.smooth(0, 0.5).is_err());
    assert!(t.smooth(101, 0.5).is_err());
    assert_eq!(t, fan());
}

/// `LaplaceSmoothing::Smooth` / `Umbrella` as written in FreeCAD, X Y Z.
fn freecad_umbrella(v: &mut [[f64; 3]], tri: &[[u32; 3]], iterations: u32, lambda: f64) {
    let n = v.len();
    let mut vv = vec![BTreeSet::new(); n]; // MeshRefPointToPoints
    let mut vf = vec![BTreeSet::new(); n]; // MeshRefPointToFacets
    for (fi, t) in tri.iter().enumerate() {
        for k in 0..3 {
            let p = t[k] as usize;
            vf[p].insert(fi);
            vv[p].insert(t[(k + 1) % 3] as usize);
            vv[p].insert(t[(k + 2) % 3] as usize);
        }
    }
    for _ in 0..iterations {
        for pos in 0..n {
            let cv = &vv[pos];
            if cv.len() < 3 || cv.len() != vf[pos].len() {
                continue;
            }
            let w = 1.0 / cv.len() as f64;
            let mut del = [0.0; 3];
            for &q in cv {
                for c in 0..3 {
                    del[c] += w * (v[q][c] - v[pos][c]);
                }
            }
            for c in 0..3 {
                v[pos][c] += lambda * del[c];
            }
        }
    }
}

#[test]
fn z_matches_freecads_formula_on_a_real_surface() {
    // A wavy 12 × 12 grid, slightly jittered so the triangulation is irregular.
    let mut pts = Vec::new();
    for i in 0..12 {
        for j in 0..12 {
            let (n, e) = (i as f64 * 5.0 + ((i * 7 + j * 3) % 5) as f64 * 0.3, j as f64 * 5.0 + ((i * 3 + j * 11) % 7) as f64 * 0.2);
            pts.push((Point::new(n, e), 100.0 + (n / 7.0).sin() * 3.0 + (e / 5.0).cos() * 2.0 + ((i * j) % 3) as f64));
        }
    }
    let (tin, _) = Tin::build(&pts, &[], DEFAULT_MAX_LENGTH, DEFAULT_MAX_ANGLE).unwrap();
    for (iters, lambda) in [(1, SMOOTH_LAMBDA), (3, SMOOTH_LAMBDA), (5, 0.3)] {
        let mut ours = tin.clone();
        let moved = ours.smooth(iters, lambda).unwrap();
        assert!(moved > 50);
        let mut fc = tin.vertices.clone();
        freecad_umbrella(&mut fc, &tin.triangles, iters, lambda);
        let mut changed = 0;
        for (i, (a, b)) in ours.vertices.iter().zip(&fc).enumerate() {
            assert!((a[2] - b[2]).abs() < 1e-9, "vertex {i}: {} vs FreeCAD {}", a[2], b[2]);
            assert_eq!((a[0], a[1]), (tin.vertices[i][0], tin.vertices[i][1]), "plan position moved");
            changed += usize::from((a[2] - tin.vertices[i][2]).abs() > 1e-9);
        }
        assert!(changed > 50);
        assert_eq!(ours.triangles, tin.triangles);
    }
}

#[test]
fn smoothing_is_an_edit_that_replays() {
    let mut t = fan();
    let e = SurfaceEdit::Smooth { iterations: 2, lambda: SMOOTH_LAMBDA };
    t.apply(&e).unwrap();
    let mut u = fan();
    u.smooth(2, SMOOTH_LAMBDA).unwrap();
    assert_eq!(t, u);
    let json = serde_json::to_string(&e).unwrap();
    assert_eq!(json, r#"{"type":"Smooth","iterations":2,"lambda":0.6307}"#);
    assert_eq!(serde_json::from_str::<SurfaceEdit>(&json).unwrap(), e);
    assert_eq!(e.to_string(), "smooth (2 iterations, lambda 0.6307)");
}
