// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::featureline::FeatureLine;
use crate::points::{CogoPoint, PointStore};
use crate::surface::{Breakline, Definition, FeatureBreakline, SurfaceData};
use crate::test_support::TempDir;

fn close(a: f64, b: f64, tol: f64) {
    assert!((a - b).abs() <= tol, "{a} vs {b} (tol {tol})");
}

/// A TIN of the plane `z(n, e)` on a 10 m grid over N, E −100…100.
fn plane(z: impl Fn(f64, f64) -> f64) -> Tin {
    let mut pts = Vec::new();
    for i in -10..=10 {
        for j in -10..=10 {
            let (n, e) = (i as f64 * 10.0, j as f64 * 10.0);
            pts.push((Point::new(n, e), z(n, e)));
        }
    }
    Tin::build(&pts, &[], 1e9, 180.0).unwrap().0
}

fn opts(side: GradeSide, target: Target) -> Options {
    Options { side, target, step: 5.0, ..Default::default() }
}

/// East along N 0 from E −20 to E 20, at z 100.
fn straight() -> Vec<[f64; 3]> {
    vec![[0.0, -20.0, 100.0], [0.0, 20.0, 100.0]]
}

#[test]
fn grading_to_a_plane_daylights_at_height_times_slope() {
    // Flat ground 10 m below: fill at 2:1 meets it 20 m out, square to the
    // line (the right of east is south).
    let flat = plane(|_, _| 90.0);
    let g = build_on(&straight(), false, &opts(GradeSide::Right, Target::Surface { cut: 3.0, fill: 2.0 }), Some(&flat)).unwrap();
    assert!(g.warnings.is_empty());
    for p in &g.projections {
        close(p.length, 20.0, 1e-6);
        close(p.end[0], -20.0, 1e-6);
        close(p.end[2], 90.0, 1e-6);
        assert_eq!(p.side, Some(Side::Fill));
    }
    // Ground falling away at 10% to the south: d = h / (1/s − 0.1) = 25.
    let falling = plane(|n, _| 90.0 + 0.1 * n);
    let g = build_on(&straight(), false, &opts(GradeSide::Right, Target::Surface { cut: 3.0, fill: 2.0 }), Some(&falling)).unwrap();
    for p in &g.projections {
        close(p.length, 25.0, 1e-6);
    }
    // In cut to the left (north) on ground rising at 10%: the ground is
    // 105 at the line... h = 5 above, rising: d = 5 / (1/3 − 0.1).
    let rising = plane(|n, _| 105.0 + 0.1 * n);
    let g = build_on(&straight(), false, &opts(GradeSide::Left, Target::Surface { cut: 3.0, fill: 2.0 }), Some(&rising)).unwrap();
    for p in &g.projections {
        assert_eq!(p.side, Some(Side::Cut));
        close(p.length, 5.0 / (1.0 / 3.0 - 0.1), 1e-6);
        assert!(p.end[0] > 0.0);
    }
    // The grading surface spans the strip: 40 m by 15 m... its plan area.
    let (_, _, area) = volumes(&g, &rising);
    close(area, 40.0 * 5.0 / (1.0 / 3.0 - 0.1), 1e-6);
    // Off the surface: a warning, not a failure.
    let small = Tin::build(&[(Point::new(-5.0, -30.0), 90.0), (Point::new(-5.0, 30.0), 90.0), (Point::new(5.0, 0.0), 90.0)], &[], 1e9, 180.0).unwrap().0;
    let g = build_on(&straight(), false, &opts(GradeSide::Right, Target::Surface { cut: 2.0, fill: 2.0 }), Some(&small)).unwrap();
    assert!(!g.warnings.is_empty());
    assert!(build_on(&straight(), false, &opts(GradeSide::Right, Target::Surface { cut: 2.0, fill: 2.0 }), None).is_err());
}

#[test]
fn grading_to_a_distance_an_elevation_or_a_relative_elevation() {
    let none = |_: Point| None;
    let g = build(&straight(), false, &opts(GradeSide::Right, Target::Distance { distance: 5.0, grade: -0.02 }), &none).unwrap();
    for p in &g.projections {
        close(p.length, 5.0, 1e-12);
        close(p.end[2], 99.9, 1e-12);
        close(p.end[0], -5.0, 1e-12);
    }
    // 100 down to 98 at 3:1: 6 m out.
    let g = build(&straight(), false, &opts(GradeSide::Left, Target::Elevation { elevation: 98.0, slope: 3.0 }), &none).unwrap();
    for p in &g.projections {
        close(p.length, 6.0, 1e-12);
        close(p.end[2], 98.0, 1e-12);
        close(p.end[0], 6.0, 1e-12);
    }
    // Up 1 m at 2:1 from a sloping line: each projection 2 m, ending 1 m
    // above its own start.
    let sloped = vec![[0.0, 0.0, 100.0], [0.0, 40.0, 104.0]];
    let g = build(&sloped, false, &opts(GradeSide::Right, Target::Relative { dz: 1.0, slope: 2.0 }), &none).unwrap();
    for p in &g.projections {
        close(p.length, 2.0, 1e-12);
        close(p.end[2], p.ray.start[2] + 1.0, 1e-12);
        assert_eq!(p.side, Some(Side::Cut));
    }
    // The strip between the line and the daylight line is the surface:
    // 40 m × 2 m in plan.
    let a: f64 = g.tin.triangles.iter().map(|t| {
        let [a, b, c] = t.map(|i| g.tin.vertices[i as usize]);
        ((b[1] - a[1]) * (c[0] - a[0]) - (c[1] - a[1]) * (b[0] - a[0])).abs() / 2.0
    }).sum();
    close(a, 80.0, 1e-9);
    // Bad criteria are refused.
    assert!(build(&straight(), false, &opts(GradeSide::Right, Target::Distance { distance: 0.0, grade: 0.0 }), &none).is_err());
    assert!(build(&straight(), false, &opts(GradeSide::Right, Target::Elevation { elevation: 98.0, slope: -1.0 }), &none).is_err());
}

#[test]
fn convex_corners_fan_and_concave_corners_mitre_on_the_bisector() {
    // East 0 → 100, then north to N 100: a left turn at (0, 100).
    let ell = vec![[0.0, 0.0, 100.0], [0.0, 100.0, 100.0], [100.0, 100.0, 100.0]];
    let none = |_: Point| None;
    let o = opts(GradeSide::Right, Target::Distance { distance: 5.0, grade: 0.0 });
    // The right side is outside the left turn: a fan from south to east,
    // 90° in 15° steps (7 rays), every end 5 m from the corner.
    let corner: Vec<Projection> = grade(&ell, false, &o, &none).unwrap().into_iter().filter(|p| p.ray.vertex == Some(1)).collect();
    assert_eq!(corner.len(), 7);
    for (k, p) in corner.iter().enumerate() {
        close((p.end[0] - 0.0).hypot(p.end[1] - 100.0), 5.0, 1e-9);
        // Bearing from south (−N) round to east (+E).
        let a = (-p.ray.dir[0]).atan2(p.ray.dir[1]).to_degrees();
        close(a, 90.0 - 15.0 * k as f64, 1e-9);
        assert!(!p.ray.inside_corner);
    }
    // The left side is inside the turn: one ray along the bisector (NW),
    // at rate cos 45°, reaching the two 5 m offset lines where they meet.
    let o = opts(GradeSide::Left, Target::Distance { distance: 5.0, grade: 0.0 });
    let ps = grade(&ell, false, &o, &none).unwrap();
    let corner: Vec<&Projection> = ps.iter().filter(|p| p.ray.vertex == Some(1)).collect();
    assert_eq!(corner.len(), 1);
    let b = corner[0];
    assert!(b.ray.inside_corner);
    close(b.ray.rate, std::f64::consts::FRAC_1_SQRT_2, 1e-12);
    close(b.end[0], 5.0, 1e-9);
    close(b.end[1], 95.0, 1e-9);
    // Side projections past the mitre are cut on it.
    let trimmed: Vec<&Projection> = ps.iter().filter(|p| p.outcome == Outcome::Trimmed).collect();
    assert!(!trimmed.is_empty());
    for p in &trimmed {
        // On the bisector line n = 100 − e (through the corner, NW).
        close(p.end[0] + p.end[1] - 100.0, 0.0, 1e-6);
    }
    // The grading builds and covers the strip without overlaps: 5 m on
    // each 100 m leg less the 5 × 5 corner counted twice.
    let g = build(&ell, false, &o, &none).unwrap();
    let a: f64 = g.tin.triangles.iter().map(|t| {
        let [a, b, c] = t.map(|i| g.tin.vertices[i as usize]);
        ((b[1] - a[1]) * (c[0] - a[0]) - (c[1] - a[1]) * (b[0] - a[0])).abs() / 2.0
    }).sum();
    close(a, 2.0 * 500.0 - 25.0, 1e-6);
}

/// A 20 m square at z 100, counter-clockwise.
fn square() -> Vec<[f64; 3]> {
    vec![[0.0, 0.0, 100.0], [0.0, 20.0, 100.0], [20.0, 20.0, 100.0], [20.0, 0.0, 100.0]]
}

#[test]
fn grading_volume_matches_the_analytic_prism() {
    // Down 1 m at 2:1 all round onto flat ground at 99, with the infill:
    // the 20 × 20 × 1 box, four 20 m wedges of section ½·2·1, and four
    // corner cones of 15° facets (six per quarter): ⅓·h·(6·½·r²·sin 15°).
    let ground = plane(|_, _| 99.0);
    let o = Options { infill: true, ..opts(GradeSide::Right, Target::Relative { dz: -1.0, slope: 2.0 }) };
    assert!(outward(&square(), GradeSide::Right));
    let g = build_on(&square(), true, &o, Some(&ground)).unwrap();
    let (cut, fill, _) = volumes(&g, &ground);
    let cone = (6.0 * 0.5 * 4.0 * 15f64.to_radians().sin()) / 3.0;
    close(fill, 400.0 + 4.0 * 20.0 + 4.0 * cone, 1e-6);
    close(cut, 0.0, 1e-9);
    // Without the infill only the slopes count.
    let o = Options { infill: false, ..o };
    let g = build_on(&square(), true, &o, Some(&ground)).unwrap();
    close(volumes(&g, &ground).1, 80.0 + 4.0 * cone, 1e-6);
    // Graded inward (a pond), the slopes run into the square down to a
    // 16 × 16 bottom (the infill) on the ground: the fill is the 20×20×1
    // box less the pit, a frustum ⅓·h·(A1 + A2 + √(A1·A2)), A1 = 400,
    // A2 = 256 (mitred corners: no fans inside).
    let o = Options { infill: true, ..opts(GradeSide::Left, Target::Relative { dz: -1.0, slope: 2.0 }) };
    assert!(!outward(&square(), GradeSide::Left));
    let g = build_on(&square(), true, &o, Some(&ground)).unwrap();
    let frustum = (400.0 + 256.0 + (400.0f64 * 256.0).sqrt()) / 3.0;
    close(volumes(&g, &ground).1, 400.0 - frustum, 1e-6);
    close(volumes(&g, &ground).2, 400.0, 1e-6);
    // Factors.
    let (ac, af, net) = adjusted(10.0, 20.0, 1.2, 0.9);
    close(ac, 12.0, 1e-12);
    close(af, 18.0, 1e-12);
    close(net, 6.0, 1e-12);
}

#[test]
fn balance_converges_to_equal_adjusted_cut_and_fill() {
    // The square on ground sloping 20% to the east: half cut, half fill.
    let ground = plane(|_, e| 98.0 + 0.2 * e);
    let o = Options { infill: true, ..opts(GradeSide::Right, Target::Surface { cut: 2.0, fill: 2.0 }) };
    let at = |dz: f64| -> crate::Result<(f64, f64)> {
        let pts: Vec<[f64; 3]> = square().iter().map(|p| [p[0], p[1], p[2] + dz]).collect();
        let g = build_on(&pts, true, &o, Some(&ground))?;
        let (c, f, _) = volumes(&g, &ground);
        Ok((c, f))
    };
    for (cf, ff) in [(1.0, 1.0), (1.0, 1.25)] {
        let (dz, cut, fill) = balance(&at, cf, ff, 20.0).unwrap();
        assert!((cut * cf - fill * ff).abs() < 0.05, "dz {dz}: cut {cut} fill {fill}");
        assert!(cut > 10.0 && fill > 10.0);
    }
    // A fill factor above 1 needs more cut: the line sits lower.
    let (d1, _, _) = balance(&at, 1.0, 1.0, 20.0).unwrap();
    let (d2, _, _) = balance(&at, 1.0, 1.25, 20.0).unwrap();
    assert!(d2 < d1);
    // Nothing balances inside a tiny range.
    assert!(balance(&|_| Ok((100.0, 0.0)), 1.0, 1.0, 2.0).unwrap_err().0.contains("no balance"));
}

#[test]
fn balance_needs_few_gradings() {
    // Hunt (LAS-Testing): bisection to 0.1 mm graded ~17 times, 11.8 s on
    // a 200k point surface. Volumes near-linear in dz (plus a curve) now
    // take a handful.
    let calls = std::cell::Cell::new(0);
    let at = |dz: f64| -> crate::Result<(f64, f64)> {
        calls.set(calls.get() + 1);
        let net = 120.0 - 400.0 * dz - 30.0 * dz * dz.abs();
        Ok((net.max(0.0) + 50.0, (-net).max(0.0) + 50.0))
    };
    let (dz, cut, fill) = balance(&at, 1.0, 1.0, 20.0).unwrap();
    assert!((cut - fill).abs() < 1e-3, "dz {dz}: {cut} {fill}");
    assert!(calls.get() <= 10, "{} gradings", calls.get());
}

fn cogo(number: u32, n: f64, e: f64, z: f64) -> CogoPoint {
    CogoPoint { number, name: None, northing: n, easting: e, elevation: Some(z), desc: String::new(), layer: None }
}

#[test]
fn a_feature_line_breakline_shapes_the_surface_and_follows_the_line() {
    // Four corners at 0; a feature line across the middle at 5.
    let store = PointStore { points: vec![cogo(1, 0.0, 0.0, 0.0), cogo(2, 0.0, 100.0, 0.0), cogo(3, 100.0, 100.0, 0.0), cogo(4, 100.0, 0.0, 0.0)], ..Default::default() };
    let fl = FeatureLine::new("Ridge", vec![[50.0, 10.0, 5.0], [50.0, 90.0, 5.0]], false).unwrap();
    let def = |bl: Vec<Breakline>| Definition::Points { groups: vec!["*".into()], breaklines: bl, contours: vec![], objects: vec![], max_length: 500.0, max_angle: 180.0 };
    let (plain, _, _) = SurfaceData::build("EG", def(vec![]), &store).unwrap();
    let mut lines = vec![Breakline::Feature(FeatureBreakline { feature_line: fl.name.clone(), points: fl.points3d(0.01) })];
    let (with, _, _) = SurfaceData::build("EG", def(lines.clone()), &store).unwrap();
    let z = |s: &SurfaceData, n: f64, e: f64| crate::surface::TinIndex::new(&s.tin).elevation_at(Point::new(n, e)).unwrap();
    close(z(&plain, 50.0, 50.0), 0.0, 1e-9);
    close(z(&with, 50.0, 50.0), 5.0, 1e-9);
    close(z(&with, 50.0, 30.0), 5.0, 1e-9);
    assert_eq!(lines[0].kind_name(), "feature line");
    assert_eq!(lines[0].feature_line(), Some("Ridge"));
    // The line is raised: a refresh reads it again and the rebuild follows.
    let mut raised = fl.clone();
    raised.raise(2.0, None).unwrap();
    let gone = Breakline::refresh_features(&mut lines, &|n| (n == "Ridge").then(|| raised.points3d(0.01)));
    assert!(gone.is_empty());
    let (again, _, _) = SurfaceData::build("EG", def(lines.clone()), &store).unwrap();
    close(z(&again, 50.0, 50.0), 7.0, 1e-9);
    // A line that is gone keeps its last points and is named.
    let gone = Breakline::refresh_features(&mut lines, &|_| None);
    assert_eq!(gone, vec!["Ridge".to_owned()]);
    close(lines[0].points()[0][2], 7.0, 1e-12);
    // The surface JSON keeps the reference.
    let text = serde_json::to_string(&lines[0]).unwrap();
    assert!(text.starts_with(r#"{"featureLine":"Ridge","points":"#), "{text}");
    assert_eq!(serde_json::from_str::<Breakline>(&text).unwrap(), lines[0]);
    // Older breaklines still read as before.
    assert!(matches!(serde_json::from_str::<Breakline>("[[0,0,0],[1,1,1]]").unwrap(), Breakline::Standard(_)));
    assert!(matches!(serde_json::from_str::<Breakline>(r#"{"type":"Proximity","points":[[0,0,0],[1,1,1]]}"#).unwrap(), Breakline::Typed(_)));
}

#[test]
fn grading_record_json_round_trip_and_storage() {
    let g = FeatGrading {
        name: "Pond".into(),
        feature_line: "Rim".into(),
        side: GradeSide::Left,
        target: Target::Surface { cut: 2.0, fill: 3.0 },
        surface: Some("EG".into()),
        step: 5.0,
        max_dist: 100.0,
        infill: true,
        cut_factor: 1.0,
        fill_factor: 1.2,
    };
    let text = serde_json::to_string(&g).unwrap();
    assert!(text.contains(r#""target":{"kind":"surface","cut":2.0,"fill":3.0}"#) && text.contains(r#""side":"left""#), "{text}");
    assert_eq!(serde_json::from_str::<FeatGrading>(&text).unwrap(), g);
    for t in [Target::Distance { distance: 5.0, grade: -0.02 }, Target::Elevation { elevation: 98.0, slope: 3.0 }, Target::Relative { dz: 1.0, slope: 2.0 }] {
        let s = serde_json::to_string(&t).unwrap();
        assert_eq!(serde_json::from_str::<Target>(&s).unwrap(), t);
    }
    // Defaults for the optional fields.
    let min: FeatGrading = serde_json::from_str(r#"{"name":"A","featureLine":"B","side":"right","target":{"kind":"distance","distance":3,"grade":0},"step":5,"maxDist":100}"#).unwrap();
    assert!(min.infill && min.cut_factor == 1.0 && min.surface.is_none());
    let t = TempDir::new("featgrade-store");
    save(t.path(), &g).unwrap();
    save(t.path(), &min).unwrap();
    assert_eq!(all(t.path()).len(), 2);
    assert_eq!(find(t.path(), "pond").unwrap(), g);
    delete(t.path(), "Pond").unwrap();
    assert_eq!(all(t.path()).len(), 1);
    assert!(find(t.path(), "Pond").unwrap_err().contains("gradings: A"));
    assert_eq!(GradeSide::parse("l"), Some(GradeSide::Left));
    assert_eq!(GradeSide::parse("x"), None);
}
