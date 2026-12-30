// SPDX-License-Identifier: GPL-3.0-or-later
//! A corridor's `curve_frequency` samples curves at their own spacing,
//! tangents keep `frequency` (user, 2026-11-25: "corridors need to add how
//! much sample on curves").

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::corridor::{self, Assembly, CorridorData, Targets};
use civil_engine::profile::{ProfileData, Pvi, Source as ProfileSource};
use civil_engine::Point;

fn road() -> (Alignment, civil_engine::profile::Profile, Assembly) {
    // Two 200 m legs at a right angle with a 60 m radius curve between.
    let g = from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(200.0, 0.0), Some(60.0)), Pi::new(Point::new(200.0, 200.0), None)]).expect("a curved road");
    let a = Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: g, ..Default::default() }).expect("a valid alignment");
    let end = a.sta_end();
    let prof = ProfileData {
        name: "FG".into(),
        alignment: "A".into(),
        desc: None,
        source: ProfileSource::Layout,
        pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(end, 100.0)],
        gaps: vec![],
        offset_of: None,
        superimposed_of: None,
    }
    .profile()
    .expect("a valid profile");
    (a, prof, Assembly::basic("Road", 3.6, -2.0, 1.0, -3.0, 2.0, 4.0))
}

fn corridor(curve_frequency: Option<f64>) -> CorridorData {
    CorridorData {
        name: "C".into(),
        alignment: "A".into(),
        profile: "FG".into(),
        assembly: "Road".into(),
        surface: None,
        start: None,
        end: None,
        frequency: 20.0,
        targets: Vec::new(),
        elevation_targets: Vec::new(),
        regions: Vec::new(),
        slots: Default::default(),
        curve_frequency,
    }
}

/// Section stations inside the curve, and on the tangents.
fn counts(curve_frequency: Option<f64>) -> (usize, usize) {
    let (a, prof, asm) = road();
    let sections = corridor::build(&a, &prof, std::slice::from_ref(&asm), &corridor(curve_frequency), None, &Targets::default()).expect("the corridor builds");
    let g = civil_engine::corridor_region_edit::geometry_stations(&a);
    let pc = g.iter().find(|(_, n)| *n == "PC").expect("a PC").0;
    let pt = g.iter().find(|(_, n)| *n == "PT").expect("a PT").0;
    let inside = |s: f64| s > pc + 1e-6 && s < pt - 1e-6;
    let on_curve = sections.iter().filter(|s| inside(s.station)).count();
    (on_curve, sections.len() - on_curve)
}

#[test]
fn curves_take_their_own_spacing() {
    let (curve_same, tangent_same) = counts(None);
    let (curve_fine, tangent_fine) = counts(Some(2.0));
    assert!(curve_fine > curve_same * 4, "2 m on the curve: {curve_fine} sections vs {curve_same} at 20 m");
    assert_eq!(tangent_fine, tangent_same, "the tangents keep 20 m");
}

#[test]
fn a_curve_frequency_must_be_positive() {
    let (a, prof, asm) = road();
    let e = corridor::build(&a, &prof, std::slice::from_ref(&asm), &corridor(Some(0.0)), None, &Targets::default()).unwrap_err().to_string();
    assert!(e.contains("curve frequency must be positive"), "{e}");
}

#[test]
fn an_old_corridor_file_reads_with_none() {
    let json = serde_json::to_string(&corridor(None)).unwrap();
    assert!(!json.contains("curveFrequency"), "not written when unset: {json}");
    let back: CorridorData = serde_json::from_str(&json).unwrap();
    assert_eq!(back.curve_frequency, None);
    let json = serde_json::to_string(&corridor(Some(5.0))).unwrap();
    assert!(json.contains("\"curveFrequency\":5.0"), "{json}");
}
