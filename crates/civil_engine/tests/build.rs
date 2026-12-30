// SPDX-License-Identifier: LGPL-2.1-or-later
//! Alignment builders: `from_pis` against Road at 90° (where Road is right),
//! plus geometric checks at other angles, and `from_segments`.

use std::f64::consts::{FRAC_PI_2, PI};

use civil_engine::alignment::build::{fit_pi_curve, from_pis, from_segments, same_geometry, to_pi_table, to_pi_table_with_stations, CurveSide, Pi, Segment};
use civil_engine::alignment::{Alignment, AlignmentData, Element, ElementData, Rotation};
use civil_engine::Point;
use serde_json::Value;

const TOL: f64 = 1e-6;

fn p(n: f64, e: f64) -> Point {
    Point::new(n, e)
}

fn build(geom: Vec<ElementData>) -> Alignment {
    Alignment::new(&AlignmentData { coord_geom: geom, ..Default::default() }).unwrap()
}

fn pt(v: &Value) -> Point {
    p(v[0].as_f64().unwrap(), v[1].as_f64().unwrap())
}

#[track_caller]
fn same(what: &str, a: Point, b: Point) {
    assert!(a.distance(b) < TOL, "{what}: {a:?} vs {b:?}");
}

#[test]
fn from_pis_matches_road_at_90_degrees() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/from_pis_90.json");
    let g: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let pis: Vec<Pi> = g["pis"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| Pi::new(pt(&v["point"]), v["radius"].as_f64()))
        .collect();
    let a = build(from_pis(&pis).unwrap());
    let want = g["elements"].as_array().unwrap();
    assert_eq!(a.elements.len(), want.len());
    for (i, (e, w)) in a.elements.iter().zip(want).enumerate() {
        assert_eq!(e.type_name(), w["Type"].as_str().unwrap(), "element {i}");
        same(&format!("{i} start"), e.start(), pt(&w["Start"]));
        same(&format!("{i} end"), e.end(), pt(&w["End"]));
        if let Element::Curve(c) = e {
            same(&format!("{i} center"), c.center, pt(&w["Center"]));
            let rot = if w["rot"] == "ccw" { Rotation::Ccw } else { Rotation::Cw };
            assert_eq!(c.rotation, rot, "element {i}");
        }
    }
}

/// Headings match across every joint and each curve has the asked radius.
#[track_caller]
fn assert_tangent_chain(a: &Alignment, radii: &[f64]) {
    let mut curves = 0;
    let dir_at = |e: &Element, end: bool| match e {
        Element::Line(l) => l.direction,
        Element::Curve(c) => {
            if end {
                c.dir_end
            } else {
                c.dir_start
            }
        }
        Element::Spiral(sp) => sp.direction_at(if end { sp.length } else { 0.0 }),
    };
    for w in a.elements.windows(2) {
        same("joint", w[0].end(), w[1].start());
        let turn = (dir_at(&w[0], true) - dir_at(&w[1], false)).rem_euclid(2.0 * PI);
        assert!(turn.min(2.0 * PI - turn) < 1e-9, "kink of {turn} rad between elements");
    }
    for e in &a.elements {
        if let Element::Curve(c) = e {
            assert!((c.radius - radii[curves]).abs() < 1e-9);
            curves += 1;
        }
    }
    assert_eq!(curves, radii.len());
}

#[test]
fn from_pis_curves_are_tangent_at_any_deflection() {
    for deg in [5.0_f64, 40.0, 90.0, 135.0, 170.0] {
        for turn in [1.0, -1.0] {
            let a = turn * deg.to_radians();
            let pis = [
                // Legs long enough for the 170° tangent (80 · tan 85° ≈ 914 m).
                Pi::new(p(0.0, 0.0), None),
                Pi::new(p(1000.0, 0.0), Some(80.0)),
                Pi::new(p(1000.0, 0.0).polar(a, 1000.0), None),
            ];
            let al = build(from_pis(&pis).unwrap());
            assert_tangent_chain(&al, &[80.0]);
            // Clockwise in the real world turns the (N, E) frame angle up.
            if let Element::Curve(c) = &al.elements[1] {
                assert_eq!(c.rotation, if turn > 0.0 { Rotation::Cw } else { Rotation::Ccw }, "{deg}° {turn}");
                assert!((c.delta - deg.to_radians()).abs() < 1e-9);
                // The curve passes the PI at the external distance.
                let mid = c.point_at(c.length / 2.0).unwrap();
                assert!((mid.distance(p(1000.0, 0.0)) - c.external).abs() < 1e-6);
            } else {
                panic!("no curve at {deg}°");
            }
        }
    }
}

#[test]
fn from_pis_straight_and_oversized() {
    // No radius: angle points only.
    let pis = [
        Pi::new(p(0.0, 0.0), None),
        Pi::new(p(100.0, 0.0), None),
        Pi::new(p(100.0, 100.0), None),
    ];
    let g = from_pis(&pis).unwrap();
    assert_eq!(g.len(), 2);
    // Collinear PI with a radius: straight, no division by zero.
    let pis = [
        Pi::new(p(0.0, 0.0), None),
        Pi::new(p(100.0, 0.0), Some(50.0)),
        Pi::new(p(200.0, 0.0), None),
    ];
    let al = build(from_pis(&pis).unwrap());
    assert!(al.elements.iter().all(|e| matches!(e, Element::Line(_))));
    assert!((al.length - 200.0).abs() < 1e-9);
    // Tangent longer than the leg: refused.
    let pis = [
        Pi::new(p(0.0, 0.0), None),
        Pi::new(p(50.0, 0.0), Some(500.0)),
        Pi::new(p(50.0, 50.0), None),
    ];
    assert!(from_pis(&pis).unwrap_err().0.contains("too large"));
}

#[test]
fn from_segments_follows_bulges() {
    // Drawing coordinates (x = E, y = N): a line east, then a quarter arc
    // turning left (counter-clockwise, bulge tan(22.5°)) to (200, 100).
    let segs = [
        Segment { start: p(0.0, 0.0), end: p(0.0, 100.0), bulge: 0.0 },
        Segment { start: p(0.0, 100.0), end: p(100.0, 200.0), bulge: (PI / 8.0).tan() },
    ];
    let al = build(from_segments(&segs).unwrap());
    let Element::Curve(c) = &al.elements[1] else { panic!() };
    same("center", c.center, p(100.0, 100.0));
    assert_eq!(c.rotation, Rotation::Ccw);
    assert!((c.radius - 100.0).abs() < 1e-9 && (c.delta - FRAC_PI_2).abs() < 1e-9);
    assert_tangent_chain(&al, &[100.0]);
    // A point inside the bend (left of travel) has a negative offset.
    let (_, off) = al.station_offset(p(20.0, 150.0)).unwrap();
    assert!(off < 0.0, "offset {off}");

    // Reversed, the same arc is clockwise with the same centre.
    let rev: Vec<Segment> = segs.iter().rev().map(|s| s.reversed()).collect();
    let al = build(from_segments(&rev).unwrap());
    let Element::Curve(c) = &al.elements[0] else { panic!() };
    same("center", c.center, p(100.0, 100.0));
    assert_eq!(c.rotation, Rotation::Cw);

    // Arc over 180° (bulge > 1): centre on the other side of the chord.
    let segs = [Segment { start: p(0.0, 0.0), end: p(0.0, 100.0), bulge: (3.0 * PI / 8.0).tan() }];
    let al = build(from_segments(&segs).unwrap());
    let Element::Curve(c) = &al.elements[0] else { panic!() };
    assert!((c.delta - 1.5 * PI).abs() < 1e-9, "delta {}", c.delta);
}

#[test]
fn to_pis_round_trips() {
    use civil_engine::alignment::build::{same_geometry, to_pis};
    // A chain built from PIs gives the same PIs back.
    let pis = [
        Pi::new(p(0.0, 0.0), None),
        Pi::new(p(400.0, 0.0), Some(120.0)),
        Pi::new(p(400.0, 0.0).polar(0.7, 400.0), None),
        Pi::new(p(400.0, 0.0).polar(0.7, 400.0).polar(-0.3, 300.0), Some(90.0)),
        Pi::new(p(400.0, 0.0).polar(0.7, 400.0).polar(-0.3, 300.0).polar(0.2, 250.0), None),
    ];
    let a = build(from_pis(&pis).unwrap());
    let back = to_pis(&a).unwrap();
    assert_eq!(back.len(), pis.len());
    for (x, y) in back.iter().zip(&pis) {
        same("pi", x.point, y.point);
        match (x.radius, y.radius) {
            (Some(r1), Some(r2)) => assert!((r1 - r2).abs() < 1e-9),
            (None, None) => {}
            other => panic!("radius mismatch {other:?}"),
        }
    }
    assert!(same_geometry(&a, &build(from_pis(&back).unwrap()), 1e-6));

    // Road's golden line-curve-line alignment round-trips too.
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/lcl_cw.json");
    let g: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let data: AlignmentData = serde_json::from_value(g["input"].clone()).unwrap();
    let a = Alignment::new(&data).unwrap();
    let rebuilt = AlignmentData { sta_start: data.sta_start, coord_geom: from_pis(&to_pis(&a).unwrap()).unwrap(), ..Default::default() };
    assert!(same_geometry(&a, &Alignment::new(&rebuilt).unwrap(), 1e-6));

    // A curve that isn't tangent to the line before it does not: rebuilding
    // either fails or gives other geometry.
    let segs = [
        Segment { start: p(0.0, 0.0), end: p(0.0, 100.0), bulge: 0.0 },
        Segment { start: p(0.0, 100.0), end: p(100.0, 200.0), bulge: 0.2 },
    ];
    let a = build(from_segments(&segs).unwrap());
    if let Ok(g) = from_pis(&to_pis(&a).unwrap()) {
        assert!(!same_geometry(&a, &build(g), 1e-3));
    }

    // Over 180°: no single PI.
    let segs = [Segment { start: p(0.0, 0.0), end: p(0.0, 100.0), bulge: 2.0 }];
    assert!(to_pis(&build(from_segments(&segs).unwrap())).is_err());
}

#[test]
fn pi_stations() {
    use civil_engine::alignment::build::to_pis_with_stations;
    // East 200 m, 90° curve R=100 to the north, 300 m, an angle point, 100 m.
    let pis = [
        Pi::new(p(0.0, 0.0), None),
        Pi::new(p(0.0, 200.0), Some(100.0)),
        Pi::new(p(300.0, 200.0), None),
        Pi::new(p(300.0, 300.0), None),
    ];
    let data = AlignmentData { sta_start: Some(1000.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
    let a = Alignment::new(&data).unwrap();
    let st: Vec<f64> = to_pis_with_stations(&a).unwrap().into_iter().map(|(_, s)| s).collect();
    let arc = 50.0 * std::f64::consts::PI;
    let want = [1000.0, 1200.0, 1000.0 + 100.0 + arc + 200.0, 1000.0 + 100.0 + arc + 300.0];
    assert_eq!(st.len(), want.len());
    for (s, w) in st.iter().zip(want) {
        assert!((s - w).abs() < 1e-6, "{s} vs {w}");
    }
}

fn golden_pis(name: &str) -> (Value, Vec<Pi>) {
    let path = format!("{}/tests/golden/{name}.json", env!("CARGO_MANIFEST_DIR"));
    let g: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let pis = g["pis"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| Pi {
            spiral_in: v["spiral_in"].as_f64().unwrap_or(0.0),
            spiral_out: v["spiral_out"].as_f64().unwrap_or(0.0),
            ..Pi::new(pt(&v["point"]), v["radius"].as_f64())
        })
        .collect();
    (g, pis)
}

/// No gaps and no kinks between elements.
fn assert_smooth(a: &Alignment, what: &str) {
    for (i, w) in a.elements.windows(2).enumerate() {
        let end = w[0].point_at(w[0].length()).unwrap();
        assert!(end.distance(w[1].start()) < 1e-6, "{what}: gap {} after element {i}", end.distance(w[1].start()));
        let dir = |e: &Element, s: f64| {
            let (_, n) = e.orthogonal(s, civil_engine::alignment::Side::Right).unwrap();
            n.e.atan2(n.n)
        };
        let k = (dir(&w[0], w[0].length()) - dir(&w[1], 0.0)).rem_euclid(std::f64::consts::TAU);
        assert!(k.min(std::f64::consts::TAU - k) < 1e-6, "{what}: kink {k} after element {i}");
    }
}

#[test]
fn from_pis_with_equal_spirals_matches_road() {
    use civil_engine::alignment::build::same_geometry;
    for name in ["scs_cw", "scs_ccw_two"] {
        let (g, pis) = golden_pis(name);
        let road: AlignmentData = serde_json::from_value(g["input"].clone()).unwrap();
        let ours = AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..road.clone() };
        let (road, ours) = (Alignment::new(&road).unwrap(), Alignment::new(&ours).unwrap());
        assert_eq!(road.elements.len(), ours.elements.len(), "{name}");
        for (x, y) in road.elements.iter().zip(&ours.elements) {
            assert_eq!(x.type_name(), y.type_name());
            same(name, x.start(), y.start());
            same(name, x.point_at(x.length()).unwrap(), y.point_at(y.length()).unwrap());
        }
        assert!(same_geometry(&road, &ours, 1e-6), "{name}");
        assert_smooth(&ours, name);
    }
}

#[test]
fn from_pis_with_unequal_spirals_is_smooth() {
    // Road gets these wrong (it ignores the shift between the spirals).
    for (ls1, ls2, d) in [(80.0, 30.0, 40.0), (0.0, 60.0, 25.0), (50.0, 0.0, 70.0), (120.0, 20.0, 100.0)] {
        let pis = [
            Pi::new(p(0.0, 0.0), None),
            Pi { spiral_in: ls1, spiral_out: ls2, ..Pi::new(p(600.0, 0.0), Some(250.0)) },
            Pi::new(p(600.0, 0.0).polar((d as f64).to_radians(), 600.0), None),
        ];
        let a = build(from_pis(&pis).unwrap());
        let what = format!("Ls {ls1}/{ls2} Δ {d}");
        assert_smooth(&a, &what);
        // Starts and ends on the PI legs.
        same(&what, a.start, p(0.0, 0.0));
        same(&what, a.end(), pis[2].point);
        let kinds: Vec<_> = a.elements.iter().map(Element::type_name).collect();
        let want_spirals = (ls1 > 0.0) as usize + (ls2 > 0.0) as usize;
        assert_eq!(kinds.iter().filter(|k| **k == "Spiral").count(), want_spirals, "{what}: {kinds:?}");
    }
    // Spirals turning more than the PI deflects are refused.
    let pis = [
        Pi::new(p(0.0, 0.0), None),
        Pi { spiral_in: 200.0, spiral_out: 200.0, ..Pi::new(p(600.0, 0.0), Some(100.0)) },
        Pi::new(p(600.0, 0.0).polar(0.3, 600.0), None),
    ];
    assert!(from_pis(&pis).unwrap_err().to_string().contains("too long"));
}

#[test]
fn to_pis_round_trips_spirals() {
    use civil_engine::alignment::build::{same_geometry, to_pis, to_pis_with_stations};
    // Road's golden spiral cases, and an unequal-spiral chain of ours.
    let mut cases: Vec<(String, Vec<Pi>)> = ["scs_cw", "scs_ccw_two"].iter().map(|n| (n.to_string(), golden_pis(n).1)).collect();
    cases.push(("unequal".into(), vec![
        Pi::new(p(0.0, 0.0), None),
        Pi { spiral_in: 80.0, spiral_out: 30.0, ..Pi::new(p(600.0, 0.0), Some(250.0)) },
        Pi { spiral_out: 45.0, ..Pi::new(p(600.0, 0.0).polar(0.6, 700.0), Some(400.0)) },
        Pi::new(p(600.0, 0.0).polar(0.6, 700.0).polar(-0.2, 500.0), None),
    ]));
    for (name, pis) in cases {
        let a = build(from_pis(&pis).unwrap());
        let back = to_pis(&a).unwrap();
        assert_eq!(back.len(), pis.len(), "{name}");
        for (x, y) in back.iter().zip(&pis) {
            same(&name, x.point, y.point);
            assert_eq!(x.radius.is_some(), y.radius.is_some(), "{name}");
            if let (Some(r1), Some(r2)) = (x.radius, y.radius) {
                assert!((r1 - r2).abs() < 1e-9, "{name}");
                assert!((x.spiral_in - y.spiral_in).abs() < 1e-9 && (x.spiral_out - y.spiral_out).abs() < 1e-9, "{name}");
            }
        }
        let rebuilt = build(from_pis(&back).unwrap());
        assert!(same_geometry(&a, &rebuilt, 1e-6), "{name}");
        // A PI's station is its TS plus the incoming tangent.
        let st = to_pis_with_stations(&a).unwrap();
        let ts = a.elements.iter().find(|e| e.type_name() != "Line").unwrap();
        let want = ts.sta_start() + ts.start().distance(st[1].0.point);
        assert!((st[1].1 - want).abs() < 1e-9, "{name}");
    }
}

// ── Curves meeting with no tangent between them (compound / reverse) ────

/// The tangent lengths of the curve at a PI (spirals in and out): from the
/// PI to where the geometry starts and ends. Built on its own with long
/// legs, so it depends only on the radius, the deflection and the spirals.
fn tangent_lengths(pi: Point, dir_in: f64, dir_out: f64, radius: f64, spirals: (f64, f64)) -> (f64, f64) {
    let far = 10_000.0;
    let g = from_pis(&[
        Pi::new(pi.polar(dir_in + PI, far), None),
        Pi { spiral_in: spirals.0, spiral_out: spirals.1, ..Pi::new(pi, Some(radius)) },
        Pi::new(pi.polar(dir_out, far), None),
    ])
    .unwrap();
    let a = build(g);
    let first = a.elements.iter().find(|e| !matches!(e, Element::Line(_))).unwrap();
    let last = a.elements.iter().rev().find(|e| !matches!(e, Element::Line(_))).unwrap();
    (pi.distance(first.start()), pi.distance(last.point_at(last.length()).unwrap()))
}

/// PIs for a 200 m lead, a curve at PI1 turning `turn1` from north, a curve
/// at PI2 turning `turn2` more (same sign: compound, opposite: reverse),
/// then a 200 m lead. PI2 sits so the two tangent lengths add up to the leg,
/// off by `residual`. Returns the PIs and the joint the curves should share.
#[allow(clippy::too_many_arguments)]
fn two_curve_pis(turn1: f64, turn2: f64, radius1: f64, radius2: f64, spirals1: (f64, f64), spirals2: (f64, f64), residual: f64) -> (Vec<Pi>, Point) {
    let pi1 = p(1000.0, 500.0);
    let dir1 = turn1;
    let dir2 = turn1 + turn2;
    let (t1_in, t1_out) = tangent_lengths(pi1, 0.0, dir1, radius1, spirals1);
    let (t2_in, t2_out) = tangent_lengths(pi1, dir1, dir2, radius2, spirals2);
    let pi2 = pi1.polar(dir1, t1_out + t2_in + residual);
    let pis = vec![
        Pi::new(pi1.polar(PI, t1_in + 200.0), None),
        Pi { spiral_in: spirals1.0, spiral_out: spirals1.1, ..Pi::new(pi1, Some(radius1)) },
        Pi { spiral_in: spirals2.0, spiral_out: spirals2.1, ..Pi::new(pi2, Some(radius2)) },
        Pi::new(pi2.polar(dir2, t2_out + 200.0), None),
    ];
    (pis, pi1.polar(dir1, t1_out))
}

fn curve_indexes(a: &Alignment) -> Vec<usize> {
    a.elements.iter().enumerate().filter(|(_, e)| matches!(e, Element::Curve(_))).map(|(i, _)| i).collect()
}

/// Two curves with nothing but their own spirals between them.
#[track_caller]
fn assert_no_line_between_curves(a: &Alignment, what: &str) {
    let c = curve_indexes(a);
    assert_eq!(c.len(), 2, "{what}: two curves");
    assert!(
        a.elements[c[0] + 1..c[1]].iter().all(|e| matches!(e, Element::Spiral(_))),
        "{what}: a line between the curves: {:?}",
        a.elements.iter().map(Element::type_name).collect::<Vec<_>>()
    );
}

#[test]
fn from_pis_builds_compound_and_reverse_curves_with_no_tangent() {
    let deg = |x: f64| x.to_radians();
    // (name, first turn, second turn, R1, R2, spirals at PI1, at PI2)
    let cases = [
        ("compound", deg(30.0), deg(25.0), 200.0, 300.0, (0.0, 0.0), (0.0, 0.0)),
        ("reverse", deg(30.0), -deg(20.0), 200.0, 250.0, (0.0, 0.0), (0.0, 0.0)),
        ("compound unequal spirals", deg(40.0), deg(30.0), 250.0, 400.0, (50.0, 0.0), (0.0, 70.0)),
        ("reverse spirals at the joint", deg(35.0), -deg(25.0), 300.0, 350.0, (0.0, 60.0), (40.0, 0.0)),
    ];
    for (name, d1, d2, r1, r2, s1, s2) in cases {
        let (pis, joint) = two_curve_pis(d1, d2, r1, r2, s1, s2, 0.0);
        let a = build(from_pis(&pis).unwrap());
        assert_no_line_between_curves(&a, name);
        // Every joint meets and runs on: no kink at the shared point.
        assert_tangent_chain(&a, &[r1, r2]);
        // The shared point is the joint between the PIs: the second curve's
        // group starts there (with its entry spiral, if any) and the first
        // curve's group ends there (with its exit spiral, if any).
        let c = curve_indexes(&a);
        let second = c[1] - usize::from(s2.0 > 0.0);
        let first_end = c[0] + usize::from(s1.1 > 0.0);
        same(name, a.elements[second].start(), joint);
        same(name, a.elements[first_end].point_at(a.elements[first_end].length()).unwrap(), joint);
        // Ends on the first and last PI.
        same(name, a.start, pis[0].point);
        same(name, a.end(), pis[3].point);
    }
}

#[test]
fn from_pis_joins_curves_within_a_millimetre() {
    let deg = |x: f64| x.to_radians();
    let (d1, d2) = (deg(30.0), deg(25.0));
    let run = |residual| two_curve_pis(d1, d2, 200.0, 300.0, (0.0, 0.0), (0.0, 0.0), residual).0;
    // PI coordinates are often given to the millimetre: a join that is
    // 0.5 mm short or 0.5 mm over still builds, with no line between the
    // curves, and each curve keeps its own exact radius.
    for (residual, what) in [(0.0005, "short"), (-0.0005, "over")] {
        let a = build(from_pis(&run(residual)).unwrap());
        assert_no_line_between_curves(&a, what);
        let c = curve_indexes(&a);
        let radii: Vec<f64> = c.iter().map(|&i| if let Element::Curve(c) = &a.elements[i] { c.radius } else { unreachable!() }).collect();
        assert!((radii[0] - 200.0).abs() < 1e-9 && (radii[1] - 300.0).abs() < 1e-9, "{what}: {radii:?}");
        assert!((a.elements[c[0]].point_at(a.elements[c[0]].length()).unwrap().distance(a.elements[c[1]].start()) - residual.abs()).abs() < 1e-9, "{what}");
    }
    // More than 1 mm short: a line fills the gap.
    let a = build(from_pis(&run(0.002)).unwrap());
    assert_eq!(curve_indexes(&a).len(), 2);
    let c = curve_indexes(&a);
    assert!(a.elements[c[0] + 1..c[1]].iter().any(|e| matches!(e, Element::Line(_))), "no 2 mm line");
    // More than 1 mm over: refused.
    assert!(from_pis(&run(-0.002)).unwrap_err().to_string().contains("too large"));
}

#[test]
fn to_pis_returns_pis_for_curve_curve_joins() {
    use civil_engine::alignment::build::{same_geometry, to_pis};
    // RD_ALIGNEDIT and RD_PICURVE go to_pis -> edit -> from_pis: the
    // untouched round trip gives the same PIs and the same alignment.
    #[track_caller]
    fn round_trip(name: &str, pis: &[Pi]) {
        let a = build(from_pis(pis).unwrap());
        let back = to_pis(&a).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(back.len(), pis.len(), "{name}");
        for (x, y) in back.iter().zip(pis) {
            same(&format!("{name} PI"), x.point, y.point);
            assert_eq!(x.radius.is_some(), y.radius.is_some(), "{name}");
            if let (Some(rx), Some(ry)) = (x.radius, y.radius) {
                assert!((rx - ry).abs() < 1e-9, "{name}: {rx} vs {ry}");
            }
            assert!((x.spiral_in - y.spiral_in).abs() < 1e-9 && (x.spiral_out - y.spiral_out).abs() < 1e-9, "{name}");
        }
        assert!(same_geometry(&a, &build(from_pis(&back).unwrap()), 1e-6), "{name}");
    }
    let deg = |x: f64| x.to_radians();
    let cases = [
        ("compound", deg(30.0), deg(25.0), 200.0, 300.0, (0.0, 0.0), (0.0, 0.0)),
        ("reverse", deg(30.0), -deg(20.0), 200.0, 250.0, (0.0, 0.0), (0.0, 0.0)),
        ("compound unequal spirals", deg(40.0), deg(30.0), 250.0, 400.0, (50.0, 0.0), (0.0, 70.0)),
        ("reverse spirals at the joint", deg(35.0), -deg(25.0), 300.0, 350.0, (0.0, 60.0), (40.0, 0.0)),
    ];
    for (name, d1, d2, r1, r2, s1, s2) in cases {
        round_trip(name, &two_curve_pis(d1, d2, r1, r2, s1, s2, 0.0).0);
    }
    // A LandXML chain of nothing but two spiral-curve-spirals (no lines at
    // all): the first and last PIs are the alignment's own ends.
    let (d1, d2, r1, r2, s1, s2) = (deg(30.0), -deg(20.0), 300.0, 350.0, (50.0, 30.0), (20.0, 40.0));
    let pi1 = p(1000.0, 500.0);
    let (t1_in, t1_out) = tangent_lengths(pi1, 0.0, d1, r1, s1);
    let (t2_in, t2_out) = tangent_lengths(pi1, d1, d1 + d2, r2, s2);
    let pi2 = pi1.polar(d1, t1_out + t2_in);
    let bare = [
        Pi::new(pi1.polar(PI, t1_in), None),
        Pi { spiral_in: s1.0, spiral_out: s1.1, ..Pi::new(pi1, Some(r1)) },
        Pi { spiral_in: s2.0, spiral_out: s2.1, ..Pi::new(pi2, Some(r2)) },
        Pi::new(pi2.polar(d1 + d2, t2_out), None),
    ];
    assert!(from_pis(&bare).unwrap().iter().all(|e| !matches!(e, ElementData::Line(_))), "no lines");
    round_trip("no lines at all", &bare);
}

// ── Two curves at one PI (one table row) ───────────────────────────────

/// Where the line through `p1` along `d1` meets the line through `p2` along
/// `d2` (both frame directions).
fn line_meet(p1: Point, d1: f64, p2: Point, d2: f64) -> Point {
    let (c1, s1, c2, s2) = (d1.cos(), d1.sin(), d2.cos(), d2.sin());
    let denom = c1 * s2 - s1 * c2;
    let k = ((p2.n - p1.n) * s2 - (p2.e - p1.e) * c2) / denom;
    Point::new(p1.n + k * c1, p1.e + k * s1)
}

#[test]
fn one_pi_holds_two_curves_that_meet_with_no_tangent() {
    let deg = |x: f64| x.to_radians();
    // (name, first turn, second turn, R1, R2, spirals at PI1, at PI2)
    let cases = [
        ("compound", deg(30.0), deg(25.0), 200.0, 300.0, (0.0, 0.0), (0.0, 0.0)),
        ("reverse", deg(30.0), -deg(20.0), 200.0, 250.0, (0.0, 0.0), (0.0, 0.0)),
        ("compound unequal spirals", deg(40.0), deg(30.0), 250.0, 400.0, (50.0, 0.0), (0.0, 70.0)),
        ("reverse spirals at the joint", deg(35.0), -deg(25.0), 300.0, 350.0, (0.0, 60.0), (40.0, 0.0)),
    ];
    for (name, d1, d2, r1, r2, s1, s2) in cases {
        let (mut pis, _) = two_curve_pis(d1, d2, r1, r2, s1, s2, 0.0);
        // Long leads put the outer tangents' meeting point (the merged PI)
        // between the first and last PIs, as a real alignment's start would.
        pis[0] = Pi::new(pis[1].point.polar(PI, 2000.0), None);
        pis[3] = Pi::new(pis[2].point.polar(d1 + d2, 2000.0), None);
        let a = build(from_pis(&pis).unwrap());
        // The pair's PI is where the two outer tangents meet.
        let v = line_meet(pis[0].point, 0.0, pis[3].point, d1 + d2);
        let table = to_pi_table(&a).unwrap();
        assert_eq!(table.len(), 3, "{name}: the pair is one row");
        let m = table[1];
        same(&format!("{name} merged PI"), m.point, v);
        assert!((m.radius.unwrap() - r1).abs() < 1e-9, "{name}: first radius");
        assert!((m.radius2.unwrap() - r2).abs() < 1e-9, "{name}: second radius");
        assert!((m.spiral_in - s1.0).abs() < 1e-9 && (m.spiral_out - s1.1).abs() < 1e-9, "{name}: first spirals");
        assert!((m.spiral_in2 - s2.0).abs() < 1e-9 && (m.spiral_out2 - s2.1).abs() < 1e-9, "{name}: second spirals");
        assert!((m.turn1 - d1).abs() < 1e-9, "{name}: turn1 {}", m.turn1.to_degrees());
        // The one row builds the same chain, tangent at the joint.
        let rebuilt = build(from_pis(&[pis[0], m, pis[3]]).unwrap());
        assert_no_line_between_curves(&rebuilt, name);
        assert_tangent_chain(&rebuilt, &[r1, r2]);
        assert!(same_geometry(&a, &rebuilt, 1e-6), "{name}: the one-row build differs");
        // The table writes it as one row and reads it back unchanged.
        let with_sta: Vec<(Pi, Option<f64>)> = to_pi_table_with_stations(&a).unwrap().into_iter().map(|(p, s)| (p, Some(s))).collect();
        let rows = civil_engine::pi_table::rows(&with_sta);
        let back = civil_engine::pi_table::from_rows(&rows).unwrap();
        assert_eq!(back.len(), 3, "{name}");
        assert!(civil_engine::pi_table::same(&back, &table), "{name}: the CSV round trip");
        assert!(same_geometry(&a, &build(from_pis(&back).unwrap()), 1e-6), "{name}: the CSV round trip builds");
        assert!(civil_engine::pi_table::same(&to_pi_table(&rebuilt).unwrap(), &table), "{name}: the table form is stable");
    }
}

// ── R=FIT: solve the radius so its curve meets a neighbour ─────────────

/// No line between curve `pair` and the one after it: spirals only.
fn no_line_between(a: &Alignment, pair: usize) -> bool {
    let c = curve_indexes(a);
    a.elements[c[pair] + 1..c[pair + 1]].iter().all(|e| matches!(e, Element::Spiral(_)))
}

/// Distance between curve `pair`'s group end and the next curve group's
/// start, when the case built an exit spiral after the first curve
/// (`first_out`) and an entry spiral before the second (`second_in`).
#[track_caller]
fn curve_gap(a: &Alignment, pair: usize, first_out: bool, second_in: bool) -> f64 {
    let c = curve_indexes(a);
    let first_end = c[pair] + usize::from(first_out);
    let second = c[pair + 1] - usize::from(second_in);
    let e = a.elements[first_end].point_at(a.elements[first_end].length()).unwrap();
    e.distance(a.elements[second].start())
}

#[test]
fn fit_pi_curve_recovers_a_known_join() {
    let deg = |x: f64| x.to_radians();
    // A joined pair of curves (from W4 part 1), with the second radius made
    // wrong: fitting SIDE=PREV must bring it back. The first radius and the
    // PIs don't change, so the solved radius is the one that joined them.
    let cases = [
        ("compound", deg(30.0), deg(25.0), 200.0, 300.0, (0.0, 0.0), (0.0, 0.0)),
        ("reverse", deg(30.0), -deg(20.0), 200.0, 250.0, (0.0, 0.0), (0.0, 0.0)),
        ("compound unequal spirals", deg(40.0), deg(30.0), 250.0, 400.0, (50.0, 0.0), (0.0, 70.0)),
        ("reverse spirals at the joint", deg(35.0), -deg(25.0), 300.0, 350.0, (0.0, 60.0), (40.0, 0.0)),
    ];
    for (name, d1, d2, r1, r2, s1, s2) in cases {
        let (pis, _) = two_curve_pis(d1, d2, r1, r2, s1, s2, 0.0);
        let mut wrong = pis.clone();
        wrong[2].radius = Some(r2 * 1.5);
        // The previous PI has a curve and the next is an end: the side
        // defaults to PREV.
        let (new, i) = fit_pi_curve(&wrong, pis[2].point, None, None).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(i, 2, "{name}");
        let r = new[2].radius.unwrap();
        assert!((r - r2).abs() < 1e-6, "{name}: fitted R {r}, expected {r2}");
        assert_eq!((new[2].spiral_in, new[2].spiral_out), (s2.0, s2.1), "{name}: spirals kept");
        let a = build(from_pis(&new).unwrap_or_else(|e| panic!("{name}: {e}")));
        assert_no_line_between_curves(&a, name);
        assert_tangent_chain(&a, &[r1, r]);
        let gap = curve_gap(&a, 0, s1.1 > 0.0, s2.0 > 0.0);
        assert!(gap < 1e-6, "{name}: residual {gap} m");
    }
}

#[test]
fn fit_pi_curve_keeps_or_sets_spirals() {
    let deg = |x: f64| x.to_radians();
    let (d1, d2, r1, r2) = (deg(40.0), deg(30.0), 250.0, 400.0);
    let (s1, s2) = ((50.0, 0.0), (0.0, 70.0));
    let (pis, _) = two_curve_pis(d1, d2, r1, r2, s1, s2, 0.0);
    // L= replaces both spirals at the fitted PI, then the joint is exact.
    let (new, i) = fit_pi_curve(&pis, pis[2].point, Some(CurveSide::Prev), Some(60.0)).unwrap();
    assert_eq!(i, 2);
    assert_eq!((new[2].spiral_in, new[2].spiral_out), (60.0, 60.0));
    let a = build(from_pis(&new).unwrap());
    assert_no_line_between_curves(&a, "with L=60");
    assert_tangent_chain(&a, &[r1, new[2].radius.unwrap()]);
    let gap = curve_gap(&a, 0, s1.1 > 0.0, true);
    assert!(gap < 1e-6, "with L=60: residual {gap} m");
}

#[test]
fn fit_pi_curve_defaults_and_both_sides() {
    // A → B → C → D → E, with curves at B, C and D (B and D smaller or
    // larger to make one side of C roomier than the other).
    let pts = [p(0.0, 0.0), p(0.0, 300.0), p(200.0, 500.0), p(500.0, 500.0), p(700.0, 800.0)];
    let list = |rb: f64, rc: f64, rd: f64| {
        vec![
            Pi::new(pts[0], None),
            Pi::new(pts[1], Some(rb)),
            Pi::new(pts[2], Some(rc)),
            Pi::new(pts[3], Some(rd)),
            Pi::new(pts[4], None),
        ]
    };
    // A small D leaves plenty of room after C; B at 300 leaves less before.
    let roomy_next = list(300.0, 250.0, 100.0);
    // Both neighbours have curves: a side is needed.
    let e = fit_pi_curve(&roomy_next, pts[2], None, None).unwrap_err().0;
    assert!(e.contains("SIDE=PREV or SIDE=NEXT"), "{e}");
    // PREV: the fitted curve meets B's curve; a line is left after it.
    let (new, i) = fit_pi_curve(&roomy_next, pts[2], Some(CurveSide::Prev), None).unwrap();
    assert_eq!(i, 2);
    let a = build(from_pis(&new).unwrap());
    assert!(no_line_between(&a, 0), "B → C joins");
    assert!(!no_line_between(&a, 1), "C → D has a line");
    assert!(curve_gap(&a, 0, false, false) < 1e-6);
    // NEXT on the same list would need a longer outgoing tangent than B
    // leaves: refused, naming the curve it would run into.
    let e = fit_pi_curve(&roomy_next, pts[2], Some(CurveSide::Next), None).unwrap_err().0;
    assert!(e.contains("overflows") && e.contains("the curve at PI 2"), "{e}");
    // A big D leaves little room after C: NEXT fits, PREV would overflow.
    let roomy_prev = list(100.0, 250.0, 500.0);
    let (new, _) = fit_pi_curve(&roomy_prev, pts[2], Some(CurveSide::Next), None).unwrap();
    let a = build(from_pis(&new).unwrap());
    assert!(no_line_between(&a, 1), "C → D joins");
    assert!(!no_line_between(&a, 0), "B → C has a line");
    assert!(curve_gap(&a, 1, false, false) < 1e-6);
    // At B only C has a curve, so the side defaults to NEXT and the curve
    // meets C's exactly.
    let (new, i) = fit_pi_curve(&roomy_next, pts[1], None, None).unwrap();
    assert_eq!(i, 1);
    let a = build(from_pis(&new).unwrap());
    assert!(no_line_between(&a, 0), "B → C joins by default");
    assert!(curve_gap(&a, 0, false, false) < 1e-6);
}

#[test]
fn fit_pi_curve_meets_a_neighbour_without_a_curve() {
    // B has no curve on either side: SIDE=PREV still fits, the curve
    // starting exactly at the previous PI with no line before it.
    let pts = [p(0.0, 0.0), p(0.0, 200.0), p(300.0, 200.0)];
    let pis = vec![Pi::new(pts[0], None), Pi::new(pts[1], None), Pi::new(pts[2], None)];
    let e = fit_pi_curve(&pis, pts[1], None, None).unwrap_err().0;
    assert!(e.contains("Neither PI next to PI 2 has a curve"), "{e}");
    let (new, i) = fit_pi_curve(&pis, pts[1], Some(CurveSide::Prev), None).unwrap();
    assert_eq!(i, 1);
    let a = build(from_pis(&new).unwrap());
    assert!(matches!(a.elements[0], Element::Curve(_)), "the curve starts at PI 1: {:?}", a.elements.iter().map(Element::type_name).collect::<Vec<_>>());
    same("curve start", a.start, pts[0]);
    assert!((new[1].radius.unwrap() - 200.0).abs() < 1e-9, "R = the 200 m leg");
}

#[test]
fn fit_pi_curve_refusals() {
    // Neither neighbour has a curve and no side is given.
    let four = vec![p(0.0, 0.0), p(0.0, 100.0), p(100.0, 200.0), p(200.0, 200.0)].into_iter().map(|q| Pi::new(q, None)).collect::<Vec<_>>();
    assert!(fit_pi_curve(&four, p(0.0, 100.0), None, None).unwrap_err().0.contains("Neither PI next to PI 2"));
    // Spirals that only the tightest radius can turn: no radius reaches
    // the 50 m of leg before the PI.
    let tight = vec![
        Pi::new(p(0.0, 0.0), None),
        Pi { point: p(0.0, 50.0), radius: None, spiral_in: 200.0, spiral_out: 200.0, ..Default::default() },
        Pi::new(p(100.0, 50.0), None),
    ];
    let e = fit_pi_curve(&tight, p(0.0, 50.0), Some(CurveSide::Prev), None).unwrap_err().0;
    assert!(e.contains("No radius fits") && e.contains("but only 50.000 m is free"), "{e}");
    // The fitted radius's other tangent runs past the short next leg.
    let short = vec![Pi::new(p(0.0, 0.0), None), Pi::new(p(0.0, 200.0), None), Pi::new(p(50.0, 230.0), None)];
    let e = fit_pi_curve(&short, p(0.0, 200.0), Some(CurveSide::Prev), None).unwrap_err().0;
    assert!(e.contains("overflows") && e.contains("before PI 3"), "{e}");
    // End PIs have no curve to fit; a straight-through PI neither.
    let two = vec![Pi::new(p(0.0, 0.0), None), Pi::new(p(0.0, 100.0), None)];
    assert!(fit_pi_curve(&two, p(0.0, 0.0), Some(CurveSide::Prev), None).unwrap_err().0.contains("only its two end PIs"));
    let straight = vec![Pi::new(p(0.0, 0.0), None), Pi::new(p(0.0, 100.0), None), Pi::new(p(0.0, 200.0), None)];
    assert!(fit_pi_curve(&straight, p(0.0, 100.0), Some(CurveSide::Prev), None).unwrap_err().0.contains("doesn't deflect"));
    // A bad spiral length.
    let bend = vec![Pi::new(p(0.0, 0.0), None), Pi::new(p(0.0, 100.0), None), Pi::new(p(100.0, 200.0), None)];
    assert!(fit_pi_curve(&bend, p(0.0, 100.0), Some(CurveSide::Prev), Some(-5.0)).unwrap_err().0.contains("0 or more"));
}

#[test]
fn offsets_stay_at_their_distance() {
    use civil_engine::alignment::build::offset;
    for name in ["lcl_cw", "lcl_ccw_equation", "scs_cw", "scs_ccw_two"] {
        let path = format!("{}/tests/golden/{name}.json", env!("CARGO_MANIFEST_DIR"));
        let g: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let data: AlignmentData = serde_json::from_value(g["input"].clone()).unwrap();
        let parent = Alignment::new(&data).unwrap();
        for d in [-7.5, 4.0, 25.0] {
            let what = format!("{name} offset {d}");
            let off = build(offset(&parent, d).unwrap());
            // No gaps, and every point of the offset is `d` from the parent.
            for w in off.elements.windows(2) {
                let end = w[0].point_at(w[0].length()).unwrap();
                assert!(end.distance(w[1].start()) < 1e-6, "{what}: gap");
            }
            // The ends are exactly beside the parent's ends; projecting them
            // can round past the parent, so sample just inside.
            use civil_engine::alignment::Side;
            for (pe, oe) in [(&parent.elements[0], off.start), (parent.elements.last().unwrap(), off.end())] {
                let s = if oe == off.start { 0.0 } else { pe.length() };
                let (q, right) = pe.orthogonal(s, Side::Right).unwrap();
                same(&what, oe, p(q.n + d * right.n, q.e + d * right.e));
            }
            let n = (off.length / 2.0).ceil() as usize;
            for k in 0..=n {
                let s = (off.length * k as f64 / n as f64).clamp(1e-6, off.length - 1e-6);
                let q = off.point_at_station(off.sta_start + s).unwrap();
                let (_, o) = parent.station_offset(q).unwrap_or_else(|| panic!("{what}: {q:?} not beside the parent"));
                assert!((o - d).abs() < 2e-3, "{what}: offset {o}");
            }
        }
    }
}

#[test]
fn offset_joins_angle_points_and_refuses_tight_curves() {
    use civil_engine::alignment::build::offset;
    // Angle point at (100, 0), turning cw (to the right) by 90°.
    let a = build(from_pis(&[Pi::new(p(0.0, 0.0), None), Pi::new(p(100.0, 0.0), None), Pi::new(p(100.0, 100.0), None)]).unwrap());
    for (d, corner) in [(5.0, p(95.0, 5.0)), (-5.0, p(105.0, -5.0))] {
        let off = build(offset(&a, d).unwrap());
        assert_eq!(off.elements.len(), 2, "offset {d}");
        same(&format!("corner {d}"), off.elements[1].start(), corner);
        same(&format!("corner {d}"), off.elements[0].point_at(off.elements[0].length()).unwrap(), corner);
    }
    // Inside the corner, more than the 100 m legs makes a line vanish.
    assert!(offset(&a, 150.0).unwrap_err().to_string().contains("too large"));
    assert!(offset(&a, -150.0).is_ok());
    // R = 20 curve turning right: 25 m to the right is inside and too much.
    let a = build(from_pis(&[Pi::new(p(0.0, 0.0), None), Pi::new(p(100.0, 0.0), Some(20.0)), Pi::new(p(100.0, 100.0), None)]).unwrap());
    assert!(offset(&a, 25.0).unwrap_err().to_string().contains("too tight"));
    let outer = build(offset(&a, -25.0).unwrap());
    let r = outer.elements.iter().find_map(|e| if let Element::Curve(c) = e { Some(c.radius) } else { None }).unwrap();
    assert!((r - 45.0).abs() < 1e-9);
}

#[test]
fn offset_link_round_trips_in_json() {
    use civil_engine::alignment::OffsetOf;
    let d = AlignmentData { name: Some("A_offset_5".into()), offset_of: Some(OffsetOf { parent: "A".into(), offset: -5.0, ..Default::default() }), ..Default::default() };
    let j = serde_json::to_string(&d).unwrap();
    assert!(j.contains(r#""offsetOf":{"parent":"A","offset":-5.0}"#), "{j}");
    let back: AlignmentData = serde_json::from_str(&j).unwrap();
    assert_eq!(back.offset_of, d.offset_of);
    // Alignments without a link don't write one.
    assert!(!serde_json::to_string(&AlignmentData::default()).unwrap().contains("offsetOf"));
}

#[test]
fn restation_keeps_equations_in_place() {
    use civil_engine::alignment::{restation, EquationAt};
    let path = format!("{}/tests/golden/lcl_cw.json", env!("CARGO_MANIFEST_DIR"));
    let g: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let data: AlignmentData = serde_json::from_value(g["input"].clone()).unwrap();
    let a = Alignment::new(&data).unwrap();
    let eqs = [
        EquationAt { at: 300.0, ahead: 6000.0, desc: None },
        EquationAt { at: 100.0, ahead: 5000.0, desc: Some("Bridge".into()) },
    ];
    let new = restation(&data, 2000.0, &eqs).unwrap();
    let b = Alignment::new(&new).unwrap();
    assert_eq!(b.sta_start, 2000.0);
    assert_eq!(new.sta_equations[0].sta_back, 2100.0);
    assert_eq!(new.sta_equations[1].sta_back, 5200.0);
    assert!((b.sta_end() - (6000.0 + a.length - 300.0)).abs() < 1e-9);
    // Same places: 50 m, 200 m and 350 m along.
    for (sta, along) in [(2050.0, 50.0), (5100.0, 200.0), (6050.0, 350.0)] {
        let want = a.point_at_station(a.sta_start + along).unwrap();
        same(&format!("station {sta}"), b.point_at_station(sta).unwrap(), want);
    }
    // Element stations follow (the curve starts 120 m along, after the first equation).
    let curve = b.elements.iter().find(|e| e.type_name() == "Curve").unwrap();
    assert!((curve.sta_start() - (5000.0 + a.elements[0].length() - 100.0)).abs() < 1e-9);
    assert_eq!(b.equations_at().iter().map(|e| (e.at.round(), e.ahead)).collect::<Vec<_>>(), [(100.0, 5000.0), (300.0, 6000.0)]);
    // Moving the start leaves the equations where they are.
    let moved = Alignment::new(&restation(&new, 0.0, &b.equations_at()).unwrap()).unwrap();
    same("moved", moved.point_at_station(5100.0).unwrap(), want_at(&a, 200.0));
    assert!(restation(&data, 0.0, &[EquationAt { at: 1e6, ahead: 1.0, desc: None }]).is_err());
    assert!(restation(&data, 0.0, &[EquationAt { at: 10.0, ahead: 1.0, desc: None }, EquationAt { at: 10.0, ahead: 2.0, desc: None }]).is_err());
}

fn want_at(a: &Alignment, along: f64) -> Point {
    a.point_at_station(a.sta_start + along).unwrap()
}

#[test]
fn reverse_runs_the_same_path_backwards() {
    use civil_engine::alignment::build::reverse;
    for name in ["lcl_cw", "lcl_ccw_equation", "scs_cw", "scs_ccw_two"] {
        let path = format!("{}/tests/golden/{name}.json", env!("CARGO_MANIFEST_DIR"));
        let g: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let data: AlignmentData = serde_json::from_value(g["input"].clone()).unwrap();
        let a = Alignment::new(&data).unwrap();
        let r = Alignment::new(&reverse(&data).unwrap()).unwrap();
        assert!((a.length - r.length).abs() < 1e-9, "{name}");
        assert_eq!(r.sta_start, a.sta_start);
        assert!(r.station_equations.is_empty());
        let s0 = a.station_to_internal(a.sta_start);
        for k in 0..=40 {
            let d = a.length * k as f64 / 40.0;
            let p = a.point_at_station(a.internal_to_station(s0 + d)).unwrap();
            let q = r.point_at_station(r.sta_start + (a.length - d)).unwrap();
            same(&format!("{name} at {d}"), p, q);
            // Right of the reversed alignment is left of the original.
            let off = r.station_offset(a.orthogonal_at_station(a.internal_to_station(s0 + d.clamp(1.0, a.length - 1.0)), civil_engine::alignment::Side::Right).map(|(p, n)| Point::new(p.n + 3.0 * n.n, p.e + 3.0 * n.e)).unwrap());
            assert!((off.unwrap().1 + 3.0).abs() < 1e-3, "{name}: {off:?}");
        }
        // Twice is the original.
        let rr = Alignment::new(&reverse(&reverse(&data).unwrap()).unwrap()).unwrap();
        assert!(civil_engine::alignment::build::same_geometry(&Alignment::new(&AlignmentData { sta_equations: vec![], ..data.clone() }).unwrap(), &rr, 1e-9), "{name}");
    }
}

mod offset_ranges {
    use super::*;
    use civil_engine::alignment::build::{offset, offset_of, TRANSITION_CHORD};
    use civil_engine::alignment::{OffsetOf, Transition, TransitionKind, Widening};

    fn ends(e: &ElementData) -> (Point, Point) {
        match e {
            ElementData::Line(l) => (l.start, l.end),
            ElementData::Curve(c) => (c.start, c.end),
            ElementData::Spiral(s) => (s.start, s.end),
        }
    }

    fn continuous(g: &[ElementData]) {
        for w in g.windows(2) {
            let gap = ends(&w[0]).1.distance(ends(&w[1]).0);
            assert!(gap <= 1e-6, "gap {gap}");
        }
    }

    fn widening(start: f64, end: f64, off: f64, entry: (f64, TransitionKind), exit: (f64, TransitionKind)) -> Widening {
        Widening { start, end, offset: off, entry: Transition { length: entry.0, kind: entry.1 }, exit: Transition { length: exit.0, kind: exit.1 } }
    }

    /// North 100 m from the origin, R 50 right (PC 50, PT 128.540), east to (100, 100).
    fn bend() -> Alignment {
        build(from_pis(&[Pi::new(p(0.0, 0.0), None), Pi::new(p(100.0, 0.0), Some(50.0)), Pi::new(p(100.0, 100.0), None)]).unwrap())
    }

    #[test]
    fn range_starting_mid_curve() {
        let a = bend();
        let arc = 50.0 * FRAC_PI_2;
        let mid = 50.0 + arc / 2.0;
        let o = OffsetOf { parent: "A".into(), offset: -5.0, start: Some(mid), ..Default::default() };
        let g = offset_of(&a, &o).unwrap();
        let b = build(g.clone());
        // Outside of the right turn: R 55 over half the arc, then the last 50 m line.
        let Element::Curve(c) = &b.elements[0] else { panic!("{:?}", b.elements[0]) };
        assert!((c.radius - 55.0).abs() < 1e-9);
        assert!((b.length - (55.0 * FRAC_PI_2 / 2.0 + 50.0)).abs() < 1e-6, "{}", b.length);
        let (pt, left) = a.orthogonal_at_station(mid, civil_engine::alignment::Side::Left).unwrap();
        assert!(b.elements[0].start().distance(Point::new(pt.n + 5.0 * left.n, pt.e + 5.0 * left.e)) < 1e-9);
        // An end too: only the curve's first half.
        let g = offset_of(&a, &OffsetOf { end: Some(mid), start: Some(50.0), ..o.clone() }).unwrap();
        assert_eq!(g.len(), 1);
        assert!((build(g).length - 55.0 * FRAC_PI_2 / 2.0).abs() < 1e-6);
        // The whole parent is the plain offset, exactly.
        assert_eq!(offset_of(&a, &OffsetOf { parent: "A".into(), offset: -5.0, ..Default::default() }).unwrap(), offset(&a, -5.0).unwrap());
        // A range off the parent is refused.
        assert!(offset_of(&a, &OffsetOf { end: Some(500.0), ..o }).unwrap_err().to_string().contains("runs off the parent"));
    }

    #[test]
    fn widening_on_a_straight_parent() {
        use TransitionKind::{Linear, SCurve};
        let a = build(from_pis(&[Pi::new(p(0.0, 0.0), None), Pi::new(p(300.0, 0.0), None)]).unwrap());
        let o = OffsetOf { parent: "A".into(), offset: 3.6, widenings: vec![widening(100.0, 200.0, 7.2, (20.0, Linear), (20.0, SCurve))], ..Default::default() };
        let g = offset_of(&a, &o).unwrap();
        continuous(&g);
        // Northbound: the offset is the east coordinate, at each vertex's north.
        let vertices: Vec<Point> = g.iter().map(|e| ends(e).0).chain([ends(g.last().unwrap()).1]).collect();
        let e_at = |n: f64| vertices.iter().find(|v| (v.n - n).abs() < 1e-9).map(|v| v.e).unwrap_or_else(|| panic!("no vertex at {n}"));
        assert!((e_at(0.0) - 3.6).abs() < 1e-9 && (e_at(300.0) - 3.6).abs() < 1e-9);
        assert!((e_at(80.0) - 3.6).abs() < 1e-9 && (e_at(100.0) - 7.2).abs() < 1e-9);
        // Linear entry: the middle is the average.
        assert!((e_at(90.0) - 5.4).abs() < 1e-9);
        // Smooth exit: 7.2 − 3.6 (3t² − 2t³), t = 0.2 at 204.
        assert!((e_at(204.0) - (7.2 - 3.6 * (3.0 * 0.04 - 2.0 * 0.008))).abs() < 1e-9);
        assert!((e_at(220.0) - 3.6).abs() < 1e-9);
        // Full width: one line at 7.2 from 100 to 200.
        assert!(g.iter().any(|e| matches!(e, ElementData::Line(l) if (l.start.n - 100.0).abs() < 1e-9 && (l.end.n - 200.0).abs() < 1e-9 && (l.start.e - 7.2).abs() < 1e-9 && (l.end.e - 7.2).abs() < 1e-9)));
        // Transition chords no longer than 2 m.
        for e in &g {
            let (s, t) = ends(e);
            if (s.n > 80.0 - 1e-9 && t.n < 100.0 + 1e-9) || (s.n > 200.0 - 1e-9 && t.n < 220.0 + 1e-9) {
                assert!(s.distance(t) <= TRANSITION_CHORD + 1e-9);
            }
        }
        // Still an alignment.
        assert!((build(g).length - 300.0) > 0.0);
        // Overlapping widenings and a transition off the range are refused.
        let mut two = o.clone();
        two.widenings.push(widening(215.0, 250.0, 6.0, (10.0, Linear), (10.0, Linear)));
        assert!(offset_of(&a, &two).unwrap_err().to_string().contains("overlaps"));
        let off = OffsetOf { end: Some(210.0), ..o.clone() };
        assert!(offset_of(&a, &off).unwrap_err().to_string().contains("runs off the offset"));
    }

    #[test]
    fn widening_on_a_curve() {
        // R 200 right turn of 90°: PC 300 − 200 = 100, arc 314.159.
        let a = build(from_pis(&[Pi::new(p(0.0, 0.0), None), Pi::new(p(300.0, 0.0), Some(200.0)), Pi::new(p(300.0, 300.0), None)]).unwrap());
        let o = OffsetOf { parent: "A".into(), offset: 3.6, widenings: vec![widening(200.0, 300.0, 7.2, (30.0, TransitionKind::Linear), (30.0, TransitionKind::Linear))], ..Default::default() };
        let g = offset_of(&a, &o).unwrap();
        continuous(&g);
        let b = build(g);
        // Inside the right turn: R 196.4 at the lane, R 192.8 at full width.
        let radii: Vec<f64> = b.elements.iter().filter_map(|e| if let Element::Curve(c) = e { Some(c.radius) } else { None }).collect();
        assert!(radii.iter().any(|r| (r - 196.4).abs() < 1e-9) && radii.iter().any(|r| (r - 192.8).abs() < 1e-9), "{radii:?}");
        let full = b.elements.iter().find_map(|e| if let Element::Curve(c) = e { (c.radius - 192.8).abs().lt(&1e-9).then_some(e.length()) } else { None }).unwrap();
        assert!((full - 100.0 * 192.8 / 200.0).abs() < 1e-6);
    }

    #[test]
    fn widenings_in_json() {
        let o = OffsetOf { parent: "A".into(), offset: 3.6, start: Some(50.0), end: None, widenings: vec![widening(100.0, 200.0, 7.2, (20.0, TransitionKind::Linear), (15.0, TransitionKind::SCurve))] };
        let j = serde_json::to_string(&o).unwrap();
        assert_eq!(
            j,
            r#"{"parent":"A","offset":3.6,"start":50.0,"widenings":[{"start":100.0,"end":200.0,"offset":7.2,"entry":{"length":20.0,"kind":"Linear"},"exit":{"length":15.0,"kind":"SCurve"}}]}"#
        );
        assert_eq!(serde_json::from_str::<OffsetOf>(&j).unwrap(), o);
        // An old link has neither.
        assert_eq!(serde_json::from_str::<OffsetOf>(r#"{"parent":"A","offset":-5.0}"#).unwrap(), OffsetOf { parent: "A".into(), offset: -5.0, ..Default::default() });
    }
}
