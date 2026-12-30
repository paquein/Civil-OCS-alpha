// SPDX-License-Identifier: LGPL-2.1-or-later
//! Editing a point's rule by hand: the kinds and their fields, and switching
//! a point's kind or start while it stays where it is drawn.

use civil_engine::corridor::Side;
use civil_engine::subassembly::{
    Mark, ParamValue, Parameter, ParameterValue, PointTemplate, RuleKind, RuleTemplate, Subassembly, VERSION,
};

fn number(v: f64) -> ParamValue {
    ParamValue::Number(v)
}

fn named(v: &str) -> ParamValue {
    ParamValue::Name(v.to_owned())
}

fn point(name: &str, from: Option<&str>, rule: RuleTemplate) -> PointTemplate {
    PointTemplate { rme: Vec::new(),
        name: name.to_owned(),
        codes: Vec::new(),
        line_by_name: false,
        from: from.map(str::to_owned),
        rule,
        reverse: false,
        superelevation: false,
        shoulder: false,
        target: None,
        elevation_target: None,
        mark: Mark::Always,
        auxiliary: false,
    }
}

fn piece(points: Vec<PointTemplate>) -> Subassembly {
    Subassembly {
        version: VERSION,
        name: "Piece".to_owned(),
        side: Side::Right,
        parameters: Vec::new(),
        targets: Vec::new(),
        geometry: Vec::new(),
        points,
        links: Vec::new(),
        shapes: Vec::new(),
        logic: None,
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-8
}

fn deltas(dx: f64, dy: f64) -> RuleTemplate {
    RuleTemplate::DeltaXY { dx: number(dx), dy: number(dy) }
}

/// A curb like the user's: P9 from P6 by ΔX 0.265, ΔY -0.071, and a point
/// that follows two parameters.
fn curb() -> Subassembly {
    let mut sub = piece(vec![
        point("P5", None, deltas(0.0, -0.2)),
        point("P6", Some("P5"), deltas(0.4, 0.0)),
        point("P9", Some("P6"), deltas(0.265, -0.071)),
        point("P3", None, RuleTemplate::DeltaXSlope { dx: named("WIDTH"), slope: named("XSLOPE") }),
    ]);
    sub.parameters = vec![
        Parameter::new("WIDTH".to_owned(), ParameterValue::Number(1.63)),
        Parameter::new("XSLOPE".to_owned(), ParameterValue::Number(1.0)),
    ];
    sub
}

#[test]
fn every_kind_has_its_fields_and_round_trips_its_values() {
    for kind in RuleKind::ALL {
        let rule = RuleTemplate::default_for(kind);
        assert_eq!(rule.kind(), kind);
        assert_eq!(rule.values().len(), kind.fields().len(), "{kind:?}");
        let values: Vec<ParamValue> = rule.values().into_iter().cloned().collect();
        assert_eq!(rule.with_values(values.clone()), Some(rule.clone()), "{kind:?}");
        // An Intersection names points, so it is never made from values alone.
        let made = (kind != RuleKind::Intersection).then_some(rule);
        assert_eq!(RuleTemplate::from_values(kind, values), made, "{kind:?}");
        assert_eq!(RuleTemplate::from_values(kind, Vec::new()), None);
    }
}

#[test]
fn a_point_switches_to_every_fixed_kind_and_stays_where_it_is() {
    let sub = curb();
    let at = sub.bones().unwrap().get("P9").unwrap();
    for kind in RuleKind::ALL {
        if kind.needs_ground() || kind == RuleKind::Depth {
            continue;
        }
        let switch = sub.rule_as("P9", kind).unwrap();
        assert_eq!(switch.moved, Some(0.0), "{kind:?}");
        let mut changed = sub.clone();
        changed.points[2].rule = switch.rule;
        let now = changed.bones().unwrap().get("P9").unwrap();
        assert!(close(now.0, at.0) && close(now.1, at.1), "{kind:?}: {now:?} != {at:?}");
    }
    // The delta becomes a width and its slope in percent.
    let switch = sub.rule_as("P9", RuleKind::WidthSlope).unwrap();
    let RuleTemplate::WidthSlope { width: ParamValue::Number(w), slope: ParamValue::Number(s) } = switch.rule else {
        panic!("a width and slope")
    };
    assert!(close(w, 0.265) && close(s, -0.071 / 0.265 * 100.0), "{w} {s}");
}

#[test]
fn a_switch_the_kind_cannot_hold_moves_the_point_and_says_how_far() {
    let sub = curb();
    // A depth has no ΔX: the drop is kept and the point moves 0.265 m.
    let switch = sub.rule_as("P9", RuleKind::Depth).unwrap();
    assert_eq!(switch.rule, RuleTemplate::Depth { depth: number(0.071) });
    assert!(close(switch.moved.unwrap(), 0.265), "{:?}", switch.moved);
    // A vertical point as a width: the starting values, and it moved.
    let switch = sub.rule_as("P5", RuleKind::WidthSlope).unwrap();
    assert_eq!(switch.rule, RuleTemplate::WidthSlope { width: number(1.0), slope: number(0.0) });
    assert!(switch.moved.unwrap() > 0.9);
    // A vertical point as a depth holds.
    let switch = sub.rule_as("P5", RuleKind::Depth).unwrap();
    assert_eq!((switch.rule, switch.moved), (RuleTemplate::Depth { depth: number(0.2) }, Some(0.0)));
    // A ground rule has no fixed place; back from one, the starting values.
    let switch = sub.rule_as("P9", RuleKind::SlopeToSurface).unwrap();
    assert_eq!(switch.moved, None);
    assert_eq!(switch.rule.kind(), RuleKind::SlopeToSurface);
    let mut ground = sub.clone();
    ground.points[2].rule = switch.rule;
    let back = ground.rule_as("P9", RuleKind::DeltaXY).unwrap();
    assert_eq!((back.rule, back.moved), (deltas(1.0, 0.0), None));
    assert!(sub.rule_as("Nope", RuleKind::Depth).is_err());
}

#[test]
fn a_switch_turns_parameter_values_into_numbers_and_names_them() {
    let sub = curb();
    let switch = sub.rule_as("P3", RuleKind::DeltaXY).unwrap();
    assert_eq!(switch.unbound, ["WIDTH", "XSLOPE"]);
    assert_eq!(switch.moved, Some(0.0));
    let RuleTemplate::DeltaXY { dx: ParamValue::Number(dx), dy: ParamValue::Number(dy) } = switch.rule else {
        panic!("deltas")
    };
    assert!(close(dx, 1.63) && close(dy, 0.0163), "{dx} {dy}");
}

#[test]
fn a_reversed_point_and_all_quadrants_keep_their_place() {
    for (dx, dy) in [(0.5, 0.25), (-0.5, 0.25), (-0.5, -0.25), (0.5, -0.25), (0.0, 0.3), (0.0, -0.3), (0.4, 0.0), (-0.4, 0.0)] {
        for reverse in [false, true] {
            let mut p = point("A", None, deltas(dx, dy));
            p.reverse = reverse;
            let sub = piece(vec![p]);
            let at = sub.bones().unwrap().get("A").unwrap();
            for kind in RuleKind::ALL {
                if RuleTemplate::for_offset(kind, dx, dy).is_none() {
                    continue;
                }
                let switch = sub.rule_as("A", kind).unwrap();
                let mut changed = sub.clone();
                changed.points[0].rule = switch.rule;
                let now = changed.bones().unwrap().get("A").unwrap();
                assert!(close(now.0, at.0) && close(now.1, at.1), "{kind:?} ({dx}, {dy}) reverse {reverse}: {now:?}");
                assert_eq!(switch.moved, Some(0.0), "{kind:?} ({dx}, {dy})");
            }
        }
    }
}

#[test]
fn a_new_start_keeps_the_point_and_the_names_that_still_hold() {
    let sub = curb();
    let at = sub.bones().unwrap().get("P9").unwrap();
    // P9 from the origin, and from P5: the same kind with new numbers.
    for from in [None, Some("P5")] {
        let switch = sub.rule_from("P9", from).unwrap();
        assert_eq!(switch.rule.kind(), RuleKind::DeltaXY);
        assert_eq!(switch.moved, Some(0.0));
        let mut changed = sub.clone();
        changed.points[2].rule = switch.rule;
        changed.points[2].from = from.map(str::to_owned);
        let now = changed.bones().unwrap().get("P9").unwrap();
        assert!(close(now.0, at.0) && close(now.1, at.1), "{from:?}: {now:?}");
    }
    let switch = sub.rule_from("P9", None).unwrap();
    assert_eq!(switch.rule, deltas(0.665, -0.271));
    // The same start: the rule and its parameter names are untouched.
    let switch = sub.rule_from("P3", None).unwrap();
    assert_eq!(switch.rule, sub.points[3].rule);
    assert!(switch.unbound.is_empty());
    // A point that is not defined before it is refused by the bones.
    assert!(sub.rule_from("P5", Some("P9")).is_err());
}
