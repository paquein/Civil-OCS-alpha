// SPDX-License-Identifier: LGPL-2.1-or-later
//! `LineData::dir` and the curve/spiral tangent fields are informational:
//! the engine derives directions from the coordinates. A project file that
//! stored a misread LandXML `dir` therefore builds right again (bug #972:
//! station ticks marched off an imported alignment).

use civil_engine::alignment::data::{CurveData, ElementData, LineData};
use civil_engine::alignment::{Alignment, AlignmentData, Element, Rotation};
use civil_engine::Point;

#[test]
fn a_stored_line_direction_is_ignored() {
    // The line runs east; 0.005 rad is the math angle from east, the value
    // Civil 3D's `dir` holds. Read as an azimuth it pointed the line north.
    let line = LineData {
        name: None,
        desc: None,
        sta_start: None,
        start: Point::new(1000.0, 2000.0),
        end: Point::new(1000.5, 2100.0),
        length: None,
        dir: Some(0.0049999583339583225),
    };
    let a = Alignment::new(&AlignmentData { coord_geom: vec![ElementData::Line(line)], ..Default::default() }).unwrap();
    let Element::Line(l) = &a.elements[0] else { panic!("not a line") };
    assert!((l.direction.to_degrees() - 89.7135).abs() < 1e-3, "direction {}", l.direction.to_degrees());
    let p = a.point_at_station(50.0).unwrap();
    assert!(p.n < 1001.0, "{p:?} is off the line");
}

#[test]
fn stored_curve_tangents_are_ignored() {
    let curve = CurveData {
        name: None,
        desc: None,
        sta_start: None,
        rot: Rotation::Cw,
        start: Point::new(5103.923048454133, 2060.0),
        center: Point::new(5003.923048454133, 2233.2050807568876),
        end: Point::new(5191.861572611315, 2164.8010520917537),
        pi: None,
        crv_type: None,
        length: None,
        delta: None,
        // Math angles from east. Read as azimuths they would turn the curve
        // to 60° and 20° instead of 30° and 70°.
        dir_start: Some(60.0_f64.to_radians()),
        dir_end: Some(20.0_f64.to_radians()),
        chord: None,
        tangent: None,
        mid_ord: None,
        external: None,
    };
    let a = Alignment::new(&AlignmentData { coord_geom: vec![ElementData::Curve(curve)], ..Default::default() }).unwrap();
    let Element::Curve(c) = &a.elements[0] else { panic!("not a curve") };
    assert!((c.dir_start.to_degrees() - 30.0).abs() < 1e-6, "dir_start {}", c.dir_start.to_degrees());
    assert!((c.dir_end.to_degrees() - 70.0).abs() < 1e-6, "dir_end {}", c.dir_end.to_degrees());
    let (_, azimuth) = a.direction_at_station(0.0).unwrap();
    assert!((azimuth.to_degrees() - 30.0).abs() < 1e-6, "azimuth {}", azimuth.to_degrees());
}
