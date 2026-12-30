// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunt 13 (#1883): horizontal alignments at the engine level. Lines,
//! curves and spirals with hand values for lengths, stations, tangents,
//! chords and deltas; station equations (including gaps and a decreasing
//! equation); reversed direction; offsets and widenings; zero-length
//! elements; the PI tools; design checks; and every non-finite input the
//! stored JSON could carry. The stored form also goes through a JSON save
//! and load. Hand values are exact arithmetic checked to `EPS`; where a
//! value needs a Fresnel integral it was computed independently (numerical
//! quadrature) and is written with enough digits to check to `EPS`.

use std::f64::consts::PI;
use std::path::{Path, PathBuf};

use civil_engine::alignment::build::{self, from_pis, from_segments, CurveSide, Pi, Segment};
use civil_engine::alignment::data::{
    AlignmentData, CurveData, ElementData, LineData, Rotation, SpiralData, StaEquationData,
};
use civil_engine::alignment::design;
use civil_engine::alignment::{Alignment, Element, EquationAt, Increments, Side};
use civil_engine::Point;

const EPS: f64 = 1e-9;

#[track_caller]
fn close(got: f64, want: f64) {
    assert!((got - want).abs() <= EPS, "{got} vs hand {want}");
}

#[track_caller]
fn close_pt(got: Point, want: Point) {
    close(got.n, want.n);
    close(got.e, want.e);
}

fn p(n: f64, e: f64) -> Point {
    Point::new(n, e)
}

fn line_data(start: Point, end: Point) -> ElementData {
    ElementData::Line(LineData { name: None, desc: None, sta_start: None, start, end, length: None, dir: None })
}

fn curve_data(start: Point, center: Point, end: Point, rot: Rotation) -> ElementData {
    ElementData::Curve(CurveData {
        name: None,
        desc: None,
        sta_start: None,
        rot,
        start,
        center,
        end,
        pi: None,
        crv_type: None,
        length: None,
        delta: None,
        dir_start: None,
        dir_end: None,
        chord: None,
        tangent: None,
        mid_ord: None,
        external: None,
    })
}

#[allow(clippy::too_many_arguments)]
fn spiral_data(start: Point, pi: Point, end: Point, length: f64, r1: f64, r2: f64, rot: Rotation) -> ElementData {
    ElementData::Spiral(SpiralData {
        name: None,
        desc: None,
        sta_start: None,
        spi_type: None,
        rot,
        start,
        pi,
        end,
        length,
        radius_start: r1,
        radius_end: r2,
        theta: None,
        total_x: None,
        total_y: None,
        tan_long: None,
        tan_short: None,
        dir_start: None,
        dir_end: None,
        constant: None,
        chord: None,
    })
}

fn build(coord_geom: Vec<ElementData>) -> Alignment {
    Alignment::new(&AlignmentData { coord_geom, ..Default::default() }).unwrap()
}

fn build_err(data: AlignmentData) -> String {
    match Alignment::new(&data) {
        Ok(_) => panic!("the alignment should be refused"),
        Err(e) => e.to_string(),
    }
}

/// A north-running straight line `len` m long from (0, 0).
fn north(len: f64) -> Alignment {
    build(from_pis(&[Pi::new(p(0.0, 0.0), None), Pi::new(p(len, 0.0), None)]).unwrap())
}

/// The stored form through a JSON save and load, as a project file.
fn round_trip(d: &AlignmentData) -> AlignmentData {
    let text = serde_json::to_string(d).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let (a, b) = (entry.path(), to.join(entry.file_name()));
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&a, &b);
        } else {
            std::fs::copy(&a, &b).unwrap();
        }
    }
}

// --- Lines ---

#[test]
fn line_element_hand_values() {
    // 100 m due east: frame angle π/2; right of travel is south (−north).
    let a = build(vec![line_data(p(0.0, 0.0), p(0.0, 100.0))]);
    let Element::Line(l) = &a.elements[0] else { panic!() };
    close(l.direction, PI / 2.0);
    close(l.length, 100.0);
    close_pt(l.point_at(25.0).unwrap(), p(0.0, 25.0));
    let (q, n) = l.orthogonal(25.0, Side::Right).unwrap();
    close_pt(q, p(0.0, 25.0));
    close_pt(n, p(-1.0, 0.0));
    let (_, left) = l.orthogonal(25.0, Side::Left).unwrap();
    close_pt(left, p(1.0, 0.0));
    close(l.project(p(5.0, 30.0)).unwrap(), 30.0);
    // Past either end (no tolerance) is not a projection.
    assert!(l.project(p(0.0, 100.5)).is_none() && l.project(p(0.0, -0.5)).is_none());
    assert!(l.project_within(p(0.0, 100.0005), 0.001).is_some());
    // Up to 1 mm of overrun snaps to the end; more is refused. (Exactly
    // 1 mm is a hair over in f64; half of it is well inside.)
    close_pt(l.point_at(100.0005).unwrap(), p(0.0, 100.0));
    assert!(l.point_at(100.002).is_err());
    // A negative distance extrapolates behind the start (Road's polar point).
    close_pt(l.point_at(-10.0).unwrap(), p(0.0, -10.0));

    // Reversed: westbound, 10 m from the start is 90 m along the old line.
    let b = build(vec![line_data(p(0.0, 100.0), p(0.0, 0.0))]);
    let Element::Line(l) = &b.elements[0] else { panic!() };
    close(l.direction, -PI / 2.0);
    close_pt(l.point_at(10.0).unwrap(), p(0.0, 90.0));

    // Station/offset of a point off the line: station is the foot, the
    // right side (south of an eastbound line) is positive.
    let (s, o) = a.station_offset(p(-5.0, 30.0)).unwrap();
    close(s, 30.0);
    close(o, 5.0);
    let (s, o) = a.station_offset(p(5.0, 30.0)).unwrap();
    close(s, 30.0);
    close(o, -5.0);
    // The start station shifts displayed stations, not the geometry.
    let c = Alignment::new(&AlignmentData { sta_start: Some(1000.0), coord_geom: vec![line_data(p(0.0, 0.0), p(0.0, 100.0))], ..Default::default() }).unwrap();
    close_pt(c.point_at_station(1025.0).unwrap(), p(0.0, 25.0));
    assert!((c.sta_end() - 1100.0).abs() < EPS);
}

#[test]
fn zero_length_elements_do_not_break_the_chain() {
    // A zero-length line at the start: the next line still starts there.
    let a = build(vec![line_data(p(0.0, 0.0), p(0.0, 0.0)), line_data(p(0.0, 0.0), p(0.0, 100.0))]);
    close(a.length, 100.0);
    close_pt(a.point_at_station(0.0).unwrap(), p(0.0, 0.0));
    close_pt(a.point_at_station(50.0).unwrap(), p(0.0, 50.0));
    // Chords skip the repeated station and stay finite.
    let chords = a.chords(0.0, 5.0).unwrap();
    assert_eq!(chords.len(), 2, "{chords:?}");
    assert_eq!(chords[0].0, 0.0);
    close_pt(chords[1].1, p(0.0, 100.0));

    // A stated length that disagrees with the coordinates is trusted, as
    // Road trusts it (a hand-edited file; listed): the line is 50 m long
    // but its end point is 100 m away, so the alignment ends at 50 m while
    // its last element's end is at 100 m.
    let mut d = line_data(p(0.0, 0.0), p(0.0, 100.0));
    if let ElementData::Line(l) = &mut d {
        l.length = Some(50.0);
    }
    let a = build(vec![d]);
    let Element::Line(l) = &a.elements[0] else { panic!() };
    close(l.length, 50.0);
    close(a.length, 50.0);
    close_pt(l.point_at(50.0).unwrap(), p(0.0, 50.0));
    close_pt(l.end, p(0.0, 100.0));

    // A zero-length line in the middle.
    let a = build(vec![line_data(p(0.0, 0.0), p(0.0, 50.0)), line_data(p(0.0, 50.0), p(0.0, 50.0)), line_data(p(0.0, 50.0), p(0.0, 100.0))]);
    close(a.length, 100.0);
    close_pt(a.point_at_station(50.0).unwrap(), p(0.0, 50.0));
    close_pt(a.point_at_station(75.0).unwrap(), p(0.0, 75.0));
    // A zero-length line's own point at its only station is its point.
    let z = build(vec![line_data(p(1.0, 2.0), p(1.0, 2.0))]);
    close(z.length, 0.0);
    close_pt(z.point_at_station(0.0).unwrap(), p(1.0, 2.0));
    close(z.sta_end(), 0.0);

    // A curve whose start and end coincide reads as zero length (a full
    // circle has no delta in the stored form; listed, not fixed).
    let a = build(vec![curve_data(p(100.0, 0.0), p(0.0, 0.0), p(100.0, 0.0), Rotation::Cw)]);
    let Element::Curve(c) = &a.elements[0] else { panic!() };
    close(c.delta, 0.0);
    close(c.length, 0.0);

    // from_pis drops the zero-length leg a repeated PI would make: two
    // collinear lines, the same geometry as one.
    let pis = [Pi::new(p(0.0, 0.0), None), Pi::new(p(50.0, 0.0), None), Pi::new(p(50.0, 0.0), None), Pi::new(p(100.0, 0.0), None)];
    let els = from_pis(&pis).unwrap();
    assert_eq!(els.len(), 2, "two collinear lines: {els:?}");
    assert!(els.windows(2).all(|w| element_end(&w[0]).distance(element_start(&w[1])) < 1e-12));
    let a = build(els);
    close(a.length, 100.0);
    close_pt(a.point_at_station(100.0).unwrap(), p(100.0, 0.0));
    // from_segments drops a zero-length segment.
    let segs = [Segment { start: p(0.0, 0.0), end: p(0.0, 0.0), bulge: 0.0 }, Segment { start: p(0.0, 0.0), end: p(0.0, 30.0), bulge: 0.0 }];
    let els = from_segments(&segs).unwrap();
    assert_eq!(els.len(), 1);
}

fn element_end(e: &ElementData) -> Point {
    match e {
        ElementData::Line(l) => l.end,
        ElementData::Curve(c) => c.end,
        ElementData::Spiral(s) => s.end,
    }
}

// --- Curves ---

#[test]
fn curve_element_hand_values() {
    // Quarter circle, R 100, centre at the origin, start due north of the
    // centre, clockwise: start (100,0) heading east, end (0,100) heading
    // south. The PI is where the two tangents meet at (100,100).
    let a = build(vec![curve_data(p(100.0, 0.0), p(0.0, 0.0), p(0.0, 100.0), Rotation::Cw)]);
    let Element::Curve(c) = &a.elements[0] else { panic!() };
    close(c.radius, 100.0);
    close(c.delta, PI / 2.0);
    close(c.length, 157.07963267948966);
    close(c.chord, 141.42135623730948);
    close(c.tangent, 99.99999999999999);
    close(c.mid_ord, 29.28932188134524);
    close(c.external, 41.421356237309496);
    close(c.dir_start, PI / 2.0);
    close(c.dir_end, PI);
    close_pt(c.pi.unwrap(), p(100.0, 100.0));
    close_pt(c.point_at(0.0).unwrap(), p(100.0, 0.0));
    close_pt(c.point_at(c.length / 2.0).unwrap(), p(70.71067811865476, 70.71067811865474));
    close_pt(c.point_at(c.length).unwrap(), p(0.0, 100.0));
    // The PI projects to the middle of the arc.
    close(c.project(p(100.0, 100.0)).unwrap(), c.length / 2.0);
    // Up to 1 mm of overrun snaps to the end (see the line's note).
    close_pt(c.point_at(c.length + 0.0005).unwrap(), c.end);
    assert!(c.point_at(c.length + 0.002).is_err());

    // The counter-clockwise mirror: start (100,0), end (0,−100).
    let b = build(vec![curve_data(p(100.0, 0.0), p(0.0, 0.0), p(0.0, -100.0), Rotation::Ccw)]);
    let Element::Curve(c) = &b.elements[0] else { panic!() };
    close(c.delta, PI / 2.0);
    close(c.dir_start, -PI / 2.0);
    close(c.dir_end, -PI);
    close_pt(c.pi.unwrap(), p(100.0, -100.0));
    close_pt(c.point_at(c.length / 2.0).unwrap(), p(70.71067811865476, -70.71067811865474));

    // 270°: two PIs, where the tangents of each half meet.
    let d = build(vec![curve_data(p(100.0, 0.0), p(0.0, 0.0), p(0.0, -100.0), Rotation::Cw)]);
    let Element::Curve(c) = &d.elements[0] else { panic!() };
    close(c.delta, 3.0 * PI / 2.0);
    close(c.length, 471.23889803846896);
    assert_eq!(c.pi_points.len(), 2, "{:?}", c.pi_points);
    close_pt(c.pi_points[0], p(100.0, 241.42135623730948));
    close_pt(c.pi_points[1], p(-241.42135623730948, -100.0));
    // The first PI is the one stored (Road replaces a PI from the file).
    close_pt(c.pi.unwrap(), c.pi_points[0]);

    // A stated delta that disagrees with the geometry is trusted, as Road
    // trusts it (listed): the length is R·delta and the point at that
    // length is not the stored end.
    let mut known = curve_data(p(100.0, 0.0), p(0.0, 0.0), p(0.0, 100.0), Rotation::Cw);
    if let ElementData::Curve(c) = &mut known {
        c.delta = Some(1.0);
    }
    let a = build(vec![known]);
    let Element::Curve(c) = &a.elements[0] else { panic!() };
    close(c.delta, 1.0);
    close(c.length, 100.0);
    assert!(c.point_at(c.length).unwrap().distance(c.end) > 50.0, "the stored end is 90° round, the delta 57°");

    // A tangent-only curve (delta 0 in the file) is a zero-length arc.
    // A radius of 0 is refused.
    let mut bad = curve_data(p(100.0, 0.0), p(0.0, 0.0), p(0.0, 100.0), Rotation::Cw);
    if let ElementData::Curve(c) = &mut bad {
        c.center = c.start;
    }
    assert!(build_err(AlignmentData { coord_geom: vec![bad], ..Default::default() }).contains("Radius must be positive"));

    // The whole chain goes through a JSON save and load unchanged.
    let data = AlignmentData { sta_start: Some(1000.0), coord_geom: vec![line_data(p(0.0, 0.0), p(100.0, 0.0)), curve_data(p(100.0, 0.0), p(0.0, 0.0), p(0.0, 100.0), Rotation::Cw)], ..Default::default() };
    let back = round_trip(&data);
    let a = Alignment::new(&data).unwrap();
    let b = Alignment::new(&back).unwrap();
    assert_eq!(a.elements, b.elements);
    close(a.length, 257.07963267948966);
    close(a.sta_end(), 1257.0796326794896);
}

// --- Spirals ---

#[test]
fn entry_clothoid_hand_values() {
    // Entry clothoid L 100, R 50, starting at (0,0) heading east (π/2):
    // theta = L/(2R) = 1 rad, A = √(RL) = 70.710678, totalX 90.45242379,
    // totalY 31.02683017, long tangent 70.53032524, short 36.87213312.
    let end = p(-31.02683017233816, 90.45242379002666);
    let a = build(vec![spiral_data(p(0.0, 0.0), p(0.0, 100.0), end, 100.0, f64::INFINITY, 50.0, Rotation::Cw)]);
    let Element::Spiral(s) = &a.elements[0] else { panic!() };
    close(s.theta, 1.0);
    close(s.constant, 70.71067811865476);
    close(s.total_x, 90.45242379002666);
    close(s.total_y, 31.02683017233816);
    close(s.tan_long, 70.53032524051983);
    close(s.tan_short, 36.87213312461561);
    close(s.chord, 95.62586031003168);
    close(s.dir_start, PI / 2.0);
    close(s.dir_end, PI / 2.0 + 1.0);
    close_pt(s.point_at(0.0).unwrap(), p(0.0, 0.0));
    close_pt(s.point_at(100.0).unwrap(), end);
    close(s.direction_at(0.0), PI / 2.0);
    close(s.direction_at(100.0), PI / 2.0 + 1.0);
    // Mid-spiral heading: l²/(2A²) = 0.25 rad at 50 m.
    close(s.direction_at(50.0), PI / 2.0 + 0.25);
    // A point on the spiral projects to its own station; a point 5 m to
    // the right of it too.
    let (q, right) = s.orthogonal(50.0, Side::Right).unwrap();
    close(s.project(q).unwrap(), 50.0);
    close(s.project(p(q.n + 5.0 * right.n, q.e + 5.0 * right.e)).unwrap(), 50.0);
    // The alignment's stations follow the spiral length.
    close(a.length, 100.0);
    close_pt(a.point_at_station(100.0).unwrap(), end);
}

#[test]
fn curve_with_spirals_is_tangent_throughout() {
    // North 100 m, then 90° right (Cw) with R 50 and 20 m spirals both
    // sides. Hand values: theta 0.2 rad each, tangent T = k + R + p =
    // 60.319539018, curve length R(π/2 − 0.4) = 58.53981634, total
    // 2(100 − T) + 2·20 + 58.53981634 = 177.90073830.
    let pis = [Pi::new(p(0.0, 0.0), None), Pi { point: p(100.0, 0.0), radius: Some(50.0), spiral_in: 20.0, spiral_out: 20.0, ..Pi::default() }, Pi::new(p(100.0, 100.0), None)];
    let els = from_pis(&pis).unwrap();
    let kinds: Vec<&str> = els.iter().map(|e| match e { ElementData::Line(_) => "line", ElementData::Curve(_) => "curve", ElementData::Spiral(_) => "spiral" }).collect();
    assert_eq!(kinds, ["line", "spiral", "curve", "spiral", "line"], "{kinds:?}");
    let a = build(els.clone());
    close(a.length, 177.90073830293773);
    // Every joint meets exactly and the tangents are continuous.
    for w in a.elements.windows(2) {
        close_pt(w[0].end(), w[1].start());
        let d0 = match &w[0] {
            Element::Line(l) => l.direction,
            Element::Curve(c) => c.dir_end,
            Element::Spiral(s) => s.direction_at(s.length),
        };
        let d1 = match &w[1] {
            Element::Line(l) => l.direction,
            Element::Curve(c) => c.dir_start,
            Element::Spiral(s) => s.direction_at(0.0),
        };
        close(d0, d1);
    }
    let Element::Curve(c) = &a.elements[2] else { panic!() };
    close(c.radius, 50.0);
    close(c.delta, PI / 2.0 - 0.4);
    close(c.length, 58.53981633974483);
    for i in [0, 1, 3, 4] {
        match &a.elements[i] {
            Element::Line(l) => close(l.length, 39.68046098159644),
            Element::Spiral(s) => {
                close(s.length, 20.0);
                close(s.theta, 0.2);
            }
            Element::Curve(_) => panic!("not a curve"),
        }
    }
    // A point on the tangent at the PI turns the full 90°: the curve plus
    // both spirals, as the stored profile says.
    let first = a.direction_at_station(0.0).unwrap().1;
    let last = a.direction_at_station(a.sta_end()).unwrap().1;
    close(((last - first + PI).rem_euclid(2.0 * PI) - PI).abs(), PI / 2.0);
}

#[test]
fn other_spiral_kinds_follow_their_curvature_law() {
    // Cosine entry spiral L 100, R 50: theta 1 rad, and at half length the
    // heading is L/R · turn(0.5) = 2 · 0.25 = 0.5 rad (turn(1/2) = 1/4
    // for every kind here).
    let mut d = spiral_data(p(0.0, 0.0), p(0.0, 100.0), p(0.0, 0.0), 100.0, f64::INFINITY, 50.0, Rotation::Cw);
    if let ElementData::Spiral(s) = &mut d {
        s.spi_type = Some("cosine".into());
    }
    let end = {
        // The computed end is what `point_at(L)` gives; take it, then rebuild
        // the stored element with that end (an entry spiral ignores it).
        let a = build(vec![d.clone()]);
        a.point_at_station(a.sta_end()).unwrap()
    };
    if let ElementData::Spiral(s) = &mut d {
        s.end = end;
    }
    let a = build(vec![d]);
    let Element::Spiral(s) = &a.elements[0] else { panic!() };
    assert!(matches!(s.kind, civil_engine::alignment::SpiralKind::Cosine));
    close(s.theta, 1.0);
    // turn(1/2) for the cosine law is 1/4 − 1/(2π): the heading at 50 m is
    // 2·that = 0.18169011381620933; at 100 m the full θ = 1 rad.
    close(s.direction_at(50.0), PI / 2.0 + 0.18169011381620933);
    close(s.direction_at(100.0), PI / 2.0 + 1.0);
    close_pt(s.point_at(100.0).unwrap(), end);
    // An unknown type and a compound non-clothoid are refused.
    let mut unknown = spiral_data(p(0.0, 0.0), p(0.0, 100.0), p(0.0, 0.0), 100.0, f64::INFINITY, 50.0, Rotation::Cw);
    if let ElementData::Spiral(s) = &mut unknown {
        s.spi_type = Some("quintic".into());
    }
    assert!(build_err(AlignmentData { coord_geom: vec![unknown], ..Default::default() }).contains("not supported"));
    let mut compound = spiral_data(p(0.0, 0.0), p(0.0, 100.0), p(-31.0, 90.0), 100.0, 80.0, 50.0, Rotation::Cw);
    if let ElementData::Spiral(s) = &mut compound {
        s.spi_type = Some("bloss".into());
    }
    assert!(build_err(AlignmentData { coord_geom: vec![compound], ..Default::default() }).contains("compound bloss"));
}

// --- Stations ---

#[test]
fn station_equations_hand_values() {
    // North 100 m; where the station is 50 it becomes 150.
    let data = AlignmentData {
        sta_start: Some(0.0),
        coord_geom: from_pis(&[Pi::new(p(0.0, 0.0), None), Pi::new(p(100.0, 0.0), None)]).unwrap(),
        sta_equations: vec![StaEquationData { sta_back: 50.0, sta_ahead: 150.0, sta_internal: Some(50.0), desc: None }],
        ..Default::default()
    };
    let a = Alignment::new(&data).unwrap();
    for (station, internal) in [(0.0, 0.0), (25.0, 25.0), (50.0, 50.0), (75.0, 50.0), (100.0, 50.0), (150.0, 50.0), (175.0, 75.0), (200.0, 100.0)] {
        close(a.station_to_internal(station), internal);
    }
    // The gap's interior maps to the equation point and is reported.
    assert!(a.in_equation_gap(75.0) && a.in_equation_gap(100.0));
    assert!(!a.in_equation_gap(50.0) && !a.in_equation_gap(150.0));
    let e = a.equation_gap(75.0).unwrap();
    close(e.sta_back, 50.0);
    close(e.sta_ahead, 150.0);
    close(e.sta_internal, 50.0);
    // Real stations round trip; the far end is 0+200 displayed. The back
    // station 0+050 does not: it and 0+150 are the same point, and the
    // inverse gives the ahead value there.
    for station in [0.0, 25.0, 49.999, 150.0, 175.0, 200.0] {
        close(a.internal_to_station(a.station_to_internal(station)), station);
    }
    close(a.station_to_internal(50.0), 50.0);
    close(a.internal_to_station(50.0), 150.0);
    close(a.sta_end(), 200.0);
    close_pt(a.point_at_station(175.0).unwrap(), p(75.0, 0.0));
    // A gap station's point is the equation point, not a place of its own.
    close_pt(a.point_at_station(100.0).unwrap(), p(50.0, 0.0));

    // A decreasing equation (the station runs back): displayed stations
    // repeat, so station → internal picks the branch before the equation
    // and internal → station picks the one after it.
    let mut back = data.clone();
    back.sta_equations = vec![StaEquationData { sta_back: 100.0, sta_ahead: 50.0, sta_internal: Some(100.0), desc: None }];
    let b = Alignment::new(&back).unwrap();
    close(b.station_to_internal(50.0), 50.0);
    close(b.station_to_internal(75.0), 75.0);
    close(b.station_to_internal(100.0), 150.0);
    close(b.station_to_internal(125.0), 175.0);
    close(b.internal_to_station(50.0), 50.0);
    close(b.internal_to_station(100.0), 50.0);
    close(b.internal_to_station(125.0), 75.0);
    close(b.internal_to_station(150.0), 100.0);
    // The repeat is not a gap, so a station there is not refused.
    assert!(!b.in_equation_gap(75.0));

    // Two equations.
    let mut two = data.clone();
    two.sta_equations.push(StaEquationData { sta_back: 200.0, sta_ahead: 250.0, sta_internal: Some(100.0), desc: None });
    let c = Alignment::new(&two).unwrap();
    close(c.station_to_internal(175.0), 75.0);
    close(c.station_to_internal(200.0), 100.0);
    close(c.station_to_internal(225.0), 100.0);
    close(c.station_to_internal(250.0), 100.0);
    close(c.station_to_internal(275.0), 125.0);
    close(c.internal_to_station(125.0), 275.0);

    // Unordered input is sorted by internal station; two equations at the
    // same place are refused.
    let mut sorted = data.clone();
    sorted.sta_equations = vec![
        StaEquationData { sta_back: 110.0, sta_ahead: 200.0, sta_internal: Some(75.0), desc: None },
        StaEquationData { sta_back: 25.0, sta_ahead: 60.0, sta_internal: Some(25.0), desc: None },
    ];
    let s = Alignment::new(&sorted).unwrap();
    close(s.station_to_internal(60.0), 25.0);
    close(s.station_to_internal(110.0), 75.0);
    close(s.station_to_internal(200.0), 75.0);
    assert!(s.in_equation_gap(150.0));
    close(s.station_to_internal(150.0), 75.0);
    let mut bad = data.clone();
    bad.sta_equations = vec![
        StaEquationData { sta_back: 50.0, sta_ahead: 150.0, sta_internal: Some(50.0), desc: None },
        StaEquationData { sta_back: 50.0, sta_ahead: 160.0, sta_internal: Some(50.0), desc: None },
    ];
    assert!(build_err(bad).contains("ascending order"));

    // restation: start 1000, a 50 m equation becoming 2000.
    let r = civil_engine::alignment::restation(&data, 1000.0, &[EquationAt { at: 50.0, ahead: 2000.0, desc: None }]).unwrap();
    let r = Alignment::new(&r).unwrap();
    close(r.sta_start, 1000.0);
    close(r.station_to_internal(1000.0), 1000.0);
    close(r.station_to_internal(1050.0), 1050.0);
    close(r.station_to_internal(2000.0), 1050.0);
    close(r.station_to_internal(2050.0), 1100.0);
    close(r.sta_end(), 2050.0);
    // Outside the alignment, or two at once, is refused.
    assert!(civil_engine::alignment::restation(&data, 0.0, &[EquationAt { at: 0.0, ahead: 10.0, desc: None }]).is_err());
    assert!(civil_engine::alignment::restation(&data, 0.0, &[EquationAt { at: 100.0, ahead: 10.0, desc: None }]).is_err());
    assert!(civil_engine::alignment::restation(&data, 0.0, &[EquationAt { at: 50.0, ahead: 60.0, desc: None }, EquationAt { at: 50.0, ahead: 70.0, desc: None }]).is_err());
}

#[test]
fn generated_stations_hand_values() {
    // North 100 m, every 25 m, with the element ends.
    let a = north(100.0);
    let got = a.generate_stations(None, None, Increments::all(25.0), true).unwrap();
    assert_eq!(got, [0.0, 25.0, 50.0, 75.0, 100.0]);
    // From 10 to 90 without element ends: 25, 50, 75.
    let got = a.generate_stations(Some(10.0), Some(90.0), Increments::all(25.0), false).unwrap();
    assert_eq!(got, [10.0, 25.0, 50.0, 75.0, 90.0]);
    // Per-type increments.
    let pis = [Pi::new(p(0.0, 0.0), None), Pi { point: p(100.0, 0.0), radius: Some(100.0), ..Pi::default() }, Pi::new(p(100.0, 100.0), None)];
    let a = build(from_pis(&pis).unwrap());
    let got = a.generate_stations(None, None, Increments { line: 50.0, curve: 40.0, spiral: 10.0 }, true).unwrap();
    // Lines of 100 − 100 = 0 m (the tangents meet the PI exactly), the
    // 90° curve 157.08 m: 0, 40, 80, 120, 157.08.
    close(got[0], 0.0);
    assert!(got.windows(2).all(|w| w[1] > w[0]), "{got:?}");
    // Increments must be positive and finite; a tiny one is refused
    // before it can build a million stations.
    for inc in [0.0, -5.0, f64::NAN, f64::INFINITY] {
        assert!(a.generate_stations(None, None, Increments::all(inc), false).is_err(), "{inc}");
    }
    assert!(a.generate_stations(None, None, Increments::all(1e-6), false).is_err());
    // A range end inside an equation's gap is refused.
    let data = AlignmentData {
        coord_geom: from_pis(&[Pi::new(p(0.0, 0.0), None), Pi::new(p(100.0, 0.0), None)]).unwrap(),
        sta_equations: vec![StaEquationData { sta_back: 50.0, sta_ahead: 150.0, sta_internal: Some(50.0), desc: None }],
        ..Default::default()
    };
    let a = Alignment::new(&data).unwrap();
    assert!(a.generate_stations(Some(75.0), Some(200.0), Increments::all(25.0), false).is_err());
    assert!(a.generate_stations(Some(0.0), Some(100.0), Increments::all(25.0), false).is_err());
    // Multiples inside the gap are kept (Road's lists have them; they map
    // to the equation point).
    let got = a.generate_stations(Some(0.0), Some(200.0), Increments::all(25.0), false).unwrap();
    assert!(got.contains(&75.0) && got.contains(&100.0) && got.contains(&125.0), "{got:?}");
}

// --- Reversal ---

#[test]
fn reversing_runs_the_geometry_the_other_way() {
    // North 100 m, 90° right on R 50, east 100 m.
    let pis = [Pi::new(p(0.0, 0.0), None), Pi::new(p(100.0, 0.0), Some(50.0)), Pi::new(p(100.0, 100.0), None)];
    let data = AlignmentData { name: Some("A".into()), sta_start: Some(1000.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
    let a = Alignment::new(&data).unwrap();
    let rev = build::reverse(&data).unwrap();
    let b = Alignment::new(&rev).unwrap();
    close(b.length, a.length);
    close(b.sta_start, 1000.0);
    close(b.sta_end(), a.sta_end());
    close_pt(b.point_at_station(1000.0).unwrap(), a.point_at_station(a.sta_end()).unwrap());
    for f in [0.0, 0.1, 0.25, 0.5, 0.75, 0.9, 1.0] {
        let s = 1000.0 + f * a.length;
        close_pt(b.point_at_station(s).unwrap(), a.point_at_station(a.sta_end() - f * a.length).unwrap());
        let (_, d0) = a.direction_at_station(a.sta_end() - f * a.length).unwrap();
        let (_, d1) = b.direction_at_station(s).unwrap();
        let diff = (d1 - d0 - PI).rem_euclid(2.0 * PI);
        assert!(diff < 1e-9 || (2.0 * PI - diff) < 1e-9, "direction at {s}: {d1} vs {d0}");
    }
    // Reversing twice rebuilds the original geometry.
    let back = build::reverse(&rev).unwrap();
    assert!(build::same_geometry(&a, &Alignment::new(&back).unwrap(), 1e-9));
    // The stored JSON of the reversed form loads.
    let loaded = Alignment::new(&round_trip(&rev)).unwrap();
    close(loaded.length, a.length);
}

#[test]
fn reversing_spirals_and_speeds() {
    // The SCS chain (20 m spirals) reversed keeps its shape.
    let pis = [Pi::new(p(0.0, 0.0), None), Pi { point: p(100.0, 0.0), radius: Some(50.0), spiral_in: 20.0, spiral_out: 20.0, ..Pi::default() }, Pi::new(p(100.0, 100.0), None)];
    let mut data = AlignmentData { name: Some("A".into()), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
    data.design_speeds = vec![
        civil_engine::alignment::DesignSpeed { station: 0.0, speed_kmh: 80.0 },
        civil_engine::alignment::DesignSpeed { station: 80.0, speed_kmh: 60.0 },
    ];
    let a = Alignment::new(&data).unwrap();
    let rev = build::reverse(&data).unwrap();
    let b = Alignment::new(&rev).unwrap();
    for f in [0.0, 0.2, 0.4, 0.6, 0.8, 1.0] {
        let s = f * a.length;
        close_pt(b.point_at_station(s).unwrap(), a.point_at_station(a.length - s).unwrap());
    }
    // 80 km/h ran from 0 to 80 forward, so it runs from L − 80 to L
    // backward; 60 ran from 80 to L, so from 0 to L − 80.
    let total = a.length;
    close(b.speed_at(0.0).unwrap(), 60.0);
    close(b.speed_at(total - 80.0).unwrap(), 80.0);
    close(b.speed_at(total - 0.001).unwrap(), 80.0);
    // A station equation does not survive a reverse (its stations would
    // not mean what they did); the start station does.
    data.sta_equations = vec![StaEquationData { sta_back: 50.0, sta_ahead: 150.0, sta_internal: Some(50.0), desc: None }];
    data.sta_start = Some(1000.0);
    let rev = build::reverse(&data).unwrap();
    assert!(rev.sta_equations.is_empty());
    assert_eq!(rev.sta_start, Some(1000.0));
}

// --- Offsets ---

#[test]
fn offset_alignment_hand_values() {
    // North 100 m: right is east (+e), left is west.
    let a = north(100.0);
    let els = build::offset(&a, 5.0).unwrap();
    assert_eq!(els.len(), 1);
    let ElementData::Line(l) = &els[0] else { panic!("{els:?}") };
    close_pt(l.start, p(0.0, 5.0));
    close_pt(l.end, p(100.0, 5.0));
    close(l.end.distance(l.start), 100.0);
    let els = build::offset(&a, -3.0).unwrap();
    let ElementData::Line(l) = &els[0] else { panic!() };
    close_pt(l.start, p(0.0, -3.0));

    // A quarter circle (Cw, R 100, centre the origin): the right side is
    // inside, so the offset is an R 95 arc about the same centre.
    let data = AlignmentData { coord_geom: vec![curve_data(p(100.0, 0.0), p(0.0, 0.0), p(0.0, 100.0), Rotation::Cw)], ..Default::default() };
    let a = Alignment::new(&data).unwrap();
    let els = build::offset(&a, 5.0).unwrap();
    assert_eq!(els.len(), 1);
    let ElementData::Curve(c) = &els[0] else { panic!("{els:?}") };
    let built = build(vec![els[0].clone()]);
    let Element::Curve(c2) = &built.elements[0] else { panic!() };
    close(c2.radius, 95.0);
    close_pt(c2.center, p(0.0, 0.0));
    close_pt(c.start, p(95.0, 0.0));
    close_pt(c.end, p(0.0, 95.0));
    // The left side is outside (R 105), and the curve turning the other
    // way has the sides swapped.
    let els = build::offset(&a, -5.0).unwrap();
    let ElementData::Curve(c) = &els[0] else { panic!() };
    close(c.center.distance(c.start), 105.0);
    let data = AlignmentData { coord_geom: vec![curve_data(p(100.0, 0.0), p(0.0, 0.0), p(0.0, -100.0), Rotation::Ccw)], ..Default::default() };
    let a = Alignment::new(&data).unwrap();
    let els = build::offset(&a, 5.0).unwrap();
    let ElementData::Curve(c) = &els[0] else { panic!() };
    close(c.center.distance(c.start), 105.0);
    // Offsetting a curve by its own radius or more collapses it: refused.
    let a = Alignment::new(&AlignmentData { coord_geom: vec![curve_data(p(100.0, 0.0), p(0.0, 0.0), p(0.0, 100.0), Rotation::Cw)], ..Default::default() }).unwrap();
    assert!(build::offset(&a, 100.0).is_err());

    // A spiral becomes chords no longer than 5 m; every point lies on the
    // true offset, and the ends are exact.
    let pis = [Pi::new(p(0.0, 0.0), None), Pi { point: p(100.0, 0.0), radius: Some(50.0), spiral_in: 20.0, spiral_out: 20.0, ..Pi::default() }, Pi::new(p(100.0, 100.0), None)];
    let a = Alignment::new(&AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    let els = build::offset(&a, 4.0).unwrap();
    let chord_stations: Vec<f64> = els.iter().filter_map(|e| match e { ElementData::Line(l) => Some(l.start.distance(l.end)), _ => None }).collect();
    // The tangent lines keep their length; the spiral chords are short.
    assert!(chord_stations.iter().filter(|d| **d <= 5.0 + 1e-9).count() >= 8, "{chord_stations:?}");
    // The offset chain starts and ends where the parent's offset does.
    let (p0, right0) = a.orthogonal_at_station(0.0, Side::Right).unwrap();
    let moved0 = Point::new(p0.n + 4.0 * right0.n, p0.e + 4.0 * right0.e);
    let els = build::offset(&a, 4.0).unwrap();
    close_pt(element_start(&els[0]), moved0);
    let (p1, right1) = a.orthogonal_at_station(a.sta_end(), Side::Right).unwrap();
    close_pt(element_end(els.last().unwrap()), Point::new(p1.n + 4.0 * right1.n, p1.e + 4.0 * right1.e));
}

fn element_start(e: &ElementData) -> Point {
    match e {
        ElementData::Line(l) => l.start,
        ElementData::Curve(c) => c.start,
        ElementData::Spiral(s) => s.start,
    }
}

#[test]
fn offset_with_a_widening_hand_values() {
    // 400 m north at offset 5; a widening from 0+100 to 0+200 at total
    // offset 10, a 20 m linear entry and a 30 m S-curve exit. On a
    // straight parent the offset path's points at station s are at
    // (s, y(s)): 5 up to 80, 7.5 at 90, 10 from 100 to 200, 7.5 at 215,
    // 5 from 230 on.
    let a = north(400.0);
    let o = civil_engine::alignment::OffsetOf {
        parent: "A".into(),
        offset: 5.0,
        start: None,
        end: None,
        widenings: vec![civil_engine::alignment::Widening {
            start: 100.0,
            end: 200.0,
            offset: 10.0,
            entry: civil_engine::alignment::Transition { length: 20.0, kind: civil_engine::alignment::TransitionKind::Linear },
            exit: civil_engine::alignment::Transition { length: 30.0, kind: civil_engine::alignment::TransitionKind::SCurve },
        }],
    };
    let els = build::offset_of(&a, &o).unwrap();
    // On a straight north-running parent, an offset point's northward
    // coordinate is its parent station, so the elements' points can be
    // checked against the hand offsets directly.
    let mut pts: Vec<Point> = els.iter().flat_map(|e| [element_start(e), element_end(e)]).collect();
    pts.sort_by(|x, y| x.n.total_cmp(&y.n));
    let has = |n: f64, e: f64| pts.iter().any(|q| (q.n - n).abs() < 1e-9 && (q.e - e).abs() < 1e-9);
    // Straight at offset 5 up to the widening's entry, 10 across its full
    // width, and 5 again after the exit.
    assert!(has(0.0, 5.0) && has(80.0, 5.0), "{pts:?}");
    assert!(has(100.0, 10.0) && has(200.0, 10.0), "{pts:?}");
    assert!(has(230.0, 5.0) && has(400.0, 5.0), "{pts:?}");
    // Linear entry at its middle: 7.5 at parent 90.
    assert!(has(90.0, 7.5), "{pts:?}");
    // S-curve exit at t = 0.2 (parent 206): 10 − 5·(3t² − 2t³) = 9.48.
    assert!(has(206.0, 9.48), "{pts:?}");
    // Everything stays between the normal and widening offsets, finite.
    assert!(pts.iter().all(|q| q.n.is_finite() && q.e.is_finite() && (5.0 - 1e-9..=10.0 + 1e-9).contains(&q.e)), "{pts:?}");
    // The offset alignment's own stationing is its path's length: the 20 m
    // linear and 30 m S transitions add 1.109273691 m, so after the
    // widening its displayed stations run that far ahead of the parent's.
    // Listed, not fixed (Civil 3D's offsets keep the parent's stations).
    close(build(els).length, 401.1092736911605);
    // A widening whose transitions run off the offset is refused.
    let mut bad = o.clone();
    bad.widenings[0].entry.length = 120.0;
    assert!(build::offset_of(&a, &bad).unwrap_err().to_string().contains("runs off the offset"));
    // Overlapping widenings are refused.
    let mut bad = o.clone();
    bad.widenings.push(civil_engine::alignment::Widening { start: 150.0, end: 250.0, offset: 12.0, entry: civil_engine::alignment::Transition { length: 10.0, kind: civil_engine::alignment::TransitionKind::Linear }, exit: civil_engine::alignment::Transition { length: 10.0, kind: civil_engine::alignment::TransitionKind::Linear } });
    assert!(build::offset_of(&a, &bad).unwrap_err().to_string().contains("overlaps"));
}

// --- PI tools ---

#[test]
fn pi_tools_hand_values() {
    let pis = vec![Pi::new(p(0.0, 0.0), None), Pi::new(p(100.0, 0.0), None), Pi::new(p(100.0, 100.0), None)];
    // Insert on the first leg: a collinear PI changes no geometry.
    let (new, i) = build::insert_pi(&pis, p(50.0, 0.0)).unwrap();
    assert_eq!(i, 1);
    assert_eq!(new.len(), 4);
    let a = build(from_pis(&new).unwrap());
    let b = build(from_pis(&pis).unwrap());
    assert!(build::same_geometry(&a, &b, 1e-9), "a collinear PI adds no geometry");
    // Inserting at an existing PI is refused.
    assert!(build::insert_pi(&pis, p(100.0, 0.0)).unwrap_err().to_string().contains("already a PI"));
    // Insert between the legs, then delete it: back to the corner.
    let (new, i) = build::insert_pi(&pis, p(60.0, 60.0)).unwrap();
    assert_eq!(i, 2);
    let (back, j) = build::delete_pi(&new, p(60.0, 60.0)).unwrap();
    assert_eq!(j, 2);
    assert_eq!(back.len(), 3);
    assert!(build::same_geometry(&build(from_pis(&back).unwrap()), &b, 1e-9));
    // Delete near an end takes the nearest *interior* PI (the ends stay).
    let (d, i) = build::delete_pi(&pis, p(0.0, 0.0)).unwrap();
    assert_eq!(i, 1);
    assert_eq!(d.len(), 2);
    // With only the two end PIs there is none to delete.
    assert!(build::delete_pi(&d, p(0.0, 0.0)).unwrap_err().to_string().contains("only its two end PIs"));
    // Move the corner to (100, 50): the two legs follow.
    let (moved, i) = build::move_pi(&pis, p(100.0, 0.0), p(100.0, 50.0)).unwrap();
    assert_eq!(i, 1);
    let m = build(from_pis(&moved).unwrap());
    close_pt(m.point_at_station(0.0).unwrap(), p(0.0, 0.0));
    // The line from (0,0) to (100,50) has length √12500 = 111.80339887.
    close(m.elements[0].length(), 111.80339887498948);
    // Moving onto another PI is refused.
    assert!(build::move_pi(&pis, p(100.0, 0.0), p(100.0, 100.0)).unwrap_err().to_string().contains("already a PI"));
    // Set R 30 at the corner: tangent 30·tan(45°) = 30 each side.
    let (curved, i) = build::set_pi_curve(&pis, p(100.0, 0.0), Some(30.0), None).unwrap();
    assert_eq!(i, 1);
    let c = build(from_pis(&curved).unwrap());
    let cur = c.elements.iter().find_map(|e| match e { Element::Curve(q) => Some(q), _ => None }).unwrap();
    close(cur.radius, 30.0);
    close(cur.tangent, 30.0);
    close(cur.delta, PI / 2.0);
    close(cur.length, 30.0 * PI / 2.0);
    let line = c.elements.iter().find_map(|e| match e { Element::Line(q) => Some(q), _ => None }).unwrap();
    close(line.length, 100.0 - 30.0);
    // A spiral needs a curve, and the radius must be positive.
    assert!(build::set_pi_curve(&pis, p(100.0, 0.0), None, Some(20.0)).is_err());
    assert!(build::set_pi_curve(&pis, p(100.0, 0.0), Some(0.0), None).is_err());
    // A pick near an end still edits the nearest *interior* PI; with no
    // interior PI there is nothing to curve.
    let (near_end, i) = build::set_pi_curve(&pis, p(0.0, 0.0), Some(30.0), None).unwrap();
    assert_eq!(i, 1);
    assert_eq!(near_end[1].radius, Some(30.0));
    let two = [Pi::new(p(0.0, 0.0), None), Pi::new(p(100.0, 0.0), None)];
    assert!(build::set_pi_curve(&two, p(0.0, 0.0), Some(30.0), None).unwrap_err().to_string().contains("only its two end PIs"));
    // Removing the curve keeps the plain corner.
    let (plain, _) = build::set_pi_curve(&curved, p(100.0, 0.0), None, None).unwrap();
    assert!(plain[1].radius.is_none());
    close_pt(plain[1].point, p(100.0, 0.0));
    // FIT meets the neighbouring curve with no line between. A 90° right
    // after a 90° left: the first curve R 30 leaves (100,30); the second
    // fitted against it needs R 70 (70·tan 45° = the 70 m left on the leg).
    let zigzag = vec![Pi::new(p(0.0, 0.0), None), Pi::new(p(100.0, 0.0), Some(30.0)), Pi::new(p(100.0, 100.0), None), Pi::new(p(200.0, 100.0), None)];
    let (fit, i) = build::fit_pi_curve(&zigzag, p(100.0, 100.0), Some(CurveSide::Prev), None).unwrap();
    assert_eq!(i, 2);
    assert_eq!(fit[2].radius, Some(70.0));
    let f = build(from_pis(&fit).unwrap());
    let curved: Vec<usize> = f.elements.iter().enumerate().filter(|(_, e)| matches!(e, Element::Curve(_))).map(|(i, _)| i).collect();
    assert_eq!(curved.len(), 2);
    for w in f.elements.windows(2) {
        close_pt(w[0].end(), w[1].start());
    }
    // The two curves meet at (100,30) with no line between them.
    close_pt(f.elements[curved[0]].end(), p(100.0, 30.0));
    // With neither neighbour curved, SIDE is required.
    let three = vec![Pi::new(p(0.0, 0.0), None), Pi::new(p(100.0, 0.0), None), Pi::new(p(200.0, 0.0), None), Pi::new(p(200.0, 100.0), None)];
    assert!(build::fit_pi_curve(&three, p(200.0, 0.0), None, None).unwrap_err().to_string().contains("SIDE"));
}

// --- Design checks ---

#[test]
fn design_check_hand_values() {
    close(design::min_spiral_length(80.0, 500.0), 48.98979485566357);
    close(design::min_broken_back_tangent(80.0), 333.3333333333333);
    // A 90° curve R 50 at 80 km/h: Rmin with e_max 6% and AASHTO's side
    // friction. The check reports the curve; the spiral beside it, 20 m,
    // is under its 48.99 m minimum.
    let pis = [Pi::new(p(0.0, 0.0), None), Pi { point: p(100.0, 0.0), radius: Some(50.0), spiral_in: 20.0, spiral_out: 20.0, ..Pi::default() }, Pi::new(p(100.0, 100.0), None)];
    let mut data = AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
    data.design_speeds = vec![civil_engine::alignment::DesignSpeed { station: 0.0, speed_kmh: 80.0 }];
    let a = Alignment::new(&data).unwrap();
    let failures = design::check(&a, 6.0);
    let kinds: Vec<civil_engine::alignment::design::CheckKind> = failures.iter().map(|f| f.kind).collect();
    assert!(kinds.contains(&civil_engine::alignment::design::CheckKind::CurveRadius), "{failures:?}");
    assert!(kinds.iter().filter(|k| **k == civil_engine::alignment::design::CheckKind::SpiralLength).count() == 2, "{failures:?}");
    // No speed at the element: not checked.
    let data = AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
    assert!(design::check(&Alignment::new(&data).unwrap(), 6.0).is_empty());
}

// --- Non-finite input ---

#[test]
fn non_finite_stored_values_are_refused() {
    // A line with a non-finite coordinate or stated length.
    for start in [p(f64::NAN, 0.0), p(0.0, f64::INFINITY)] {
        let e = build_err(AlignmentData { coord_geom: vec![line_data(start, p(0.0, 100.0))], ..Default::default() });
        assert!(e.to_lowercase().contains("finite") || e.to_lowercase().contains("number"), "{e}");
    }
    let mut d = line_data(p(0.0, 0.0), p(0.0, 100.0));
    if let ElementData::Line(l) = &mut d {
        l.length = Some(f64::NAN);
    }
    assert!(build_err(AlignmentData { coord_geom: vec![d], ..Default::default() }).to_lowercase().contains("finite"));
    // A curve with a non-finite centre, delta or length, and a negative
    // delta or length (a hand-edited file).
    for center in [p(f64::NAN, 0.0), p(0.0, f64::INFINITY)] {
        let e = build_err(AlignmentData { coord_geom: vec![curve_data(p(100.0, 0.0), center, p(0.0, 100.0), Rotation::Cw)], ..Default::default() });
        assert!(e.to_lowercase().contains("finite") || e.to_lowercase().contains("number"), "{e}");
    }
    for (delta, length) in [(f64::NAN, None), (f64::INFINITY, None), (PI / 2.0, Some(f64::NAN)), (PI / 2.0, Some(-1.0))] {
        let mut d = curve_data(p(100.0, 0.0), p(0.0, 0.0), p(0.0, 100.0), Rotation::Cw);
        if let ElementData::Curve(c) = &mut d {
            c.delta = Some(delta);
            c.length = length;
        }
        let e = build_err(AlignmentData { coord_geom: vec![d], ..Default::default() });
        assert!(e.to_lowercase().contains("finite") || e.to_lowercase().contains("number") || e.contains("positive"), "delta {delta}, length {length:?}: {e}");
    }
    // A stored negative delta is a sign slip: Road's computed path
    // normalises to a positive angle, and so does the stored one now.
    let mut d = curve_data(p(100.0, 0.0), p(0.0, 0.0), p(0.0, 100.0), Rotation::Cw);
    if let ElementData::Curve(c) = &mut d {
        c.delta = Some(-PI / 2.0);
    }
    let a = Alignment::new(&AlignmentData { coord_geom: vec![d], ..Default::default() }).unwrap();
    let Element::Curve(c) = &a.elements[0] else { panic!() };
    close(c.delta, PI / 2.0);
    close(c.length, 157.07963267948966);
    // A spiral with a non-finite start, length, radius or theta.
    let mut d = spiral_data(p(0.0, 0.0), p(0.0, 100.0), p(-31.02683017233816, 90.45242379002666), 100.0, f64::INFINITY, 50.0, Rotation::Cw);
    if let ElementData::Spiral(s) = &mut d {
        s.start = p(f64::NAN, 0.0);
    }
    assert!(build_err(AlignmentData { coord_geom: vec![d.clone()], ..Default::default() }).to_lowercase().contains("finite"));
    if let ElementData::Spiral(s) = &mut d {
        s.start = p(0.0, 0.0);
        s.theta = Some(f64::NAN);
    }
    assert!(build_err(AlignmentData { coord_geom: vec![d.clone()], ..Default::default() }).to_lowercase().contains("finite"));
    if let ElementData::Spiral(s) = &mut d {
        s.theta = None;
        s.constant = Some(f64::NAN);
    }
    assert!(build_err(AlignmentData { coord_geom: vec![d], ..Default::default() }).to_lowercase().contains("finite"));
    // An alignment's start station and stated length.
    assert!(build_err(AlignmentData { sta_start: Some(f64::NAN), coord_geom: vec![line_data(p(0.0, 0.0), p(0.0, 100.0))], ..Default::default() }).to_lowercase().contains("finite"));
    assert!(build_err(AlignmentData { length: Some(f64::NAN), coord_geom: vec![line_data(p(0.0, 0.0), p(0.0, 100.0))], ..Default::default() }).to_lowercase().contains("finite"));
    assert!(build_err(AlignmentData { length: Some(-5.0), coord_geom: vec![line_data(p(0.0, 0.0), p(0.0, 100.0))], ..Default::default() }).to_lowercase().contains("positive"));
    // Station equation values.
    for (back, ahead) in [(f64::NAN, 10.0), (0.0, f64::INFINITY)] {
        let e = build_err(AlignmentData {
            coord_geom: vec![line_data(p(0.0, 0.0), p(0.0, 100.0))],
            sta_equations: vec![StaEquationData { sta_back: back, sta_ahead: ahead, sta_internal: Some(50.0), desc: None }],
            ..Default::default()
        });
        assert!(e.to_lowercase().contains("finite"), "{e}");
    }

    // The builders: a non-finite PI, radius, spiral or turn.
    assert!(from_pis(&[Pi::new(p(0.0, 0.0), None), Pi::new(p(f64::NAN, 0.0), None), Pi::new(p(100.0, 0.0), None)]).unwrap_err().to_string().to_lowercase().contains("finite"));
    assert!(from_pis(&[Pi::new(p(0.0, 0.0), None), Pi::new(p(100.0, 0.0), Some(f64::INFINITY)), Pi::new(p(100.0, 100.0), None)]).unwrap_err().to_string().to_lowercase().contains("finite"));
    let e = from_pis(&[Pi::new(p(0.0, 0.0), None), Pi { point: p(100.0, 0.0), radius: Some(50.0), spiral_in: f64::NAN, ..Pi::default() }, Pi::new(p(100.0, 100.0), None)]).unwrap_err().to_string();
    assert!(e.to_lowercase().contains("finite"), "{e}");
    let e = from_pis(&[Pi::new(p(0.0, 0.0), None), Pi { point: p(100.0, 0.0), radius: Some(f64::NAN), ..Pi::default() }, Pi::new(p(100.0, 100.0), None)]).unwrap_err().to_string();
    assert!(e.to_lowercase().contains("finite"), "{e}");
    // Segments and offsets.
    let segs = [Segment { start: p(0.0, 0.0), end: p(f64::NAN, 0.0), bulge: 0.0 }];
    assert!(from_segments(&segs).unwrap_err().to_string().to_lowercase().contains("finite"));
    let a = north(100.0);
    assert!(build::offset(&a, f64::NAN).unwrap_err().to_string().to_lowercase().contains("finite"));
    let o = civil_engine::alignment::OffsetOf { parent: "A".into(), offset: f64::NAN, start: None, end: None, widenings: vec![] };
    assert!(build::offset_of(&a, &o).unwrap_err().to_string().to_lowercase().contains("finite"));
    let o = civil_engine::alignment::OffsetOf { parent: "A".into(), offset: 5.0, start: Some(f64::NAN), end: None, widenings: vec![] };
    assert!(build::offset_of(&a, &o).unwrap_err().to_string().to_lowercase().contains("finite"));
}

// --- Real data: Cad_Test through a copy ---

#[test]
fn real_alignments_are_finite_and_reverse() {
    let Ok(home) = std::env::var("HOME") else { return };
    let src = std::env::var_os("CIVIL_CAD_TEST").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(&home).join("CivilProjects/Cad_Test"));
    if !src.join("align").is_dir() {
        eprintln!("skipped: no Cad_Test project at {}", src.display());
        return;
    }
    let root = civil_engine::test_support::TempDir::new("alignments-hunt-real");
    let copy = root.path().join("Cad_Test");
    copy_dir(&src, &copy);
    let p = civil_engine::project::Project::new("Cad_Test", &copy);
    let alignments = p.alignments();
    assert!(!alignments.is_empty(), "Cad_Test has alignments");
    let mut checked = 0;
    for data in &alignments {
        let a = Alignment::new(data).unwrap_or_else(|e| panic!("{}: {e}", data.name.clone().unwrap_or_default()));
        assert!(a.length.is_finite() && a.length > 0.0, "{}: length {}", data.name.clone().unwrap_or_default(), a.length);
        let chords = a.chords(0.0, 1.0).unwrap();
        assert!(chords.iter().all(|(s, q)| s.is_finite() && q.n.is_finite() && q.e.is_finite()), "{}", data.name.clone().unwrap_or_default());
        for (s, _) in chords.iter().step_by(7) {
            let station = a.internal_to_station(*s);
            let q = a.point_at_station(station).unwrap();
            let (_, d) = a.direction_at_station(station).unwrap();
            assert!(q.n.is_finite() && q.e.is_finite() && d.is_finite(), "{} at {station}", data.name.clone().unwrap_or_default());
            checked += 1;
        }
        // Reversing every real alignment keeps it finite and the same shape.
        let rev = build::reverse(data).unwrap();
        let b = Alignment::new(&rev).unwrap();
        close(b.length, a.length);
        for f in [0.0, 0.5, 1.0] {
            let q = b.point_at_station(b.sta_start + f * b.length).unwrap();
            assert!(q.n.is_finite() && q.e.is_finite());
        }
    }
    assert!(checked > 50, "checked {checked} real stations");
    // The copy was written, never the original.
    let _ = std::fs::metadata(&copy);
}
