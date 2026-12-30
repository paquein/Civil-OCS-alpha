// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunt 17 (#1954): pads, surface analysis and watersheds at the
//! engine level. Pad volumes are checked by their exact scaling (a pad's
//! solid grows with the cube of its height) and against the analytic volume
//! of a rounded-corner offset; analysis areas are clipped hand planes;
//! watersheds are hand shapes (a valley, a ridge, a bowl, a flat and a
//! tilted plane). Values are exact arithmetic checked to `EPS` unless a
//! case says otherwise.

use civil_engine::grading::{balance, build, volumes, Criteria};
use civil_engine::surface::{Analysis, AnalysisKind, Tin, WatershedKind};
use civil_engine::Point;

const EPS: f64 = 1e-6;

#[track_caller]
fn close(got: f64, want: f64) {
    assert!((got - want).abs() <= EPS, "{got} vs hand {want}");
}

/// A flat TIN at `z` over `half` metres each way.
fn flat_tin(z: f64, half: f64) -> Tin {
    let pts = [(-half, -half, z), (-half, half, z), (half, -half, z), (half, half, z)]
        .iter()
        .map(|&(n, e, zz)| (Point::new(n, e), zz))
        .collect::<Vec<_>>();
    Tin::build(&pts, &[], 1e9, 180.0).unwrap().0
}

/// Points on a square grid at `h(n, e)`.
fn grid_tin(h: impl Fn(f64, f64) -> f64) -> Tin {
    let mut pts = Vec::new();
    for i in 0..6 {
        for j in 0..6 {
            let (n, e) = (i as f64 * 5.0, j as f64 * 5.0);
            pts.push((Point::new(n, e), h(n, e)));
        }
    }
    Tin::build(&pts, &[], 1e9, 180.0).unwrap().0
}

/// A counter-clockwise square footprint `size` a side at `z`, first corner
/// not repeated.
fn square(c: f64, size: f64, z: f64) -> Vec<[f64; 3]> {
    let h = size / 2.0;
    vec![[c - h, c - h, z], [c - h, c + h, z], [c + h, c + h, z], [c + h, c - h, z]]
}

// --- Pads ---

/// A pad on flat ground: with the footprint's plan shape fixed, the solid is
/// the pad (`A·dz`, linear), the side bands (`P·dz²`, they widen only) and
/// the corner fans (`C·dz³`, they scale radially about each corner):
/// `V(dz) = A·dz + P·dz² + C·dz³`. The daylight area is `A + P·dz + K·dz²`
/// (the corner fan chords are fixed in angle). A pad cut below the ground is
/// the same solid cut.
#[test]
fn pad_volumes_follow_height_on_flat_ground() {
    let ground = flat_tin(100.0, 60.0);
    let one = |z: f64| {
        let g = build(&square(0.0, 20.0, z), &Criteria::default(), &ground).unwrap();
        volumes(&g, &ground)
    };
    let (cut1, fill1, area1) = one(101.0);
    assert!(cut1.abs() < EPS, "{cut1}");
    // Per metre of height: the side bands add P·dz² to the volume, while
    // the daylight sides move out 2 m (2:1), so they add 2P·dz to the area.
    let (a, pv, pa) = (400.0, 80.0, 160.0);
    let c = fill1 - a - pv;
    let k = area1 - a - pa;
    assert!(c > 0.0, "the corner fans add fill: {c}");
    for dz in [2.0, 5.0, 10.0] {
        let (cut, fill, area) = one(100.0 + dz);
        assert!(cut.abs() < EPS, "{dz}: cut {cut}");
        let want = a * dz + pv * dz * dz + c * dz * dz * dz;
        assert!((fill - want).abs() <= EPS * fill, "{dz}: fill {fill} vs {want}");
        let want = a + pa * dz + k * dz * dz;
        assert!((area - want).abs() <= EPS * area, "{dz}: area {area} vs {want}");
    }
    for dz in [2.0, 5.0, 10.0] {
        let (cut, fill, area) = one(100.0 - dz);
        assert!(fill.abs() < EPS, "{dz}: fill {fill}");
        let want = a * dz + pv * dz * dz + c * dz * dz * dz;
        assert!((cut - want).abs() <= EPS * cut, "{dz}: cut {cut} vs {want}");
        assert!((area - (a + pa * dz + k * dz * dz)).abs() <= EPS * area, "{dz}: area {area}");
    }
}

/// The 5 m raised square against its analytic volume: the pad (5 × 400)
/// plus the slope band over the rounded-corner offset (2 000 + 500/3 × π).
/// The corner fans are chords, so the built solid is a little smaller; the
/// hand value bounds it within 1 %.
#[test]
fn pad_volume_bounds_the_analytic_solid() {
    let ground = flat_tin(100.0, 60.0);
    let g = build(&square(0.0, 20.0, 105.0), &Criteria::default(), &ground).unwrap();
    let (cut, fill, area) = volumes(&g, &ground);
    assert!(cut.abs() < EPS, "{cut}");
    // ∫0..10 (5 − u/2)(80 + 2πu) du over the band, plus 5 × 20².
    let band = 2000.0 + (500.0 - 1000.0 / 3.0) * std::f64::consts::PI;
    let ideal = 2000.0 + band;
    let ideal_area = 400.0 + 80.0 * 10.0 + std::f64::consts::PI * 100.0;
    assert!(fill <= ideal && fill >= 0.99 * ideal, "fill {fill} vs analytic {ideal}");
    assert!(area <= ideal_area && area >= 0.99 * ideal_area, "area {area} vs analytic {ideal_area}");
    // The daylight line is the 40 m square's sides: the pad reaches 10 m
    // out on each side.
    let (n0, e0) = g.daylight.iter().fold((f64::MAX, f64::MAX), |(n, e), p| (n.min(p[0]), e.min(p[1])));
    let (n1, e1) = g.daylight.iter().fold((f64::MIN, f64::MIN), |(n, e), p| (n.max(p[0]), e.max(p[1])));
    assert!((n0 + 20.0).abs() < 1e-6 && (n1 - 20.0).abs() < 1e-6 && (e0 + 20.0).abs() < 1e-6 && (e1 - 20.0).abs() < 1e-6, "{n0} {e0} {n1} {e1}");
}

/// Balance on flat ground moves the pad down onto the ground: at the
/// balance every slope has zero length and no volume, cut = fill = 0.
/// On a 10 % plane a factor of 1 and of 2 find their roots.
#[test]
fn pad_balance_finds_its_root() {
    let ground = flat_tin(100.0, 60.0);
    let b = balance(&square(0.0, 20.0, 105.0), &Criteria::default(), &ground, 1.0, 50.0).unwrap();
    assert!((b.dz + 5.0).abs() < 2e-4, "dz {} at the ground", b.dz);
    // The 0.1 mm bisection leaves a hair of volume on a 400 m² pad.
    assert!(b.cut.abs() < 0.1 && b.fill.abs() < 0.1, "cut {} fill {}", b.cut, b.fill);

    let pts = [(-60.0, -60.0, 94.0), (-60.0, 60.0, 106.0), (60.0, -60.0, 94.0), (60.0, 60.0, 106.0)]
        .iter()
        .map(|&(n, e, z)| (Point::new(n, e), z))
        .collect::<Vec<_>>();
    let plane = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    for factor in [1.0, 2.0, 0.5] {
        let b = balance(&square(0.0, 20.0, 105.0), &Criteria::default(), &plane, factor, 50.0).unwrap();
        assert!((b.cut - factor * b.fill).abs() <= 1e-3 * (1.0 + b.cut.max(b.fill)), "factor {factor}: cut {} fill {}", b.cut, b.fill);
        // And the same volumes by hand at that offset.
        let g = build(&civil_engine::grading::offset_footprint(&square(0.0, 20.0, 105.0), b.dz), &Criteria::default(), &plane).unwrap();
        let (cut, fill, _) = volumes(&g, &plane);
        close(cut, b.cut);
        close(fill, b.fill);
    }
}

/// Bad criteria and footprints are refused with a reason: a slope or step
/// of 0, a fan angle outside 1..90, a footprint with fewer than 3 points or
/// no area, and a pad whose slope outruns its reach.
#[test]
fn pad_refusals_and_warnings() {
    let ground = flat_tin(100.0, 60.0);
    for (c, want) in [
        (Criteria { cut: 0.0, ..Default::default() }, "cut and fill slopes"),
        (Criteria { fill: -1.0, ..Default::default() }, "cut and fill slopes"),
        (Criteria { step: 0.0, ..Default::default() }, "projection spacing"),
        (Criteria { max_dist: 0.0, ..Default::default() }, "maximum distance"),
        (Criteria { fan_angle: 0.5, ..Default::default() }, "corner fan angle"),
        (Criteria { fan_angle: 91.0, ..Default::default() }, "corner fan angle"),
    ] {
        assert!(build(&square(0.0, 20.0, 105.0), &c, &ground).unwrap_err().0.contains(want), "{c:?}");
    }
    assert!(build(&[[0.0, 0.0, 105.0], [1.0, 0.0, 105.0]], &Criteria::default(), &ground).unwrap_err().0.contains("at least three"));
    assert!(build(&[[0.0, 0.0, 105.0], [10.0, 0.0, 105.0], [20.0, 0.0, 105.0]], &Criteria::default(), &ground).unwrap_err().0.contains("no area"));

    // 300 m up with a 50 m reach: every projection warns, and the daylight
    // line is where they stopped.
    let c = Criteria { max_dist: 50.0, ..Default::default() };
    let g = build(&square(0.0, 20.0, 400.0), &c, &ground).unwrap();
    assert!(!g.warnings.is_empty(), "warnings expected");
    assert!(g.warnings.iter().all(|w| w.at.iter().all(|x| x.is_finite()) && !w.text.is_empty()), "{:?}", g.warnings);
    assert!(g.projections.iter().all(|p| p.length <= 50.0 + 1e-9), "no projection past the reach");
    let (cut, fill, area) = volumes(&g, &ground);
    assert!(cut.abs() < EPS && fill > 0.0 && area > 0.0, "{cut} {fill} {area}");
}

// --- Analysis ---

/// A 100 m square plane rising 10 % east, z = easting / 10: elevation breaks
/// at 2 and 7 split its 10 000 m² into 2 000, 5 000 and 3 000 m²; two equal
/// ranges split it at 5 into 5 000 each. Both triangles slope 10 % and
/// drain due west (azimuth 270°).
fn plane_100() -> Tin {
    let pts = [(0.0, 0.0, 0.0), (0.0, 100.0, 10.0), (100.0, 0.0, 0.0), (100.0, 100.0, 10.0)]
        .iter()
        .map(|&(n, e, z)| (Point::new(n, e), z))
        .collect::<Vec<_>>();
    Tin::build(&pts, &[], 1e9, 180.0).unwrap().0
}

#[test]
fn analysis_areas_on_a_hand_plane() {
    let t = plane_100();
    close(t.statistics().unwrap().area_2d, 10000.0);

    let mut a = Analysis::equal(AnalysisKind::Elevation, 2);
    a.breaks = Some(vec![2.0, 7.0]);
    let ar = t.analysis_areas(&a);
    assert_eq!(ar.ranges.len(), 3);
    for (got, want) in ar.ranges.iter().zip([(0.0, 2.0, 2000.0), (2.0, 7.0, 5000.0), (7.0, 10.0, 3000.0)]) {
        close(got.0, want.0);
        close(got.1, want.1);
        close(got.2, want.2);
    }
    close(ar.total, 10000.0);
    close(ar.unclassified, 0.0);

    // Equal ranges: from the triangle means (3.33 to 6.67) in two steps …
    let ar = t.analysis_areas(&Analysis::equal(AnalysisKind::Elevation, 2));
    let sum: f64 = ar.ranges.iter().map(|r| r.2).sum();
    close(sum, 10000.0);
    // … while the outer bounds reach the surface's own ends, 0 and 10.
    close(ar.ranges[0].0, 0.0);
    close(ar.ranges[1].1, 10.0);

    // Slope and direction are whole triangles: each kind has one value, so
    // all 10 000 m² sit in one range.
    for kind in [AnalysisKind::Slope, AnalysisKind::Direction] {
        let ar = t.analysis_areas(&Analysis::equal(kind, 4));
        let total: f64 = ar.ranges.iter().map(|r| r.2).sum();
        close(total + ar.unclassified, 10000.0);
        assert_eq!(ar.ranges.iter().filter(|r| r.2 > 0.0).count(), 1, "{kind:?}: {:?}", ar.ranges);
        assert!((ar.ranges.iter().map(|r| r.2).fold(0.0, f64::max) - 10000.0).abs() < EPS, "{kind:?}: {:?}", ar.ranges);
    }
    // Slope 10 % on both.
    let (idx, bounds) = t.analysis(&Analysis::equal(AnalysisKind::Slope, 4));
    assert_eq!(idx, [Some(0), Some(0)], "{bounds:?}");
    close(bounds[0].0, 10.0);
    // Direction 270° (downhill west), in the last quarter.
    let (idx, _) = t.analysis(&Analysis::equal(AnalysisKind::Direction, 4));
    assert_eq!(idx, [Some(3), Some(3)]);

    // The pieces of the breaks' three ranges are the clipped triangles: a
    // flat (level with a bound) triangle is one whole piece in the upper
    // range, not dropped from both.
    let mut a = Analysis::equal(AnalysisKind::Elevation, 1);
    a.breaks = Some(vec![5.0]);
    let pieces = t.analysis_pieces(&a);
    assert_eq!(pieces.len(), 2);
    let areas: Vec<f64> = pieces.iter().map(|ps| ps.iter().map(|p| plan_area(p)).sum::<f64>()).collect();
    close(areas[0], 5000.0);
    close(areas[1], 5000.0);
}

fn plan_area(poly: &[[f64; 3]]) -> f64 {
    let n = poly.len();
    (0..n).map(|k| { let (a, b) = (poly[k], poly[(k + 1) % n]); a[1] * b[0] - b[1] * a[0] }).sum::<f64>().abs() / 2.0
}

/// Analysis areas add up to the surface on hand shapes (a hill, a bowl, a
/// ripple), for every kind and with user breaks; watershed basins cover
/// every triangle and name finite outlets.
#[test]
fn analysis_and_watersheds_keep_their_totals() {
    let shapes = [
        ("tilt", grid_tin(|n, _| n / 10.0)),
        ("hill", grid_tin(|n, e| 10.0 - (n - 12.5).hypot(e - 12.5) / 2.0)),
        ("bowl", grid_tin(|n, e| (n - 12.5).hypot(e - 12.5) / 2.0)),
        ("ripple", grid_tin(|n, e| (n / 7.0).sin() + (e / 5.0).cos())),
    ];
    for (name, t) in &shapes {
        for kind in [AnalysisKind::Elevation, AnalysisKind::Slope, AnalysisKind::Direction] {
            for brk in [None, Some(vec![0.0]), Some(vec![-1.0, 0.5, 1.0])] {
                let mut a = Analysis::equal(kind, 5);
                a.breaks = brk.clone();
                let ar = t.analysis_areas(&a);
                let sum: f64 = ar.ranges.iter().map(|r| r.2).sum();
                assert!((sum + ar.unclassified - ar.total).abs() <= 1e-6 * ar.total.max(1.0), "{name} {kind:?} {brk:?}");
                assert!(ar.ranges.iter().all(|r| r.0.is_finite() && r.1.is_finite() && r.2.is_finite()), "{name} {kind:?} {brk:?}");
            }
        }
        let w = t.watersheds();
        assert_eq!(w.basins.iter().map(|b| b.triangles).sum::<usize>(), t.triangles.len(), "{name}");
        assert!(w.basins.iter().all(|b| !b.outlet.is_empty() && b.outlet.iter().all(|p| p.iter().all(|c| c.is_finite()))), "{name}");
        assert_eq!(w.triangle_basin.len(), t.triangles.len(), "{name}");
        assert!(w.triangle_basin.iter().all(|&b| b < w.basins.len()), "{name}");
        // Divides are TIN edges, so every point is a vertex.
        for line in w.divides(t) {
            assert!(line.iter().all(|p| t.vertices.iter().any(|v| v == p)), "{name}");
        }
    }
}

// --- Watersheds ---

/// Hand shapes: a V valley drains to one border point, a ridge splits in
/// two border segments (one each side), a bowl to one depression, and a
/// flat surface to one flat area.
#[test]
fn watersheds_on_hand_shapes() {
    let tin = |pts: &[(f64, f64, f64)]| {
        let p = pts.iter().map(|&(n, e, z)| (Point::new(n, e), z)).collect::<Vec<_>>();
        Tin::build(&p, &[], 1e9, 180.0).unwrap().0
    };
    // z = |e|: a valley along the northing axis, dropping to the border at
    // n = -10.
    let valley = tin(&[(-10.0, -10.0, 10.0), (-10.0, 0.0, 0.0), (-10.0, 10.0, 10.0), (10.0, -10.0, 10.0), (10.0, 0.0, 0.0), (10.0, 10.0, 10.0)]);
    let w = valley.watersheds();
    assert_eq!(w.basins.len(), 1);
    assert_eq!(w.basins[0].kind, WatershedKind::BoundaryPoint);
    assert_eq!(w.basins[0].outlet, [[-10.0, 0.0, 0.0]]);
    assert_eq!(w.basins[0].triangles, 4);
    assert_eq!(w.triangle_basin, [0, 0, 0, 0]);

    // z = −|e|: a ridge along the axis, draining each way.
    let ridge = tin(&[(-10.0, -10.0, -10.0), (-10.0, 0.0, 0.0), (-10.0, 10.0, -10.0), (10.0, -10.0, -10.0), (10.0, 0.0, 0.0), (10.0, 10.0, -10.0)]);
    let w = ridge.watersheds();
    assert_eq!(w.basins.len(), 2);
    assert!(w.basins.iter().all(|b| b.kind == WatershedKind::BoundarySegment && b.triangles == 2), "{:?}", w.basins);
    assert_eq!(w.basins[0].outlet[0][1], -10.0);
    assert_eq!(w.basins[1].outlet[0][1], 10.0);

    // A bowl at the centre.
    let bowl = tin(&[(-10.0, -10.0, 10.0), (10.0, -10.0, 10.0), (10.0, 10.0, 10.0), (-10.0, 10.0, 10.0), (0.0, 0.0, 0.0)]);
    let w = bowl.watersheds();
    assert_eq!(w.basins.len(), 1);
    assert_eq!(w.basins[0].kind, WatershedKind::Depression);
    assert_eq!(w.basins[0].outlet, [[0.0, 0.0, 0.0]]);
    assert_eq!(w.basins[0].triangles, 4);

    // Flat: one flat area of every vertex.
    let flat = flat_tin(100.0, 10.0);
    let w = flat.watersheds();
    assert_eq!(w.basins.len(), 1);
    assert_eq!(w.basins[0].kind, WatershedKind::FlatArea);
    assert_eq!(w.basins[0].outlet.len(), 4);
    assert!(w.divides(&flat).is_empty());

    // A tilted plane drains west across one border edge, both triangles.
    let pts = [(-10.0, -10.0, -10.0), (-10.0, 10.0, 10.0), (10.0, -10.0, -10.0), (10.0, 10.0, 10.0)]
        .iter()
        .map(|&(n, e, z)| (Point::new(n, e), z))
        .collect::<Vec<_>>();
    let slope = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    let w = slope.watersheds();
    assert_eq!(w.basins.len(), 1);
    assert_eq!(w.basins[0].kind, WatershedKind::BoundarySegment);
    assert_eq!(w.basins[0].triangles, 2);
    assert_eq!(w.basins[0].outlet.len(), 2);
    assert!(w.basins[0].outlet.iter().all(|p| p[1] == -10.0), "{:?}", w.basins[0].outlet);
}

