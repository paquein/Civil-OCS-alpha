// SPDX-License-Identifier: LGPL-2.1-or-later
//! The Intersection rule (two lines meeting) and several codes per point
//! and per link. Synthetic pieces only.
use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::corridor::*;
use civil_engine::profile::{ProfileData, Pvi, Source};
use civil_engine::subassembly::*;
use civil_engine::Point;

fn piece(json: &str) -> Subassembly {
    serde_json::from_str(json).expect("the piece reads")
}

fn close(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
}

/// P1 at (2, 0), P2 at (4, -1); P3 where a line falling 10% from P1 meets
/// the line rising at 45° from P2 ... or what the test puts there.
fn base(p3: &str) -> Subassembly {
    piece(&format!(
        r#"{{ "version": 2, "name": "X", "side": "Right",
            "parameters": [{{ "name": "Fall", "value": -10.0 }}],
            "points": [
              {{ "name": "P1", "code": "ETW", "rule": {{ "type": "DeltaXY", "dx": 2.0, "dy": 0.0 }} }},
              {{ "name": "P2", "code": "EOP", "rule": {{ "type": "DeltaXY", "dx": 4.0, "dy": -1.0 }} }},
              {{ "name": "P3", "code": "LOG_TOP", "from": "P1", "rule": {p3} }}
            ],
            "links": [{{ "from": "Origin", "to": "P1", "code": "Top" }}, {{ "from": "P1", "to": "P2" }}] }}"#
    ))
}

#[test]
fn an_intersection_is_where_its_lines_meet() {
    // Level from P1, and plumb through P2: (4, 0).
    let sub = base(
        r#"{ "type": "Intersection", "a": { "by": "Slope", "point": "P1", "slope": 0.0 }, "b": { "by": "Angle", "point": "P2", "angle": 90.0 } }"#,
    );
    assert!(close(sub.bones().unwrap().get("P3").unwrap(), (4.0, 0.0)));
    // A slope from a parameter, and the line through Origin and P2.
    let sub = base(
        r#"{ "type": "Intersection", "a": { "by": "Slope", "point": "P1", "slope": "Fall" }, "b": { "by": "Points", "from": "Origin", "to": "P2" } }"#,
    );
    // y = -0.1 (x - 2) and y = -x / 4: x = 0.2 / -0.15 ... meet at x = -4/3.
    let at = sub.bones().unwrap().get("P3").unwrap();
    assert!(close(at, (-4.0 / 3.0, 1.0 / 3.0)), "{at:?}");
    // An expression reading a point: the slope through P1 and P2, so the
    // lines are one and the same direction as the other line: parallel.
    let sub = base(
        r#"{ "type": "Intersection", "a": { "by": "Slope", "point": "P1", "slope": "(P2.Y - P1.Y) / (P2.X - P1.X) * 100" }, "b": { "by": "Points", "from": "P1", "to": "P2" } }"#,
    );
    let bones = sub.bones().unwrap();
    assert_eq!(bones.get("P3"), None);
    assert!(bones.unplaced.contains(&"P3".to_owned()));
    assert_eq!(bones.missed.len(), 1);
    assert!(bones.missed[0].1.contains("parallel"), "{:?}", bones.missed);
}

#[test]
fn an_intersection_is_mirrored_on_the_left_and_follows_its_points() {
    let mut sub = base(
        r#"{ "type": "Intersection", "a": { "by": "Slope", "point": "P1", "slope": -50.0 }, "b": { "by": "Angle", "point": "P2", "angle": 90.0 } }"#,
    );
    sub.side = Side::Left;
    let placed = sub.resolve().unwrap().place(None).unwrap();
    // The piece's (4, -1) drawn for the left lies at x = -4.
    let at = placed.get("LOG_TOP_L").unwrap();
    assert!(close(at, (-4.0, -1.0)), "{at:?}");
    // P2 moves out: the point follows it along the first line.
    sub.points[1].rule = RuleTemplate::DeltaXY { dx: ParamValue::Number(6.0), dy: ParamValue::Number(0.0) };
    let at = sub.resolve().unwrap().place(None).unwrap().get("LOG_TOP_L").unwrap();
    assert!(close(at, (-6.0, -2.0)), "{at:?}");
}

#[test]
fn an_intersection_reads_only_earlier_points() {
    let sub = base(
        r#"{ "type": "Intersection", "a": { "by": "Slope", "point": "P1", "slope": 0.0 }, "b": { "by": "Angle", "point": "P9", "angle": 90.0 } }"#,
    );
    assert!(sub.validate().unwrap_err().0.contains("P9"));
    let sub = base(
        r#"{ "type": "Intersection", "a": { "by": "Points", "from": "P1", "to": "P1" }, "b": { "by": "Angle", "point": "P2", "angle": 90.0 } }"#,
    );
    assert!(sub.validate().unwrap_err().0.contains("two different points"));
}

#[test]
fn switching_to_an_intersection_keeps_the_point_and_back() {
    let sub = base(r#"{ "type": "DeltaXY", "dx": 1.0, "dy": -0.5 }"#);
    let was = sub.bones().unwrap().get("P3").unwrap();
    let to = sub.rule_as("P3", RuleKind::Intersection).unwrap();
    assert_eq!(to.moved, Some(0.0));
    let RuleTemplate::Intersection { a, b } = &to.rule else { panic!("{:?}", to.rule) };
    // One line through its start, the other through another earlier point.
    assert_eq!(a.points(), ["P1"]);
    assert_ne!(b.points(), ["P1"]);
    let mut changed = sub.clone();
    changed.points[2].rule = to.rule.clone();
    assert!(close(changed.bones().unwrap().get("P3").unwrap(), was));
    // And back to a width and slope, in place.
    let back = changed.rule_as("P3", RuleKind::WidthSlope).unwrap();
    assert_eq!(back.moved, Some(0.0));
    assert_eq!(back.rule, RuleTemplate::WidthSlope { width: ParamValue::Number(1.0), slope: ParamValue::Number(-50.0) });
    // A rename follows into the lines; a delete of a line's point is refused.
    let mut renamed = changed.clone();
    renamed.rename_point("P1", "Edge").unwrap();
    assert_eq!(renamed.points[2].rule.points_read()[0], "Edge");
    assert!(close(renamed.bones().unwrap().get("P3").unwrap(), was));
    let gone = changed.delete_items(&["P2".to_owned()], &[]);
    let refused = match &b.points()[..] {
        ["P2"] => gone.is_err(),
        _ => true,
    };
    assert!(refused);
    // It cannot be dragged.
    assert!(changed.move_point("P3", 5.0, 5.0, false).is_err());
}

#[test]
fn an_intersection_round_trips_through_its_file() {
    let sub = base(
        r#"{ "type": "Intersection", "a": { "by": "Slope", "point": "P1", "slope": "Fall" }, "b": { "by": "Points", "from": "Origin", "to": "P2" } }"#,
    );
    let text = serde_json::to_string(&sub).unwrap();
    assert!(text.contains(r#""type":"Intersection""#) && text.contains(r#""by":"Points""#), "{text}");
    assert_eq!(piece(&text), sub);
}

#[test]
fn codes_read_one_string_or_a_list_and_write_a_list_only_for_several() {
    let one = piece(
        r#"{ "version": 2, "name": "X", "side": "Right",
            "points": [{ "name": "P1", "code": "ETW", "rule": { "type": "DeltaXY", "dx": 2.0, "dy": 0.0 } },
                       { "name": "P2", "code": null, "rule": { "type": "DeltaXY", "dx": 3.0, "dy": 0.0 } }],
            "links": [{ "from": "Origin", "to": "P1", "code": "Top" }] }"#,
    );
    assert_eq!(one.points[0].codes, ["ETW"]);
    assert!(one.points[1].codes.is_empty());
    let text = serde_json::to_string(&one).unwrap();
    assert!(text.contains(r#""code":"ETW""#) && text.contains(r#""code":"Top""#), "{text}");
    assert!(!text.contains(r#""name":"P2","code""#), "{text}");
    let mut two = one.clone();
    two.points[0].codes.push("SW".into());
    two.links[0].codes.push("Datum".into());
    let text = serde_json::to_string(&two).unwrap();
    assert!(text.contains(r#""code":["ETW","SW"]"#) && text.contains(r#""code":["Top","Datum"]"#), "{text}");
    assert_eq!(piece(&text), two);
    assert_eq!(two.points[0].code(), Some("ETW"));
    assert!(two.points[0].has_code("sw") && two.links[0].has_code("DATUM"));
    // A code twice is refused.
    two.points[0].codes.push("etw".into());
    assert!(two.validate().unwrap_err().0.contains("twice"));
}

#[test]
fn every_unknown_code_is_a_warning() {
    let mut sub = base(r#"{ "type": "DeltaXY", "dx": 1.0, "dy": 0.0 }"#);
    sub.points[0].codes = vec!["ETW".into(), "NOPE".into()];
    sub.links[0].codes = vec!["Top".into(), "WHAT".into()];
    let warnings = sub.code_warnings(&PCodeLibrary::default());
    assert!(warnings.contains(&CodeWarning::Point { point: "P1".into(), code: Some("NOPE".into()) }), "{warnings:?}");
    assert!(warnings.contains(&CodeWarning::Link { link: 1, code: Some("WHAT".into()) }), "{warnings:?}");
    assert!(!warnings.iter().any(|w| matches!(w, CodeWarning::Point { point, code: None } if point == "P1")));
}

fn road() -> (Alignment, civil_engine::profile::Profile, CorridorData) {
    let a = Alignment::new(&AlignmentData {
        name: Some("A".into()),
        sta_start: Some(0.0),
        coord_geom: from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)]).unwrap(),
        ..Default::default()
    })
    .unwrap();
    let prof = ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 100.0)], gaps: vec![], offset_of: None, superimposed_of: None };
    let d = CorridorData { name: "C".into(), alignment: "A".into(), profile: "FG".into(), assembly: "X".into(), surface: None, start: None, end: None, frequency: 25.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
    (a, prof.profile().unwrap(), d)
}

#[test]
fn a_point_with_two_codes_makes_a_feature_line_for_each() {
    let mut sub = base(
        r#"{ "type": "Intersection", "a": { "by": "Slope", "point": "P1", "slope": 0.0 }, "b": { "by": "Angle", "point": "P2", "angle": 90.0 } }"#,
    );
    sub.points[1].codes = vec!["EOP".into(), "SW".into()];
    sub.links[0].codes = vec!["Top".into(), "Datum".into()];
    let asm = sub.resolve().unwrap();
    let (a, profile, d) = road();
    let sections = build(&a, &profile, &[asm], &d, None, &Targets::default()).unwrap();
    let lines = feature_lines(&sections);
    let names: Vec<&str> = lines.iter().map(|(n, _)| n.as_str()).collect();
    for want in ["EOP_R", "SW_R", "ETW_R", "LOG_TOP_R"] {
        assert!(names.contains(&want), "{want} in {names:?}");
    }
    // The two lines of P2 run along the same points.
    let line = |n: &str| lines.iter().find(|(m, _)| m == n).unwrap().1.clone();
    assert_eq!(line("EOP_R"), line("SW_R"));
    assert_eq!(line("EOP_R")[0].len(), 5);
    // Corridor points pick the point by either code.
    let by_second = corridor_points(&sections, Some(&["SW_R".to_owned()]), None, None).unwrap();
    assert_eq!(by_second.len(), 5);
    // The link is in both surfaces; the second code's surface is built.
    let codes = link_codes(&sections);
    assert!(codes.iter().any(|c| c.eq_ignore_ascii_case("Datum")), "{codes:?}");
    assert_eq!(code_line(&sections[0], "Datum").len(), 2);
    // The top surface takes the point once, not once per code.
    assert!(surface(&sections).is_ok());
    // The Intersection point is placed at every section, at (4, 0).
    for s in &sections {
        assert!(close(s.placed.get("LOG_TOP_R").unwrap(), (4.0, 0.0)));
    }
}
