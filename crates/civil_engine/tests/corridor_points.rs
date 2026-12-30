// SPDX-License-Identifier: LGPL-2.1-or-later
//! Corridor points (Civil 3D's Create Points → Corridor Points).
use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::corridor::*;
use civil_engine::profile::{ProfileData, Pvi, Source};
use civil_engine::Point;

/// A 100 m road north from 0,0 on a flat 101 m grade, sections every 25 m,
/// no surface (so no daylight): Origin, ETW_L, ETW_R at 0, 25, …, 100.
fn sections() -> Vec<CorridorSection> {
    let a = Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)]).unwrap(), ..Default::default() }).unwrap();
    let prof = ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 101.0), Pvi::new(100.0, 101.0)], gaps: vec![], offset_of: None, superimposed_of: None };
    let asm = Assembly::basic("Road", 3.5, -2.0, 0.0, 0.0, 50.0, 50.0);
    let d = CorridorData { name: "C".into(), alignment: "A".into(), profile: "FG".into(), assembly: "Road".into(), surface: None, start: None, end: None, frequency: 25.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
    build(&a, &prof.profile().unwrap(), &[asm], &d, None, &Targets::default()).unwrap()
}

fn codes(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn code_filter() {
    let secs = sections();
    assert_eq!(secs.len(), 5);
    let pts = corridor_points(&secs, Some(&codes(&["etw_r"])), None, None).unwrap();
    assert_eq!(pts.len(), 5);
    for (k, p) in pts.iter().enumerate() {
        assert_eq!(p.code, "ETW_R");
        assert!((p.station - 25.0 * k as f64).abs() < 1e-9);
        // 3.5 m right of a north line is east; down 2 % across the lane.
        assert!(p.point.distance(Point::new(p.station, 3.5)) < 1e-9, "{:?}", p.point);
        assert!((p.z - 100.93).abs() < 1e-12);
    }
    let two = corridor_points(&secs, Some(&codes(&["ETW_L", "Origin"])), None, None).unwrap();
    assert_eq!(two.len(), 10);
    // Station order, then as the assembly lists its points.
    assert_eq!(two[0].station, 0.0);
    assert_eq!(two[1].station, 0.0);
    let o = two.iter().find(|p| p.code == "Origin").unwrap();
    assert!(o.point.distance(Point::new(0.0, 0.0)) < 1e-9 && (o.z - 101.0).abs() < 1e-12);
    let l = two.iter().find(|p| p.code == "ETW_L").unwrap();
    assert!(l.point.distance(Point::new(0.0, -3.5)) < 1e-9);
}

#[test]
fn all_codes() {
    let secs = sections();
    let pts = corridor_points(&secs, None, None, None).unwrap();
    assert_eq!(pts.len(), secs.iter().map(|s| s.placed.points.len()).sum::<usize>());
    let mut names: Vec<&str> = pts.iter().map(|p| p.code.as_str()).collect();
    names.sort();
    names.dedup();
    assert_eq!(names, ["ETW_L", "ETW_R", "Origin"]);
}

#[test]
fn station_range() {
    let secs = sections();
    let only = |f, t| corridor_points(&secs, Some(&codes(&["Origin"])), f, t).unwrap().iter().map(|p| p.station).collect::<Vec<_>>();
    assert_eq!(only(Some(25.0), Some(75.0)), [25.0, 50.0, 75.0]);
    // Inclusive within 1 mm.
    assert_eq!(only(Some(25.0005), Some(74.9995)), [25.0, 50.0, 75.0]);
    assert_eq!(only(Some(25.01), None), [50.0, 75.0, 100.0]);
    assert_eq!(only(None, Some(30.0)), [0.0, 25.0]);
}

#[test]
fn none_found_and_unknown_code() {
    let secs = sections();
    let e = corridor_points(&secs, Some(&codes(&["Origin"])), Some(10.0), Some(20.0)).unwrap_err().to_string();
    assert!(e.contains("No corridor points") && e.contains("from 10 to 20 (sections run from 0 to 100)"), "{e}");
    let e = corridor_points(&secs, Some(&codes(&["ETW_R", "DL_R", "XX"])), None, None).unwrap_err().to_string();
    // No surface: the daylight points were never placed.
    assert!(e.contains("No code DL_R, XX"), "{e}");
    let have = e.split("codes: ").nth(1).unwrap_or("");
    for c in ["Origin", "ETW_L", "ETW_R"] {
        assert!(have.contains(c), "{e}");
    }
    assert!(!have.contains("DL_"), "{e}");
    assert!(corridor_points(&[], None, None, None).is_err());
    assert!(corridor_points(&secs, Some(&[]), None, None).is_err());
}

/// A target line that starts exactly abeam of the point, parallel to the
/// baseline, is still reached (the offset solver steps off the line's start).
#[test]
fn target_offset_reaches_a_parallel_line_starting_abeam() {
    use civil_engine::corridor::target_offset;
    let line = |e: f64, n0: f64| {
        Alignment::new(&AlignmentData {
            name: Some("T".into()),
            sta_start: Some(0.0),
            coord_geom: from_pis(&[Pi::new(Point::new(n0, e), None), Pi::new(Point::new(100.0, e), None)]).unwrap(),
            ..Default::default()
        })
        .unwrap()
    };
    let (c, right) = (Point::new(0.0, 0.0), Point::new(0.0, 1.0));
    for n0 in [0.0, -10.0] {
        let o = target_offset(c, right, &line(5.0, n0));
        assert!(o.is_some_and(|o| (o - 5.0).abs() < 1e-6), "start {n0}: {o:?}");
    }
}

/// A section line near the corner between two elements of the target (the
/// end of a widening's taper) meets it. The probes of the offset solver lie
/// in the wedge outside the corner, where no element projects, and the lane
/// used to keep its own width within half a metre of the corner (Hunt 34).
#[test]
fn target_offset_is_reached_near_a_corner_of_the_target() {
    use civil_engine::corridor::target_offset;
    // 3.6 m, a 15 m taper to 6 m, then 6 m: corners at n = 35 and n = 50.
    for (far, sign) in [(6.0, 1.0), (1.2, -1.0)] {
        for (pis, name) in [
            (vec![(0.0, 3.6), (35.0, 3.6), (50.0, far), (100.0, far)], "taper out"),
            (vec![(0.0, far), (35.0, far), (50.0, 3.6), (100.0, 3.6)], "taper back"),
        ] {
            let target = Alignment::new(&AlignmentData {
                name: Some("T".into()),
                sta_start: Some(0.0),
                coord_geom: from_pis(&pis.iter().map(|&(n, e)| Pi::new(Point::new(n, e), None)).collect::<Vec<_>>()).unwrap(),
                ..Default::default()
            })
            .unwrap();
            let want_at = |n: f64| {
                let at = |n0: f64, e0: f64, n1: f64, e1: f64| e0 + (e1 - e0) * (n - n0) / (n1 - n0);
                let ((n0, e0), (n1, e1)) = if n <= 35.0 { (pis[0], pis[1]) } else if n <= 50.0 { (pis[1], pis[2]) } else { (pis[2], pis[3]) };
                at(n0, e0, n1, e1)
            };
            for corner in [35.0, 50.0] {
                for d in [-0.9, -0.5, -0.2, -0.05, 0.0, 0.05, 0.2, 0.5, 0.9] {
                    let n = corner + d;
                    let o = target_offset(Point::new(n, 0.0), Point::new(0.0, 1.0), &target).unwrap_or_else(|| panic!("{name} ({sign}): no offset at n {n}"));
                    // the taper's slope makes the crossing a little off the line's own n
                    assert!((o - want_at(n)).abs() < 0.05, "{name} ({sign}): n {n}: {o} want {}", want_at(n));
                }
            }
        }
    }
}
