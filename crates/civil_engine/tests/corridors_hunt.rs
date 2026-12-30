// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunt 14 (#1893): corridor and grading commands at the engine level,
//! on hand-built assemblies (imported PKTs are covered by
//! docs/pkt-corridor-hunt.md). Hand values for widths, slopes, daylight,
//! regions, targets and superelevation; the corridor surface and its volumes
//! on a simple prism; grading on a plane; bad input and no NaN.
//!
//! The command level of the same hunt is `civil_plugin`'s
//! `commands::corridors_hunt`, on a temporary project through a save and a
//! load. Run both:
//!
//! ```text
//! cargo test -p civil_engine --test corridors_hunt
//! cargo test -p civil_plugin --lib commands::corridors_hunt::
//! ```

use std::collections::HashMap;

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::data::{AlignmentData, StaEquationData};
use civil_engine::alignment::Alignment;
use civil_engine::corridor::*;
use civil_engine::grading::{self, Criteria};
use civil_engine::profile::{Profile, ProfileData, Pvi, Source};
use civil_engine::section::SampleLine;
use civil_engine::subassembly::Mark;
use civil_engine::surface::{tin_volume, Tin, TinIndex};
use civil_engine::superelevation::{CurveSuper, SuperelevationSettings};
use civil_engine::Point;

/// Hand values are exact arithmetic; the engine's float maths should stay
/// within this of them (elevations, offsets and volumes of hand shapes).
const EPS: f64 = 1e-9;

fn close(a: f64, b: f64) {
    assert!((a - b).abs() <= EPS, "{a} != {b}");
}

/// A straight road north: station 0 is northing 0, easting 0, so offset +
/// is east.
fn north(len: f64) -> Alignment {
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(len, 0.0), None)];
    Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
}

fn layout(name: &str, alignment: &str, pvis: &[(f64, f64)]) -> Profile {
    ProfileData {
        name: name.into(),
        alignment: alignment.into(),
        desc: None,
        source: Source::Layout,
        pvis: pvis.iter().map(|&(s, z)| Pvi::new(s, z)).collect(),
        gaps: vec![],
        offset_of: None,
        superimposed_of: None,
    }
    .profile()
    .unwrap()
}

fn corridor(assembly: &str, frequency: f64) -> CorridorData {
    CorridorData {
        name: "C".into(),
        alignment: "A".into(),
        profile: "FG".into(),
        assembly: assembly.into(),
        surface: None,
        start: None,
        end: None,
        frequency,
        targets: vec![],
        elevation_targets: vec![],
        regions: vec![],
        slots: Default::default(),
        curve_frequency: None,
    }
}

/// Flat ground at `z`, as the section builder reads it.
fn flat_ground(z: f64) -> impl Fn(&SampleLine) -> Vec<Vec<(f64, f64)>> {
    move |_| vec![vec![(-2000.0, z), (2000.0, z)]]
}

fn pt(name: &str, from: Option<&str>, rule: Rule) -> ComponentPoint {
    ComponentPoint { name: name.into(), from: from.map(str::to_owned), rule, reverse: false, below: false, superelevation: false, shoulder: false, mark: Mark::Always, when: None, values: Vec::new(), auxiliary: false }
}

fn reversed(p: ComponentPoint) -> ComponentPoint {
    ComponentPoint { reverse: true, ..p }
}

fn one_component(side: Side, points: Vec<ComponentPoint>, links: Vec<[String; 2]>) -> Component {
    Component { rme: Vec::new(), also: Vec::new(), link_more_codes: Vec::new(), name: "Hand".into(), side, points, links, link_codes: vec![], link_marks: vec![], shapes: vec![] }
}

fn point_assembly(components: Vec<Component>) -> Assembly {
    Assembly { name: "Hand".into(), components }
}

// --- Rules: hand-built assembly ---

#[test]
fn hand_built_rules_place_exact_points_on_both_sides() {
    let link = |a: &str, b: &str| [a.to_owned(), b.to_owned()];
    let left = Component { rme: Vec::new(), also: Vec::new(), link_more_codes: Vec::new(),
        name: "Left".into(),
        side: Side::Left,
        points: vec![
            pt("A", None, Rule::DeltaXY { dx: 2.0, dy: 1.0 }),
            pt("B", Some("A"), Rule::DeltaXSlope { dx: 3.0, slope: -2.0 }),
            pt("C", Some("B"), Rule::DeltaYSlope { dy: -0.5, slope: -50.0 }),
            pt("D", None, Rule::DeltaXAngle { dx: 2.0, angle: 30.0 }),
            reversed(pt("E", Some("D"), Rule::DeltaXY { dx: 1.0, dy: 0.5 })),
            pt("F", None, Rule::DeltaYAngle { dy: 2.0, angle: 120.0 }),
        ],
        links: vec![link(ORIGIN, "A"), link("A", "B"), link("B", "C")],
        link_codes: vec![Some(TOP_CODE.into()), Some(DATUM_CODE.into()), Some(TOP_CODE.into())],
        link_marks: vec![],
        shapes: vec![],
    };
    let right = Component { rme: Vec::new(), also: Vec::new(), link_more_codes: Vec::new(),
        name: "Right".into(),
        side: Side::Right,
        points: vec![
            pt("G", None, Rule::DeltaXY { dx: 2.0, dy: 1.0 }),
            pt("H", Some("G"), Rule::DistanceAngle { distance: 5.0, angle: 30.0 }),
            pt("I", Some("G"), Rule::DistanceAngle { distance: 5.0, angle: 150.0 }),
            reversed(pt("J", Some("G"), Rule::DeltaXY { dx: 1.0, dy: 0.5 })),
        ],
        links: vec![link(ORIGIN, "G")],
        link_codes: vec![],
        link_marks: vec![],
        shapes: vec![],
    };
    let asm = point_assembly(vec![left, right]);
    asm.validate().unwrap();
    let p = asm.place(None).unwrap();
    let at = |n: &str| p.get(n).unwrap_or_else(|| panic!("{n} is not placed"));
    // Left: x is mirrored, y is the rule's own.
    close(at("A").0, -2.0);
    close(at("A").1, 1.0);
    // "Delta X and Slope": 3 m at -2 % drops 0.06 m.
    close(at("B").0, -5.0);
    close(at("B").1, 0.94);
    // "Delta Y and Slope": -0.5 m at -50 % goes 1 m out.
    close(at("C").0, -6.0);
    close(at("C").1, 0.44);
    // "Delta X and Angle": 2 m at 30° carries 2 tan 30° up.
    close(at("D").0, -2.0);
    close(at("D").1, 2.0 * 30.0_f64.to_radians().tan());
    // Reverse goes back inwards and down from D.
    close(at("E").0, -1.0);
    close(at("E").1, 2.0 * 30.0_f64.to_radians().tan() - 0.5);
    // "Delta Y and Angle": 2 m up at 120° goes 2/tan 120° outwards (negative
    // dx, mirrored by the left side).
    close(at("F").0, -2.0 / 120.0_f64.to_radians().tan());
    close(at("F").1, 2.0);
    // Right: as written.
    close(at("G").0, 2.0);
    close(at("G").1, 1.0);
    close(at("H").0, 2.0 + 5.0 * 30.0_f64.to_radians().cos());
    close(at("H").1, 1.0 + 5.0 * 30.0_f64.to_radians().sin());
    close(at("I").0, 2.0 - 5.0 * 30.0_f64.to_radians().cos());
    close(at("I").1, 1.0 + 5.0 * 30.0_f64.to_radians().sin());
    close(at("J").0, 1.0);
    close(at("J").1, 0.5);
    // Links: the left three with their codes, then the right one, whose
    // component has no code list and so reads as TOP (an older file).
    assert_eq!(p.links.len(), 4);
    assert_eq!(p.link_codes.iter().map(|c| c.as_deref()).collect::<Vec<_>>(), [Some(TOP_CODE), Some(DATUM_CODE), Some(TOP_CODE), Some(TOP_CODE)]);
    assert_eq!(p.points[p.links[0].1].0, "A");
    assert!(p.points.iter().all(|q| q.1.is_finite() && q.2.is_finite()));

    // What validate refuses, with the message naming the reason.
    let bad = |c: &Component| point_assembly(vec![c.clone()]).validate().unwrap_err().to_string();
    let dup = one_component(Side::Right, vec![pt("P", None, Rule::DeltaXY { dx: 1.0, dy: 0.0 }), pt("p", None, Rule::DeltaXY { dx: 1.0, dy: 0.0 })], vec![]);
    let e = bad(&dup);
    assert!(e.contains("used twice"), "{e}");
    let unknown = one_component(Side::Right, vec![pt("P", Some("Q"), Rule::DeltaXY { dx: 1.0, dy: 0.0 })], vec![]);
    let e = bad(&unknown);
    assert!(e.contains("not defined before"), "{e}");
    let right_angle = one_component(Side::Right, vec![pt("P", None, Rule::DeltaXAngle { dx: 1.0, angle: 90.0 })], vec![]);
    let e = bad(&right_angle);
    assert!(e.contains("no point at 90"), "{e}");
    let flat_angle = one_component(Side::Right, vec![pt("P", None, Rule::DeltaYAngle { dy: 1.0, angle: 180.0 })], vec![]);
    let e = bad(&flat_angle);
    assert!(e.contains("no point at 180"), "{e}");
    let zero_slope = one_component(Side::Right, vec![pt("P", None, Rule::DeltaYSlope { dy: 1.0, slope: 0.0 })], vec![]);
    let e = bad(&zero_slope);
    assert!(e.contains("slope can't be 0"), "{e}");
    let bad_link = one_component(Side::Right, vec![pt("P", None, Rule::DeltaXY { dx: 1.0, dy: 0.0 })], vec![[ORIGIN.to_owned(), "Nowhere".into()]]);
    let e = bad(&bad_link);
    assert!(e.contains("unknown point 'Nowhere'"), "{e}");
    let mut bad_codes = one_component(Side::Right, vec![pt("P", None, Rule::DeltaXY { dx: 1.0, dy: 0.0 })], vec![[ORIGIN.to_owned(), "P".into()]]);
    bad_codes.link_codes = vec![Some(TOP_CODE.into()), Some(DATUM_CODE.into())];
    let e = bad(&bad_codes);
    assert!(e.contains("1 links but 2 link codes"), "{e}");
    let mut bad_shape = one_component(Side::Right, vec![pt("P", None, Rule::DeltaXY { dx: 1.0, dy: 0.0 })], vec![]);
    bad_shape.shapes = vec![Shape { name: "S".into(), material: None, points: vec![ORIGIN.into(), "P".into()], look: None }];
    let e = bad(&bad_shape);
    assert!(e.contains("at least three points"), "{e}");
    // A non-finite value would place a NaN or infinite point: validate names
    // the point rather than letting it reach a drawing or a surface.
    let inf = one_component(Side::Right, vec![pt("P", None, Rule::DeltaXSlope { dx: f64::INFINITY, slope: -2.0 })], vec![]);
    let e = bad(&inf);
    assert!(e.contains("Point 'P'") && e.contains("finite"), "{e}");
    let nan = one_component(Side::Right, vec![pt("P", None, Rule::DistanceAngle { distance: f64::NAN, angle: 0.0 })], vec![]);
    let e = bad(&nan);
    assert!(e.contains("finite"), "{e}");
}

// --- Widths, slopes and daylight on hand ground ---

#[test]
fn widths_slopes_and_daylight_are_hand_values() {
    // 3.5 m lanes at -2 %, 1 m shoulders at -4 %, 2:1 cut and 3:1 fill.
    let asm = Assembly::basic("Road", 3.5, -2.0, 1.0, -4.0, 50.0, 100.0 / 3.0);
    asm.validate().unwrap();
    // No ground: the daylight points and their links are left out.
    let p = asm.place(None).unwrap();
    for (name, x, y) in [("ETW_R", 3.5, -0.07), ("EPS_R", 4.5, -0.11), ("ETW_L", -3.5, -0.07), ("EPS_L", -4.5, -0.11)] {
        let (gx, gy) = p.get(name).unwrap();
        close(gx, x);
        close(gy, y);
    }
    assert!(p.get("DL_R").is_none() && p.get("DL_L").is_none());
    assert_eq!(p.links.len(), 4);

    let a = north(100.0);
    let prof = layout("FG", "A", &[(0.0, 100.0), (100.0, 100.0)]);
    let d = corridor("Road", 25.0);
    // Flat ground 1 m below grade: fill from the shoulder at -0.11 down to
    // -1.00, 0.89 m at 1/3 per metre -> 2.67 m out at (7.17, -1).
    let g = flat_ground(99.0);
    let secs = build(&a, &prof, std::slice::from_ref(&asm), &d, Some(&g), &Targets::default()).unwrap();
    assert_eq!(secs.len(), 5);
    for s in &secs {
        let (x, y) = s.placed.get("DL_R").unwrap();
        close(x, 4.5 + 0.89 * 3.0);
        close(y, -1.0);
        // The world point is on the ground: grade 100 + y = 99.
        let i = s.placed.points.iter().position(|q| q.0 == "DL_R").unwrap();
        close(s.world[i].1, 99.0);
        close(s.world[i].0.n, s.station);
        close(s.world[i].0.e, 4.5 + 0.89 * 3.0);
        let (lx, ly) = s.placed.get("DL_L").unwrap();
        close(lx, -(4.5 + 0.89 * 3.0));
        close(ly, -1.0);
    }

    // Flat ground 0.5 m above grade: cut from -0.11 up to +0.50, 0.61 m at
    // 1/2 per metre -> 1.22 m out at (5.72, +0.5).
    let g = flat_ground(100.5);
    let s = section_at(&a, &prof, &asm, 50.0, Some(&g), &Targets::default()).unwrap().unwrap();
    let (x, y) = s.placed.get("DL_R").unwrap();
    close(x, 4.5 + 0.61 * 2.0);
    close(y, 0.5);

    // A ground at 10 % across the offsets: each daylight lands where the
    // fill slope meets it, at different distances left and right.
    let g = |_: &SampleLine| vec![vec![(-2000.0, 99.0 - 200.0), (2000.0, 99.0 + 200.0)]];
    let s = section_at(&a, &prof, &asm, 50.0, Some(&g), &Targets::default()).unwrap().unwrap();
    // Right: 99.89 - d/3 = 99 + 0.1 (4.5 + d) -> d = 0.44 / (1/3 + 0.1).
    let d = 0.44 / (1.0 / 3.0 + 0.1);
    let (x, y) = s.placed.get("DL_R").unwrap();
    close(x, 4.5 + d);
    close(y, 99.0 + 0.1 * (4.5 + d) - 100.0);
    // Left: 99.89 - d/3 = 99 - 0.1 (4.5 + d) -> d = 1.34 / (1/3 - 0.1).
    let d = 1.34 / (1.0 / 3.0 - 0.1);
    let (x, y) = s.placed.get("DL_L").unwrap();
    close(x, -(4.5 + d));
    close(y, 99.0 - 0.1 * (4.5 + d) - 100.0);
    assert!(s.placed.points.iter().all(|q| q.1.is_finite() && q.2.is_finite()));
}

#[test]
fn daylight_edges_are_finite_and_omitted_cleanly() {
    let asm = Assembly::basic("Road", 3.5, -2.0, 1.0, -4.0, 50.0, 100.0 / 3.0);
    let a = north(100.0);
    let prof = layout("FG", "A", &[(0.0, 100.0), (100.0, 100.0)]);
    // Ground exactly at the shoulder: zero-length daylights on it.
    let g = flat_ground(99.89);
    let s = section_at(&a, &prof, &asm, 50.0, Some(&g), &Targets::default()).unwrap().unwrap();
    close(s.placed.get("DL_R").unwrap().0, 4.5);
    close(s.placed.get("DL_R").unwrap().1, -0.11);
    assert!(s.world.iter().all(|w| w.1.is_finite() && w.0.n.is_finite() && w.0.e.is_finite()));
    // Ground that falls away faster than the fill slope: no daylight at
    // all, so the points and their links are left out rather than made
    // infinite. (Ground z = 99 - 0.5x; at the right shoulder it is 96.75,
    // and it drops 0.5 m/m while the fill drops 1/3 m/m.)
    let g = |_: &SampleLine| vec![vec![(-2000.0, 99.0 + 1000.0), (2000.0, 99.0 - 1000.0)]];
    let s = section_at(&a, &prof, &asm, 50.0, Some(&g), &Targets::default()).unwrap().unwrap();
    assert!(s.placed.get("DL_L").is_none() && s.placed.get("DL_R").is_none());
    assert!(s.placed.points.iter().all(|q| q.1.is_finite() && q.2.is_finite()));
    assert_eq!(s.placed.links.len(), 4);
    // A ground that ends before the daylight: no point, no NaN.
    let g = |_: &SampleLine| vec![vec![(-4.0, 99.0), (4.0, 99.0)]];
    let s = section_at(&a, &prof, &asm, 50.0, Some(&g), &Targets::default()).unwrap().unwrap();
    assert!(s.placed.get("DL_L").is_none() && s.placed.get("DL_R").is_none());
    assert!(s.placed.points.iter().all(|q| q.1.is_finite() && q.2.is_finite()));
}

// --- Regions and gaps ---

#[test]
fn regions_hand_stations_widths_and_gaps() {
    let a = north(200.0);
    let prof = layout("FG", "A", &[(0.0, 100.0), (200.0, 100.0)]);
    let narrow = Assembly::basic("Narrow", 3.0, -2.0, 0.0, 0.0, 50.0, 50.0);
    let wide = Assembly::basic("Wide", 5.0, -2.0, 0.0, 0.0, 50.0, 50.0);
    let mut d = corridor("Narrow", 20.0);
    d.set_region(&a, 40.0, 100.0, Some("Wide"), Some(25.0)).unwrap();
    d.set_region(&a, 100.0, 120.0, None, None).unwrap();
    assert_eq!(
        d.regions.iter().map(|r| (r.start, r.end, r.assembly.as_str(), r.frequency)).collect::<Vec<_>>(),
        [(0.0, 40.0, "Narrow", None), (40.0, 100.0, "Wide", Some(25.0)), (120.0, 200.0, "Narrow", None)]
    );
    assert_eq!(d.assembly_names(), ["Narrow", "Wide"]);
    assert_eq!(d.assembly_at(&a, 40.0).as_deref(), Some("Wide"));
    assert_eq!(d.assembly_at(&a, 100.0).as_deref(), Some("Wide"));
    assert_eq!(d.assembly_at(&a, 110.0), None);
    assert_eq!(d.assembly_at(&a, 120.0).as_deref(), Some("Narrow"));

    let secs = build(&a, &prof, &[narrow, wide], &d, None, &Targets::default()).unwrap();
    let stations: Vec<f64> = secs.iter().map(|s| s.station).collect();
    // Region 1 every 20 m; region 2 every 25 m; the join at 40 is the later
    // region's section; then the gap; then 20 m again.
    assert_eq!(stations, [0.0, 20.0, 40.0, 50.0, 75.0, 100.0, 120.0, 140.0, 160.0, 180.0, 200.0]);
    for s in &secs {
        let want = if (40.0..=100.0).contains(&s.station) { 5.0 } else { 3.0 };
        close(s.placed.get("ETW_R").unwrap().0, want);
        assert_eq!(s.gap_before, s.station == 120.0);
    }
    // Feature lines break at the gap; the top surface has none there.
    let fl = feature_lines(&secs);
    let etw = &fl.iter().find(|f| f.0 == "ETW_R").unwrap().1;
    assert_eq!(etw.iter().map(|r| r.len()).collect::<Vec<_>>(), [6, 5]);
    let top = surface(&secs).unwrap();
    assert!(top.elevation_at(Point::new(110.0, 0.0)).is_none());
    assert!(top.elevation_at(Point::new(60.0, 0.0)).is_some());

    // A region stored in displayed stations past a station equation builds
    // at the internal stations Road maps them to.
    let mut data = AlignmentData {
        name: Some("A".into()),
        sta_start: Some(0.0),
        coord_geom: from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(200.0, 0.0), None)]).unwrap(),
        ..Default::default()
    };
    data.sta_equations = vec![StaEquationData { sta_back: 50.0, sta_ahead: 150.0, sta_internal: Some(50.0), desc: None }];
    let eq = Alignment::new(&data).unwrap();
    let fg = layout("FG", "A", &[(0.0, 100.0), (200.0, 100.0)]);
    let mut de = corridor("Narrow", 20.0);
    de.regions = vec![Region { start: 150.0, end: 200.0, assembly: "Narrow".into(), frequency: None, slots: Default::default(), overrides: Vec::new() }];
    let secs = build(&eq, &fg, std::slice::from_ref(&Assembly::basic("Narrow", 3.0, -2.0, 0.0, 0.0, 50.0, 50.0)), &de, None, &Targets::default()).unwrap();
    assert_eq!(secs.iter().map(|s| s.station).collect::<Vec<_>>(), [150.0, 160.0, 180.0, 200.0]);
    // Displayed 150 is internal 50, so the built sections run northing 50-100.
    assert_eq!(secs.first().unwrap().world[0].0.n, 50.0);
    assert_eq!(secs.last().unwrap().world[0].0.n, 100.0);

    // A corridor file round-trips its regions and targets exactly.
    let mut d = corridor("Narrow", 20.0);
    d.targets = vec![Target { point: "ETW_R".into(), alignment: "E".into() }];
    d.elevation_targets = vec![ElevationTarget { point: "ETW_L".into(), alignment: "E".into(), profile: "EP".into() }];
    d.set_region(&a, 40.0, 100.0, Some("Wide"), Some(25.0)).unwrap();
    let text = serde_json::to_string(&d).unwrap();
    assert_eq!(serde_json::from_str::<CorridorData>(&text).unwrap(), d);
}

// --- Targets ---

#[test]
fn width_and_elevation_targets_are_hand_values() {
    let a = north(100.0);
    let prof = layout("FG", "A", &[(0.0, 50.0), (100.0, 50.0)]);
    // The edge follows an alignment 4 m east, from northing 0 to 50 only,
    // with a 1 % profile from 50 m at its start.
    let edge = Alignment::new(&AlignmentData {
        name: Some("Edge".into()),
        sta_start: Some(0.0),
        coord_geom: from_pis(&[Pi::new(Point::new(0.0, 4.0), None), Pi::new(Point::new(50.0, 4.0), None)]).unwrap(),
        ..Default::default()
    })
    .unwrap();
    let ep = layout("EP", "Edge", &[(0.0, 50.0), (50.0, 50.5)]);
    let asm = Assembly::basic("Road", 3.5, -2.0, 0.0, 0.0, 50.0, 50.0);
    let d = corridor("Road", 20.0);
    let t = Targets { width: vec![("ETW_R".into(), &edge)], elevation: vec![("ETW_R".into(), &edge, &ep)], ..Default::default() };
    let secs = build(&a, &prof, std::slice::from_ref(&asm), &d, None, &t).unwrap();
    for s in &secs {
        let (x, y) = s.placed.get("ETW_R").unwrap();
        if s.station <= 50.0 {
            // The width target reaches 4 m; the elevation target is 1 % of
            // the edge station, which is the road station here.
            close(x, 4.0);
            close(y, 0.01 * s.station);
        } else {
            // Past the target's end (with the 0.1 m slack): as designed.
            close(x, 3.5);
            close(y, -0.07);
        }
            // The left side is untouched by the right side's target.
        close(s.placed.get("ETW_L").unwrap().0, -3.5);
        close(s.placed.get("ETW_L").unwrap().1, -0.07);
    }
    // A "Delta Y and Slope" point's width comes from its own dy and slope,
    // so a width target cannot move it; an elevation target keeps the slope
    // and its width follows.
    let dy = one_component(Side::Right, vec![pt("P", None, Rule::DeltaYSlope { dy: -1.0, slope: -50.0 })], vec![]);
    let asm = point_assembly(vec![dy]);
    let p = asm.place_targeted(None, &HashMap::from([("P".to_owned(), 4.0)]), &HashMap::new()).unwrap();
    let (x, y) = p.get("P").unwrap();
    close(x, 2.0);
    close(y, -1.0);
    let p = asm.place_targeted(None, &HashMap::new(), &HashMap::from([("P".to_owned(), -3.0)])).unwrap();
    let (x, y) = p.get("P").unwrap();
    close(x, 6.0);
    close(y, -3.0);
    // A daylight ignores an elevation target.
    let day = one_component(Side::Right, vec![pt("P", None, Rule::SlopeToSurface { cut: 50.0, fill: 50.0 })], vec![]);
    let asm = point_assembly(vec![day]);
    let g = |x: f64| Some(-1.0 + 0.0 * x);
    let p = asm.place_targeted(Some(&g), &HashMap::new(), &HashMap::from([("P".to_owned(), 5.0)])).unwrap();
    let (x, y) = p.get("P").unwrap();
    close(x, 2.0);
    close(y, -1.0);
}

// --- Superelevation ---

#[test]
fn superelevation_lanes_and_shoulders_are_hand_values() {
    let road = north(200.0);
    let prof = layout("FG", "A", &[(0.0, 100.0), (200.0, 100.0)]);
    // A hand superelevation table: 2 % normal crown, 4 % design e, full
    // super from station 30 to 70.
    let super_c = CurveSuper {
        start: 0.0,
        end: 100.0,
        side: civil_engine::alignment::Side::Right,
        radius: 300.0,
        e_design: 4.0,
        begin_normal_crown: 0.0,
        level_crown: 10.0,
        reverse_crown: 20.0,
        begin_full_super: 30.0,
        end_full_super: 70.0,
        reverse_crown_out: 80.0,
        level_crown_out: 90.0,
        end_normal_crown: 100.0,
        direct_entry: false,
        direct_exit: false,
        overridden: [false; 9],
    };
    let curves = vec![super_c];
    let s = SuperelevationSettings::default();
    let asm = Assembly::basic("Road", 3.5, -2.0, 1.0, -4.0, 50.0, 50.0);
    let d = corridor("Road", 10.0);
    let t = Targets { superelevation: Some((&curves, &s)), ..Default::default() };
    let secs = build(&road, &prof, std::slice::from_ref(&asm), &d, None, &t).unwrap();
    let at = |st: f64| secs.iter().find(|x| (x.station - st).abs() < 1e-9).unwrap();
    // Full super (4 %) on the right curve's outside (left): the left edge
    // is 3.5 × 0.04 up, the right edge the same down.
    let x = at(50.0);
    close(x.placed.get("ETW_L").unwrap().1, 0.14);
    close(x.placed.get("ETW_R").unwrap().1, -0.14);
    // Shoulders: the high shoulder's 4 % lane is 8 % from its -4 % slope,
    // at the limit but not over it, so neither rolls.
    close(x.placed.get("EPS_L").unwrap().1, 0.14 - 0.04);
    close(x.placed.get("EPS_R").unwrap().1, -0.14 - 0.04);
    // Normal crown at the start: both edges at -2 %.
    let x = at(0.0);
    close(x.placed.get("ETW_L").unwrap().1, -0.07);
    close(x.placed.get("ETW_R").unwrap().1, -0.07);
    // Level crown: the outside edge is at grade.
    let x = at(10.0);
    close(x.placed.get("ETW_L").unwrap().1, 0.0);
    close(x.placed.get("ETW_R").unwrap().1, -0.07);
    // An elevation target wins over the lane's superelevation.
    let t = Targets { elevation: vec![("ETW_R".into(), &road, &prof)], superelevation: Some((&curves, &s)), ..Default::default() };
    let x = section_at(&road, &prof, &asm, 50.0, None, &t).unwrap().unwrap();
    close(x.placed.get("ETW_R").unwrap().1, 0.0);
    // Without superelevation the same section is at normal crown.
    let x = section_at(&road, &prof, &asm, 50.0, None, &Targets::default()).unwrap().unwrap();
    close(x.placed.get("ETW_L").unwrap().1, -0.07);

    // A 6 % table with an 8 % rollover limit rolls the high shoulder to
    // 6 − 8 = −2 % and puts the low shoulder at the lane's −6 %.
    let mut c6 = curves[0].clone();
    c6.e_design = 6.0;
    let curves6 = vec![c6];
    let t = Targets { superelevation: Some((&curves6, &s)), ..Default::default() };
    let x = section_at(&road, &prof, &asm, 50.0, None, &t).unwrap().unwrap();
    close(x.placed.get("ETW_L").unwrap().1, 0.21);
    close(x.placed.get("EPS_L").unwrap().1, 0.21 - 0.02);
    close(x.placed.get("ETW_R").unwrap().1, -0.21);
    close(x.placed.get("EPS_R").unwrap().1, -0.21 - 0.06);
}

// --- The corridor surface and volumes on a simple prism ---

/// A flat TIN at `z` over a rectangle wide enough for the prism.
fn flat_tin(n0: f64, n1: f64, e0: f64, e1: f64, z: f64) -> Tin {
    let pts = [(n0, e0), (n0, e1), (n1, e0), (n1, e1)].iter().map(|&(n, e)| (Point::new(n, e), z)).collect::<Vec<_>>();
    Tin::build(&pts, &[], 1e9, 180.0).unwrap().0
}

#[test]
fn corridor_surface_and_volumes_on_a_prism() {
    // 3.5 m lanes at -2 %, 1 m shoulders at -4 %, 0.3 m of pavement, on a
    // flat grade. No daylight: the top surface is a prism 100 m long.
    let asm = Assembly::basic_with_depth("Road", 3.5, -2.0, 1.0, -4.0, 50.0, 50.0, 0.3);
    let a = north(100.0);
    let prof = layout("FG", "A", &[(0.0, 100.0), (100.0, 100.0)]);
    let d = corridor("Road", 25.0);
    let secs = build(&a, &prof, std::slice::from_ref(&asm), &d, None, &Targets::default()).unwrap();
    assert_eq!(secs.len(), 5);
    assert_eq!(secs[0].placed.points.len(), 9, "the origin, ETW, EPS, ETWB and PB per side");
    // Hand section: offsets -4.5, -3.5, 0, 3.5, 4.5 at -0.11, -0.07, 0.00,
    // -0.07, -0.11 above grade.
    let top_line = top_line(&secs[0]);
    let want = [(-4.5, 99.89), (-3.5, 99.93), (0.0, 100.0), (3.5, 99.93), (4.5, 99.89)];
    assert_eq!(top_line.len(), want.len());
    for (got, want) in top_line.iter().zip(want) {
        close(got.0, want.0);
        close(got.1, want.1);
    }
    let tin = surface(&secs).unwrap();
    assert!(tin.vertices.iter().all(|v| v.iter().all(|c| c.is_finite())));
    close(tin.elevation_at(Point::new(50.0, 0.0)).unwrap(), 100.0);
    close(tin.elevation_at(Point::new(50.0, 3.5)).unwrap(), 99.93);
    close(tin.elevation_at(Point::new(50.0, 4.5)).unwrap(), 99.89);
    // The cross-section's area above ground 1 m below grade: 4.5..3.5 is
    // 0.91 × 1; 3.5..0 and 0..-3.5 are 0.965 × 3.5 each; -3.5..-4.5 is
    // 0.91 × 1 -> 8.575 m²; over 100 m that is 857.5 m³ (a prism).
    let ground = flat_tin(-10.0, 110.0, -10.0, 10.0, 99.0);
    let (cut, fill, area) = tin_volume(&ground, &tin);
    close(cut, 0.0);
    close(fill, 8.575 * 100.0);
    close(area, 9.0 * 100.0);
    // The datum surface is the pavement bottom, 0.3 m under the lanes: the
    // volume between the top and the datum is both lanes' pavement,
    // 2 × 3.5 × 0.3 × 100 = 210 m³.
    let datum = code_surface(&secs, DATUM_CODE).unwrap();
    let dline = code_line(&secs[0], "datum");
    let want = [(-3.5, 99.63), (0.0, 99.7), (3.5, 99.63)];
    assert_eq!(dline.len(), want.len(), "{dline:?}");
    for (got, want) in dline.iter().zip(want) {
        close(got.0, want.0);
        close(got.1, want.1);
    }
    let (cut, fill, area) = tin_volume(&datum, &tin);
    close(cut, 0.0);
    close(fill, 2.0 * 3.5 * 0.3 * 100.0);
    close(area, 2.0 * 3.5 * 100.0);
    // Material quantities agree: one material, 210 m³ at the end.
    let q = quantities(&secs.iter().map(|s| (s.station, s.placed.material_areas())).collect::<Vec<_>>());
    assert_eq!(q.materials, ["Pavement"]);
    close(q.rows.last().unwrap().cumulative[0], 210.0);
    assert!(datum.vertices.iter().all(|v| v.iter().all(|c| c.is_finite())));
}

// --- Grading on a plane ---

fn square(z: f64) -> Vec<[f64; 3]> {
    vec![[-20.0, -20.0, z], [-20.0, 20.0, z], [20.0, 20.0, z], [20.0, -20.0, z]]
}

/// A plane z = `z0` + `grade` × northing over ±100 m.
fn plane_tin(grade: f64, z0: f64) -> Tin {
    let pts = [(-100.0, -100.0), (-100.0, 100.0), (100.0, -100.0), (100.0, 100.0)]
        .iter()
        .map(|&(n, e)| (Point::new(n, e), z0 + grade * n))
        .collect::<Vec<_>>();
    Tin::build(&pts, &[], 1e9, 180.0).unwrap().0
}

/// A square pad's fill (or cut) against flat ground `depth` away: the pad
/// top, four side strips and four corner fans of `ceil(90/fan)` triangular
/// wedges each. Returns (volume, plan area).
fn square_hand(side: f64, depth: f64, ratio: f64, fan_deg: f64) -> (f64, f64) {
    let d = depth * ratio;
    let wedges = (90.0 / fan_deg).ceil();
    let wedge = 0.5 * d * d * fan_deg.to_radians().sin();
    let area = side * side + 4.0 * side * d + 4.0 * wedges * wedge;
    let pad = side * side * depth;
    let strips = 4.0 * side * d * depth / 2.0;
    let corners = 4.0 * wedges * wedge * depth / 3.0;
    (pad + strips + corners, area)
}

#[test]
fn grading_on_a_plane_matches_hand_values() {
    // A 40 m square pad at 100 on flat ground at 98, 2:1 fill: every
    // daylight is exactly 4 m out, and the volume is the hand prism: pad,
    // four side strips and four six-wedge corner fans.
    let c = Criteria::default(); // 2:1 cut and fill, step 5, reach 100, fan 15°
    let foot = square(100.0);
    let g = grading::build_with(&foot, &c, &|_| Some(98.0)).unwrap();
    assert!(g.warnings.is_empty(), "{:?}", g.warnings);
    assert_eq!(g.projections.len(), 4 * 7 + 4 * 7, "four fans of seven rays and four sides of seven interior rays");
    assert!(g.projections.iter().all(|p| p.outcome == grading::Outcome::Daylight));
    for p in &g.projections {
        close(p.length, 4.0);
        close(p.end[2], 98.0);
    }
    let (fill, area) = square_hand(40.0, 2.0, 2.0, 15.0);
    let ground = flat_tin(-100.0, 100.0, -100.0, 100.0, 98.0);
    let (cut, fill_got, area_got) = grading::volumes(&g, &ground);
    close(cut, 0.0);
    close(fill_got, fill);
    close(area_got, area);
    // Inside the footprint the pad top; halfway down a side the slope's
    // hand elevation; nothing past the daylight.
    let idx = TinIndex::new(&g.tin);
    close(idx.elevation_at(Point::new(0.0, 0.0)).unwrap(), 100.0);
    close(idx.elevation_at(Point::new(0.0, 22.0)).unwrap(), 99.0);
    close(idx.elevation_at(Point::new(0.0, 24.0)).unwrap(), 98.0);
    assert!(idx.elevation_at(Point::new(0.0, 25.0)).is_none());
    // A 90° fan angle makes each corner one triangle; the formula follows.
    let g90 = grading::build_with(&foot, &Criteria { fan_angle: 90.0, ..c }, &|_| Some(98.0)).unwrap();
    assert_eq!(g90.projections.len(), 4 * 2 + 4 * 7);
    let (fill90, area90) = square_hand(40.0, 2.0, 2.0, 90.0);
    let (_, f90, a90) = grading::volumes(&g90, &ground);
    close(f90, fill90);
    close(a90, area90);
    // A pad 2 m below the ground is the same shape in cut.
    let g = grading::build_with(&square(96.0), &c, &|_| Some(98.0)).unwrap();
    let (cut, fill, _) = grading::volumes(&g, &ground);
    close(cut, fill_got);
    close(fill, 0.0);
    // A footprint sloping into and out of flat ground: it is antisymmetric
    // about the ground (z = 99 + 0.1 n), so cut = fill, every point is
    // finite and the daylight crosses the ground where the footprint does.
    let sloped: Vec<[f64; 3]> = square(0.0).iter().map(|p| [p[0], p[1], 99.0 + 0.1 * p[0]]).collect();
    let g = grading::build_with(&sloped, &c, &|_| Some(99.0)).unwrap();
    let flat = flat_tin(-100.0, 100.0, -100.0, 100.0, 99.0);
    let (cut, fill, area) = grading::volumes(&g, &flat);
    assert!((cut - fill).abs() <= 1e-6 * (cut + fill), "cut {cut}, fill {fill}");
    assert!(area > 1600.0 && area.is_finite(), "{area}");
    assert!(g.tin.vertices.iter().all(|v| v.iter().all(|c| c.is_finite())));
    // The pad is above the ground where n > 0 (fill) and below it where
    // n < 0 (cut), so every ray's side follows its start's northing; on the
    // n = 0 line the pad is on the ground and the daylight has no length.
    for p in &g.projections {
        let n = p.ray.start[0];
        if n > 1e-9 {
            assert_eq!(p.side, Some(grading::Side::Fill), "{p:?}");
            close(p.length, 2.0 * 0.1 * n);
        } else if n < -1e-9 {
            assert_eq!(p.side, Some(grading::Side::Cut), "{p:?}");
            close(p.length, -2.0 * 0.1 * n);
        } else {
            close(p.length, 0.0);
        }
    }
}

#[test]
fn grading_raise_and_balance_are_hand_values() {
    let c = Criteria::default();
    let ground = flat_tin(-100.0, 100.0, -100.0, 100.0, 98.0);
    // Raising the pad 1 m widens every daylight to 6 m; the hand prism grows
    // as the formula says.
    let g = grading::build_with(&grading::offset_footprint(&square(100.0), 1.0), &c, &|_| Some(98.0)).unwrap();
    let (fill, area) = square_hand(40.0, 3.0, 2.0, 15.0);
    let (_, fill_got, area_got) = grading::volumes(&g, &ground);
    close(fill_got, fill);
    close(area_got, area);
    for p in &g.projections {
        close(p.length, 6.0);
    }
    // Balance on a plane: the square straddles n = 0 on a 10 % plane, so
    // cut = fill where the pad's elevation is the ground's at its centre.
    let plane = plane_tin(0.1, 98.0);
    // The bisection stops at 0.1 mm, and cut - fill moves by about the
    // daylight area per metre of offset, so allow that much.
    let near = |a: f64, b: f64| assert!((a - b).abs() <= 1e-4 * (a + b).max(1.0), "{a} != {b}");
    let b = grading::balance(&square(98.0), &c, &plane, 1.0, 100.0).unwrap();
    assert!(b.dz.abs() < 1e-4, "dz {}", b.dz);
    near(b.cut, b.fill);
    assert!(b.cut > 0.0);
    // One metre high, balance is one metre lower: dz = -1.
    let b = grading::balance(&square(99.0), &c, &plane, 1.0, 100.0).unwrap();
    assert!((b.dz + 1.0).abs() < 1e-4, "dz {}", b.dz);
    near(b.cut, b.fill);
    // With a factor the balance is cut = 2 × fill: the pad goes lower.
    let b = grading::balance(&square(99.0), &c, &plane, 2.0, 100.0).unwrap();
    assert!(b.dz < -1.0 - 1e-3, "dz {}", b.dz);
    near(b.cut, 2.0 * b.fill);
}

// --- Bad input and no NaN ---

#[test]
fn bad_corridors_are_refused_with_a_reason() {
    let a = north(100.0);
    let prof = layout("FG", "A", &[(0.0, 100.0), (100.0, 100.0)]);
    let asm = Assembly::basic("Road", 3.5, -2.0, 0.0, 0.0, 50.0, 50.0);
    let ok = corridor("Road", 25.0);
    let built = |d: &CorridorData, asms: &[Assembly]| build(&a, &prof, asms, d, None, &Targets::default()).map(|s| s.len()).map_err(|e| e.0);
    // A frequency of zero, below zero, NaN or infinity is refused, not a
    // hang or an empty corridor.
    for f in [0.0, -10.0, f64::NAN, f64::INFINITY] {
        let e = built(&corridor("Road", f), std::slice::from_ref(&asm)).unwrap_err();
        assert!(e.contains("frequency") || e.contains("Increment"), "f={f}: {e}");
    }
    // An unknown assembly.
    let mut d = ok.clone();
    d.assembly = "Nowhere".into();
    assert!(built(&d, std::slice::from_ref(&asm)).unwrap_err().contains("No assembly 'Nowhere'"));
    // A region past the end of the alignment's geometry.
    let mut d = ok.clone();
    d.regions = vec![Region { start: 0.0, end: 150.0, assembly: "Road".into(), frequency: None, slots: Default::default(), overrides: Vec::new() }];
    assert!(built(&d, std::slice::from_ref(&asm)).unwrap_err().contains("past the end of the alignment's geometry"));
    // A region that starts after it ends.
    let mut d = ok.clone();
    d.regions = vec![Region { start: 80.0, end: 20.0, assembly: "Road".into(), frequency: None, slots: Default::default(), overrides: Vec::new() }];
    assert!(built(&d, std::slice::from_ref(&asm)).is_err());
    // A profile that covers none of the corridor.
    let later = layout("FG", "A", &[(200.0, 100.0), (300.0, 100.0)]);
    let e = build(&a, &later, std::slice::from_ref(&asm), &ok, None, &Targets::default()).map(|_| ()).unwrap_err().0;
    assert!(e.contains("covers none"), "{e}");
    // A region in a station equation's gap.
    let mut data = AlignmentData {
        name: Some("A".into()),
        sta_start: Some(0.0),
        coord_geom: from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)]).unwrap(),
        ..Default::default()
    };
    data.sta_equations = vec![StaEquationData { sta_back: 50.0, sta_ahead: 150.0, sta_internal: Some(50.0), desc: None }];
    let eq = Alignment::new(&data).unwrap();
    let mut dg = corridor("Road", 25.0);
    dg.start = Some(100.0); // in the gap (0+050 becomes 0+150)
    let e = build(&eq, &prof, std::slice::from_ref(&asm), &dg, None, &Targets::default()).map(|_| ()).unwrap_err().0;
    assert!(e.contains("gap of a station equation"), "{e}");
    // A non-finite assembly value is refused before it can reach a drawing
    // or a surface (validate is what the build calls first).
    let mut bad = asm.clone();
    bad.components[0].points[0].rule = Rule::DeltaXSlope { dx: f64::INFINITY, slope: -2.0 };
    let e = bad.validate().unwrap_err().0;
    assert!(e.contains("finite"), "{e}");
    let e = built(&ok, std::slice::from_ref(&bad)).unwrap_err();
    assert!(e.contains("finite"), "{e}");
}

#[test]
fn bad_gradings_are_refused_and_never_nan() {
    let c = Criteria::default();
    // The footprint checks.
    let e = grading::build_with(&[[0.0, 0.0, 1.0], [1.0, 0.0, 1.0]], &c, &|_| Some(0.0)).unwrap_err().0;
    assert!(e.contains("at least three points"), "{e}");
    let e = grading::build_with(&[[0.0, 0.0, 1.0], [1.0, 1.0, 1.0], [2.0, 2.0, 1.0]], &c, &|_| Some(0.0)).unwrap_err().0;
    assert!(e.contains("no area"), "{e}");
    let e = grading::build_with(&[[0.0, 0.0, 1.0], [f64::NAN, 1.0, 1.0], [1.0, 1.0, 1.0]], &c, &|_| Some(0.0)).unwrap_err().0;
    assert!(e.contains("without coordinates"), "{e}");
    // The criteria checks.
    for (bad, want) in [
        (Criteria { cut: 0.0, ..c }, "cut and fill slopes"),
        (Criteria { step: -1.0, ..c }, "projection spacing"),
        (Criteria { max_dist: f64::NAN, ..c }, "maximum distance"),
        (Criteria { fan_angle: 0.0, ..c }, "corner fan angle"),
    ] {
        let e = grading::build_with(&square(100.0), &bad, &|_| Some(98.0)).unwrap_err().0;
        assert!(e.contains(want), "{e}");
    }
    // No ground anywhere: every projection starts off the surface, so the
    // surface is the footprint alone, with a warning on every ray; nothing
    // is NaN and the volume against a ground is finite.
    let g = grading::build_with(&square(100.0), &c, &|_| None).unwrap();
    assert_eq!(g.warnings.len(), g.projections.len());
    assert!(g.projections.iter().all(|p| p.outcome == grading::Outcome::StartOffSurface && p.length == 0.0));
    assert!(g.tin.vertices.iter().all(|v| v.iter().all(|c| c.is_finite())));
    // Ground that never meets the slopes: warnings, a bounded surface, and
    // every point finite (the volume is short, as the warning says).
    let g = grading::build_with(&square(100.0), &Criteria { max_dist: 3.0, ..c }, &|_| Some(90.0)).unwrap();
    assert!(!g.warnings.is_empty());
    assert!(g.tin.vertices.iter().all(|v| v.iter().all(|c| c.is_finite())));
    let (cut, fill, area) = grading::volumes(&g, &flat_tin(-100.0, 100.0, -100.0, 100.0, 90.0));
    assert!([cut, fill, area].iter().all(|x| x.is_finite()));
    // A balance factor of zero or a non-finite one is refused; a pad with no
    // balance within the reach says so.
    let ground = flat_tin(-100.0, 100.0, -100.0, 100.0, 98.0);
    assert!(grading::balance(&square(100.0), &c, &ground, 0.0, 100.0).is_err());
    assert!(grading::balance(&square(100.0), &c, &ground, f64::NAN, 100.0).is_err());
    let e = grading::balance(&square(100.0), &c, &ground, 1.0, 0.5).unwrap_err().0;
    assert!(e.contains("no balance"), "{e}");
}

// --- Extra probes: partial ground, a prism with daylights, an arc target ---

#[test]
fn a_corridor_whose_ground_ends_midway_keeps_a_finite_surface() {
    // The ground runs only to station 60: beyond it the daylights fail and
    // those points are left out, but the corridor and its top surface still
    // build across the whole line, with no NaN.
    let asm = Assembly::basic("Road", 3.5, -2.0, 1.0, -4.0, 50.0, 100.0 / 3.0);
    let a = north(100.0);
    let prof = layout("FG", "A", &[(0.0, 100.0), (100.0, 100.0)]);
    let d = corridor("Road", 25.0);
    let g = |l: &SampleLine| if l.station <= 60.0 { vec![vec![(-2000.0, 99.0), (2000.0, 99.0)]] } else { Vec::new() };
    let secs = build(&a, &prof, std::slice::from_ref(&asm), &d, Some(&g), &Targets::default()).unwrap();
    assert_eq!(secs.len(), 5);
    assert!(secs[0].placed.get("DL_R").is_some());
    assert!(secs[4].placed.get("DL_R").is_none(), "no ground at station 100");
    assert!(secs.iter().flat_map(|s| s.world.iter()).all(|w| w.1.is_finite() && w.0.n.is_finite() && w.0.e.is_finite()));
    let top = surface(&secs).unwrap();
    assert!(top.vertices.iter().all(|v| v.iter().all(|c| c.is_finite())));
    // Where the ground is, the top reaches the daylight; past its end the top
    // ends at the shoulders (offset 4.5).
    assert!(top.elevation_at(Point::new(50.0, 7.0)).is_some());
    assert!(top.elevation_at(Point::new(90.0, 4.4)).is_some());
    assert!(top.elevation_at(Point::new(90.0, 4.6)).is_none());
}

#[test]
fn a_prism_with_daylights_has_the_hand_volume() {
    // The same prism, now with the ground 1 m below grade: each side adds a
    // 2.67 m fill strip whose mean height is 0.445 m. The section's area is
    // 8.575 + 2 × 2.67 × 0.445 = 10.9513 m², so 1095.13 m³ over 100 m.
    let asm = Assembly::basic("Road", 3.5, -2.0, 1.0, -4.0, 50.0, 100.0 / 3.0);
    let a = north(100.0);
    let prof = layout("FG", "A", &[(0.0, 100.0), (100.0, 100.0)]);
    let d = corridor("Road", 25.0);
    let g = flat_ground(99.0);
    let secs = build(&a, &prof, std::slice::from_ref(&asm), &d, Some(&g), &Targets::default()).unwrap();
    let tin = surface(&secs).unwrap();
    let ground = flat_tin(-10.0, 110.0, -10.0, 10.0, 99.0);
    let (cut, fill, area) = tin_volume(&ground, &tin);
    let strip = 0.89 * 3.0;
    let want = (8.575 + 2.0 * strip * 0.445) * 100.0;
    assert!(cut.abs() < 1e-9);
    close(fill, want);
    close(area, (9.0 + 2.0 * strip) * 100.0);
    // The daylight vertices of the surface are on the ground.
    let on = tin.vertices.iter().filter(|v| (v[2] - 99.0).abs() < 1e-9).count();
    assert!(on >= 2, "the daylight line is on the ground: {on}");
}

#[test]
fn a_width_target_on_an_arc_is_hand_values() {
    // The target alignment is a 90° arc of R 100 about (100, 0): from the
    // road's start (0, 0) to (100, 100). At station s the section line crosses
    // the circle at e = sqrt(100² - (100 - s)²); past station 100 the line
    // misses the arc and the point is as designed.
    use civil_engine::alignment::data::{CurveData, ElementData};
    let rot = civil_engine::alignment::Rotation::Ccw;
    let arc = Alignment::new(&AlignmentData {
        name: Some("Arc".into()),
        sta_start: Some(0.0),
        coord_geom: vec![ElementData::Curve(CurveData {
            name: None,
            desc: None,
            sta_start: None,
            rot,
            start: Point::new(0.0, 0.0),
            center: Point::new(100.0, 0.0),
            end: Point::new(100.0, 100.0),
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
        })],
        ..Default::default()
    })
    .unwrap();
    assert!((arc.length - 100.0 * std::f64::consts::FRAC_PI_2).abs() < 1e-9, "length {}", arc.length);
    let a = north(200.0);
    let prof = layout("FG", "A", &[(0.0, 50.0), (200.0, 50.0)]);
    let asm = Assembly::basic("Road", 3.5, -2.0, 0.0, 0.0, 50.0, 50.0);
    let d = corridor("Road", 25.0);
    let t = Targets { width: vec![("ETW_R".into(), &arc)], ..Default::default() };
    let secs = build(&a, &prof, std::slice::from_ref(&asm), &d, None, &t).unwrap();
    for s in &secs {
        let x = s.placed.get("ETW_R").unwrap().0;
        if s.station <= 100.0 {
            let want = (100.0_f64.powi(2) - (100.0 - s.station).powi(2)).sqrt();
            // The secant search converges to the crossing within its own
            // station tolerance; 1e-6 is far tighter than the 1 mm scale.
            assert!((x - want).abs() < 1e-6, "{}: {x} != {want}", s.station);
        } else {
            assert!((x - 3.5).abs() < 1e-9, "{}: the section line misses the arc: {x}", s.station);
        }
    }
}
