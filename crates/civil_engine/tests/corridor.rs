// SPDX-License-Identifier: LGPL-2.1-or-later
use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::corridor::*;
use civil_engine::profile::{ProfileData, Pvi, Source};
use civil_engine::section::{sections, SampleLine};
use civil_engine::subassembly::Mark;
use civil_engine::surface::Tin;
use civil_engine::Point;
use serde_json::Value;

fn one_point(rule: Rule, side: Side, reverse: bool) -> Assembly {
    Assembly { name: "A".into(), components: vec![Component { rme: Vec::new(), also: Vec::new(), link_more_codes: Vec::new(), name: "C".into(), side, points: vec![ComponentPoint { name: "P".into(), from: None, rule, reverse, below: false, superelevation: false, shoulder: false, mark: Default::default(), when: None, values: Vec::new(), auxiliary: false }], links: vec![], link_codes: vec![], link_marks: vec![], shapes: vec![] }] }
}

#[test]
fn rules_match_road() {
    let g: Value = serde_json::from_str(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/component.json")).unwrap()).unwrap();
    for c in g.as_array().unwrap() {
        let a = |k: &str| c["args"][k].as_f64().unwrap_or(0.0);
        let rule = match c["rule"].as_str().unwrap() {
            "Delta X and Delta Y" => Rule::DeltaXY { dx: a("DeltaX"), dy: a("DeltaY") },
            "Delta X and Angle" => Rule::DeltaXAngle { dx: a("DeltaX"), angle: a("Angle") },
            "Delta Y and Angle" => Rule::DeltaYAngle { dy: a("DeltaY"), angle: a("Angle") },
            "Delta X and Slope" => Rule::DeltaXSlope { dx: a("DeltaX"), slope: a("Slope") },
            "Delta Y and Slope" => Rule::DeltaYSlope { dy: a("DeltaY"), slope: a("Slope") },
            "Distance and Angle" => Rule::DistanceAngle { distance: a("Distance"), angle: a("Angle") },
            r => panic!("{r}"),
        };
        let side = if c["side"] == "Left" { Side::Left } else { Side::Right };
        let p = one_point(rule, side, c["reverse"].as_bool().unwrap()).place(None).unwrap().get("P").unwrap();
        let want = (c["point"][0].as_f64().unwrap(), c["point"][1].as_f64().unwrap());
        assert!((p.0 - want.0).abs() < 1e-9 && (p.1 - want.1).abs() < 1e-9, "{c}: {p:?}");
    }
    assert!(one_point(Rule::DeltaXAngle { dx: 1.0, angle: 90.0 }, Side::Right, false).validate().is_err());
}

#[test]
fn daylight_in_cut_and_fill() {
    let asm = Assembly::basic("Road", 3.5, -2.0, 1.0, -4.0, 50.0, 33.0);
    asm.validate().unwrap();
    // Ground 1 m above grade on the right (cut), 2 m below on the left (fill).
    let ground = |x: f64| Some(if x >= 0.0 { 1.0 } else { -2.0 });
    let p = asm.place(Some(&ground)).unwrap();
    // The side state a drainage command reads: left is in fill, right in cut.
    assert_eq!(p.sides, [Some(true), Some(false)]);
    let (ex, ey) = p.get("EPS_R").unwrap();
    assert!((ex - 4.5).abs() < 1e-12 && (ey - (-0.07 - 0.04)).abs() < 1e-12);
    let (dx, dy) = p.get("DL_R").unwrap();
    assert!((dy - 1.0).abs() < 1e-9 && ((dy - ey) / (dx - ex) - 0.5).abs() < 1e-9);
    let (lx, ly) = p.get("DL_L").unwrap();
    let (sx, sy) = p.get("EPS_L").unwrap();
    assert!((ly + 2.0).abs() < 1e-9 && ((ly - sy) / (sx - lx) + 0.33).abs() < 1e-9, "{lx} {ly}");
    assert_eq!(p.links.len(), 6);
    // No surface: the daylight points and their lines are left out, and the
    // sides have no state.
    let p = asm.place(None).unwrap();
    assert!(p.get("DL_L").is_none() && p.links.len() == 4);
    assert_eq!(p.sides, [None, None]);
}

#[test]
fn corridor_on_a_plane() {
    // Ground falls 1 % to the east; the road runs north, on a flat grade 1 m above it at the centre.
    let mut pts = Vec::new();
    for i in 0..=30 {
        for j in 0..=30 {
            let (n, e) = (i as f64 * 10.0 - 50.0, j as f64 * 10.0 - 150.0);
            pts.push((Point::new(n, e), 100.0 - 0.01 * e));
        }
    }
    let tin = Tin::build(&pts, &[], 500.0, 180.0).unwrap().0;
    let a = Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(200.0, 0.0), None)]).unwrap(), ..Default::default() }).unwrap();
    let prof = ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 101.0), Pvi::new(200.0, 101.0)], gaps: vec![], offset_of: None, superimposed_of: None };
    let asm = Assembly::basic("Road", 3.5, -2.0, 0.0, 0.0, 50.0, 50.0);
    let d = CorridorData { name: "C".into(), alignment: "A".into(), profile: "FG".into(), assembly: "Road".into(), surface: Some("EG".into()), start: None, end: None, frequency: 25.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
    let g = |l: &SampleLine| sections(std::slice::from_ref(l), &[("EG", &tin)]).remove(0).remove(0).1;
    let secs = build(&a, &prof.profile().unwrap(), &[asm], &d, Some(&g), &Targets::default()).unwrap();
    assert_eq!(secs.len(), 9);
    for s in &secs {
        let (x, y) = s.placed.get("DL_R").unwrap();
        // Fill on both sides at 1:2 down to the ground plane.
        assert!((s.grade + y - (100.0 - 0.01 * x)).abs() < 1e-6, "{x} {y}");
        let i = s.placed.points.iter().position(|p| p.0 == "ETW_R").unwrap();
        assert!(s.world[i].0.distance(Point::new(s.station, 3.5)) < 1e-9 && (s.world[i].1 - 100.93).abs() < 1e-12);
    }
    let fl = feature_lines(&secs);
    assert_eq!(fl.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["Origin", "ETW_L", "DL_L", "ETW_R", "DL_R"]);
    assert!(fl.iter().all(|f| f.1.len() == 1 && f.1[0].len() == 9));
    assert_eq!(top_line(&secs[0]).len(), 5);
    // The corridor surface: the lanes' cross slope, nothing past the daylight.
    let top = surface(&secs).unwrap();
    assert!((top.elevation_at(Point::new(110.0, 0.0)).unwrap() - 101.0).abs() < 1e-9);
    assert!((top.elevation_at(Point::new(110.0, 1.75)).unwrap() - (101.0 - 0.035)).abs() < 1e-9);
    assert!((top.elevation_at(Point::new(110.0, -2.0)).unwrap() - (101.0 - 0.04)).abs() < 1e-9);
    let (dx, _) = secs[0].placed.get("DL_R").unwrap();
    assert!(top.elevation_at(Point::new(110.0, dx + 0.5)).is_none());
    assert!(top.elevation_at(Point::new(110.0, dx - 0.5)).is_some());
}

#[test]
fn corridor_sides_feed_the_drainage_section_cuts() {
    // Ground slopes 5 % down to the east through grade 101, so the road's
    // left (west) side is in cut and its right in fill at every station.
    let mut pts = Vec::new();
    for i in 0..=30 {
        for j in 0..=30 {
            let (n, e) = (i as f64 * 10.0 - 50.0, j as f64 * 10.0 - 150.0);
            pts.push((Point::new(n, e), 101.0 - 0.05 * e));
        }
    }
    let tin = Tin::build(&pts, &[], 500.0, 180.0).unwrap().0;
    let a = Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(200.0, 0.0), None)]).unwrap(), ..Default::default() }).unwrap();
    let prof = ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 101.0), Pvi::new(200.0, 101.0)], gaps: vec![], offset_of: None, superimposed_of: None };
    let asm = Assembly::basic("Road", 3.5, -2.0, 0.0, 0.0, 50.0, 50.0);
    let d = CorridorData { name: "C".into(), alignment: "A".into(), profile: "FG".into(), assembly: "Road".into(), surface: Some("EG".into()), start: None, end: None, frequency: 50.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
    let g = |l: &SampleLine| sections(std::slice::from_ref(l), &[("EG", &tin)]).remove(0).remove(0).1;
    let secs = build(&a, &prof.profile().unwrap(), &[asm], &d, Some(&g), &Targets::default()).unwrap();
    let cuts = civil_engine::drainage::section_cuts(&secs);
    assert_eq!(cuts.len(), secs.len());
    assert!(cuts.iter().all(|c| c.left && !c.right), "{cuts:?}");
    // Without a ground the sides are unknown, and neither counts as cut.
    let secs = build(&a, &prof.profile().unwrap(), &[Assembly::basic("Road", 3.5, -2.0, 0.0, 0.0, 50.0, 50.0)], &d, None, &Targets::default()).unwrap();
    let cuts = civil_engine::drainage::section_cuts(&secs);
    assert!(cuts.iter().all(|c| !c.left && !c.right), "{cuts:?}");
}

#[test]
fn lane_widening_to_a_target() {
    // A road north along e = 0; the right edge follows a line from e = 3.5 at n = 0 to e = 7.5 at n = 200.
    let road = Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(200.0, 0.0), None)]).unwrap(), ..Default::default() }).unwrap();
    let edge = Alignment::new(&AlignmentData { name: Some("E".into()), sta_start: Some(0.0), coord_geom: from_pis(&[Pi::new(Point::new(-10.0, 3.3), None), Pi::new(Point::new(210.0, 7.7), None)]).unwrap(), ..Default::default() }).unwrap();
    let prof = ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 50.0), Pvi::new(200.0, 50.0)], gaps: vec![], offset_of: None, superimposed_of: None };
    let asm = Assembly::basic("Road", 3.5, -2.0, 0.0, 0.0, 50.0, 50.0);
    let d = CorridorData { name: "C".into(), alignment: "A".into(), profile: "FG".into(), assembly: "Road".into(), surface: None, start: None, end: None, frequency: 50.0, targets: vec![Target { point: "ETW_R".into(), alignment: "E".into() }], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
    let secs = build(&road, &prof.profile().unwrap(), &[asm], &d, None, &Targets { width: vec![("ETW_R".into(), &edge)], elevation: vec![], ..Default::default() }).unwrap();
    for s in &secs {
        let want = 3.5 + 4.0 * s.station / 200.0;
        let (x, y) = s.placed.get("ETW_R").unwrap();
        assert!((x - want).abs() < 1e-7 && (y + 0.02 * want).abs() < 1e-9, "{}: {x}", s.station);
        // The left lane is untouched.
        assert!((s.placed.get("ETW_L").unwrap().0 + 3.5).abs() < 1e-12);
    }
}

/// Feature-line runs keep the station of every point, in baseline order,
/// and split where the corridor has a gap. `feature_lines` still gives the
/// same plan points, without the stations.
#[test]
fn feature_line_runs_keep_stations_and_split_at_gaps() {
    let a = Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(200.0, 0.0), None)]).unwrap(), ..Default::default() }).unwrap();
    let prof = ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 101.0), Pvi::new(200.0, 101.0)], gaps: vec![], offset_of: None, superimposed_of: None };
    let asm = Assembly::basic("Road", 3.5, -2.0, 0.0, 0.0, 50.0, 50.0);
    let d = CorridorData {
        name: "C".into(),
        alignment: "A".into(),
        profile: "FG".into(),
        assembly: "Road".into(),
        surface: None,
        start: None,
        end: None,
        frequency: 25.0,
        targets: vec![],
        elevation_targets: vec![],
        // Two regions 50 m apart: the feature lines run 0–50 and 100–150.
        regions: vec![
            Region { start: 0.0, end: 50.0, assembly: "Road".into(), frequency: None, slots: Default::default(), overrides: Vec::new() },
            Region { start: 100.0, end: 150.0, assembly: "Road".into(), frequency: None, slots: Default::default(), overrides: Vec::new() },
        ],
        slots: Default::default(),
        curve_frequency: None,
    };
    let secs = build(&a, &prof.profile().unwrap(), &[asm], &d, None, &Targets::default()).unwrap();
    assert_eq!(secs.iter().map(|s| s.station).collect::<Vec<_>>(), [0.0, 25.0, 50.0, 100.0, 125.0, 150.0]);
    let all = feature_line_runs(&secs);
    let (_, runs) = all.iter().find(|(n, _)| n == "ETW_R").unwrap();
    assert_eq!(runs.len(), 2, "one run each side of the gap");
    assert_eq!(runs[0].stations, [0.0, 25.0, 50.0]);
    assert_eq!(runs[1].stations, [100.0, 125.0, 150.0]);
    assert!((runs[0].length() - 50.0).abs() < 1e-9);
    assert!((runs[1].length() - 50.0).abs() < 1e-9);
    // The right lane: 3.5 m east of the baseline, at the section's grade
    // less 2% cross slope (101.00 − 0.07).
    assert!(runs[1].points[0].0.distance(Point::new(100.0, 3.5)) < 1e-9);
    assert!((runs[1].points[0].1 - 100.93).abs() < 1e-9);
    // The older accessor gives exactly the same points.
    let plain = feature_lines(&secs);
    let (_, pruns) = plain.iter().find(|(n, _)| n == "ETW_R").unwrap();
    assert_eq!(pruns.len(), 2);
    assert_eq!(pruns[0], runs[0].points);
    assert_eq!(pruns[1], runs[1].points);
}

/// A code placed at one station is a one-point run in
/// `feature_line_runs` (so a caller can refuse it), while `feature_lines`
/// still drops it as before.
#[test]
fn a_single_station_is_a_one_point_run() {
    let sec = CorridorSection {
        station: 0.0,
        grade: 10.0,
        placed: Placed { rme: Vec::new(), missed: Vec::new(), also: Vec::new(), link_more_codes: Vec::new(), points: vec![("P".into(), 0.0, 0.0)], links: vec![], link_codes: vec![], below: vec![false], sides: [None, None], shapes: vec![], shape_info: vec![] },
        world: vec![(Point::new(0.0, 0.0), 10.0)],
        gap_before: false,
    };
    let runs = feature_line_runs(std::slice::from_ref(&sec));
    assert_eq!(runs.len(), 1);
    assert_eq!((runs[0].0.as_str(), runs[0].1.len()), ("P", 1));
    assert_eq!(runs[0].1[0].stations, [0.0]);
    assert_eq!(runs[0].1[0].points, [(Point::new(0.0, 0.0), 10.0)]);
    assert!((runs[0].1[0].length() - 0.0).abs() < 1e-12);
    assert!(feature_lines(&[sec]).is_empty(), "a one-point run is not a feature line");
}

fn line(name: &str, a: Point, b: Point) -> Alignment {
    Alignment::new(&AlignmentData { name: Some(name.into()), sta_start: Some(0.0), coord_geom: from_pis(&[Pi::new(a, None), Pi::new(b, None)]).unwrap(), ..Default::default() }).unwrap()
}

fn layout(name: &str, alignment: &str, pvis: &[(f64, f64)]) -> civil_engine::profile::Profile {
    ProfileData { name: name.into(), alignment: alignment.into(), desc: None, source: Source::Layout, pvis: pvis.iter().map(|&(s, z)| Pvi::new(s, z)).collect(), gaps: vec![], offset_of: None, superimposed_of: None }.profile().unwrap()
}

#[test]
fn edge_of_lane_to_a_profile() {
    // A flat road north along e = 0; the right edge's elevation follows a
    // profile on a parallel alignment at e = 3.5 that starts at n = -10.
    let road = line("A", Point::new(0.0, 0.0), Point::new(200.0, 0.0));
    let edge = line("E", Point::new(-10.0, 3.5), Point::new(210.0, 3.5));
    let fg = layout("FG", "A", &[(0.0, 50.0), (200.0, 50.0)]);
    let edge_fg = layout("EP", "E", &[(0.0, 50.0), (220.0, 52.2)]);
    let asm = Assembly::basic("Road", 3.5, -2.0, 0.0, 0.0, 50.0, 50.0);
    let d = CorridorData { name: "C".into(), alignment: "A".into(), profile: "FG".into(), assembly: "Road".into(), surface: None, start: None, end: None, frequency: 50.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
    let t = Targets { width: vec![], elevation: vec![("ETW_R".into(), &edge, &edge_fg)], ..Default::default() };
    let secs = build(&road, &fg, &[asm.clone()], &d, None, &t).unwrap();
    assert_eq!(secs.len(), 5);
    for s in &secs {
        let want = 0.01 * (s.station + 10.0);
        let (x, y) = s.placed.get("ETW_R").unwrap();
        assert!((x - 3.5).abs() < 1e-9 && (y - want).abs() < 1e-7, "{}: {x} {y}", s.station);
        assert!((s.placed.get("ETW_L").unwrap().1 + 0.07).abs() < 1e-12);
    }
}

#[test]
fn width_and_elevation_targets_together() {
    // The widening edge of `lane_widening_to_a_target`, with a profile on it.
    let road = line("A", Point::new(0.0, 0.0), Point::new(200.0, 0.0));
    let edge = line("E", Point::new(-10.0, 3.3), Point::new(210.0, 7.7));
    let fg = layout("FG", "A", &[(0.0, 50.0), (200.0, 50.0)]);
    let edge_fg = layout("EP", "E", &[(0.0, 49.0), (500.0, 49.0)]);
    let asm = Assembly::basic("Road", 3.5, -2.0, 3.0, -4.0, 50.0, 50.0);
    let d = CorridorData { name: "C".into(), alignment: "A".into(), profile: "FG".into(), assembly: "Road".into(), surface: None, start: None, end: None, frequency: 50.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
    let t = Targets { width: vec![("ETW_R".into(), &edge)], elevation: vec![("ETW_R".into(), &edge, &edge_fg)], ..Default::default() };
    for s in build(&road, &fg, std::slice::from_ref(&asm), &d, None, &t).unwrap() {
        let w = 3.5 + 4.0 * s.station / 200.0;
        let (x, y) = s.placed.get("ETW_R").unwrap();
        assert!((x - w).abs() < 1e-7 && (y + 1.0).abs() < 1e-9, "{}: {x} {y}", s.station);
        // The shoulder hangs off the moved edge with its own slope.
        let (xs, ys) = s.placed.get("EPS_R").unwrap();
        assert!((xs - w - 3.0).abs() < 1e-7 && (ys + 1.12).abs() < 1e-9);
    }
}

#[test]
fn elevation_target_keeps_delta_y_slope() {
    // A "Delta Y and Slope" point keeps its slope; its width follows.
    let asm = one_point(Rule::DeltaYSlope { dy: -1.0, slope: -50.0 }, Side::Left, false);
    let p = asm.place_targeted(None, &Default::default(), &[("P".to_owned(), -3.0)].into()).unwrap();
    let (x, y) = p.get("P").unwrap();
    assert!((x + 6.0).abs() < 1e-12 && (y + 3.0).abs() < 1e-12, "{x} {y}");
    // A daylight ignores it.
    let asm = one_point(Rule::SlopeToSurface { cut: 50.0, fill: 50.0 }, Side::Right, false);
    let g = |x: f64| Some(-1.0 - x * 0.1);
    let p = asm.place_targeted(Some(&g), &Default::default(), &[("P".to_owned(), 5.0)].into()).unwrap();
    let (x, y) = p.get("P").unwrap();
    assert!((x - 2.5).abs() < 1e-9 && (y + 1.25).abs() < 1e-9, "{x} {y}");
}

#[test]
fn regions_split_and_gap() {
    let road = line("A", Point::new(0.0, 0.0), Point::new(200.0, 0.0));
    let fg = layout("FG", "A", &[(0.0, 50.0), (200.0, 50.0)]);
    let narrow = Assembly::basic("Narrow", 3.0, -2.0, 0.0, 0.0, 50.0, 50.0);
    let wide = Assembly::basic("Wide", 4.0, -2.0, 0.0, 0.0, 50.0, 50.0);
    let mut d = CorridorData { name: "C".into(), alignment: "A".into(), profile: "FG".into(), assembly: "Narrow".into(), surface: None, start: None, end: None, frequency: 20.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
    // Wide from 60 to 120, every 10 m; nothing from 160 to 180.
    d.set_region(&road, 60.0, 120.0, Some("Wide"), Some(10.0)).unwrap();
    d.set_region(&road, 160.0, 180.0, None, None).unwrap();
    let r: Vec<_> = d.regions.iter().map(|r| (r.start, r.end, r.assembly.as_str())).collect();
    assert_eq!(r, [(0.0, 60.0, "Narrow"), (60.0, 120.0, "Wide"), (120.0, 160.0, "Narrow"), (180.0, 200.0, "Narrow")]);
    assert_eq!(d.assembly_names(), ["Narrow", "Wide"]);
    assert_eq!(d.assembly_at(&road, 60.0).as_deref(), Some("Wide"));
    assert_eq!(d.assembly_at(&road, 120.0).as_deref(), Some("Narrow"));
    assert_eq!(d.assembly_at(&road, 170.0), None);

    let secs = build(&road, &fg, &[narrow, wide], &d, None, &Targets::default()).unwrap();
    let st: Vec<f64> = secs.iter().map(|s| s.station).collect();
    assert_eq!(st, [0.0, 20.0, 40.0, 60.0, 70.0, 80.0, 90.0, 100.0, 110.0, 120.0, 140.0, 160.0, 180.0, 200.0]);
    for s in &secs {
        let w = if (60.0..120.0).contains(&s.station) { 4.0 } else { 3.0 };
        assert_eq!(s.placed.get("ETW_R").unwrap().0, w, "{}", s.station);
        assert_eq!(s.gap_before, s.station == 180.0);
    }
    // Feature lines break at the gap; the surface leaves it out.
    let fl = feature_lines(&secs);
    let etw = &fl.iter().find(|f| f.0 == "ETW_R").unwrap().1;
    assert_eq!(etw.iter().map(|r| r.len()).collect::<Vec<_>>(), [12, 2]);
    let top = surface(&secs).unwrap();
    assert!(top.elevation_at(Point::new(150.0, 0.0)).is_some());
    assert!(top.elevation_at(Point::new(170.0, 0.0)).is_none());
    assert!(top.elevation_at(Point::new(190.0, 0.0)).is_some());

    // Overwriting part of a region, and errors.
    d.set_region(&road, 100.0, 140.0, Some("Narrow"), None).unwrap();
    let r: Vec<_> = d.regions.iter().map(|r| (r.start, r.end, r.assembly.as_str())).collect();
    assert_eq!(r, [(0.0, 60.0, "Narrow"), (60.0, 100.0, "Wide"), (100.0, 140.0, "Narrow"), (140.0, 160.0, "Narrow"), (180.0, 200.0, "Narrow")]);
    assert!(d.set_region(&road, 50.0, 40.0, Some("Wide"), None).is_err());
    assert!(d.set_region(&road, 300.0, 400.0, Some("Wide"), None).is_err());
    assert!(d.set_region(&road, 0.0, 200.0, None, None).is_err());
}

#[test]
fn pavement_shapes_and_quantities() {
    // 3.5 m lanes at -2 %, 0.3 m deep: each lane is a parallelogram of 3.5 × 0.3.
    let asm = Assembly::basic_with_depth("Road", 3.5, -2.0, 1.5, -4.0, 50.0, 33.0, 0.3);
    let p = asm.place(None).unwrap();
    assert_eq!(p.shapes.len(), 2);
    let areas = p.material_areas();
    assert_eq!(areas.len(), 1);
    assert_eq!(areas[0].0, "Pavement");
    assert!((areas[0].1 - 2.0 * 3.5 * 0.3).abs() < 1e-12);
    assert!((polygon_area(&[(0.0, 0.0), (0.0, 1.0), (2.0, 1.0)]) - 1.0).abs() < 1e-12);

    // The bottom points stay out of the top line and the corridor surface.
    let road = line("A", Point::new(0.0, 0.0), Point::new(100.0, 0.0));
    let fg = layout("FG", "A", &[(0.0, 50.0), (100.0, 50.0)]);
    let d = CorridorData { name: "C".into(), alignment: "A".into(), profile: "FG".into(), assembly: "Road".into(), surface: None, start: None, end: None, frequency: 25.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
    let secs = build(&road, &fg, std::slice::from_ref(&asm), &d, None, &Targets::default()).unwrap();
    let top = top_line(&secs[0]);
    assert_eq!(top.len(), 5);
    assert!(top.iter().all(|&(_, z)| z > 49.8), "{top:?}");
    // The datum runs along the pavement bottom, then the shoulders.
    let datum = datum_line(&secs[0]);
    let want = [(-5.0, 50.0 - 0.07 - 0.06), (-3.5, 49.63), (0.0, 49.7), (3.5, 49.63), (5.0, 49.87)];
    assert_eq!(datum.len(), want.len());
    for (d, w) in datum.iter().zip(want) {
        assert!((d.0 - w.0).abs() < 1e-9 && (d.1 - w.1).abs() < 1e-9, "{datum:?}");
    }
    let tin = surface(&secs).unwrap();
    assert!(tin.vertices.iter().all(|v| v[2] > 49.8));
    // Shapes survive in the built sections; 2.1 m² over 100 m is 210 m³.
    let q = quantities(&secs.iter().map(|s| (s.station, s.placed.material_areas())).collect::<Vec<_>>());
    assert_eq!(q.materials, ["Pavement"]);
    assert!((q.rows.last().unwrap().cumulative[0] - 210.0).abs() < 1e-9);

    // A material that appears part way: zero area before it.
    let q = quantities(&[(0.0, vec![("A".into(), 1.0)]), (10.0, vec![("A".into(), 1.0), ("B".into(), 2.0)]), (20.0, vec![("B".into(), 2.0)])]);
    assert_eq!(q.materials, ["A", "B"]);
    let last = q.rows.last().unwrap();
    assert_eq!(last.cumulative, [10.0 + 5.0, 10.0 + 20.0]);

    // A shape through an unknown point is refused.
    let mut bad = asm.clone();
    bad.components[0].shapes[0].points[1] = "Nowhere".into();
    assert!(bad.validate().is_err());
}

/// Link codes name corridor surfaces (Q5): each section has a line per
/// code, and the corridor has one surface per code. The built-in road's
/// pavement bottom is the Datum link; its top and shoulders are TOP.
#[test]
fn link_codes_make_section_lines_and_one_surface_each() {
    let asm = Assembly::basic_with_depth("Road", 3.5, -2.0, 1.5, -4.0, 50.0, 33.0, 0.3);
    let road = line("A", Point::new(0.0, 0.0), Point::new(100.0, 0.0));
    let fg = layout("FG", "A", &[(0.0, 50.0), (100.0, 50.0)]);
    let d = CorridorData { name: "C".into(), alignment: "A".into(), profile: "FG".into(), assembly: "Road".into(), surface: None, start: None, end: None, frequency: 25.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
    let secs = build(&road, &fg, std::slice::from_ref(&asm), &d, None, &Targets::default()).unwrap();

    assert_eq!(link_codes(&secs), ["TOP", "DATUM"]);
    // The top code's line is the top line; codes match ignoring case.
    assert_eq!(code_line(&secs[0], "top"), top_line(&secs[0]));
    let datum = code_line(&secs[0], "datum");
    let want = [(-3.5, 49.63), (0.0, 49.7), (3.5, 49.63)];
    assert_eq!(datum.len(), want.len(), "{datum:?}");
    for (d, w) in datum.iter().zip(want) {
        assert!((d.0 - w.0).abs() < 1e-9 && (d.1 - w.1).abs() < 1e-9, "{datum:?}");
    }

    // One surface per code: the top above the design grade, the datum below
    // it and only as wide as the pavement.
    let all = code_surfaces(&secs);
    assert_eq!(all.iter().map(|(c, _)| c.as_str()).collect::<Vec<_>>(), ["TOP", "DATUM"]);
    let top = all[0].1.as_ref().expect("the top surface builds");
    assert!(top.vertices.iter().all(|v| v[2] > 49.8));
    let datum = all[1].1.as_ref().expect("the datum surface builds");
    assert!(datum.vertices.iter().all(|v| v[2] > 49.6 && v[2] < 49.75), "{:?}", datum.vertices);
    assert!(datum.elevation_at(Point::new(50.0, 0.0)).is_some());
    assert!(datum.elevation_at(Point::new(50.0, -4.5)).is_none(), "the datum stops at the pavement edge");
}

/// A component from before link codes counts every link as TOP; a code the
/// assembly does not use has no line and no surface.
#[test]
fn an_old_assembly_counts_every_link_as_top() {
    let asm = Assembly::basic("Road", 3.5, -2.0, 0.0, 0.0, 50.0, 33.0);
    let road = line("A", Point::new(0.0, 0.0), Point::new(100.0, 0.0));
    let fg = layout("FG", "A", &[(0.0, 50.0), (100.0, 50.0)]);
    let d = CorridorData { name: "C".into(), alignment: "A".into(), profile: "FG".into(), assembly: "Road".into(), surface: None, start: None, end: None, frequency: 25.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
    let secs = build(&road, &fg, std::slice::from_ref(&asm), &d, None, &Targets::default()).unwrap();
    assert_eq!(link_codes(&secs), ["TOP"]);
    assert!(code_line(&secs[0], "DATUM").is_empty());
    assert!(code_surface(&secs, DATUM_CODE).is_err(), "no datum links, no datum surface");
    assert!(code_surface(&secs, TOP_CODE).is_ok());
}

/// A user's own link code makes its own line, and a component's code list
/// must line up with its links.
#[test]
fn a_users_own_link_code_makes_its_own_line() {
    let pt = |name: &str, from: Option<&str>, dx: f64, dy: f64| ComponentPoint {
        name: name.into(),
        from: from.map(str::to_owned),
        rule: Rule::DeltaXY { dx, dy },
        reverse: false,
        below: false,
        superelevation: false,
        shoulder: false,
        mark: Default::default(),
        when: None,
        values: Vec::new(),
        auxiliary: false,
    };
    let mut asm = Assembly {
        name: "Face".into(),
        components: vec![Component { rme: Vec::new(), also: Vec::new(), link_more_codes: Vec::new(),
            name: "Face".into(),
            side: Side::Right,
            points: vec![pt("A", None, 2.0, 0.0), pt("B", Some("A"), 1.0, -1.0), pt("C", Some("B"), 1.0, 1.0)],
            links: vec![[ORIGIN.into(), "A".into()], ["A".into(), "B".into()], ["B".into(), "C".into()]],
            link_codes: vec![None, Some("FACE".into()), None],
            link_marks: vec![],
            shapes: vec![],
        }],
    };
    let placed = asm.place(None).unwrap();
    let world = placed.points.iter().map(|&(_, x, y)| (Point::new(x, 0.0), y)).collect();
    let sec = CorridorSection { station: 0.0, grade: 0.0, placed, world, gap_before: false };
    assert_eq!(link_codes(std::slice::from_ref(&sec)), ["TOP", "FACE"]);
    assert_eq!(code_line(&sec, "face"), [(2.0, 0.0), (3.0, -1.0)]);

    asm.components[0].link_codes.pop();
    let e = asm.validate().unwrap_err().to_string();
    assert!(e.contains("3 links but 2 link codes"), "{e}");
}

/// A link with no code is in no corridor surface; a component with no
/// `link_codes` list at all (an older file) has every link on `TOP`.
#[test]
fn a_link_with_no_code_is_in_no_surface_and_an_older_list_is_top() {
    let pt = |name: &str, from: Option<&str>, dx: f64, dy: f64| ComponentPoint {
        name: name.into(),
        from: from.map(str::to_owned),
        rule: Rule::DeltaXY { dx, dy },
        reverse: false,
        below: false,
        superelevation: false,
        shoulder: false,
        mark: Default::default(),
        when: None,
        values: Vec::new(),
        auxiliary: false,
    };
    let comp = |link_codes: Vec<Option<String>>| Component { rme: Vec::new(), also: Vec::new(), link_more_codes: Vec::new(),
        name: "C".into(),
        side: Side::Right,
        points: vec![pt("A", None, 2.0, 0.0), pt("B", Some("A"), 1.0, -1.0)],
        links: vec![[ORIGIN.into(), "A".into()], ["A".into(), "B".into()]],
        link_codes,
        link_marks: vec![],
        shapes: vec![],
    };
    let section = |c: Component| {
        let placed = Assembly { name: "A".into(), components: vec![c] }.place(None).unwrap();
        let world = placed.points.iter().map(|&(_, x, y)| (Point::new(x, 0.0), y)).collect();
        CorridorSection { station: 0.0, grade: 0.0, placed, world, gap_before: false }
    };
    // Only the second link is coded FACE; the first has no code.
    let sec = section(comp(vec![None, Some("FACE".into())]));
    assert_eq!(sec.placed.link_codes, [None, Some("FACE".to_owned())]);
    assert_eq!(link_codes(std::slice::from_ref(&sec)), ["TOP", "FACE"]);
    assert_eq!(code_line(&sec, "face"), [(2.0, 0.0), (3.0, -1.0)]);
    // All links with no code: no list entry for them, and a list of Nones is written.
    let none = comp(vec![None, None]);
    let sec = section(none.clone());
    assert_eq!(sec.placed.link_codes, [None, None]);
    assert_eq!(link_codes(std::slice::from_ref(&sec)), ["TOP"]);
    assert_eq!(code_line(&sec, "TOP").len(), 3, "the top line takes the points not below");
    let json = serde_json::to_string(&none).unwrap();
    assert!(json.contains("link_codes"), "{json}");
    let back: Component = serde_json::from_str(&json).unwrap();
    assert_eq!(back.link_codes, [None, None]);
    // An older file has no list: every link is TOP.
    let old = section(comp(vec![]));
    assert_eq!(old.placed.link_codes, [Some("TOP".to_owned()), Some("TOP".to_owned())]);
}

mod superelevated {
    use super::*;
    use civil_engine::balance::{alignment_curve_info, balance_alignment, curve_supers, lane_slopes, BalanceSettings, CurveBalance, CurveDirection, CurveStatus, PairOutcome, RotationCode};
    use civil_engine::profile::Profile;
    use civil_engine::superelevation::{apply_override, calculate, CurveOverride, CurveSuper, SuperelevationSettings};

    /// North 500 m, then 45° right on R 200 (e = e_max = 6% at 80 km/h).
    fn road() -> Alignment {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), Some(200.0)), Pi::new(Point::new(1000.0, 500.0), None)];
        Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
    }

    fn flat(a: &Alignment) -> civil_engine::profile::Profile {
        let d = ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(a.length, 100.0)], gaps: vec![], offset_of: None, superimposed_of: None };
        d.profile().unwrap()
    }

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    #[test]
    fn basic_lanes_follow_cross_slopes() {
        let (a, s) = (road(), SuperelevationSettings::default());
        let prof = flat(&a);
        let (curves, _) = calculate(&a, &s);
        let c = &curves[0];
        let asm = Assembly::basic_with_depth("Road", 3.6, -2.0, 1.0, -4.0, 50.0, 50.0, 0.3);
        let t = Targets { superelevation: Some((&curves, &s)), ..Default::default() };
        let at = |st: f64| section_at(&a, &prof, &asm, st, None, &t).unwrap().unwrap().placed;
        let y = |p: &Placed, n: &str| p.get(n).unwrap().1;

        // Tangent: normal crown.
        let p = at(100.0);
        close(y(&p, "ETW_L"), -0.072);
        close(y(&p, "ETW_R"), -0.072);
        // Mid-curve of a right curve: the left (outside) lane is up.
        let p = at((c.start + c.end) / 2.0);
        close(y(&p, "ETW_L"), 0.216);
        close(y(&p, "ETW_R"), -0.216);
        // The pavement bottom follows the lane edge. The shoulders roll
        // over: high side 6 − 8 = −2%, low side the lane's −6%.
        close(y(&p, "ETWB_L"), 0.216 - 0.3);
        close(y(&p, "EPS_L") - y(&p, "ETW_L"), -0.02);
        close(y(&p, "EPS_R") - y(&p, "ETW_R"), -0.06);
        // Level crown: the outside lane edge is at grade.
        let p = at(c.level_crown);
        close(y(&p, "ETW_L"), 0.0);
        close(y(&p, "ETW_R"), -0.072);

        // Without superelevation, the curve is at normal crown as before.
        let p = section_at(&a, &prof, &asm, (c.start + c.end) / 2.0, None, &Targets::default()).unwrap().unwrap().placed;
        close(y(&p, "ETW_L"), -0.072);
    }

    // --- The balance's curves (VB6 step 3 part 2) through the corridor ---

    /// A 45° R 200 fillet's tangent length (its arc is 157.0796 m).
    fn t45() -> f64 {
        200.0 * std::f64::consts::FRAC_PI_8.tan()
    }

    /// North 500 m, then two 45° R 200 curves `tangent` m apart, then 300 m
    /// straight. `first` and `second` are +1 for a right turn, −1 for a left.
    fn two_curves(first: f64, second: f64, tangent: f64) -> Alignment {
        let d = 2.0 * t45() + tangent;
        let a1 = first * std::f64::consts::FRAC_PI_4;
        let a2 = a1 + second * std::f64::consts::FRAC_PI_4;
        let (n2, e2) = (500.0 + d * a1.cos(), d * a1.sin());
        let pis = [
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(500.0, 0.0), Some(200.0)),
            Pi::new(Point::new(n2, e2), Some(200.0)),
            Pi::new(Point::new(n2 + 300.0 * a2.cos(), e2 + 300.0 * a2.sin()), None),
        ];
        Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
    }

    /// `a`'s balance (runoffs unrounded), its rows for the corridor's
    /// superelevation input, and the settings.
    fn balanced(a: &Alignment) -> (civil_engine::balance::AlignmentBalance, Vec<CurveSuper>, SuperelevationSettings) {
        let s = SuperelevationSettings::default();
        let bal = balance_alignment(a, &s, &BalanceSettings::default(), false).unwrap();
        let rows = curve_supers(&bal, &alignment_curve_info(a));
        (bal, rows, s)
    }

    fn curve(bal: &civil_engine::balance::AlignmentBalance, i: usize) -> &CurveBalance {
        match &bal.curves[i] {
            CurveStatus::Balanced(b) => b,
            CurveStatus::Spiral => panic!("curve {i} has spirals"),
        }
    }

    const LANE: f64 = 3.5;

    /// The corridor's lane slopes (%) at a station: the ETW heights over the
    /// lane width.
    fn placed_slopes(a: &Alignment, prof: &Profile, asm: &Assembly, rows: &[CurveSuper], s: &SuperelevationSettings, st: f64) -> (f64, f64) {
        let t = Targets { superelevation: Some((rows, s)), ..Default::default() };
        let sec = section_at(a, prof, asm, st, None, &t).unwrap().unwrap();
        let y = |n: &str| sec.placed.get(n).unwrap().1;
        (y("ETW_L") / LANE * 100.0, y("ETW_R") / LANE * 100.0)
    }

    /// `lane_slopes` as the corridor's (left, right) lanes: a left curve's
    /// outside is its right lane, a right curve's its left.
    fn want_slopes(b: &CurveBalance, crown: f64, st: f64) -> Option<(f64, f64)> {
        lane_slopes(b, crown, st).map(|l| if b.dir == CurveDirection::Left { (l.inside, l.outside) } else { (l.outside, l.inside) })
    }

    /// Every 0.5 m of the transition, the corridor places the balance's own
    /// lane slopes.
    fn check_run(a: &Alignment, prof: &Profile, asm: &Assembly, rows: &[CurveSuper], s: &SuperelevationSettings, b: &CurveBalance) {
        let n = ((b.finish - b.begin) / 0.5).ceil() as usize;
        for k in 0..=n {
            let st = b.begin + (b.finish - b.begin) * k as f64 / n as f64;
            let want = want_slopes(b, s.normal_crown, st).expect("inside the transition");
            let got = placed_slopes(a, prof, asm, rows, s, st);
            close(got.0, want.0);
            close(got.1, want.1);
        }
    }

    /// Hand values from the balance's 2-decimal cells: a few millimetres.
    fn hand(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-3, "{a} != {b}");
    }

    fn road_asm() -> Assembly {
        Assembly::basic("Road", LANE, -2.0, 1.0, -4.0, 50.0, 50.0)
    }

    fn road_data() -> CorridorData {
        CorridorData { name: "C".into(), alignment: "A".into(), profile: "FG".into(), assembly: "Road".into(), surface: None, start: None, end: None, frequency: 10.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None }
    }

    /// A plain curve: PC 417.157, PT 574.237, e 6 % and a 43.2 m runoff
    /// (3.6 m lane, one lane, Δ 0.5 %, unrounded), Rout 14.4 m, the VB's
    /// 66.66 % of the runoff outside the curve.
    #[test]
    fn corridor_on_a_plain_balanced_curve() {
        let a = road();
        let prof = flat(&a);
        let asm = road_asm();
        let (bal, rows, s) = balanced(&a);
        assert_eq!(rows.len(), 1);
        let c = &rows[0];
        assert!(!c.direct_entry && !c.direct_exit, "a plain curve keeps the crown shape");
        hand(c.start, 417.157);
        hand(c.end, 574.237);
        close(c.e_design, 6.0);
        hand(c.begin_normal_crown, 373.960);
        hand(c.level_crown, 388.360);
        hand(c.reverse_crown, 402.760);
        hand(c.begin_full_super, 431.560);
        hand(c.end_full_super, 559.834);
        hand(c.reverse_crown_out, 588.634);
        hand(c.level_crown_out, 603.034);
        hand(c.end_normal_crown, 617.434);
        // Hand sections: normal crown on the tangent, level crown and full
        // super (ETW ±0.21 m; the high shoulder rolls to 6 − 8 = −2 %, the
        // low one takes the lane's −6 %).
        let at = |st: f64| section_at(&a, &prof, &asm, st, None, &Targets { superelevation: Some((&rows, &s)), ..Default::default() }).unwrap().unwrap();
        let y = |sec: &CorridorSection, n: &str| sec.placed.get(n).unwrap().1;
        let p = at(100.0);
        close(y(&p, "ETW_L"), -0.07);
        close(y(&p, "ETW_R"), -0.07);
        let p = at(c.level_crown);
        close(y(&p, "ETW_L"), 0.0);
        close(y(&p, "ETW_R"), -0.07);
        let p = at(c.begin_full_super);
        close(y(&p, "ETW_L"), 0.21);
        close(y(&p, "ETW_R"), -0.21);
        close(y(&p, "EPS_L"), 0.19);
        close(y(&p, "EPS_R"), -0.27);
        // Point elevations: grade 100 plus the hand heights.
        hand(p.grade, 100.0);
        hand(p.grade + y(&p, "ETW_L"), 100.21);
        let i = p.placed.points.iter().position(|q| q.0 == "ETW_R").unwrap();
        hand(p.world[i].1, 99.79);
        // Every 0.5 m of the transition, the balance's lane slopes.
        check_run(&a, &prof, &asm, &rows, &s, curve(&bal, 0));
        // The whole corridor builds, with finite points.
        let secs = build(&a, &prof, std::slice::from_ref(&asm), &road_data(), None, &Targets { superelevation: Some((&rows, &s)), ..Default::default() }).unwrap();
        assert!(secs.len() > 40);
        assert!(secs.iter().all(|x| x.world.iter().all(|(q, z)| q.n.is_finite() && q.e.is_finite() && z.is_finite())));
    }

    /// North 2000 m, then two 45° right curves of radii `r1` and `r2`,
    /// `tangent` m apart, then 300 m straight.
    fn two_radii(r1: f64, r2: f64, tangent: f64) -> Alignment {
        let k = std::f64::consts::FRAC_PI_8.tan();
        let d = (r1 + r2) * k + tangent;
        let a1 = std::f64::consts::FRAC_PI_4;
        let a2 = 2.0 * a1;
        let (n2, e2) = (2000.0 + d * a1.cos(), d * a1.sin());
        let pis = [
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(2000.0, 0.0), Some(r1)),
            Pi::new(Point::new(n2, e2), Some(r2)),
            Pi::new(Point::new(n2 + 300.0 * a2.cos(), e2 + 300.0 * a2.sin()), None),
        ];
        Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
    }

    /// `calculate_balanced` is the balance's rows (not the plain ones) for a
    /// clashing pair that was fixed, with no overlap warning left; a file
    /// with balance off is the plain calculation, byte for byte.
    #[test]
    fn balanced_rows_replace_the_plain_ones() {
        use civil_engine::balance::calculate_balanced;
        let a = two_curves(1.0, -1.0, 20.0);
        let s = SuperelevationSettings::default();
        let (rows, warnings) = calculate_balanced(&a, &s);
        let (bal, want, _) = balanced(&a);
        assert_eq!(bal.pairs[0].outcome, PairOutcome::FixedDirectRotation);
        assert_eq!(rows, want);
        assert!(rows[0].direct_exit && rows[1].direct_entry);
        assert!(warnings.iter().all(|w| !w.contains("overlap")), "{warnings:?}");
        let (plain, pw) = calculate(&a, &s);
        assert_ne!(rows, plain);
        assert!(pw.iter().any(|w| w.contains("overlap")), "the plain rows overlap: {pw:?}");
        // Off: the file gives exactly `calculate`'s rows.
        let off = civil_engine::superelevation::SuperFile { settings: s.clone(), ..Default::default() };
        assert_eq!(civil_engine::superelevation::calculate_file(&a, &off), (plain, pw));
        // On: the same file with the switch, and hand overrides still apply on a balanced row.
        let on = civil_engine::superelevation::SuperFile { balance: true, ..off.clone() };
        assert_eq!(civil_engine::superelevation::calculate_file(&a, &on).0, rows);
        let o = CurveOverride { curve_start: rows[0].start, e_design: Some(5.5), ..Default::default() };
        let with = civil_engine::superelevation::SuperFile { overrides: vec![o], ..on };
        let (got, w) = civil_engine::superelevation::calculate_file(&a, &with);
        assert!(w.is_empty() || w.iter().all(|x| !x.contains("override")), "{w:?}");
        assert_eq!((got[0].e_design, got[0].overridden[8], got[1].e_design), (5.5, true, rows[1].e_design));
        assert_eq!(got[0].direct_exit, rows[0].direct_exit);
    }

    /// A refused pair (a curve without Se next to one with) and a spiral
    /// curve keep their plain rows, each with a warning saying so.
    #[test]
    fn refused_pairs_and_spirals_keep_the_plain_row() {
        use civil_engine::balance::calculate_balanced;
        let s = SuperelevationSettings::default();
        // R 3000 stays at normal crown, so it cannot share the tangent.
        let a = two_radii(3000.0, 200.0, 10.0);
        let (bal, _, _) = balanced(&a);
        assert!(matches!(bal.pairs[0].outcome, PairOutcome::Refused(_)), "{:?}", bal.pairs[0].outcome);
        let (rows, warnings) = calculate_balanced(&a, &s);
        let (plain, _) = calculate(&a, &s);
        assert_eq!(rows, plain);
        assert!(warnings.iter().any(|w| w.contains("not balanced") && w.contains("plain rows kept")), "{warnings:?}");
    }

    /// Three 45° right-hand curves (radii `r`), `gap` m of tangent between each.
    fn three_radii(r: [f64; 3], gap: f64) -> Alignment {
        let k = std::f64::consts::FRAC_PI_8.tan();
        let mut pis = vec![Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(2000.0, 0.0), Some(r[0]))];
        let (mut n, mut e) = (2000.0, 0.0);
        for i in 1..3 {
            let ang = std::f64::consts::FRAC_PI_4 * i as f64;
            let d = (r[i - 1] + r[i]) * k + gap;
            n += d * ang.cos();
            e += d * ang.sin();
            pis.push(Pi::new(Point::new(n, e), Some(r[i])));
        }
        let ang = 3.0 * std::f64::consts::FRAC_PI_4;
        pis.push(Pi::new(Point::new(n + 300.0 * ang.cos(), e + 300.0 * ang.sin()), None));
        Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
    }

    /// Pair (1,2) refused (R3000 stays at normal crown) and pair (2,3) fixed:
    /// curve 2 goes plain, so curve 3 cannot keep its fix and goes plain too.
    #[test]
    fn a_plain_curve_takes_its_fixed_neighbour_with_it() {
        use civil_engine::balance::calculate_balanced;
        let s = SuperelevationSettings::default();
        let a = three_radii([3000.0, 200.0, 200.0], 10.0);
        let (bal, _, _) = balanced(&a);
        assert!(matches!(bal.pairs[0].outcome, PairOutcome::Refused(_)), "{:?}", bal.pairs[0].outcome);
        assert_eq!(bal.pairs[1].outcome, PairOutcome::FixedSameDirection);
        let (rows, warnings) = calculate_balanced(&a, &s);
        let (plain, _) = calculate(&a, &s);
        assert_eq!(rows, plain, "all three plain");
        assert!(warnings.iter().any(|w| w.contains("fixed neighbour")), "{warnings:?}");
        // Each message once.
        let mut u = warnings.clone();
        u.sort();
        u.dedup();
        assert_eq!(u.len(), warnings.len(), "{warnings:?}");
    }

    #[test]
    fn a_spiral_curve_keeps_its_plain_row_and_says_so() {
        use civil_engine::balance::calculate_balanced;
        let s = SuperelevationSettings::default();
        let mut p = Pi::new(Point::new(500.0, 0.0), Some(300.0));
        p.spiral_in = 60.0;
        p.spiral_out = 60.0;
        let pis = [Pi::new(Point::new(0.0, 0.0), None), p, Pi::new(Point::new(1000.0, 500.0), None)];
        let a = Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let (rows, warnings) = calculate_balanced(&a, &s);
        assert_eq!(rows, calculate(&a, &s).0);
        assert!(warnings.iter().any(|w| w.contains("has a spiral")), "{warnings:?}");
    }

    /// A same-direction pair: both ends get `CI`, the crown is kept across
    /// the tangent, and each runoff shrinks to 43.2·(6 − 2)/6 = 28.8 m, then
    /// split at 24.4 m / 40.98 % because the shortened ramps still overlap.
    #[test]
    fn corridor_on_a_same_direction_pair_with_ci_ends() {
        let a = two_curves(1.0, 1.0, 20.0);
        let prof = flat(&a);
        let asm = road_asm();
        let (bal, rows, s) = balanced(&a);
        assert_eq!(bal.pairs[0].outcome, PairOutcome::FixedSameDirection);
        assert_eq!(rows.len(), 2);
        assert!(!rows[0].direct_entry && !rows[0].direct_exit);
        assert!(!rows[1].direct_entry && !rows[1].direct_exit);
        let (b1, b2) = (curve(&bal, 0), curve(&bal, 1));
        assert_eq!((b1.code_out, b2.code_in), (Some(RotationCode::Ci), Some(RotationCode::Ci)));
        hand(b1.roff_out, 24.4);
        hand(b1.pct_out, 40.98);
        hand(b2.roff_in, 24.4);
        hand(b2.pct_in, 40.98);
        let (r1, r2) = (&rows[0], &rows[1]);
        // The two ends meet at the middle of the 20 m tangent (PC 594.237).
        hand(r1.end_normal_crown, 584.236);
        hand(r2.begin_normal_crown, 584.238);
        hand(r2.begin_full_super, 608.638);
        let at = |st: f64| section_at(&a, &prof, &asm, st, None, &Targets { superelevation: Some((&rows, &s)), ..Default::default() }).unwrap().unwrap();
        let y = |sec: &CorridorSection, n: &str| sec.placed.get(n).unwrap().1;
        // The crown stays reversed across the tangent: outside +2 %, inside
        // −2 % at both ends (0.07 m at the lane edge).
        let p = at(r1.end_normal_crown);
        close(y(&p, "ETW_L"), 0.07);
        close(y(&p, "ETW_R"), -0.07);
        let p = at(r2.begin_normal_crown);
        close(y(&p, "ETW_L"), 0.07);
        close(y(&p, "ETW_R"), -0.07);
        // The entry ramps +2 % → +6 % outside and −2 % → −6 % inside over
        // its 24.4 m: halfway, +4 % and −4 %.
        let p = at(r2.begin_normal_crown + 12.2);
        close(y(&p, "ETW_L"), 0.14);
        close(y(&p, "ETW_R"), -0.14);
        check_run(&a, &prof, &asm, &rows, &s, b1);
        check_run(&a, &prof, &asm, &rows, &s, b2);
    }

    /// A direct-rotation pair: `RDS` leaves the first curve on one ramp from
    /// full Se to 0, `RDE` enters the second the same way from 0.
    #[test]
    fn corridor_on_a_direct_rotation_pair() {
        let a = two_curves(1.0, -1.0, 20.0);
        let prof = flat(&a);
        let asm = road_asm();
        let (bal, rows, s) = balanced(&a);
        assert_eq!(bal.pairs[0].outcome, PairOutcome::FixedDirectRotation);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].direct_exit && !rows[0].direct_entry);
        assert!(rows[1].direct_entry && !rows[1].direct_exit);
        let (b1, b2) = (curve(&bal, 0), curve(&bal, 1));
        assert_eq!((b1.code_out, b2.code_in), (Some(RotationCode::Rds), Some(RotationCode::Rde)));
        let (r1, r2) = (&rows[0], &rows[1]);
        // Both runouts go; the 48.806 m between the full-Se points splits
        // evenly (Se 6 % at both ends): 24.4 m each, and the ends meet at
        // 584.24 (the 2-decimal cells). The exit ramp runs from 559.84 (the
        // full-Se point, before the PT) to 584.24.
        hand(r1.end_full_super, 559.84);
        hand(r1.end_normal_crown, 584.24);
        hand(r2.begin_normal_crown, 584.24);
        hand(r2.begin_full_super, 608.64);
        let at = |st: f64| section_at(&a, &prof, &asm, st, None, &Targets { superelevation: Some((&rows, &s)), ..Default::default() }).unwrap().unwrap();
        let y = |sec: &CorridorSection, n: &str| sec.placed.get(n).unwrap().1;
        // Halfway down the exit and up the entry: ±3 %.
        let p = at((r1.end_full_super + r1.end_normal_crown) / 2.0);
        close(y(&p, "ETW_L"), 0.105);
        close(y(&p, "ETW_R"), -0.105);
        let p = at((r2.begin_normal_crown + r2.begin_full_super) / 2.0);
        close(y(&p, "ETW_L"), -0.105); // the left curve's inside lane
        close(y(&p, "ETW_R"), 0.105);
        // Full super is the hand section with the outside on the right.
        let p = at(r2.begin_full_super);
        close(y(&p, "ETW_L"), -0.21);
        close(y(&p, "ETW_R"), 0.21);
        close(y(&p, "EPS_L"), -0.27);
        close(y(&p, "EPS_R"), 0.19);
        check_run(&a, &prof, &asm, &rows, &s, b1);
        check_run(&a, &prof, &asm, &rows, &s, b2);
    }

    /// An override on a direct end keeps a sane ramp: moving the entry's
    /// begin full super stretches its one ramp (34.4 m instead of 24.4 m),
    /// and moving the exit's unused reverse crown changes nothing.
    #[test]
    fn an_override_on_a_direct_end_keeps_a_sane_ramp() {
        let a = two_curves(1.0, -1.0, 20.0);
        let prof = flat(&a);
        let asm = road_asm();
        let (_, rows, s) = balanced(&a);
        let mut rows = rows;
        let mut c = rows[1].clone();
        assert!(c.direct_entry);
        let mut o = CurveOverride { curve_start: c.start, ..Default::default() };
        o.stations[3] = Some(c.begin_full_super + 10.0);
        apply_override(&mut c, &o, &|x| format!("{x:.3}")).unwrap();
        assert!(c.direct_entry, "the override does not change the end's shape");
        rows[1] = c.clone();
        let at = |st: f64| section_at(&a, &prof, &asm, st, None, &Targets { superelevation: Some((&rows, &s)), ..Default::default() }).unwrap().unwrap();
        let y = |sec: &CorridorSection, n: &str| sec.placed.get(n).unwrap().1;
        let p = at(c.begin_normal_crown);
        close(y(&p, "ETW_L"), 0.0);
        close(y(&p, "ETW_R"), 0.0);
        let p = at((c.begin_normal_crown + c.begin_full_super) / 2.0);
        close(y(&p, "ETW_L"), -0.105);
        close(y(&p, "ETW_R"), 0.105);
        let p = at(c.begin_full_super);
        close(y(&p, "ETW_L"), -0.21);
        close(y(&p, "ETW_R"), 0.21);
        // The stretched ramp stays finite and in range, each lane one way.
        for k in 0..=88 {
            let st = c.begin_normal_crown + (c.begin_full_super - c.begin_normal_crown) * k as f64 / 88.0;
            let (l, r) = placed_slopes(&a, &prof, &asm, &rows, &s, st);
            assert!(l.is_finite() && r.is_finite(), "{st}");
            assert!((-6.0 - 1e-9..=1e-9).contains(&l), "{l} at {st}");
            assert!((-1e-9..=6.0 + 1e-9).contains(&r), "{r} at {st}");
        }
        // The direct exit ignores its reverse crown (station 5 of 8): moving
        // it earlier, still after the end of full super, leaves the ramp as
        // it was.
        let mut c2 = rows[0].clone();
        assert!(c2.direct_exit);
        let mut o2 = CurveOverride { curve_start: c2.start, ..Default::default() };
        o2.stations[5] = Some(c2.end_full_super + 10.0);
        apply_override(&mut c2, &o2, &|x| format!("{x:.3}")).unwrap();
        let st = (c2.end_full_super + c2.end_normal_crown) / 2.0;
        let before = placed_slopes(&a, &prof, &asm, &rows, &s, st);
        rows[0] = c2;
        let after = placed_slopes(&a, &prof, &asm, &rows, &s, st);
        close(before.0, after.0);
        close(before.1, after.1);
    }

    #[test]
    fn shoulder_rollover() {
        use civil_engine::corridor::{rollover_slope, SectionSlopes};
        let asm = Assembly::basic("Road", 3.6, -2.0, 1.5, -4.0, 50.0, 50.0);
        let none = std::collections::HashMap::new();
        let at = |left: f64, right: f64| asm.place_section(None, &none, &none, Some(SectionSlopes { left, right, rollover: Some((2.0, 8.0)) })).unwrap();
        let slope = |p: &Placed, side: &str| {
            let (e, s) = (p.get(&format!("ETW_{side}")).unwrap(), p.get(&format!("EPS_{side}")).unwrap());
            (s.1 - e.1) / (s.0 - e.0).abs() * 100.0
        };
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} != {b}");
        // Full super 6% on a right curve: left (high) 6 − 8 = −2%, right (low) takes −6%.
        let p = at(6.0, -6.0);
        near(slope(&p, "L"), -2.0);
        near(slope(&p, "R"), -6.0);
        // e = 3%: the difference is 7%, the high shoulder keeps −4%.
        let p = at(3.0, -3.0);
        near(slope(&p, "L"), -4.0);
        near(slope(&p, "R"), -4.0);
        // Normal crown: both −4%.
        let p = at(-2.0, -2.0);
        near(slope(&p, "L"), -4.0);
        near(slope(&p, "R"), -4.0);
        // Without rollover (place_super) or superelevation, shoulders are as designed.
        let p = asm.place_super(None, &none, &none, Some((6.0, -6.0))).unwrap();
        near(slope(&p, "L"), -4.0);
        near(slope(&p, "R"), -4.0);
        // A gentle shoulder (−1%) at normal crown stays −1% (low-side rule only once rotated).
        near(rollover_slope(-2.0, -1.0, 2.0, 8.0), -1.0);
        near(rollover_slope(-5.0, -1.0, 2.0, 8.0), -5.0);
    }

    #[test]
    fn feature_lines_through_the_runoff() {
        let (a, s) = (road(), SuperelevationSettings::default());
        let prof = flat(&a);
        let (curves, _) = calculate(&a, &s);
        let c = &curves[0];
        let asm = Assembly::basic("Road", 3.6, -2.0, 0.0, 0.0, 50.0, 50.0);
        let d = CorridorData { name: "C".into(), alignment: "A".into(), profile: "FG".into(), assembly: "Road".into(), surface: None, start: None, end: None, frequency: 2.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
        let t = Targets { superelevation: Some((&curves, &s)), ..Default::default() };
        let secs = build(&a, &prof, &[asm], &d, None, &t).unwrap();
        let edge = |n: &str| -> Vec<f64> {
            secs.iter().filter(|x| x.station >= c.begin_normal_crown && x.station <= c.begin_full_super).map(|x| x.placed.get(n).unwrap().1).collect()
        };
        let (l, r) = (edge("ETW_L"), edge("ETW_R"));
        assert!(l.len() > 20);
        // Outside edge rises, inside edge falls (or holds until reverse crown).
        assert!(l.windows(2).all(|w| w[1] > w[0]), "{l:?}");
        assert!(r.windows(2).all(|w| w[1] <= w[0] + 1e-12), "{r:?}");
        // The first section is within one 2 m step of normal crown.
        assert!(l[0] >= -0.072 - 1e-9 && l[0] < -0.07, "{}", l[0]);
    }

    #[test]
    fn reverse_and_other_rules() {
        let pt = |name: &str, rule: Rule, reverse: bool| ComponentPoint { name: name.into(), from: None, rule, reverse, below: false, superelevation: true, shoulder: false, mark: Default::default(), when: None, values: Vec::new(), auxiliary: false };
        let asm = Assembly {
            name: "A".into(),
            components: vec![Component { rme: Vec::new(), also: Vec::new(), link_more_codes: Vec::new(),
                name: "C".into(),
                side: Side::Right,
                points: vec![
                    pt("P", Rule::DeltaXSlope { dx: 2.0, slope: -2.0 }, false),
                    pt("Q", Rule::DeltaXSlope { dx: 2.0, slope: -2.0 }, true),
                    pt("R", Rule::DeltaXY { dx: 2.0, dy: -0.1 }, false),
                    pt("T", Rule::DeltaXSlope { dx: 2.0, slope: -2.0 }, false),
                ],
                links: vec![],
                link_codes: vec![],
                link_marks: vec![],
                shapes: vec![],
            }],
        };
        let none = std::collections::HashMap::new();
        let elev = std::collections::HashMap::from([("T".to_owned(), 0.5)]);
        let p = asm.place_super(None, &none, &elev, Some((-2.0, 5.0))).unwrap();
        // Outwards on the right side's 5% plane.
        assert_eq!(p.get("P"), Some((2.0, 0.1)));
        // Reverse goes inwards: still on the same plane through the start point.
        let (x, y) = p.get("Q").unwrap();
        close(x, -2.0);
        close(y, -0.1);
        // Other rules ignore the flag; an elevation target wins.
        assert_eq!(p.get("R"), Some((2.0, -0.1)));
        assert_eq!(p.get("T"), Some((2.0, 0.5)));
        // No superelevation: the design slope.
        assert_eq!(asm.place_super(None, &none, &none, None).unwrap().get("P"), Some((2.0, -0.04)));
    }

    #[test]
    fn old_json_loads() {
        let p: ComponentPoint = serde_json::from_str(r#"{"name":"P","rule":{"type":"DeltaXSlope","dx":3.5,"slope":-2.0}}"#).unwrap();
        assert!(!p.superelevation);
        assert!(!serde_json::to_string(&p).unwrap().contains("superelevation"));
        let basic = serde_json::to_string(&Assembly::basic("R", 3.5, -2.0, 0.0, 0.0, 50.0, 50.0)).unwrap();
        assert_eq!(basic.matches("\"superelevation\":true").count(), 2);
        // A component written before link codes: every link counts as TOP.
        let c: Component = serde_json::from_str(r#"{"name":"C","side":"Right","points":[],"links":[["Origin","P"]]}"#).unwrap();
        assert!(c.link_codes.is_empty());
        assert!(!serde_json::to_string(&c).unwrap().contains("link_codes"));
        let coded: Component =
            serde_json::from_str(r#"{"name":"C","side":"Right","points":[],"links":[["Origin","P"]],"link_codes":["DATUM"]}"#).unwrap();
        assert_eq!(coded.link_codes, [Some("DATUM".to_owned())]);
        assert!(serde_json::to_string(&coded).unwrap().contains("\"link_codes\":[\"DATUM\"]"));
    }
}

/// LandXML rounded to 2 decimals: length 220.05 on a 220.043996 line. A
/// blank TO builds to the geometry's end; a typed TO past it errors with the
/// station rounded.
#[test]
fn blank_to_ends_on_the_geometry() {
    let mut a = AlignmentData { name: Some("E".into()), sta_start: Some(0.0), coord_geom: from_pis(&[Pi::new(Point::new(-10.0, 3.3), None), Pi::new(Point::new(210.0, 7.7), None)]).unwrap(), ..Default::default() };
    a.length = Some(220.05);
    let road = Alignment::new(&a).unwrap();
    assert_eq!(road.length, 220.05); // kept, as Road does
    let geom = 220.0f64.hypot(4.4);
    let fg = layout("FG", "E", &[(0.0, 50.0), (220.05, 50.0)]);
    let asm = Assembly::basic("Road", 3.5, -2.0, 0.0, 0.0, 50.0, 50.0);
    let mut d = CorridorData { name: "C".into(), alignment: "E".into(), profile: "FG".into(), assembly: "Road".into(), surface: None, start: None, end: None, frequency: 50.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
    let secs = build(&road, &fg, std::slice::from_ref(&asm), &d, None, &Targets::default()).unwrap();
    let last = secs.last().unwrap().station;
    assert!((last - geom).abs() < 1e-9, "last {last} vs geometry {geom}");
    d.end = Some(220.05);
    let e = build(&road, &fg, std::slice::from_ref(&asm), &d, None, &Targets::default()).unwrap_err().to_string();
    assert!(e.contains("220.05") && e.contains("0+220.04)") && !e.contains("220.0439"), "{e}");
    // Also when the profile stops at the geometry's end (no grade at 220.05).
    let short = layout("FG", "E", &[(0.0, 50.0), (geom, 50.0)]);
    assert!(build(&road, &short, &[asm], &d, None, &Targets::default()).is_err());
}

/// LandXML rounded down to 2 decimals: length 220.04 on a 220.043996 line.
/// A blank TO builds to the stated length (the earlier end), as before #571.
#[test]
fn blank_to_ends_on_a_shorter_stated_length() {
    let mut a = AlignmentData { name: Some("E".into()), sta_start: Some(0.0), coord_geom: from_pis(&[Pi::new(Point::new(-10.0, 3.3), None), Pi::new(Point::new(210.0, 7.7), None)]).unwrap(), ..Default::default() };
    a.length = Some(220.04);
    let road = Alignment::new(&a).unwrap();
    assert_eq!(road.length, 220.04);
    let fg = layout("FG", "E", &[(0.0, 50.0), (220.05, 50.0)]);
    let asm = Assembly::basic("Road", 3.5, -2.0, 0.0, 0.0, 50.0, 50.0);
    let mut d = CorridorData { name: "C".into(), alignment: "E".into(), profile: "FG".into(), assembly: "Road".into(), surface: None, start: None, end: None, frequency: 50.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
    let secs = build(&road, &fg, std::slice::from_ref(&asm), &d, None, &Targets::default()).unwrap();
    let last = secs.last().unwrap().station;
    assert!((last - 220.04).abs() < 1e-9, "last {last}");
    // Splitting the whole corridor keeps that end.
    d.set_region(&road, 100.0, 150.0, Some("Road"), None).unwrap();
    let ends: Vec<f64> = d.regions.iter().map(|r| r.end).collect();
    assert_eq!(ends, vec![100.0, 150.0, 220.04]);
    let secs = build(&road, &fg, &[asm], &d, None, &Targets::default()).unwrap();
    assert!((secs.last().unwrap().station - 220.04).abs() < 1e-9);
}

/// A typed TO (or region end) within display rounding (0.5 mm) of the built
/// end builds to that end: TO=220.044 on a 220.0439956 line. Further past
/// still errors.
#[test]
fn to_within_display_rounding_builds_to_the_end() {
    let a = AlignmentData { name: Some("E".into()), sta_start: Some(0.0), coord_geom: from_pis(&[Pi::new(Point::new(-10.0, 3.3), None), Pi::new(Point::new(210.0, 7.7), None)]).unwrap(), ..Default::default() };
    let road = Alignment::new(&a).unwrap();
    let geom = 220.0f64.hypot(4.4);
    let fg = layout("FG", "E", &[(0.0, 50.0), (220.05, 50.0)]);
    let asm = Assembly::basic("Road", 3.5, -2.0, 0.0, 0.0, 50.0, 50.0);
    let mut d = CorridorData { name: "C".into(), alignment: "E".into(), profile: "FG".into(), assembly: "Road".into(), surface: None, start: None, end: Some(220.044), frequency: 50.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
    let secs = build(&road, &fg, std::slice::from_ref(&asm), &d, None, &Targets::default()).unwrap();
    assert!((secs.last().unwrap().station - geom).abs() < 1e-9);
    // A region ending there, too.
    d.end = None;
    d.set_region(&road, 100.0, 220.044, Some("Road"), None).unwrap();
    let secs = build(&road, &fg, std::slice::from_ref(&asm), &d, None, &Targets::default()).unwrap();
    assert!((secs.last().unwrap().station - geom).abs() < 1e-9);
    // 1 mm past is refused.
    d.regions.clear();
    d.end = Some(220.045);
    assert!(build(&road, &fg, std::slice::from_ref(&asm), &d, None, &Targets::default()).is_err());
    // On a length rounded down (220.04 on 220.044), 220.0403 snaps to 220.04.
    let mut a2 = a.clone();
    a2.length = Some(220.04);
    let r2 = Alignment::new(&a2).unwrap();
    d.end = Some(220.0403);
    let secs = build(&r2, &fg, std::slice::from_ref(&asm), &d, None, &Targets::default()).unwrap();
    assert!((secs.last().unwrap().station - 220.04).abs() < 1e-9);
    // set_region refuses a start past the built end (220.044..220.05 on a
    // length rounded up has no geometry).
    let mut a3 = a.clone();
    a3.length = Some(220.05);
    let r3 = Alignment::new(&a3).unwrap();
    d.end = None;
    assert!(d.set_region(&r3, 220.047, 220.05, Some("Road"), None).is_err());
}

// ---- cut-only and fill-only marks ----

/// One side: an edge `E`, a cut-only ditch `D` (and `DD` built from it), a
/// fill-only berm `B` and a daylight `DL`, all from the edge.
fn marked_side(side: Side, suffix: &str) -> Component {
    let n = |k: &str| format!("{k}{suffix}");
    let pt = |name: String, from: Option<String>, rule: Rule, mark: Mark| ComponentPoint { name, from, rule, reverse: false, below: false, superelevation: false, shoulder: false, mark, when: None, values: Vec::new(), auxiliary: false };
    Component { rme: Vec::new(), also: Vec::new(), link_more_codes: Vec::new(),
        name: format!("M{suffix}"),
        side,
        points: vec![
            pt(n("E"), None, Rule::DeltaXY { dx: 4.0, dy: 0.0 }, Mark::Always),
            pt(n("D"), Some(n("E")), Rule::DeltaXY { dx: 1.0, dy: -0.5 }, Mark::CutOnly),
            pt(n("DD"), Some(n("D")), Rule::DeltaXY { dx: 1.0, dy: 0.0 }, Mark::Always),
            pt(n("B"), Some(n("E")), Rule::DeltaXY { dx: 1.0, dy: 0.3 }, Mark::FillOnly),
            pt(n("DL"), Some(n("E")), Rule::SlopeToSurface { cut: 50.0, fill: 50.0 }, Mark::Always),
        ],
        links: vec![[ORIGIN.into(), n("E")], [n("E"), n("D")], [n("E"), n("B")]],
        link_codes: vec![],
        link_marks: vec![Mark::Always, Mark::CutOnly, Mark::FillOnly],
        shapes: vec![],
    }
}

fn names(p: &civil_engine::corridor::Placed) -> Vec<String> {
    p.points.iter().map(|q| q.0.clone()).collect()
}

#[test]
fn cut_keeps_cut_only_and_leaves_fill_only_out() {
    let asm = Assembly { name: "A".into(), components: vec![marked_side(Side::Right, "")] };
    let ground = |_x: f64| Some(1.0); // above the edge: cut
    let p = asm.place(Some(&ground)).unwrap();
    let n = names(&p);
    assert!(n.contains(&"D".to_owned()) && n.contains(&"DD".to_owned()) && n.contains(&"DL".to_owned()));
    assert!(!n.contains(&"B".to_owned()));
    // Origin-E and E-D stay, E-B is out.
    assert_eq!(p.links.len(), 2);
}

#[test]
fn fill_keeps_fill_only_and_leaves_cut_only_and_what_hangs_on_it_out() {
    let asm = Assembly { name: "A".into(), components: vec![marked_side(Side::Right, "")] };
    let ground = |_x: f64| Some(-1.0); // below the edge: fill
    let p = asm.place(Some(&ground)).unwrap();
    let n = names(&p);
    assert!(n.contains(&"B".to_owned()) && n.contains(&"DL".to_owned()));
    // D is cut-only; DD is built from it, so it goes too.
    assert!(!n.contains(&"D".to_owned()) && !n.contains(&"DD".to_owned()));
    assert_eq!(p.links.len(), 2);
}

#[test]
fn each_side_decides_for_itself() {
    let asm = Assembly { name: "A".into(), components: vec![marked_side(Side::Left, "_L"), marked_side(Side::Right, "_R")] };
    // Left is cut (ground above), right is fill (ground below).
    let ground = |x: f64| Some(if x < 0.0 { 1.0 } else { -1.0 });
    let p = asm.place(Some(&ground)).unwrap();
    let n = names(&p);
    assert!(n.contains(&"D_L".to_owned()) && !n.contains(&"B_L".to_owned()));
    assert!(n.contains(&"B_R".to_owned()) && !n.contains(&"D_R".to_owned()));
    assert_eq!(p.sides, [Some(false), Some(true)]);
}

#[test]
fn no_surface_keeps_every_marked_point() {
    let asm = Assembly { name: "A".into(), components: vec![marked_side(Side::Right, "")] };
    let p = asm.place(None).unwrap();
    let n = names(&p);
    assert!(n.contains(&"D".to_owned()) && n.contains(&"DD".to_owned()) && n.contains(&"B".to_owned()));
    assert_eq!(p.links.len(), 3);
    assert_eq!(p.sides, [None, None]);
}

#[test]
fn marks_round_trip_in_the_file() {
    let asm = Assembly { name: "A".into(), components: vec![marked_side(Side::Right, "")] };
    let back: Assembly = serde_json::from_str(&serde_json::to_string(&asm).unwrap()).unwrap();
    assert_eq!(asm, back);
    // An unmarked component writes neither field.
    let plain = one_point(Rule::DeltaXY { dx: 1.0, dy: 0.0 }, Side::Right, false);
    let text = serde_json::to_string(&plain).unwrap();
    assert!(!text.contains("mark"));
}

/// A side in two pieces, as an assembly file makes it: the first holds the
/// edge and a marked ditch (with a shape on it), the second holds the daylight.
fn two_piece_side() -> Vec<Component> {
    let pt = |name: &str, from: Option<&str>, rule: Rule, mark: Mark| ComponentPoint { name: name.into(), from: from.map(Into::into), rule, reverse: false, below: false, superelevation: false, shoulder: false, mark, when: None, values: Vec::new(), auxiliary: false };
    let first = Component { rme: Vec::new(), also: Vec::new(), link_more_codes: Vec::new(),
        name: "P1".into(),
        side: Side::Right,
        points: vec![
            pt("E", None, Rule::DeltaXY { dx: 4.0, dy: 0.0 }, Mark::Always),
            pt("D", Some("E"), Rule::DeltaXY { dx: 1.0, dy: -0.5 }, Mark::CutOnly),
        ],
        links: vec![[ORIGIN.into(), "E".into()], ["E".into(), "D".into()]],
        link_codes: vec![],
        link_marks: vec![Mark::Always, Mark::CutOnly],
        shapes: vec![Shape { name: "Ditch".into(), material: None, points: vec!["E".into(), "D".into(), ORIGIN.into()], look: None }],
    };
    let second = Component { rme: Vec::new(), also: Vec::new(), link_more_codes: Vec::new(),
        name: "P2".into(),
        side: Side::Right,
        points: vec![pt("DL", Some("E"), Rule::SlopeToSurface { cut: 50.0, fill: 50.0 }, Mark::Always)],
        links: vec![],
        link_codes: vec![],
        link_marks: vec![],
        shapes: vec![],
    };
    vec![first, second]
}

#[test]
fn daylight_in_a_later_piece_decides_an_earlier_pieces_marks() {
    let asm = Assembly { name: "A".into(), components: two_piece_side() };
    let cut = |_x: f64| Some(1.0);
    let p = asm.place(Some(&cut)).unwrap();
    assert!(names(&p).contains(&"D".to_owned()));
    assert_eq!(p.links.len(), 2);
    assert_eq!(p.shapes.len(), 1);
    let fill = |_x: f64| Some(-1.0);
    let p = asm.place(Some(&fill)).unwrap();
    assert!(!names(&p).contains(&"D".to_owned()));
    assert_eq!(p.links.len(), 1);
    // The shape uses the marked-out D, so it goes too.
    assert!(p.shapes.is_empty());
}

/// A corridor range stored before an equation: adding the equation later
/// puts its FROM (or a region's end) in the gap. The rebuild refuses with
/// the corridor's name and what to change, and builds nothing.
#[test]
fn stored_range_in_an_equation_gap_names_the_corridor() {
    use civil_engine::alignment::data::StaEquationData;
    let a = Alignment::new(&AlignmentData {
        name: Some("A".into()),
        sta_start: Some(0.0),
        coord_geom: from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)]).unwrap(),
        sta_equations: vec![StaEquationData { sta_back: 50.0, sta_ahead: 150.0, sta_internal: Some(50.0), desc: None }],
        ..Default::default()
    })
    .unwrap();
    let prof = ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(100.0, 10.0)], gaps: vec![], offset_of: None, superimposed_of: None };
    let asm = Assembly::basic("Road", 3.5, -2.0, 0.0, 0.0, 50.0, 50.0);
    let d = CorridorData { name: "Main".into(), alignment: "A".into(), profile: "FG".into(), assembly: "Road".into(), surface: None, start: Some(60.0), end: None, frequency: 10.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
    let e = build(&a, &prof.profile().unwrap(), std::slice::from_ref(&asm), &d, None, &Targets::default()).unwrap_err().to_string();
    assert!(e.contains("Corridor 'Main'") && e.contains("FROM station 0+060.00"), "{e}");
    assert!(e.contains("in the gap of a station equation (0+050.00 to 0+150.00)"), "{e}");
    assert!(e.contains("RD_CORRIDOR") && e.contains("RD_ALIGNSTATION"), "{e}");
    // The same TO, and a region end, each named.
    let d = CorridorData { start: None, end: Some(60.0), ..d };
    let e = build(&a, &prof.profile().unwrap(), std::slice::from_ref(&asm), &d, None, &Targets::default()).unwrap_err().to_string();
    assert!(e.contains("Corridor 'Main'") && e.contains("TO station 0+060.00"), "{e}");
    let d = CorridorData { start: None, end: None, regions: vec![Region { start: 0.0, end: 60.0, assembly: "Road".into(), frequency: None, slots: Default::default(), overrides: Vec::new() }], ..d };
    let e = build(&a, &prof.profile().unwrap(), &[asm], &d, None, &Targets::default()).unwrap_err().to_string();
    assert!(e.contains("Corridor 'Main'") && e.contains("region end station 0+060.00"), "{e}");
    assert!(e.contains("REGION=") && e.contains("RD_ALIGNSTATION"), "{e}");
}
