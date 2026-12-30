// SPDX-License-Identifier: LGPL-2.1-or-later
//! Read `tests/fixtures/sample.xml` and check it against Road's golden values.
//! "Main Road" is the `lcl_cw` golden case written out as LandXML.

use civil_engine::alignment::{Alignment, Side};
use civil_engine::Point;
use serde_json::Value;

fn sample() -> civil_landxml::LandXml {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/sample.xml");
    civil_landxml::parse(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn reads_alignments_including_bloss_spirals() {
    let x = sample();
    let names: Vec<_> = x.alignments.iter().map(|a| a.name.as_deref().unwrap()).collect();
    assert_eq!(names, ["Main Road", "Ramp A", "Spiral Road", "Bloss Road"]);
    assert!(x.warnings.is_empty(), "{:?}", x.warnings);
    let bloss = Alignment::new(&x.alignments[3]).unwrap();
    assert!(bloss.elements.iter().any(|e| matches!(e, civil_engine::alignment::Element::Spiral(s) if s.kind == civil_engine::alignment::SpiralKind::Bloss)));

    let ramp = Alignment::new(&x.alignments[1]).unwrap();
    assert_eq!(ramp.station_equations.len(), 1);
    assert_eq!(ramp.sta_end(), 110.0);
}

#[test]
fn main_road_matches_road() {
    let x = sample();
    let a = Alignment::new(&x.alignments[0]).unwrap();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../civil_engine/tests/golden/lcl_cw.json");
    let g: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let f = |v: &Value| v.as_f64().unwrap();
    assert!((a.sta_end() - f(&g["sta_end"])).abs() < 1e-6);
    for p in g["points"].as_array().unwrap() {
        let s = f(&p["station"]);
        let want = Point::new(f(&p["point"][0]), f(&p["point"][1]));
        let got = a.point_at_station(s).unwrap();
        assert!(got.distance(want) < 1e-6, "@{s}: {got:?} vs {want:?}");
        let (_, v) = a.orthogonal_at_station(s, Side::Right).unwrap();
        assert!((v.n - f(&p["left"][0])).abs() < 1e-6 && (v.e - f(&p["left"][1])).abs() < 1e-6);
    }
}

/// "Spiral Road" is the `scs_cw` golden case (spiral, curve, spiral).
#[test]
fn spiral_road_matches_road() {
    let x = sample();
    let a = Alignment::new(&x.alignments[2]).unwrap();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../civil_engine/tests/golden/scs_cw.json");
    let g: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let f = |v: &Value| v.as_f64().unwrap();
    assert_eq!(a.elements.len(), 5);
    assert!((a.sta_end() - f(&g["sta_end"])).abs() < 1e-6);
    for p in g["points"].as_array().unwrap() {
        let s = f(&p["station"]);
        let want = Point::new(f(&p["point"][0]), f(&p["point"][1]));
        let got = a.point_at_station(s).unwrap();
        assert!(got.distance(want) < 1e-6, "@{s}: {got:?} vs {want:?}");
    }
}

#[test]
fn reads_imperial_as_metres() {
    // Converted, not refused (tests/units.rs checks the numbers).
    let xml = r#"<LandXML><Units><Imperial linearUnit="USSurveyFoot"/></Units></LandXML>"#;
    assert!(civil_landxml::parse(xml).unwrap().warnings.iter().any(|w| w.contains("USSurveyFoot")));
}
