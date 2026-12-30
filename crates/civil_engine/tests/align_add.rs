// SPDX-License-Identifier: LGPL-2.1-or-later
//! Adding a drawn line or arc to an alignment's start or end (W14; Road has
//! none: Road chains objects into a new alignment, this adds to an existing
//! one, as Civil 3D's Add Fixed Line/Arc does).

use civil_engine::alignment::build::{add_segment, from_pis, nearest_gap, touched_end, Pi, Segment};
use civil_engine::alignment::data::StaEquationData;
use civil_engine::alignment::{Alignment, AlignmentData, DesignSpeed, Element};
use civil_engine::Point;
use std::f64::consts::{FRAC_PI_2, PI};

/// A drawn point from (easting, northing), the way the tests name them.
fn p(x: f64, y: f64) -> Point {
    Point::new(y, x)
}

/// One drawn segment from (x, y) to (x, y), `bulge` as CAD stores it.
fn seg(a: (f64, f64), b: (f64, f64), bulge: f64) -> Segment {
    Segment { start: p(a.0, a.1), end: p(b.0, b.1), bulge }
}

/// "Main": east along y = 0 from x = 0 to x = 100, one line.
fn base() -> AlignmentData {
    let pis = [Pi::new(p(0.0, 0.0), None), Pi::new(p(100.0, 0.0), None)];
    AlignmentData { name: Some("Main".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }
}

const TOL: f64 = 1e-3;

#[test]
fn a_line_is_added_at_each_end() {
    let d = base();
    let r = add_segment(&d, seg((100.0, 0.0), (200.0, 0.0), 0.0), TOL).unwrap();
    assert!(!r.at_start);
    assert!(r.turn.abs() < 1e-9, "tangent: {}", r.turn);
    assert!((r.joint_station - 100.0).abs() < 1e-9);
    let a = Alignment::new(&r.data).unwrap();
    assert_eq!(a.elements.len(), 2);
    assert_eq!(a.elements[1].start(), p(100.0, 0.0));
    assert_eq!(a.elements[1].end(), p(200.0, 0.0));
    assert!((a.length - 200.0).abs() < 1e-9);
    assert!((a.sta_end() - 200.0).abs() < 1e-9);

    let r = add_segment(&d, seg((-50.0, 0.0), (0.0, 0.0), 0.0), TOL).unwrap();
    assert!(r.at_start);
    assert!(r.turn.abs() < 1e-9, "tangent: {}", r.turn);
    assert!((r.joint_station - 50.0).abs() < 1e-9);
    let a = Alignment::new(&r.data).unwrap();
    assert_eq!(a.elements.len(), 2);
    assert_eq!(a.elements[0].start(), p(-50.0, 0.0));
    assert_eq!(a.elements[0].end(), p(0.0, 0.0));
    assert!((a.length - 150.0).abs() < 1e-9);
    assert!((a.sta_end() - 150.0).abs() < 1e-9);
}

#[test]
fn a_line_drawn_backwards_is_turned_round() {
    let d = base();
    let r = add_segment(&d, seg((200.0, 0.0), (100.0, 0.0), 0.0), TOL).unwrap();
    assert!(!r.at_start);
    assert!(r.turn.abs() < 1e-9, "{}", r.turn);
    let a = Alignment::new(&r.data).unwrap();
    assert_eq!(a.elements[1].start(), p(100.0, 0.0));
    assert_eq!(a.elements[1].end(), p(200.0, 0.0));

    // At the start, drawn from the joint outwards: also turned round.
    let r = add_segment(&d, seg((0.0, 0.0), (-50.0, 0.0), 0.0), TOL).unwrap();
    assert!(r.at_start);
    let a = Alignment::new(&r.data).unwrap();
    assert_eq!(a.elements[0].start(), p(-50.0, 0.0));
    assert_eq!(a.elements[0].end(), p(0.0, 0.0));
}

#[test]
fn an_arc_is_added_at_each_end_keeping_its_radius() {
    let d = base();
    let b = (FRAC_PI_2 / 4.0).tan();
    // Appended: a quarter circle from (100, 0) to (200, 100), centre
    // (100, 100), leaving the line eastwards.
    let r = add_segment(&d, seg((100.0, 0.0), (200.0, 100.0), b), TOL).unwrap();
    assert!(!r.at_start);
    assert!(r.turn.abs() < 1e-9, "tangent: {}", r.turn);
    let a = Alignment::new(&r.data).unwrap();
    let Element::Curve(c) = &a.elements[1] else { panic!("not a curve: {:?}", a.elements[1]) };
    assert!((c.radius - 100.0).abs() < 1e-9);
    assert!(c.center.distance(p(100.0, 100.0)) < 1e-9);
    assert!((a.length - 100.0 - 50.0 * PI).abs() < 1e-9, "line plus the arc: {}", a.length);

    // Prepended: a quarter circle from (-100, -100) to (0, 0), centre
    // (0, -100), ending tangent to the alignment's start.
    let r = add_segment(&d, seg((-100.0, -100.0), (0.0, 0.0), -b), TOL).unwrap();
    assert!(r.at_start);
    assert!(r.turn.abs() < 1e-6, "tangent: {}", r.turn);
    let a = Alignment::new(&r.data).unwrap();
    let Element::Curve(c) = &a.elements[0] else { panic!("not a curve: {:?}", a.elements[0]) };
    assert!((c.radius - 100.0).abs() < 1e-9);
    assert!(c.center.distance(p(0.0, -100.0)) < 1e-9);
    assert_eq!(a.elements[1].start(), p(0.0, 0.0));
}

#[test]
fn a_gap_is_refused_with_its_size() {
    let d = base();
    let e = add_segment(&d, seg((100.01, 0.0), (200.0, 0.0), 0.0), TOL).unwrap_err().to_string();
    assert!(e.contains("0.0100") && e.contains("end") && e.contains("1 mm"), "{e}");
    // From the object's far end, at the other alignment end.
    let e = add_segment(&d, seg((-200.0, 0.0), (-0.02, 0.0), 0.0), TOL).unwrap_err().to_string();
    assert!(e.contains("0.0200") && e.contains("start"), "{e}");
}

#[test]
fn a_kink_is_reported_and_the_line_still_added() {
    let d = base();
    // North out of the alignment's end: a 90° turn there.
    let r = add_segment(&d, seg((100.0, 0.0), (100.0, 100.0), 0.0), TOL).unwrap();
    assert!((r.turn - 90.0).abs() < 1e-9, "{}", r.turn);
    assert_eq!(r.data.coord_geom.len(), 2, "kept as drawn");
    let a = Alignment::new(&r.data).unwrap();
    assert_eq!(a.elements[1].end(), p(100.0, 100.0));
}

#[test]
fn station_equations_refuse_the_add() {
    let mut d = base();
    d.sta_equations.push(StaEquationData { sta_back: 50.0, sta_ahead: 60.0, sta_internal: None, desc: None });
    let e = add_segment(&d, seg((100.0, 0.0), (200.0, 0.0), 0.0), TOL).unwrap_err().to_string();
    assert!(e.to_lowercase().contains("station equation"), "{e}");
}

#[test]
fn prepending_moves_the_design_speeds_with_the_ground() {
    let mut d = base();
    d.design_speeds.push(DesignSpeed { station: 50.0, speed_kmh: 80.0 });
    let r = add_segment(&d, seg((-50.0, 0.0), (0.0, 0.0), 0.0), TOL).unwrap();
    assert_eq!(r.data.design_speeds[0].station, 100.0, "the same ground point, 50 m further along");
    let a = Alignment::new(&r.data).unwrap();
    assert_eq!(a.speed_at(100.0), Some(80.0));
    assert_eq!(a.speed_at(99.0), None);
    // Appending leaves them where they were.
    let r = add_segment(&d, seg((100.0, 0.0), (200.0, 0.0), 0.0), TOL).unwrap();
    assert_eq!(r.data.design_speeds[0].station, 50.0);
}

#[test]
fn adding_at_the_start_keeps_the_start_station() {
    let mut d = base();
    d.sta_start = Some(1000.0);
    let r = add_segment(&d, seg((-50.0, 0.0), (0.0, 0.0), 0.0), TOL).unwrap();
    let a = Alignment::new(&r.data).unwrap();
    assert!((a.sta_start - 1000.0).abs() < 1e-9);
    assert!((r.joint_station - 1050.0).abs() < 1e-9);
    assert!(a.point_at_station(1050.0).unwrap().distance(p(0.0, 0.0)) < 1e-9);
}

#[test]
fn touching_is_reported_without_regard_to_direction() {
    let d = base();
    assert_eq!(touched_end(&d, &seg((100.0, 0.0), (200.0, 0.0), 0.0), TOL).unwrap(), Some(false));
    assert_eq!(touched_end(&d, &seg((0.0, 0.0), (-50.0, 0.0), 0.0), TOL).unwrap(), Some(true));
    assert_eq!(touched_end(&d, &seg((101.0, 0.0), (200.0, 0.0), 0.0), TOL).unwrap(), None);
    let (gap, at_start) = nearest_gap(&d, &seg((101.0, 0.0), (200.0, 0.0), 0.0)).unwrap();
    assert!((gap - 1.0).abs() < 1e-9 && !at_start, "{gap} {at_start}");
}
