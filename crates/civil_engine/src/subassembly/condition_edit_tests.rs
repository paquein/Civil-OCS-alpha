// SPDX-License-Identifier: LGPL-2.1-or-later
//! Tests of the condition rows, readings and edits on a hand-made piece.

use std::collections::HashMap;

use super::super::{
    LinkTemplate, Mark, ParamValue, Parameter, ParameterValue, PointTemplate, RuleTemplate, Subassembly, TargetDef, TargetKind, LOGIC_VERSION,
    VERSION,
};
use super::{condition_rows, condition_text, CmpOp, ConditionRow, Join, ReadingKind};
use crate::corridor::Side;

fn point(name: &str, from: Option<&str>, dx: f64, dy: f64) -> PointTemplate {
    PointTemplate { rme: Vec::new(),
        name: name.to_owned(),
        codes: Vec::new(),
        line_by_name: false,
        from: from.map(str::to_owned),
        rule: RuleTemplate::DeltaXY { dx: ParamValue::Number(dx), dy: ParamValue::Number(dy) },
        reverse: false,
        superelevation: false,
        shoulder: false,
        target: None,
        elevation_target: None,
        mark: Mark::Always,
        auxiliary: false,
    }
}

/// P1 a lane edge 3.5 out, P2 a curb drop from it, P3 a verge from P2 that
/// follows the offset target `Edge`.
fn piece() -> Subassembly {
    let mut p3 = point("P3", Some("P2"), 1.0, 0.0);
    p3.target = Some("Edge".to_owned());
    Subassembly {
        version: VERSION,
        name: "Piece".to_owned(),
        side: Side::Right,
        parameters: vec![Parameter::new("Width".to_owned(), ParameterValue::Number(3.5))],
        targets: vec![TargetDef { name: "Edge".to_owned(), kind: TargetKind::Offset }],
        geometry: Vec::new(),
        points: vec![point("P1", None, 3.5, -0.07), point("P2", Some("P1"), 0.0, -0.15), p3],
        links: vec![LinkTemplate { rme: Vec::new(), from: "P1".into(), to: "P2".into(), codes: Vec::new(), mark: Mark::Always, auxiliary: false }],
        shapes: Vec::new(),
        logic: None,
    }
}

fn row(join: Join, left: &str, op: CmpOp, right: &str) -> ConditionRow {
    ConditionRow { join, left: left.to_owned(), op, right: right.to_owned() }
}

#[test]
fn simple_conditions_read_as_rows_and_back() {
    let rows = condition_rows("P1.CUT > 0 and side == left or Width <= 3.5").unwrap();
    assert_eq!(
        rows,
        vec![
            row(Join::And, "P1.CUT", CmpOp::Gt, "0"),
            row(Join::And, "side", CmpOp::Eq, "left"),
            row(Join::Or, "Width", CmpOp::Le, "3.5"),
        ]
    );
    assert_eq!(condition_text(&rows), "P1.CUT > 0 and side = left or Width <= 3.5");
    // Brackets inside an operand are part of it; `!=`, `>=`, `<` read.
    let rows = condition_rows("max(P1.Y, 0) != 1e-3 and abs(Width) >= 2*Width").unwrap();
    assert_eq!(rows[0], row(Join::And, "max(P1.Y, 0)", CmpOp::Ne, "1e-3"));
    assert_eq!(rows[1], row(Join::And, "abs(Width)", CmpOp::Ge, "2*Width"));
    // A half-typed row still reads, so the row editor keeps showing it.
    assert_eq!(condition_rows("P1.Y <").unwrap(), vec![row(Join::And, "P1.Y", CmpOp::Lt, "")]);
    assert_eq!(condition_rows("  ").unwrap(), Vec::new());
}

#[test]
fn conditions_beyond_rows_are_left_to_the_text() {
    for text in ["not P1.Y > 0", "(P1.Y > 0 or Width > 2) and side = left", "Width", "0 < Width < 5", "Width <> 2", "(Width > 2"] {
        assert!(condition_rows(text).is_none(), "{text}");
    }
}

#[test]
fn readings_list_only_earlier_points_parameters_targets_and_side() {
    let sub = piece();
    let texts: Vec<String> = sub.condition_readings("P2").into_iter().map(|r| r.text).collect();
    assert_eq!(texts.first().map(String::as_str), Some("Width"));
    assert!(texts.contains(&"Origin.Y".to_owned()) && texts.contains(&"P1.CUT".to_owned()));
    assert!(!texts.iter().any(|t| t.starts_with("P2.") || t.starts_with("P3.")), "{texts:?}");
    assert!(texts.contains(&"Edge.OFFSET".to_owned()) && texts.last().map(String::as_str) == Some("side"));
    let side = sub.condition_readings("P1").into_iter().find(|r| r.kind == ReadingKind::Side).unwrap();
    assert!(side.what.contains("left or right"));
}

#[test]
fn a_condition_is_checked_set_in_point_order_and_cleared() {
    let mut sub = piece();
    // A later point is refused with the order rule's reason.
    let error = sub.set_condition("P2", Some("P3.Y > 0")).unwrap_err().0;
    assert!(error.contains("not placed before 'P2'") && error.contains("only earlier points"), "{error}");
    assert!(sub.set_condition("P2", Some("Nope > 1")).is_err());
    assert!(sub.set_condition("P2", Some("P1.Y >")).is_err());
    assert!(sub.set_condition("P9", Some("Width > 1")).is_err());
    assert_eq!(sub, piece(), "a refused condition leaves the file alone");

    sub.set_condition("P3", Some("Edge.OFFSET < 20")).unwrap();
    sub.set_condition("P2", Some(" P1.CUT > 0 ")).unwrap();
    assert_eq!(sub.version, LOGIC_VERSION);
    let when = sub.logic().unwrap().unwrap().when;
    assert_eq!(when.iter().map(|e| (e.point.as_str(), e.condition.as_str())).collect::<Vec<_>>(), vec![("P2", "P1.CUT > 0"), ("P3", "Edge.OFFSET < 20")]);
    assert_eq!(sub.condition_of("P2").as_deref(), Some("P1.CUT > 0"));
    assert!(sub.resolve().is_ok());

    sub.set_condition("P2", Some("Width > 3")).unwrap();
    assert_eq!(sub.condition_of("P2").as_deref(), Some("Width > 3"), "replaced, not added");
    sub.set_condition("P2", None).unwrap();
    sub.set_condition("P3", Some("")).unwrap();
    assert_eq!((sub.version, &sub.logic), (VERSION, &None), "no condition left: the old version again");
}

#[test]
fn a_condition_saves_and_loads() {
    let dir = std::env::temp_dir().join(format!("civil-condition-edit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("piece.json");
    let mut sub = piece();
    sub.points[0].superelevation = true;
    sub.points[1].shoulder = true;
    sub.set_condition("P2", Some("side = right and P1.Y < Width")).unwrap();
    sub.save(&path).unwrap();
    let read = Subassembly::load(&path).unwrap();
    assert_eq!(read, sub);
    // A file with no logic and no flags (an older file) loads as it was.
    piece().save(&path).unwrap();
    let old = Subassembly::load(&path).unwrap();
    assert_eq!((old.version, old.condition_of("P2"), old.points[0].superelevation), (VERSION, None, false));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn the_evaluation_gives_the_answer_or_why_it_cannot() {
    let mut sub = piece();
    sub.set_condition("P2", Some("P1.CUT > 0 and side = right")).unwrap();
    sub.set_condition("P3", Some("Edge.OFFSET < 20")).unwrap();
    let assembly = sub.resolve().unwrap();
    let c = &assembly.components[0];
    let name = |i: usize| c.points[i].name.clone();
    let p1 = name(0);
    let when2 = c.points[1].when.clone().unwrap();
    let when3 = c.points[2].when.clone().unwrap();
    let placed: HashMap<String, (f64, f64)> = HashMap::from([(p1.clone(), (3.5, -0.07))]);
    let at = |n: &str| placed.get(n).copied();
    let ground = |_: &str, _: f64| Some(0.0);
    let none = |_: &str, _: f64| None;
    let no_target = |_: &str| None;
    assert_eq!(when2.evaluate(Side::Right, &at, &ground, &no_target), Ok(true));
    assert_eq!(when2.evaluate(Side::Left, &at, &ground, &no_target), Ok(false));
    let why = when2.evaluate(Side::Right, &at, &none, &no_target).unwrap_err();
    assert!(why.contains("no ground"), "{why}");
    let why = when3.evaluate(Side::Right, &at, &ground, &no_target).unwrap_err();
    assert!(why.contains("target 'Edge' is not found"), "{why}");
    let target = |_: &str| Some(12.0);
    assert_eq!(when3.evaluate(Side::Right, &at, &ground, &target), Ok(true));
    // The corridor places by the same reading: with flat ground at 0, P2
    // (below it) is placed and P3 has no target, so it is left out.
    let flat = |_: f64| Some(0.0);
    let out = assembly.place(Some(&flat)).unwrap();
    assert!(out.get(&name(1)).is_some() && out.get(&name(2)).is_none());
}

/// The piece with a fourth point P4 from P2 on the surface slot `Grd`, and
/// an offset slot `Unused` no point follows.
fn with_surface() -> Subassembly {
    let mut sub = piece();
    sub.targets.push(TargetDef { name: "Grd".to_owned(), kind: TargetKind::Surface });
    sub.targets.push(TargetDef { name: "Unused".to_owned(), kind: TargetKind::Offset });
    let mut p4 = point("P4", Some("P2"), 0.0, 0.0);
    p4.rule = RuleTemplate::DeltaXOnSurface { dx: ParamValue::Number(2.0) };
    p4.target = Some("Grd".to_owned());
    sub.points.push(p4);
    sub
}

#[test]
fn found_and_superelevation_readings_are_offered_and_checked() {
    let sub = with_surface();
    let texts: Vec<String> = sub.condition_readings("P4").into_iter().map(|r| r.text).collect();
    for want in ["Edge.FOUND", "Grd.FOUND", "SE.LANE", "SE.SHOULDER"] {
        assert!(texts.iter().any(|t| t == want), "{want} in {texts:?}");
    }
    assert!(!texts.iter().any(|t| t == "Unused.FOUND"), "a slot no point follows is never looked for: {texts:?}");
    let kinds: Vec<ReadingKind> = sub.condition_readings("P1").into_iter().filter(|r| r.text.starts_with("SE.")).map(|r| r.kind).collect();
    assert_eq!(kinds, vec![ReadingKind::Superelevation; 2]);
    for good in ["Edge.FOUND = true", "Grd.FOUND = false and SE.LANE > 0", "se.shoulder < -2", "SE.Lane != 0"] {
        assert_eq!(sub.condition_problem("P1", good), None, "{good}");
    }
    let why = sub.condition_problem("P1", "Unused.FOUND = true").unwrap();
    assert!(why.contains("followed by no point"), "{why}");
    let why = sub.condition_problem("P1", "Grd.OFFSET > 0").unwrap();
    assert!(why.contains("Grd.FOUND"), "{why}");
}

#[test]
fn the_corridor_reads_whether_a_target_is_found() {
    let mut sub = with_surface();
    // P1 only where Edge is found; P2 (from the origin) only where Grd is not.
    sub.set_condition("P1", Some("Edge.FOUND = true")).unwrap();
    sub.points[1].from = None;
    sub.set_condition("P2", Some("Grd.FOUND = false")).unwrap();
    let assembly = sub.resolve().unwrap();
    let c = &assembly.components[0];
    let name = |i: usize| c.points[i].name.clone();
    let flat = |_: f64| Some(0.0);
    let none = HashMap::new();
    let out = assembly.place_targeted(Some(&flat), &none, &none).unwrap();
    assert!(out.get(&name(0)).is_none() && out.get(&name(1)).is_some(), "no target found");
    let edge = HashMap::from([(name(2), 6.0)]);
    let out = assembly.place_targeted(Some(&flat), &edge, &none).unwrap();
    assert!(out.get(&name(0)).is_some(), "Edge found");
    // Grd bound to a surface that covers the section: found, P2 left out;
    // one that misses the section line: not found.
    let grounds: HashMap<String, crate::corridor::Ground> = HashMap::from([(name(3), &flat as crate::corridor::Ground)]);
    let out = assembly.place_section_on(Some(&flat), &grounds, &edge, &none, None).unwrap();
    assert!(out.get(&name(1)).is_none(), "Grd found");
    let bare = std::collections::HashSet::from([name(3)]);
    let out = assembly.place_section_found(Some(&flat), &grounds, &bare, &edge, &none, None).unwrap();
    assert!(out.get(&name(1)).is_some(), "Grd's surface misses the section line");
}

#[test]
fn the_corridor_reads_the_superelevation() {
    use crate::corridor::SectionSlopes;
    let mut sub = piece();
    // P1 a lane, P2 its shoulder at -4 %; P3 placed only on the high side,
    // P4 only where the shoulder rolls over to -2 %.
    sub.points[0].rule = RuleTemplate::DeltaXSlope { dx: ParamValue::Number(3.5), slope: ParamValue::Number(-2.0) };
    sub.points[0].superelevation = true;
    sub.points[1].rule = RuleTemplate::DeltaXSlope { dx: ParamValue::Number(1.0), slope: ParamValue::Number(-4.0) };
    sub.points[1].shoulder = true;
    sub.points[2].target = None;
    sub.targets.clear();
    sub.points.push(point("P4", Some("P2"), 1.0, 0.0));
    sub.set_condition("P3", Some("SE.LANE > 0")).unwrap();
    sub.set_condition("P4", Some("SE.SHOULDER > -2.5 and SE.SHOULDER < -1.5")).unwrap();
    let assembly = sub.resolve().unwrap();
    let c = &assembly.components[0];
    let name = |i: usize| c.points[i].name.clone();
    let none = HashMap::new();
    let place = |slopes| assembly.place_section(None, &none, &none, slopes).unwrap();
    // No superelevation: both read 0.
    let out = place(None);
    assert!(out.get(&name(2)).is_none() && out.get(&name(3)).is_none());
    // High side at +6 % with an 8 % rollover limit: the shoulder goes to -2 %.
    let out = place(Some(SectionSlopes { left: 6.0, right: 6.0, rollover: Some((2.0, 8.0)) }));
    assert!(out.get(&name(2)).is_some() && out.get(&name(3)).is_some());
    // Low side at -6 %: the shoulder takes the lane's -6 %.
    let out = place(Some(SectionSlopes { left: -6.0, right: -6.0, rollover: Some((2.0, 8.0)) }));
    assert!(out.get(&name(2)).is_none() && out.get(&name(3)).is_none());
    // The piece is on the right: it reads the right side's slopes.
    assert_eq!(c.super_readings(Some(SectionSlopes { left: 1.0, right: -6.0, rollover: Some((2.0, 8.0)) })), Some((-6.0, -6.0)));
}

#[test]
fn an_older_condition_without_found_readings_still_reads() {
    let text = r#"{"text":"side = left","targets":[["Edge","P3"]]}"#;
    let old: crate::corridor::Condition = serde_json::from_str(text).unwrap();
    assert!(old.found.is_empty());
    assert_eq!(serde_json::to_string(&old).unwrap(), text, "a condition with no FOUND reading saves as before");
    let new = crate::corridor::Condition { found: vec![("Edge".into(), "P3".into(), TargetKind::Offset)], ..old };
    let saved = serde_json::to_string(&new).unwrap();
    assert!(saved.contains(r#""found":[["Edge","P3","offset"]]"#), "{saved}");
}
