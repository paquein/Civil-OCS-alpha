// SPDX-License-Identifier: GPL-3.0-or-later
//! Connected alignment (Civil 3D's Create Connected Alignment; Road has no
//! such tool): curve – tangent – curve between two points and headings.

use civil_engine::alignment::build::connect;
use civil_engine::alignment::{Alignment, AlignmentData, AlignmentKind, Element};
use civil_engine::Point;
use std::f64::consts::{FRAC_PI_2, PI};

const EAST: f64 = FRAC_PI_2;
const NORTH: f64 = 0.0;

/// Difference of two azimuths, in (−π, π].
fn ang(a: f64, b: f64) -> f64 {
    (a - b + PI).rem_euclid(2.0 * PI) - PI
}

/// Build it, check it starts and ends where and how it should, and that
/// each element runs on from the last (position and direction).
fn check(p1: Point, d1: f64, p2: Point, d2: f64, r: f64) -> Alignment {
    let geom = connect(p1, d1, p2, d2, r).unwrap();
    let a = Alignment::new(&AlignmentData { coord_geom: geom, ..Default::default() }).unwrap();
    let (s0, d0) = a.direction_at_station(a.sta_start).unwrap();
    let (s9, d9) = a.direction_at_station(a.sta_end()).unwrap();
    assert!(s0.distance(p1) < 1e-6 && s9.distance(p2) < 1e-6, "ends {s0:?} {s9:?}");
    assert!(ang(d0, d1).abs() < 1e-6 && ang(d9, d2).abs() < 1e-6, "directions {d0} {d9}");
    let mut sta = a.sta_start;
    for w in a.elements.windows(2) {
        sta += w[0].length();
        assert!(w[0].end().distance(w[1].start()) < 1e-6);
        let (_, before) = a.direction_at_station(sta - 1e-7).unwrap();
        let (_, after) = a.direction_at_station(sta + 1e-7).unwrap();
        assert!(ang(before, after).abs() < 1e-5, "kink at {sta}");
    }
    for e in &a.elements {
        if let Element::Curve(c) = e {
            assert!((c.radius - r).abs() < 1e-6);
        }
    }
    a
}

fn types(a: &Alignment) -> Vec<&'static str> {
    a.elements.iter().map(Element::type_name).collect()
}

#[test]
fn right_angle_turn() {
    // East from (0,0), arriving heading north at (n 300, e 100): a 90° left turn
    // round the centre (n 100, e 0) to (n 100, e 100), then 200 m north.
    let a = check(Point::new(0.0, 0.0), EAST, Point::new(300.0, 100.0), NORTH, 100.0);
    assert_eq!(types(&a), ["Curve", "Line"]);
    // Ending 100 m further east instead needs a right turn back: curve, tangent, curve.
    let b = check(Point::new(0.0, 0.0), EAST, Point::new(300.0, 200.0), NORTH, 100.0);
    assert_eq!(types(&b), ["Curve", "Line", "Curve"]);
    // Exact: the curve turns 90° (length π·r/2 = 50π), then 200 m north.
    assert!((a.length - (PI * 50.0 + 200.0)).abs() < 1e-6, "{}", a.length);
}

#[test]
fn s_curve_between_parallel_lines() {
    // Both heading east, 40 m apart sideways: reverse curves (opposite turns).
    let a = check(Point::new(0.0, 0.0), EAST, Point::new(40.0, 300.0), EAST, 150.0);
    let curves: Vec<_> = a.elements.iter().filter_map(|e| if let Element::Curve(c) = e { Some(c.rotation) } else { None }).collect();
    assert_eq!(curves.len(), 2);
    assert_ne!(curves[0], curves[1], "one left, one right");
}

#[test]
fn same_way_curves_and_a_long_tangent() {
    // Heading north, then arriving heading south further east: a U turn of two right curves.
    let a = check(Point::new(0.0, 0.0), NORTH, Point::new(-100.0, 400.0), PI, 80.0);
    assert_eq!(types(&a), ["Curve", "Line", "Curve"]);
}

#[test]
fn straight_ahead_is_a_line() {
    let a = check(Point::new(0.0, 0.0), EAST, Point::new(0.0, 250.0), EAST, 50.0);
    assert_eq!(types(&a), ["Line"]);
    assert!((a.length - 250.0).abs() < 1e-9);
}

#[test]
fn refusals() {
    // Opposite headings 20 m apart with R 500: every way round turns more than 180°.
    let e = connect(Point::new(0.0, 0.0), EAST, Point::new(20.0, 0.0), -EAST, 500.0).unwrap_err().0;
    assert!(e.contains("Radius 500 doesn't fit") && e.contains("more than 180°"), "{e}");
    assert!(connect(Point::new(0.0, 0.0), EAST, Point::new(0.0, 0.0), NORTH, 50.0).unwrap_err().0.contains("same"));
    assert!(connect(Point::new(0.0, 0.0), EAST, Point::new(10.0, 100.0), EAST, 0.0).is_err());
}

#[test]
fn alignment_kinds() {
    let mut d = AlignmentData::default();
    assert_eq!(d.kind(), AlignmentKind::Centerline);
    d.offset_of = Some(Default::default());
    assert_eq!(d.kind(), AlignmentKind::Offset, "an offset that follows a parent");
    d.kind = Some(AlignmentKind::Rail);
    assert_eq!(d.kind(), AlignmentKind::Rail);
    assert_eq!(AlignmentKind::parse("curb_return"), Some(AlignmentKind::CurbReturn));
    assert_eq!(AlignmentKind::parse("Curb Return"), Some(AlignmentKind::CurbReturn));
    assert_eq!(AlignmentKind::parse("MISC"), Some(AlignmentKind::Miscellaneous));
    assert_eq!(AlignmentKind::parse("road"), None);
    let json = serde_json::to_string(&AlignmentData { kind: Some(AlignmentKind::CurbReturn), ..Default::default() }).unwrap();
    assert!(json.contains("\"kind\":\"CurbReturn\""), "{json}");
    assert!(!serde_json::to_string(&AlignmentData::default()).unwrap().contains("kind"), "unset stays out of the file");
}
