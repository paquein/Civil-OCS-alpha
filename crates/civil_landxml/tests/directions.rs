// SPDX-License-Identifier: LGPL-2.1-or-later
//! The `dir`, `dirStart` and `dirEnd` attributes are ignored: real files
//! disagree on their convention (Civil 3D's export writes math angles from
//! east, others write azimuths), and the coordinates fix the geometry. This
//! is bug #972: a Civil 3D line's `dir` was read as an azimuth, so drawn
//! station ticks marched north off an eastbound alignment.

use civil_engine::alignment::{Alignment, Element};
use civil_engine::Point;

const TOL: f64 = 1e-9;

fn doc(coord_geom: &str, length: f64) -> String {
    format!(
        r#"<?xml version="1.0"?>
<LandXML xmlns="http://www.landxml.org/schema/LandXML-1.2" version="1.2">
  <Units><Metric linearUnit="meter" angularUnit="decimal degrees" directionUnit="decimal degrees"/></Units>
  <Alignments><Alignment name="A" length="{length}" staStart="0.">
    <CoordGeom>{coord_geom}</CoordGeom>
  </Alignment></Alignments>
</LandXML>"#
    )
}

fn parse(coord_geom: &str, length: f64) -> Alignment {
    let xml = doc(coord_geom, length);
    let x = civil_landxml::parse(&xml).unwrap();
    Alignment::new(&x.alignments[0]).unwrap()
}

/// A small synthetic eastbound line: (N, E) runs 100 m east, 0.5 m north.
const LINE: &str = "<Line{attrs} staStart=\"0.\" length=\"100.0012499921876\">\
                    <Start>1000.0 2000.0</Start><End>1000.5 2100.0</End></Line>";

fn line_with(attrs: &str) -> Alignment {
    parse(&LINE.replace("{attrs}", attrs), 100.0012499921876)
}

#[test]
fn a_line_direction_comes_from_its_coordinates_not_dir() {
    // Civil 3D's export writes the math angle from east (0.2865°); an
    // azimuth-writing file writes the bearing (89.7135°). Both must build
    // the same line, and the file without `dir` too.
    let variants = ["", " dir=\"0.2864765102770745\"", " dir=\"89.71352348972293\""];
    let azimuth = (100.0_f64).atan2(0.5);
    for attrs in variants {
        let a = line_with(attrs);
        let Element::Line(l) = &a.elements[0] else { panic!("not a line") };
        assert!((l.direction - azimuth).abs() < TOL, "{attrs}: direction {}", l.direction);
        let p = a.point_at_station(50.0).unwrap();
        let want = Point::new(1000.0, 2000.0).polar(azimuth, 50.0);
        assert!((p.n - want.n).abs() < TOL && (p.e - want.e).abs() < TOL, "{attrs}: {p:?} != {want:?}");
        // Read as an azimuth, dir 0.2865° would put the tick ~50 m north.
        assert!(p.n < 1001.0, "{attrs}: {p:?} is off the line");
    }
}

/// A cw curve: Start→Center→End plus `rot` fix it. The file values below are
/// written as math angles from east, the convention that used to be read as
/// an azimuth.
const CURVE: &str = "<Curve rot=\"cw\" crvType=\"arc\" delta=\"40.\" dirStart=\"60.\" dirEnd=\"20.\" \
                     staStart=\"0.\" length=\"139.62634015954612\" radius=\"200.\">\
                     <Start>5103.923048454133 2060.0</Start>\
                     <Center>5003.923048454133 2233.2050807568876</Center>\
                     <End>5191.861572611315 2164.8010520917537</End></Curve>";

#[test]
fn a_curve_tangent_comes_from_its_coordinates_not_dir_start() {
    let a = parse(CURVE, 139.62634015954612);
    let Element::Curve(c) = &a.elements[0] else { panic!("not a curve") };
    assert!((c.dir_start.to_degrees() - 30.0).abs() < 1e-6, "dir_start {}", c.dir_start.to_degrees());
    assert!((c.dir_end.to_degrees() - 70.0).abs() < 1e-6, "dir_end {}", c.dir_end.to_degrees());
    // A station tick at the arc's midpoint sits on the circle, not off it.
    let p = a.point_at_station(c.length / 2.0).unwrap();
    assert!((p.distance(c.center) - c.radius).abs() < 1e-6, "{p:?}");
}
