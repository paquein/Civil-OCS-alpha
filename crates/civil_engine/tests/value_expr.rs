// SPDX-License-Identifier: LGPL-2.1-or-later
//! Rule values that are expressions: over the piece's parameters
//! (`Width-0.1`), and over earlier points (`P4.Y - 0.13`), which are worked
//! out at each section so they follow a point that moves. Synthetic pieces.

use std::collections::HashMap;

use civil_engine::corridor::Side;
use civil_engine::subassembly::{
    check_value_syntax, Mark, ParamValue, Parameter, ParameterValue, PointTemplate, RuleKind, RuleTemplate, Subassembly, VERSION,
};
use civil_engine::test_support::TempDir;

fn number(v: f64) -> ParamValue {
    ParamValue::Number(v)
}

fn text(v: &str) -> ParamValue {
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

fn piece(side: Side, points: Vec<PointTemplate>) -> Subassembly {
    Subassembly {
        version: VERSION,
        name: "Piece".to_owned(),
        side,
        parameters: vec![
            Parameter::new("Width".to_owned(), ParameterValue::Number(1.2)),
            Parameter::new("Slope".to_owned(), ParameterValue::Number(-2.0)),
        ],
        targets: Vec::new(),
        geometry: Vec::new(),
        points,
        links: Vec::new(),
        shapes: Vec::new(),
        logic: None,
    }
}

/// The user's case: a lane edge P4 by a width and slope, and P5 under the
/// origin, 0.13 m below P4's elevation.
fn lane(side: Side) -> Subassembly {
    let mut p4 = point("P4", None, RuleTemplate::WidthSlope { width: text("Width"), slope: text("Slope") });
    p4.superelevation = true;
    piece(
        side,
        vec![
            p4,
            point("P5", None, RuleTemplate::DeltaXY { dx: text("P4.X"), dy: text("P4.Y - 0.13") }),
            point("P6", Some("P5"), RuleTemplate::WidthSlope { width: text("-(Width-0.1)"), slope: number(0.0) }),
        ],
    )
}

fn at(sub: &Subassembly, name: &str) -> (f64, f64) {
    sub.bones().unwrap().get(name).unwrap()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn a_value_is_an_expression_over_the_parameters_in_any_case() {
    let sub = lane(Side::Right);
    // P6 from P5 by -(Width-0.1): 1.1 m back towards the centreline.
    let (p5, p6) = (at(&sub, "P5"), at(&sub, "P6"));
    assert!(close(p5.0 - p6.0, 1.1), "{p5:?} {p6:?}");
    assert!(close(sub.rule_value_now("P6", 0).unwrap(), -1.1));
    let mut other = sub.clone();
    other.points[2].rule = RuleTemplate::WidthSlope { width: text("max(WIDTH, 2) / 2 + abs(slope)"), slope: number(0.0) };
    assert!(close(other.rule_value_now("P6", 0).unwrap(), 3.0));
    // A plain name in another case reads too.
    other.points[0].rule = RuleTemplate::WidthSlope { width: text("width"), slope: text("-SLOPE") };
    assert!(close(at(&other, "P4").0, 1.2));
    assert!(close(at(&other, "P4").1, 0.024));
}

#[test]
fn a_value_reads_an_earlier_point_and_follows_it_at_every_section() {
    let sub = lane(Side::Right);
    // In the composer: P4 at 1.2 out, 2% down; P5 right under it, 0.13 lower.
    let (p4, p5) = (at(&sub, "P4"), at(&sub, "P5"));
    assert!(close(p4.0, 1.2) && close(p4.1, -0.024), "{p4:?}");
    assert!(close(p5.0, 1.2) && close(p5.1, -0.154), "{p5:?}");
    assert!(close(sub.rule_value_now("P5", 1).unwrap(), -0.154));
    assert!(close(sub.rule_value_now("P5", 0).unwrap(), 1.2));

    // In the corridor: a section with superelevation tilts the lane to +4%;
    // P5 follows P4 up, and so does P6, which starts from P5.
    let assembly = sub.resolve().unwrap();
    let get = |placed: &civil_engine::corridor::Placed, name: &str| placed.get(name).unwrap();
    let normal = assembly.place_super(None, &HashMap::new(), &HashMap::new(), None).unwrap();
    assert!(close(get(&normal, "P5_R").1, -0.154));
    let tilted = assembly.place_super(None, &HashMap::new(), &HashMap::new(), Some((-4.0, 4.0))).unwrap();
    assert!(close(get(&tilted, "P4_R").1, 0.048), "{:?}", get(&tilted, "P4_R"));
    assert!(close(get(&tilted, "P5_R").1, 0.048 - 0.13));
    assert!(close(get(&tilted, "P6_R").1, 0.048 - 0.13));
    // A width target moves P4 out; P5 reads its X and follows.
    let wide = assembly.place_super(None, &HashMap::from([("P4_R".to_owned(), 2.0)]), &HashMap::new(), None).unwrap();
    assert!(close(get(&wide, "P5_R").0, 2.0));
    assert!(close(get(&wide, "P5_R").1, -0.04 - 0.13));
}

#[test]
fn a_left_piece_reads_x_outwards_and_the_civil_3d_names_are_aliases() {
    let mut sub = lane(Side::Left);
    sub.points[1].rule = RuleTemplate::DeltaXY { dx: text("p4.Offset"), dy: text("P4.Elevation - 0.13") };
    let placed = sub.resolve().unwrap().place_super(None, &HashMap::new(), &HashMap::new(), None).unwrap();
    let p5 = placed.get("P5_L").unwrap();
    assert!(close(p5.0, -1.2) && close(p5.1, -0.154), "{p5:?}");
}

#[test]
fn a_file_with_expressions_round_trips_and_old_values_are_stored_as_before() {
    let dir = TempDir::new("value-expr-file");
    let file = dir.path().join("Piece.json");
    let sub = lane(Side::Right);
    sub.save(&file).unwrap();
    let json = std::fs::read_to_string(&file).unwrap();
    assert!(json.contains("\"dy\": \"P4.Y - 0.13\""), "{json}");
    assert!(json.contains("\"width\": \"Width\""), "{json}");
    assert_eq!(Subassembly::load(&file).unwrap(), sub);
    let again = dir.path().join("Again.json");
    Subassembly::load(&file).unwrap().save(&again).unwrap();
    assert_eq!(std::fs::read_to_string(&again).unwrap(), json);
}

#[test]
fn a_bad_expression_is_refused_with_the_point_the_text_and_the_reason() {
    let refusal = |index: usize, rule: RuleTemplate| {
        let mut sub = lane(Side::Right);
        sub.points[index].rule = rule;
        sub.validate().unwrap_err().to_string()
    };
    let dxy = |dx: &str| RuleTemplate::DeltaXY { dx: text(dx), dy: number(0.0) };
    // An unknown name, with the near one offered.
    let e = refusal(2, dxy("Widht - 0.1"));
    assert!(e.contains("Point 'P6'") && e.contains("'Widht - 0.1'") && e.contains("'Widht'"), "{e}");
    let e = refusal(1, dxy("P4.X + Widht"));
    assert!(e.contains("'Widht' is not a Subassembly Parameter of this piece. Did you mean Width?"), "{e}");
    // Only earlier points can be read, and the refusal says so.
    let e = refusal(0, dxy("P5.X"));
    assert!(e.contains("'P5.X' reads point 'P5', which is not placed before 'P4'"), "{e}");
    let e = refusal(1, dxy("P9.X"));
    assert!(e.contains("'P9', which is not a point of this piece"), "{e}");
    let e = refusal(1, dxy("P4.Z"));
    assert!(e.contains("use .X or .Y"), "{e}");
    // Syntax: where it stops.
    let e = refusal(2, dxy("Width - "));
    assert!(e.contains("Point 'P6'") && e.contains("ends early"), "{e}");
    let e = refusal(2, dxy("Width 2"));
    assert!(e.contains("has more after position"), "{e}");
    assert!(check_value_syntax("(P4.Y - 0.13").unwrap_err().to_string().contains("')'"));
    assert!(check_value_syntax("P4.Y - 0.13").is_ok());
    // A division by zero is refused where it is worked out, naming the point.
    let e = refusal(2, dxy("1 / (Width - 1.2)"));
    assert!(e.contains("Point 'P6'"), "{e}");
    let mut sub = lane(Side::Right);
    sub.points[1].rule = dxy("1 / (P4.X - 1.2)");
    let e = sub.bones().unwrap_err().to_string();
    assert!(e.contains("Point 'P5'"), "{e}");
}

#[test]
fn renames_follow_into_expressions() {
    let mut sub = lane(Side::Right);
    sub.rename_point("P4", "Edge").unwrap();
    assert_eq!(sub.points[1].rule, RuleTemplate::DeltaXY { dx: text("Edge.X"), dy: text("Edge.Y - 0.13") });
    sub.validate().unwrap();
    let mut value = text("-(Width-0.1) + WidthExtra");
    assert!(value.expression_reads("width"));
    assert!(!value.expression_reads("Extra"));
    assert!(value.follow_rename("Width", "W", false));
    assert_eq!(value, text("-(W-0.1) + WidthExtra"));
    assert!(text("P4.Y - 0.13").reads_point("P4"));
    assert!(!text("P4.Y - 0.13").reads_point("P"));
    assert!(text("Width-0.1").is_expression());
    assert!(!text("-Width").is_expression());
    assert!(!number(1.0).is_expression());
}

#[test]
fn switching_the_rule_type_turns_an_expression_into_its_number_and_says_so() {
    let sub = lane(Side::Right);
    let before = at(&sub, "P6");
    let switch = sub.rule_as("P6", RuleKind::DeltaXY).unwrap();
    assert_eq!(switch.moved, Some(0.0));
    assert!(switch.rule.values().iter().all(|v| matches!(v, ParamValue::Number(_))), "{:?}", switch.rule);
    assert_eq!(switch.unbound, vec!["(Width-0.1)".to_owned()]);
    let mut changed = sub.clone();
    changed.points[2].rule = switch.rule;
    assert!(close(at(&changed, "P6").0, before.0));
    // A point that reads another keeps its place too.
    let switch = sub.rule_as("P5", RuleKind::DistanceAngle).unwrap();
    assert_eq!(switch.moved, Some(0.0));
    assert_eq!(switch.unbound, vec!["P4.X".to_owned(), "P4.Y - 0.13".to_owned()]);
}

#[test]
fn deleting_a_point_an_expression_reads_is_refused() {
    let sub = lane(Side::Right);
    let e = sub.delete_items(&["P4".to_owned()], &[]).unwrap_err().to_string();
    assert!(e.contains("Cannot remove point 'P4'") && e.contains("'P5'") && e.contains("P4.X"), "{e}");
    // Together with its reader it goes.
    assert!(sub.delete_items(&["P4".to_owned(), "P5".to_owned()], &[]).is_ok());
}
