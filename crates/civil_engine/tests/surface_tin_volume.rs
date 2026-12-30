// SPDX-License-Identifier: GPL-3.0-or-later
//! TIN volume surfaces (Civil 3D's; RD_SURFVOLTIN) and the cut/fill
//! analysis: the overlay's elevations, its cut and fill against the exact
//! TIN volume, and depth ranges with zero as a break. Values by hand.

use civil_engine::surface::{cut_fill_bounds, cut_fill_label, nice_step, tin_volume, tin_volume_surface, Analysis, AnalysisKind, Definition, SurfaceData, Tin};
use civil_engine::Point;

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} != {b}");
}

/// Within 1e-9 relative (the overlay fans and shares vertices to 1 µm).
fn near(a: f64, b: f64) {
    assert!((a - b).abs() <= 1e-9 * (1.0 + a.abs().max(b.abs())), "{a} != {b}");
}

/// A TIN over the square `n0`–`n0 + 100`, `e0`–`e0 + 100`, with inner
/// points so it isn't just two triangles, z from `z`.
fn square_at(n0: f64, e0: f64, inner: &[(f64, f64)], z: &dyn Fn(f64, f64) -> f64) -> Tin {
    let mut pts = vec![(0.0, 0.0), (0.0, 100.0), (100.0, 0.0), (100.0, 100.0)];
    pts.extend_from_slice(inner);
    let pts: Vec<_> = pts.iter().map(|&(n, e)| (Point::new(n0 + n, e0 + e), z(n0 + n, e0 + e))).collect();
    Tin::build(&pts, &[], 1e9, 180.0).unwrap().0
}

fn square(z: &dyn Fn(f64, f64) -> f64) -> Tin {
    square_at(0.0, 0.0, &[(30.0, 20.0), (70.0, 60.0), (20.0, 80.0), (55.0, 35.0)], z)
}

/// The same square triangulated differently (other inner points), so the
/// overlay has to cut triangles against triangles.
fn square_other(z: &dyn Fn(f64, f64) -> f64) -> Tin {
    square_at(0.0, 0.0, &[(50.0, 50.0), (10.0, 90.0), (85.0, 15.0)], z)
}

#[test]
fn overlay_elevations_are_comparison_minus_base() {
    let (base, comp) = (square(&|_, _| 10.0), square_other(&|_, _| 12.0));
    let v = tin_volume_surface(&base, &comp).unwrap();
    v.check().unwrap();
    assert!(v.vertices.iter().all(|p| (p[2] - 2.0).abs() < 1e-9), "{:?}", v.vertices);
    // Vertices are shared: the overlay of two 8- and 7-point squares has
    // far fewer distinct corners than pieces × corners.
    assert!(v.vertices.len() < 3 * v.triangles.len(), "{} vertices for {} triangles", v.vertices.len(), v.triangles.len());
    close(v.statistics().unwrap().area_2d, 10_000.0);
    // A tilted comparison: every vertex sits at its own depth.
    let tilt = square_other(&|_, e| 10.0 + (e - 50.0) / 50.0);
    let v = tin_volume_surface(&base, &tilt).unwrap();
    for p in &v.vertices {
        close(p[2], (p[1] - 50.0) / 50.0);
    }
    // Swapped, the depths change sign.
    let w = tin_volume_surface(&tilt, &base).unwrap();
    for p in &w.vertices {
        close(p[2], -(p[1] - 50.0) / 50.0);
    }
}

#[test]
fn overlay_covers_only_where_both_surfaces_are() {
    // The comparison is shifted 30 m north and 40 m east: the overlay is
    // the 70 × 60 m overlap and nothing else.
    let base = square(&|_, _| 10.0);
    let comp = square_at(30.0, 40.0, &[(20.0, 20.0), (60.0, 70.0)], &|_, _| 11.0);
    let v = tin_volume_surface(&base, &comp).unwrap();
    close(v.statistics().unwrap().area_2d, 70.0 * 60.0);
    let ext = v.statistics().unwrap().extents;
    assert!((ext[0] - 30.0).abs() < 1e-9 && (ext[1] - 40.0).abs() < 1e-9 && (ext[2] - 100.0).abs() < 1e-9 && (ext[3] - 100.0).abs() < 1e-9, "{ext:?}");
    // No overlap at all is refused.
    let far = square_at(500.0, 500.0, &[], &|_, _| 11.0);
    assert!(tin_volume_surface(&base, &far).unwrap_err().to_string().contains("don't overlap"));
}

#[test]
fn cut_fill_of_the_surface_equals_the_exact_tin_volume() {
    let base = square(&|n, e| 10.0 + n / 200.0 - e / 300.0);
    let cases: Vec<(&str, Tin)> = vec![
        ("flat offset", square_other(&|_, _| 12.0)),
        ("tilted, crossing", square_other(&|_, e| 10.0 + (e - 50.0) / 50.0)),
        ("skewed, crossing", square_other(&|n, e| 10.0 + (e - 47.0) / 50.0 + (n - 50.0) / 100.0)),
        ("shifted extents", square_at(30.0, 40.0, &[(20.0, 20.0), (60.0, 70.0)], &|n, e| 9.0 + (n + e) / 100.0)),
    ];
    for (what, comp) in cases {
        let (tcut, tfill, tarea) = tin_volume(&base, &comp);
        let v = tin_volume_surface(&base, &comp).unwrap();
        let (cut, fill, area) = v.cut_fill_volume();
        eprintln!("{what}: cut {cut:.6} vs {tcut:.6}, fill {fill:.6} vs {tfill:.6}, area {area:.6} vs {tarea:.6}");
        near(cut, tcut);
        near(fill, tfill);
        near(area, tarea);
        assert!(cut + fill > 0.0, "{what}: something to compare");
    }
    // By hand, the tilted plane: 100 · ½ · 50 · 1 = 2 500 m³ each way.
    let flat = square(&|_, _| 10.0);
    let tilt = square_other(&|_, e| 10.0 + (e - 50.0) / 50.0);
    let (cut, fill, area) = tin_volume_surface(&flat, &tilt).unwrap().cut_fill_volume();
    near(cut, 2_500.0);
    near(fill, 2_500.0);
    near(area, 10_000.0);
}

#[test]
fn surface_data_tin_volume_checks_names_and_keeps_its_tin() {
    let (base, comp) = (square(&|_, _| 10.0), square_other(&|_, _| 12.0));
    let same = SurfaceData::tin_volume("V", "EG", "eg", &base, &comp).unwrap_err().to_string();
    assert!(same.contains("both 'EG'"), "{same}");
    let own = SurfaceData::tin_volume("EG", "eg", "FG", &base, &comp).unwrap_err().to_string();
    assert!(own.contains("can't be its own source"), "{own}");
    let s = SurfaceData::tin_volume("V", "EG", "FG", &base, &comp).unwrap();
    assert_eq!(s.definition, Definition::TinVolume { base: "EG".into(), comparison: "FG".into() });
    assert_eq!(s.definition.volume_sources(), Some(("EG", "FG")));
    assert!(s.definition.is_volume());
    // Stored with its TIN (there is no grid to rebuild it from) and read back the same.
    let json = serde_json::to_string(&s).unwrap();
    assert!(json.contains(r#""type":"TinVolume""#) && json.contains(r#""tin":"#), "{json}");
    let back: SurfaceData = serde_json::from_str(&json).unwrap();
    assert_eq!(back, s);
    // It can't be built from points.
    let e = SurfaceData::build("V", s.definition.clone(), &Default::default()).unwrap_err().to_string();
    assert!(e.contains("rebuilt from those two surfaces"), "{e}");
    assert!(s.point_groups().unwrap_err().to_string().contains("TIN volume 'EG' → 'FG'"));
}

// --- Cut/fill ranges: zero is always a break ---

#[test]
fn nice_steps() {
    for (raw, want) in [(0.7, 1.0), (1.0, 1.0), (1.2, 2.0), (2.2, 2.5), (3.0, 5.0), (6.0, 10.0), (0.03, 0.05), (0.5, 0.5), (0.26, 0.5), (0.0, 0.0)] {
        close(nice_step(raw), want);
    }
}

#[test]
fn default_ranges_are_round_depth_steps_split_at_zero() {
    // −1.3 to 2.2 in 5: raw 0.7 → 1 m steps on the multiples, zero among
    // them; the outer ranges reach the data.
    let a = Analysis::equal(AnalysisKind::CutFill, 5);
    assert_eq!(cut_fill_bounds(-1.3, 2.2, &a), [(-1.3, -1.0), (-1.0, 0.0), (0.0, 1.0), (1.0, 2.0), (2.0, 2.2)]);
    // All fill: no cut range, no zero-width range at zero.
    assert_eq!(cut_fill_bounds(0.1, 2.0, &a), [(0.1, 0.5), (0.5, 1.0), (1.0, 1.5), (1.5, 2.0)]);
    // All cut, data ending on a multiple: that multiple isn't a break.
    assert_eq!(cut_fill_bounds(-2.0, -0.3, &a), [(-2.0, -1.5), (-1.5, -1.0), (-1.0, -0.5), (-0.5, -0.3)]);
    // A flat difference is one range.
    assert_eq!(cut_fill_bounds(0.4, 0.4, &a), [(0.4, 0.4)]);
    // Few ranges: still never one across zero.
    let one = Analysis::equal(AnalysisKind::CutFill, 1);
    assert_eq!(cut_fill_bounds(-0.4, 0.6, &one), [(-0.4, 0.0), (0.0, 0.6)]);
}

#[test]
fn user_breaks_keep_zero_as_a_break() {
    let mut a = Analysis::equal(AnalysisKind::CutFill, 5);
    a.breaks = Some(vec![-0.5, 0.5]);
    assert_eq!(cut_fill_bounds(-1.3, 2.2, &a), [(-1.3, -0.5), (-0.5, 0.0), (0.0, 0.5), (0.5, 2.2)]);
    // Zero given: not doubled. Breaks outside the data widen the ends, as
    // elevation breaks do.
    a.breaks = Some(vec![-2.0, 0.0, 1.0]);
    assert_eq!(cut_fill_bounds(-1.3, 2.2, &a), [(-2.0, -2.0), (-2.0, 0.0), (0.0, 1.0), (1.0, 2.2)]);
    // All fill: zero isn't inside, so it isn't added.
    a.breaks = Some(vec![1.0]);
    assert_eq!(cut_fill_bounds(0.2, 2.2, &a), [(0.2, 1.0), (1.0, 2.2)]);
}

#[test]
fn labels_read_as_cut_and_fill_depths() {
    assert_eq!(cut_fill_label(-1.0, -0.5), "Cut 0.50–1.00 m");
    assert_eq!(cut_fill_label(-1.3, -1.0), "Cut 1.00–1.30 m");
    assert_eq!(cut_fill_label(0.0, 0.25), "Fill 0.00–0.25 m");
    assert_eq!(cut_fill_label(-0.5, 0.5), "Cut 0.50 to fill 0.50 m");
}

#[test]
fn cut_fill_analysis_classifies_and_clips_like_elevation() {
    // Depth = (e − 50) / 50 over the square: −1 in the west to +1 in the east.
    let flat = square(&|_, _| 10.0);
    let tilt = square_other(&|_, e| 10.0 + (e - 50.0) / 50.0);
    let v = tin_volume_surface(&flat, &tilt).unwrap();
    let a = Analysis::equal(AnalysisKind::CutFill, 4);
    let (idx, bounds) = v.analysis(&a);
    // Raw 0.5 → 0.5 m steps: −0.5, 0, 0.5 as breaks.
    assert_eq!(bounds, [(-1.0, -0.5), (-0.5, 0.0), (0.0, 0.5), (0.5, 1.0)]);
    assert_eq!(idx.len(), v.triangles.len());
    // Each triangle takes the range of its mean depth.
    for (t, k) in v.triangles.iter().zip(&idx) {
        let z = t.iter().map(|&i| v.vertices[i as usize][2]).sum::<f64>() / 3.0;
        let want = bounds.iter().position(|&(_, hi)| z < hi).unwrap_or(3);
        assert_eq!(*k, Some(want), "triangle at depth {z}");
    }
    // Areas are clipped at the bounds: four 25 m strips of 2 500 m² each.
    let areas = v.analysis_areas(&a);
    assert_eq!(areas.ranges.len(), 4);
    for &(_, _, ar) in &areas.ranges {
        assert!((ar - 2_500.0).abs() < 1e-6, "{ar}");
    }
    close(areas.total, 10_000.0);
    assert_eq!(areas.unclassified, 0.0);
    // The pieces are the same strips, and no piece crosses zero.
    let pieces = v.analysis_pieces(&a);
    assert_eq!(pieces.len(), 4);
    for (k, ps) in pieces.iter().enumerate() {
        let (lo, hi) = bounds[k];
        for poly in ps {
            for p in poly {
                assert!(p[2] >= lo - 1e-9 && p[2] <= hi + 1e-9, "range {k}: {p:?}");
            }
        }
    }
}
