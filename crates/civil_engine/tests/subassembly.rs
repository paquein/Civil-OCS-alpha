// SPDX-License-Identifier: LGPL-2.1-or-later
//! Subassembly files: geometry to bones, codes, values, targets, marks,
//! saving, loading and resolving to the corridor's assembly.

use civil_engine::corridor::{Rule, Side, ORIGIN};
use civil_engine::subassembly::{
    CodeWarning, Entity, LinkTemplate, Mark, ParamValue, Parameter, ParameterValue, PCode, PCodeLibrary, PointTemplate,
    RuleTemplate, ShapeTemplate, Subassembly, TargetDef, TargetKind, ASSEMBLY_VERSION, CODES_VERSION, CODE_WARNING,
    DATUM_LINK, DEFAULT_CURVE_SEGMENTS, MAX_CURVE_SEGMENTS, TOP_LINK, VERSION, expression_name,
};
use civil_engine::test_support::TempDir;

fn number(v: f64) -> ParamValue {
    ParamValue::Number(v)
}

fn named(v: &str) -> ParamValue {
    ParamValue::Name(v.to_owned())
}

fn point(name: &str, code: Option<&str>, from: Option<&str>, rule: RuleTemplate) -> PointTemplate {
    PointTemplate { rme: Vec::new(),
        name: name.to_owned(),
        codes: code.map(str::to_owned).into_iter().collect(),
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

fn link(from: &str, to: &str, code: Option<&str>) -> LinkTemplate {
    LinkTemplate { rme: Vec::new(), from: from.to_owned(), to: to.to_owned(), codes: code.map(str::to_owned).into_iter().collect(), mark: Mark::Always, auxiliary: false }
}

/// A bare file around given bones.
fn bones(name: &str, side: Side, points: Vec<PointTemplate>, links: Vec<LinkTemplate>) -> Subassembly {
    Subassembly {
        version: VERSION,
        name: name.to_owned(),
        side,
        parameters: Vec::new(),
        targets: Vec::new(),
        geometry: Vec::new(),
        points,
        links,
        shapes: Vec::new(),
        logic: None,
    }
}

fn width(v: ParamValue, slope: ParamValue) -> RuleTemplate {
    RuleTemplate::WidthSlope { width: v, slope }
}

fn depth(v: ParamValue) -> RuleTemplate {
    RuleTemplate::Depth { depth: v }
}

fn polyline(vertices: Vec<[f64; 2]>) -> Entity {
    Entity::Polyline { vertices, closed: false }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

// --- geometry to bones ---------------------------------------------------

#[test]
fn geometry_becomes_points_and_links() {
    let lane = polyline(vec![[10.0, 20.0], [13.5, 20.0], [13.5, 19.93]]);
    let s = Subassembly::from_geometry("Lane", Side::Right, [10.0, 20.0], std::slice::from_ref(&lane)).unwrap();
    assert_eq!(s.version, VERSION);
    assert_eq!(s.name, "Lane");
    assert_eq!(s.side, Side::Right);
    assert!(s.parameters.is_empty());
    assert!(s.shapes.is_empty());
    assert_eq!(s.points.len(), 2, "the origin vertex is not a stored point");
    assert_eq!(s.points[0].name, "P1");
    assert_eq!(s.points[0].from, None);
    assert_eq!(s.points[0].code().map(str::to_owned), None);
    assert_eq!(s.points[0].rule, width(number(3.5), number(0.0)), "a flat segment is width and slope");
    assert_eq!(s.points[1].name, "P2");
    assert_eq!(s.points[1].from.as_deref(), Some("P1"));
    let RuleTemplate::Depth { depth: ParamValue::Number(d) } = &s.points[1].rule else { panic!("a vertical segment is a depth") };
    assert!((*d - 0.07).abs() < 1e-12, "a vertical segment is a depth: {d}");
    assert_eq!(s.links, vec![link(ORIGIN, "P1", None), link("P1", "P2", None)]);
    let Entity::Polyline { vertices, .. } = &s.geometry[0] else { panic!("the drawn geometry is kept") };
    assert_eq!(vertices.len(), 3);
    assert!(close(vertices[0][0], 0.0) && close(vertices[0][1], 0.0), "moved to the origin");
    assert!(close(vertices[1][0], 3.5) && close(vertices[1][1], 0.0));
}

#[test]
fn shared_vertices_are_one_point() {
    let first = polyline(vec![[0.0, 0.0], [3.5, 0.0], [3.5, -0.2]]);
    let second = polyline(vec![[3.5, 0.0], [5.0, 0.0]]); // starts where the first turns down
    let s = Subassembly::from_geometry("Lane", Side::Right, [0.0, 0.0], &[first, second]).unwrap();
    let names: Vec<&str> = s.points.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["P1", "P2", "P3"]);
    assert_eq!(s.points[2].from.as_deref(), Some("P1"), "the shared vertex is P1");
    assert_eq!(s.points[2].rule, width(number(1.5), number(0.0)));
    assert_eq!(
        s.links,
        vec![link(ORIGIN, "P1", None), link("P1", "P2", None), link("P1", "P3", None)]
    );
}

#[test]
fn a_segment_shared_by_two_entities_is_one_link() {
    let first = polyline(vec![[0.0, 0.0], [3.5, 0.0], [3.5, -0.2]]);
    // Draws the first polyline's last segment again, backwards.
    let second = polyline(vec![[3.5, -0.2], [3.5, 0.0]]);
    let s = Subassembly::from_geometry("Lane", Side::Right, [0.0, 0.0], &[first, second]).unwrap();
    assert_eq!(s.points.len(), 2);
    assert_eq!(
        s.links,
        vec![link(ORIGIN, "P1", None), link("P1", "P2", None)],
        "the repeated segment is one link, whichever way it was drawn"
    );
}

#[test]
fn a_link_repeated_within_one_polyline_is_dropped() {
    // A→B→A: the way back is the same segment.
    let there_and_back = polyline(vec![[0.0, 0.0], [3.5, 0.0], [0.0, 0.0]]);
    let s = Subassembly::from_geometry("Lane", Side::Right, [0.0, 0.0], &[there_and_back]).unwrap();
    assert_eq!(s.links, vec![link(ORIGIN, "P1", None)]);
}

#[test]
fn vertices_within_a_micrometre_are_the_same_point() {
    let first = polyline(vec![[0.0, 0.0], [3.5, 0.0]]);
    let second = polyline(vec![[3.5 + 5e-7, 5e-7], [5.0, 0.0]]); // near the first polyline's end
    let s = Subassembly::from_geometry("Lane", Side::Right, [0.0, 0.0], &[first, second]).unwrap();
    assert_eq!(s.points.len(), 2, "the near start merges into P1");
    assert_eq!(s.points[1].from.as_deref(), Some("P1"));
    let RuleTemplate::WidthSlope { width: w, slope } = &s.points[1].rule else { panic!("not a width") };
    let ParamValue::Number(w) = w else { panic!("not a number") };
    let ParamValue::Number(slope) = slope else { panic!("not a number") };
    let want_slope = -5e-7 / (1.5 - 5e-7) * 100.0;
    assert!((*w - (1.5 - 5e-7)).abs() < 1e-12 && (slope - want_slope).abs() < 1e-12, "{} {}", w, slope);
}

#[test]
fn a_vertex_within_a_micrometre_of_the_origin_is_the_origin() {
    let line = polyline(vec![[5e-7, -5e-7], [1.0, 0.0]]);
    let s = Subassembly::from_geometry("Lane", Side::Right, [0.0, 0.0], &[line]).unwrap();
    assert_eq!(s.points.len(), 1);
    assert_eq!(s.points[0].from, None, "the first vertex is the origin");
    assert_eq!(s.links, vec![link(ORIGIN, "P1", None)]);
}

#[test]
fn a_closed_polyline_links_back_to_its_first_point() {
    let looped = Entity::Polyline { vertices: vec![[0.0, 0.0], [3.5, 0.0], [3.5, -0.2]], closed: true };
    let s = Subassembly::from_geometry("Lane", Side::Right, [0.0, 0.0], &[looped]).unwrap();
    assert_eq!(s.points.len(), 2);
    assert_eq!(
        s.links,
        vec![link(ORIGIN, "P1", None), link("P1", "P2", None), link("P2", ORIGIN, None)]
    );
}

#[test]
fn a_closed_polyline_repeating_its_first_vertex_keeps_one_copy() {
    let looped = Entity::Polyline { vertices: vec![[0.0, 0.0], [3.5, 0.0], [3.5, -0.2], [0.0, 0.0]], closed: true };
    let s = Subassembly::from_geometry("Lane", Side::Right, [0.0, 0.0], &[looped]).unwrap();
    assert_eq!(s.points.len(), 2);
    assert_eq!(s.links.len(), 3);
    let Entity::Polyline { vertices, .. } = &s.geometry[0] else { panic!("not a polyline") };
    assert_eq!(vertices.len(), 3, "the repeated closing vertex is stored once");
}

#[test]
fn a_polyline_starting_away_from_the_origin_is_placed_from_it() {
    let line = polyline(vec![[5.0, 2.0], [6.0, 2.0]]);
    let s = Subassembly::from_geometry("Lane", Side::Right, [0.0, 0.0], &[line]).unwrap();
    assert_eq!(s.points[0].from, None);
    assert_eq!(s.points[0].rule, width(number(5.0), number(40.0)));
    assert_eq!(s.points[1].from.as_deref(), Some("P1"));
    assert_eq!(s.points[1].rule, width(number(1.0), number(0.0)));
}

#[test]
fn an_arc_becomes_straight_segments() {
    let arc = Entity::Arc {
        center: [10.0, 10.0],
        radius: 2.0,
        start_angle: 0.0,
        end_angle: 90.0,
        segments: 4,
    };
    let s = Subassembly::from_geometry("Curve", Side::Right, [10.0, 10.0], &[arc]).unwrap();
    assert_eq!(s.points.len(), 5, "four segments give five vertices");
    assert_eq!(s.links.len(), 4);
    let placed = s.resolve().unwrap().place(None).unwrap();
    for i in 0..=4 {
        let a = (90.0 * f64::from(i) / 4.0).to_radians();
        let (x, y) = placed.get(&format!("P{}_R", i + 1)).expect("every vertex is placed");
        assert!(close(x, 2.0 * a.cos()) && close(y, 2.0 * a.sin()), "vertex {i}: ({x}, {y})");
    }
    let Entity::Arc { segments, .. } = &s.geometry[0] else { panic!("not an arc") };
    assert_eq!(*segments, 4, "the segment count is kept");
}

#[test]
fn an_arc_without_a_segment_count_uses_the_default() {
    let text = r#"{"version":2,"name":"Curve","side":"Right","geometry":[{"type":"Arc","center":[0,0],"radius":1,"start_angle":0,"end_angle":90}],"points":[],"links":[]}"#;
    let dir = TempDir::new("subassembly-arc-default");
    let path = dir.join("arc.json");
    std::fs::write(&path, text).unwrap();
    let s = Subassembly::load(&path).unwrap();
    let Entity::Arc { segments, .. } = &s.geometry[0] else { panic!("not an arc") };
    assert_eq!(*segments, DEFAULT_CURVE_SEGMENTS);
}

#[test]
fn a_circle_becomes_a_closed_ring() {
    let circle = Entity::Circle { center: [0.0, 0.0], radius: 1.0, segments: 4 };
    let s = Subassembly::from_geometry("Ring", Side::Right, [0.0, 0.0], &[circle]).unwrap();
    assert_eq!(s.points.len(), 4);
    assert_eq!(
        s.links,
        vec![
            link("P1", "P2", None),
            link("P2", "P3", None),
            link("P3", "P4", None),
            link("P4", "P1", None),
        ],
        "the ring starts away from the origin, so no link runs to it"
    );
    let placed = s.resolve().unwrap().place(None).unwrap();
    for i in 0..4 {
        let a = (90.0 * f64::from(i)).to_radians();
        let (x, y) = placed.get(&format!("P{}_R", i + 1)).expect("every vertex is placed");
        assert!(close(x, a.cos()) && close(y, a.sin()), "vertex {i}: ({x}, {y})");
    }
}

// --- values, codes and resolution ---------------------------------------

#[test]
fn parameters_resolve_to_a_plain_assembly() {
    let mut s = bones(
        "Lane",
        Side::Right,
        vec![
            point("P1", Some("ETW"), None, width(named("Width"), number(-2.0))),
            point("P2", Some("ETWB"), Some("P1"), depth(number(0.07))),
        ],
        vec![link(ORIGIN, "P1", Some("Top")), link("P1", "P2", Some("Datum"))],
    );
    s.parameters = vec![Parameter::new("Width".to_owned(), ParameterValue::Number(3.5))];
    let a = s.resolve().unwrap();
    assert_eq!(a.name, "Lane");
    let c = &a.components[0];
    assert_eq!(c.side, Side::Right);
    assert_eq!(c.points[0].name, "ETW_R", "feature lines take code and side");
    assert_eq!(c.points[0].rule, Rule::DeltaXSlope { dx: 3.5, slope: -2.0 });
    assert_eq!(c.points[1].name, "ETWB_R");
    assert_eq!(c.points[1].from.as_deref(), Some("ETW_R"));
    assert_eq!(c.points[1].rule, Rule::DeltaXY { dx: 0.0, dy: -0.07 });
    assert!(!c.points[0].below, "a Top link keeps the point in the top");
    assert!(c.points[1].below, "a point on only a Datum link is below");
    assert_eq!(c.links, vec![["Origin".to_owned(), "ETW_R".to_owned()], ["ETW_R".to_owned(), "ETWB_R".to_owned()]]);

    let placed = a.place(None).unwrap();
    assert_eq!(placed.get("Origin"), Some((0.0, 0.0)));
    let (x, y) = placed.get("ETW_R").unwrap();
    assert!(close(x, 3.5) && close(y, -0.07));
    let (x, y) = placed.get("ETWB_R").unwrap();
    assert!(close(x, 3.5) && close(y, -0.14));
}

#[test]
fn a_left_piece_is_mirrored_by_the_corridor() {
    let mut s = bones(
        "Lane",
        Side::Left,
        vec![point("P1", Some("ETW"), None, width(number(3.5), number(-2.0)))],
        vec![link(ORIGIN, "P1", Some("Top"))],
    );
    s.parameters = Vec::new();
    let placed = s.resolve().unwrap().place(None).unwrap();
    let (x, y) = placed.get("ETW_L").expect("the name takes the side");
    assert!(close(x, -3.5) && close(y, -0.07), "({x}, {y})");
}

// --- the composer's bones view ------------------------------------------

#[test]
fn bones_keep_the_file_names_and_are_drawn_as_stored() {
    let mut s = bones(
        "Lane",
        Side::Left,
        vec![
            point("P1", Some("ETW"), None, width(named("Width"), number(-2.0))),
            point("P2", Some("ETWB"), Some("P1"), depth(number(0.07))),
        ],
        vec![link(ORIGIN, "P1", Some("Top")), link("P1", "P2", Some("Datum"))],
    );
    s.parameters = vec![Parameter::new("Width".to_owned(), ParameterValue::Number(3.5))];
    let bones = s.bones().unwrap();
    // The window labels by the file's names, not by code and side...
    let (x, y) = bones.get("P1").unwrap();
    assert!(close(x, 3.5) && close(y, -0.07), "({x}, {y})");
    let (x, y) = bones.get("P2").unwrap();
    assert!(close(x, 3.5) && close(y, -0.14), "({x}, {y})");
    assert!(bones.get("Origin").is_some());
    // ...and a Left piece is drawn as stored, not mirrored.
    assert!(bones.get("P1").unwrap().0 > 0.0);
    assert_eq!(
        bones.links,
        vec![
            (ORIGIN.to_owned(), "P1".to_owned(), Some("Top".to_owned())),
            ("P1".to_owned(), "P2".to_owned(), Some("Datum".to_owned())),
        ]
    );
    assert!(bones.unplaced.is_empty());
}

#[test]
fn bones_list_points_a_surface_rule_cannot_place_without_ground() {
    let s = bones(
        "Ditch",
        Side::Right,
        vec![
            point("P1", None, None, RuleTemplate::DeltaXOnSurface { dx: number(4.0) }),
            point("P2", None, Some("P1"), depth(number(0.2))),
            point("P3", None, None, RuleTemplate::SlopeToSurface { cut: number(50.0), fill: number(33.0) }),
            point("P4", None, Some("P3"), depth(number(0.2))),
            point("P5", None, None, width(number(1.0), number(0.0))),
        ],
        vec![link(ORIGIN, "P1", None), link("P4", "P5", None)],
    );
    let bones = s.bones().unwrap();
    assert_eq!(bones.get("P5"), Some((1.0, 0.0)), "a placed point after the missing ones is still drawn");
    // P1 and P3 need the ground; P2 and P4 start from them, so they are
    // missing too, as in the corridor.
    assert_eq!(bones.unplaced, ["P1", "P2", "P3", "P4"]);
    // A link to a missing point is left out; one between placed points stays.
    assert!(bones.links.iter().all(|l| l.0 != "P1" && l.1 != "P1"));
    assert!(bones.links.is_empty());
}

#[test]
fn bones_need_the_named_numbers_the_file_uses() {
    let s = bones("Lane", Side::Right, vec![point("P1", None, None, width(named("Width"), number(0.0)))], Vec::new());
    assert!(s.bones().is_err(), "an undefined named number is refused, as resolve refuses it");
}

#[test]
fn signed_named_numbers_negate_the_value() {
    let mut s = bones(
        "Curb",
        Side::Right,
        vec![
            point("P1", None, None, width(named("AX"), number(0.0))),
            point("P2", Some("F"), Some("P1"), width(named("-AX"), number(0.0))),
        ],
        Vec::new(),
    );
    s.parameters = vec![Parameter::new("AX".to_owned(), ParameterValue::Number(0.4))];
    let c = &s.resolve().unwrap().components[0];
    assert_eq!(c.points[0].rule, Rule::DeltaXSlope { dx: 0.4, slope: 0.0 });
    assert_eq!(c.points[1].rule, Rule::DeltaXSlope { dx: -0.4, slope: 0.0 });
}

#[test]
fn an_unknown_value_is_refused_and_an_expression_is_worked_out() {
    let mut s = bones("Lane", Side::Right, vec![point("P1", None, None, width(named("Width"), number(0.0)))], Vec::new());
    let e = s.resolve().expect_err("Width is not defined");
    assert!(e.to_string().contains("parameter 'Width', which is not defined"), "{e}");

    s.points[0].rule = width(named("2*Width"), number(0.0));
    s.parameters = vec![Parameter::new("Width".to_owned(), ParameterValue::Number(3.5))];
    // An expression over the parameters is worked out (value_expr.rs).
    assert_eq!(s.resolve().unwrap().components[0].points[0].rule, Rule::DeltaXSlope { dx: 7.0, slope: 0.0 });
    s.points[0].rule = width(named("2*Wide"), number(0.0));
    let e = s.resolve().expect_err("Wide is not defined");
    assert!(e.to_string().contains("'Wide'"), "{e}");
}

#[test]
fn a_parameter_defined_twice_or_not_finite_is_refused() {
    let mut s = bones("Lane", Side::Right, vec![point("P1", None, None, width(number(3.5), number(0.0)))], Vec::new());
    s.parameters = vec![
        Parameter::new("Width".to_owned(), ParameterValue::Number(3.5)),
        Parameter::new("Width".to_owned(), ParameterValue::Number(4.0)),
    ];
    let e = s.resolve().expect_err("two Widths");
    assert!(e.to_string().contains("Parameter 'Width' is defined twice"), "{e}");

    s.parameters = vec![Parameter::new("Width".to_owned(), ParameterValue::Number(f64::NAN))];
    let e = s.resolve().expect_err("NaN is not a value");
    assert!(e.to_string().contains("Parameter 'Width' is not a finite number"), "{e}");
}

/// A named number may be an expression over the others, in any order in the
/// file and with chains: Width 2.5, Half = Width/2 = 1.25, Edge = Half*2 =
/// 2.5, Second = Edge + Half - 0.25 = 3.5. The points move to those values.
#[test]
fn a_named_number_may_be_an_expression_over_the_others() {
    let mut s = bones(
        "Lane",
        Side::Right,
        vec![
            point("P1", Some("EOP"), None, width(named("Edge"), number(0.0))),
            point("P2", Some("ETW"), Some("P1"), width(named("Second"), number(0.0))),
        ],
        Vec::new(),
    );
    // Edge is declared before Half, which it uses: the order does not matter.
    s.parameters = vec![
        Parameter::new("Edge".to_owned(), ParameterValue::Expression("Half*2".to_owned())),
        Parameter::new("Half".to_owned(), ParameterValue::Expression("Width/2".to_owned())),
        Parameter::new("Width".to_owned(), ParameterValue::Number(2.5)),
        Parameter::new("Second".to_owned(), ParameterValue::Expression("Edge + Half - 0.25".to_owned())),
    ];
    let a = s.resolve().unwrap();
    let c = &a.components[0];
    assert_eq!(c.points[0].rule, Rule::DeltaXSlope { dx: 2.5, slope: 0.0 }, "Edge = Half*2 = 2.5");
    assert_eq!(c.points[1].rule, Rule::DeltaXSlope { dx: 3.5, slope: 0.0 }, "Second = 2.5 + 1.25 - 0.25");
    let placed = a.place(None).unwrap();
    assert_eq!(placed.get("EOP_R"), Some((2.5, 0.0)));
    assert_eq!(placed.get("ETW_R"), Some((6.0, 0.0)));

    // A signed name and a bare number written as text are expressions too.
    s.parameters = vec![
        Parameter::new("Edge".to_owned(), ParameterValue::Expression("-Width + 0.5".to_owned())),
        Parameter::new("Width".to_owned(), ParameterValue::Expression("2.5".to_owned())),
        Parameter::new("Second".to_owned(), ParameterValue::Expression("3".to_owned())),
    ];
    let c = &s.resolve().unwrap().components[0];
    assert_eq!(c.points[0].rule, Rule::DeltaXSlope { dx: -2.0, slope: 0.0 }, "Edge = -2.5 + 0.5");
    assert_eq!(c.points[1].rule, Rule::DeltaXSlope { dx: 3.0, slope: 0.0 }, "a number written as text");
}

/// A cycle, an unknown name and a result that is not finite are refused,
/// naming the parameter (and the name or cycle involved).
#[test]
fn a_bad_expression_is_refused_naming_the_parameter() {
    let mut s = bones("Lane", Side::Right, vec![point("P1", None, None, width(number(1.0), number(0.0)))], Vec::new());
    s.parameters = vec![
        Parameter::new("A".to_owned(), ParameterValue::Expression("B + 1".to_owned())),
        Parameter::new("B".to_owned(), ParameterValue::Expression("A + 1".to_owned())),
    ];
    let e = s.resolve().expect_err("A and B need each other");
    let text = e.to_string();
    assert!(text.contains("Parameter 'A' is in a cycle") && text.contains("A -> B -> A"), "{text}");

    s.parameters = vec![Parameter::new("Edge".to_owned(), ParameterValue::Expression("Nope*2".to_owned()))];
    let e = s.resolve().expect_err("Nope is not a parameter");
    let text = e.to_string();
    assert!(text.contains("Parameter 'Edge'") && text.contains("'Nope'"), "{text}");

    // A division by zero gives infinity, and 0/0 gives NaN: both refused.
    for text in ["Width/0", "0/0"] {
        s.parameters = vec![
            Parameter::new("Width".to_owned(), ParameterValue::Number(3.0)),
            Parameter::new("Edge".to_owned(), ParameterValue::Expression(text.to_owned())),
        ];
        let e = s.resolve().expect_err("not a finite number");
        let message = e.to_string();
        assert!(message.contains("Parameter 'Edge'") && message.contains("not a finite number"), "{message}");
    }

    // A chain reaches the same refusal and names the parameter that broke.
    s.parameters = vec![
        Parameter::new("Width".to_owned(), ParameterValue::Number(3.0)),
        Parameter::new("Half".to_owned(), ParameterValue::Expression("Width/0".to_owned())),
        Parameter::new("Edge".to_owned(), ParameterValue::Expression("Half*2".to_owned())),
    ];
    let e = s.resolve().expect_err("Half is not finite");
    assert!(e.to_string().contains("Parameter 'Half'"), "{e}");
}

/// Logic resolves through the piece's parameters: the branch of `if` taken
/// only follows what it names, so a cycle behind the other branch is no
/// cycle and a division by zero there is no division by zero. `min`, `max`
/// and `abs` work in the same expressions.
#[test]
fn a_parameter_expression_with_logic_follows_only_what_it_takes() {
    let mut s = bones("Lane", Side::Right, vec![point("P1", None, None, width(named("Edge"), number(0.0)))], Vec::new());
    s.parameters = vec![
        Parameter::new("X".to_owned(), ParameterValue::Number(0.0)),
        Parameter::new("Edge".to_owned(), ParameterValue::Expression("if(X > 0, 1/X, 2.5)".to_owned())),
        Parameter::new("Top", ParameterValue::Expression("max(Edge, min(1, 3)) + abs(-0.5)".to_owned())),
    ];
    let c = &s.resolve().unwrap().components[0];
    assert_eq!(c.points[0].rule, Rule::DeltaXSlope { dx: 2.5, slope: 0.0 }, "X is 0, so if takes 2.5");

    // The branch not taken names Q; with X = 0 nothing follows Q, so P and
    // Q are no cycle. With X = 1 the branch taken needs Q, which needs P.
    s.parameters = vec![
        Parameter::new("X".to_owned(), ParameterValue::Number(0.0)),
        Parameter::new("Edge".to_owned(), ParameterValue::Expression("P".to_owned())),
        Parameter::new("P".to_owned(), ParameterValue::Expression("if(X > 0, Q, 2.5)".to_owned())),
        Parameter::new("Q".to_owned(), ParameterValue::Expression("P + 1".to_owned())),
    ];
    let c = &s.resolve().unwrap().components[0];
    assert_eq!(c.points[0].rule, Rule::DeltaXSlope { dx: 2.5, slope: 0.0 });
    s.parameters[0] = Parameter::new("X".to_owned(), ParameterValue::Number(1.0));
    let e = s.resolve().expect_err("P needs Q, and Q needs P");
    assert!(e.to_string().contains("is in a cycle"), "{e}");
}

/// A chain of parameter expressions long enough to overflow the stack is
/// refused with a message; an ordinary chain still resolves.
#[test]
fn a_very_long_parameter_chain_is_refused_with_a_message() {
    let mut s = bones("Lane", Side::Right, vec![point("P1", None, None, width(number(1.0), number(0.0)))], Vec::new());
    let chain = |n: usize| {
        (0..n)
            .map(|i| {
                let value = if i + 1 < n {
                    ParameterValue::Expression(format!("P{}", i + 1))
                } else {
                    ParameterValue::Number(1.0)
                };
                Parameter::new(format!("P{i}"), value)
            })
            .collect::<Vec<_>>()
    };
    s.parameters = chain(40);
    assert!(s.resolve().is_ok(), "40 links are ordinary");
    s.parameters = chain(100_000);
    let e = s.resolve().expect_err("100000 links would overflow the stack");
    assert!(e.to_string().contains("more than 64 levels deep"), "{e}");
}

/// A chain whose links each nest deeply is refused rather than followed
/// until the stack overflows: the resolver and the expression reader share
/// one depth budget. Runs on a 1 MB stack, where the two old limits
/// (64 links of 64 levels) multiplied into an abort.
#[test]
fn a_chain_of_deeply_nested_expressions_is_refused_on_a_small_stack() {
    let outcome = std::thread::Builder::new()
        .name("chain-nesting".into())
        .stack_size(1024 * 1024)
        .spawn(|| {
            let mut s = bones("Lane", Side::Right, vec![point("P1", None, None, width(number(1.0), number(0.0)))], Vec::new());
            s.parameters = (0..60)
                .map(|i| {
                    let inner = if i + 1 < 60 { format!("P{}", i + 1) } else { "1".to_owned() };
                    Parameter::new(format!("P{i}"), ParameterValue::Expression(format!("{}{inner}{}", "(".repeat(60), ")".repeat(60))))
                })
                .collect();
            s.resolve().map(|_| ()).map_err(|e| e.to_string())
        })
        .expect("spawn the thread")
        .join()
        .expect("the resolver must neither panic nor overflow the stack");
    let text = outcome.expect_err("60 links of 60 nested parentheses reach the depth budget");
    assert!(text.contains("more than 64"), "{text}");
}

/// An expression is stored and loaded as written, and a file written before
/// expressions existed (plain numbers) still loads and resolves the same.
#[test]
fn expressions_round_trip_and_old_files_still_load() {
    let dir = TempDir::new("subassembly-expressions");
    let mut s = bones("Lane", Side::Right, vec![point("P1", None, None, width(named("Edge"), number(0.0)))], Vec::new());
    s.parameters = vec![
        Parameter::new("Width".to_owned(), ParameterValue::Number(3.5)),
        Parameter::new("Edge".to_owned(), ParameterValue::Expression("Width/2".to_owned())),
    ];
    let path = dir.join("Lane.json");
    s.save(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains(r#""value": "Width/2""#), "{text}");
    assert!(text.contains(r#""value": 3.5"#), "a number stays a number: {text}");
    let back = Subassembly::load(&path).unwrap();
    assert_eq!(back, s);
    assert_eq!(back.resolve().unwrap().components[0].points[0].rule, Rule::DeltaXSlope { dx: 1.75, slope: 0.0 });

    // The file an old build wrote: numeric values only.
    let old = dir.join("Old.json");
    std::fs::write(
        &old,
        r#"{"version":2,"name":"Old","side":"Right","parameters":[{"name":"Width","value":3.5}],
            "points":[{"name":"P1","rule":{"type":"WidthSlope","width":"Width","slope":0.0}}]}"#,
    )
    .unwrap();
    let old = Subassembly::load(&old).unwrap();
    assert_eq!(old.parameters, [Parameter::new("Width".to_owned(), ParameterValue::Number(3.5))]);
    assert_eq!(old.resolve().unwrap().components[0].points[0].rule, Rule::DeltaXSlope { dx: 3.5, slope: 0.0 });
}

/// A value cell's checks: an expression that names a value the piece does
/// not have, calls itself in a cycle, or gives no finite number is refused
/// with the resolver's reason without touching the piece; a good one reads
/// with the piece's other values on top.
#[test]
fn a_parameter_value_is_checked_without_changing_the_piece() {
    let mut s = bones("Lane", Side::Right, vec![point("P1", None, None, width(named("Edge"), number(0.0)))], Vec::new());
    s.parameters = vec![
        Parameter::new("Width".to_owned(), ParameterValue::Number(3.5)),
        Parameter::new("Edge".to_owned(), ParameterValue::Expression("Width/2".to_owned())),
    ];
    let read = |name: &str, value: ParameterValue, overrides: &[Parameter]| {
        s.parameter_problem(name, &value, overrides)
    };
    let expression = |text: &str| ParameterValue::Expression(text.to_owned());
    // A good expression reads, over another parameter and over an override.
    assert_eq!(read("Edge", expression("Width*2"), &[]), None);
    assert_eq!(
        read("Edge", expression("Width*2"), &[Parameter::new("Width".to_owned(), expression("2"))]),
        None,
        "a piece's own value is applied"
    );
    // An unknown name, a cycle (through itself or another value) and a
    // non-finite result keep the resolver's reason.
    let problem = read("Edge", expression("Nope*2"), &[]).expect("Nope is not a parameter");
    assert!(problem.contains("'Nope'") && problem.contains("Parameter 'Edge'"), "{problem}");
    let problem = read("Edge", expression("Edge*2"), &[]).expect("Edge uses itself");
    assert!(problem.contains("cycle") && problem.contains("Edge -> Edge"), "{problem}");
    let problem = read("Edge", expression("Width/0"), &[]).expect("not finite");
    assert!(problem.contains("not a finite number"), "{problem}");
    assert_eq!(read("Gone", expression("1"), &[]).as_deref(), Some("No Subassembly Parameter 'Gone' is in this piece"));
    // `width` is another name than `Width`, as the resolver's matching is
    // case-sensitive, and an unknown name is refused.
    assert!(read("Edge", expression("width*2"), &[]).is_some());
    // Nothing above changed the piece.
    assert_eq!(s.parameters[1].value, expression("Width/2"));
    assert_eq!(s.resolve().unwrap().components[0].points[0].rule, Rule::DeltaXSlope { dx: 1.75, slope: 0.0 });
}

/// A new value is checked against every parameter, not only its own: `A`
/// dividing by `B` is broken by `B` typed 0, and the reason names `A`. The
/// edited cell's own reason still comes first.
#[test]
fn a_value_that_breaks_another_parameter_is_refused_naming_it() {
    let mut s = bones("Lane", Side::Right, vec![point("P1", None, None, width(named("Edge"), number(0.0)))], Vec::new());
    s.parameters = vec![
        Parameter::new("B".to_owned(), ParameterValue::Number(2.0)),
        Parameter::new("A".to_owned(), ParameterValue::Expression("10/B".to_owned())),
    ];
    assert_eq!(s.parameter_problem("B", &ParameterValue::Number(5.0), &[]), None, "A still resolves");
    let problem = s.parameter_problem("B", &ParameterValue::Number(0.0), &[]).expect("A is broken by B = 0");
    assert!(problem.contains("Parameter 'A'"), "the broken parameter is named: {problem}");
    assert!(problem.contains("not a finite number"), "{problem}");
    // An assembly piece's own value breaks the same way.
    let over = [Parameter::new("A".to_owned(), ParameterValue::Expression("10/(B-4)".to_owned()))];
    assert_eq!(s.parameter_problem("B", &ParameterValue::Number(5.0), &over), None, "the piece's A resolves");
    let problem = s.parameter_problem("B", &ParameterValue::Number(4.0), &over).expect("the piece's A divides by zero");
    assert!(problem.contains("Parameter 'A'"), "{problem}");
    // The edited cell's own reason is reported first.
    let problem = s.parameter_problem("A", &ParameterValue::Expression("A+1".to_owned()), &[]).expect("A uses itself");
    assert!(problem.contains("cycle") && problem.contains("A -> A"), "{problem}");
    // Nothing above changed the piece.
    assert_eq!(s.parameters[0].value, ParameterValue::Number(2.0));
    assert_eq!(s.parameters[1].value, ParameterValue::Expression("10/B".to_owned()));
}

/// A file whose parameters are already broken by their own values keeps
/// letting each be fixed: `A = 1/X` and `B = 1/Y` with `X` and `Y` both `0`
/// refuses `X` because of `A`, not because `B` is broken too. Only the
/// edited cell and what the edit newly breaks are refused.
#[test]
fn an_already_broken_parameter_does_not_block_fixing_another() {
    let value = |text: &str| ParameterValue::Expression(text.to_owned());
    let mut s = bones("Lane", Side::Right, vec![point("P1", None, None, width(named("Edge"), number(0.0)))], Vec::new());
    s.parameters = vec![
        Parameter::new("A".to_owned(), value("1/X")),
        Parameter::new("B".to_owned(), value("1/Y")),
        Parameter::new("X".to_owned(), ParameterValue::Number(0.0)),
        Parameter::new("Y".to_owned(), ParameterValue::Number(0.0)),
    ];
    // Each cell can be fixed while the other's parameter is still broken.
    assert_eq!(s.parameter_problem("X", &ParameterValue::Number(2.0), &[]), None, "A is fixed; B was already broken");
    assert_eq!(s.parameter_problem("Y", &ParameterValue::Number(3.0), &[]), None, "B is fixed; A was already broken");
    // The edit is still refused when it newly breaks a parameter.
    assert_eq!(
        s.parameter_problem("X", &ParameterValue::Number(0.0), &[]),
        None,
        "A was broken by X = 0 before the edit too"
    );
    let mut good = s.clone();
    good.parameters[2].value = ParameterValue::Number(2.0);
    good.parameters[3].value = ParameterValue::Number(2.0);
    let problem = good.parameter_problem("X", &ParameterValue::Number(0.0), &[]).expect("A = 1/X breaks on X = 0");
    assert!(problem.contains("Parameter 'A'"), "the newly broken parameter is named: {problem}");
    assert!(problem.contains("not a finite number"), "{problem}");
}

/// A rename follows whole-name uses in the piece's expressions: the signed
/// rule spelling and the expression's words, not a longer name and not
/// another case. An expression name the reader cannot write refuses the
/// rename; a name with a '.' still works for rules when no expression uses
/// it.
#[test]
fn a_rename_follows_expressions_by_whole_name_and_exact_case() {
    let mut s = bones("Lane", Side::Right, vec![point("P1", None, None, width(named("Width"), number(0.0)))], Vec::new());
    s.parameters = vec![
        Parameter::new("Width".to_owned(), ParameterValue::Number(3.5)),
        Parameter::new("width".to_owned(), ParameterValue::Number(1.0)),
        Parameter::new("Edge".to_owned(), ParameterValue::Expression("WidthExtra + Width*2 - width".to_owned())),
    ];
    let mut value = s.parameters[2].value.clone();
    assert!(value.uses("Width"));
    assert!(!value.uses("Widt"), "a name must match whole");
    assert!(value.uses("WidthExtra"), "a longer name is its own name");
    assert!(value.uses("width"), "case matters");
    value.follow_rename("Width", "Half");
    assert_eq!(value, ParameterValue::Expression("WidthExtra + Half*2 - width".to_owned()));
    value.follow_rename("Width", "Gone");
    assert_eq!(value, ParameterValue::Expression("WidthExtra + Half*2 - width".to_owned()), "no such whole name");
    // Numbers are unchanged, and a name is writable in an expression only
    // when the reader's grammar can spell it.
    let mut number = ParameterValue::Number(1.0);
    number.follow_rename("Width", "Half");
    assert_eq!(number, ParameterValue::Number(1.0));
    for good in ["Width", "_a2", "A_1"] {
        assert!(expression_name(good), "{good}");
    }
    for bad in ["", "2ab", "A.B", "Width Extra", "Été", "and", "or", "not"] {
        assert!(!expression_name(bad), "{bad}");
    }
    for good in ["Not", "android", "notable"] {
        assert!(expression_name(good), "a longer or another-case word is a name: {good}");
    }
}

/// `and`, `or` and `not` cannot be written as expression names, but a file
/// that already holds a parameter with one still loads and resolves: the
/// refusal is the composer's, not the file format's.
#[test]
fn a_file_with_a_parameter_named_like_logic_still_loads() {
    let mut s = bones("Old", Side::Right, vec![point("P1", None, None, width(named("not"), number(0.0)))], Vec::new());
    s.parameters = vec![Parameter::new("not".to_owned(), ParameterValue::Number(2.5))];
    let dir = TempDir::new("subassembly-logic-name");
    let path = dir.join("old.json");
    s.save(&path).unwrap();
    let loaded = Subassembly::load(&path).unwrap();
    assert_eq!(loaded, s);
    let placed = loaded.resolve().unwrap().place(None).unwrap();
    let (x, y) = placed.get("P1_R").unwrap();
    assert!(close(x, 2.5) && close(y, 0.0), "the rule still names it: ({x}, {y})");
}

#[test]
fn a_width_or_depth_of_zero_is_refused() {
    let s = bones("Bad", Side::Right, vec![point("P1", None, None, width(number(0.0), number(0.0)))], Vec::new());
    let e = s.resolve().expect_err("a width of zero is not a horizontal segment");
    assert!(e.to_string().contains("width of 0"), "{e}");

    let s = bones("Bad", Side::Right, vec![point("P1", None, None, depth(number(0.0)))], Vec::new());
    let e = s.resolve().expect_err("a depth of zero is not a vertical segment");
    assert!(e.to_string().contains("depth of 0"), "{e}");
}

#[test]
fn a_second_use_of_a_code_on_the_same_side_gets_a_number() {
    let s = bones(
        "Double",
        Side::Right,
        vec![
            point("P1", Some("ETW"), None, width(number(1.0), number(0.0))),
            point("P2", Some("ETW"), Some("P1"), width(number(1.0), number(0.0))),
        ],
        Vec::new(),
    );
    let c = &s.resolve().unwrap().components[0];
    assert_eq!(c.points[0].name, "ETW_R");
    assert_eq!(c.points[1].name, "ETW_R2");
}

#[test]
fn below_comes_from_link_codes() {
    let s = bones(
        "Curb",
        Side::Right,
        vec![
            point("P1", None, None, width(number(1.0), number(0.0))),
            point("P2", Some("B"), Some("P1"), depth(number(0.2))),
            point("P3", Some("C"), Some("P2"), width(number(0.1), number(0.0))),
            point("P4", Some("D"), Some("P3"), depth(number(0.2))),
        ],
        vec![
            link(ORIGIN, "P1", None), // uncoded counts as Top
            link("P1", "P2", Some("Top")),
            link("P2", "P3", Some("Datum")),
            link("P3", "P4", Some("CurbFace")),
        ],
    );
    let c = &s.resolve().unwrap().components[0];
    let below: Vec<bool> = c.points.iter().map(|p| p.below).collect();
    assert_eq!(
        below,
        [false, false, true, true],
        "P2 shares a Top link; P3 and P4 only touch Datum/custom ones, so both are below"
    );
    assert_eq!(
        c.link_codes,
        [None, Some("TOP".to_owned()), Some("DATUM".to_owned()), Some("CurbFace".to_owned())],
        "a link's code takes the library's spelling (case-insensitively); an unknown one stays as written"
    );
}

#[test]
fn a_point_on_no_code_links_only_is_below() {
    let s = bones(
        "Curb",
        Side::Right,
        vec![
            point("P1", None, None, width(number(1.0), number(0.0))),
            point("P2", None, Some("P1"), depth(number(0.2))),
        ],
        vec![link(ORIGIN, "P1", Some("Top")), link("P1", "P2", None)],
    );
    let c = &s.resolve().unwrap().components[0];
    let below: Vec<bool> = c.points.iter().map(|p| p.below).collect();
    assert_eq!(below, [false, true], "P2 is only on a link with no code: out of TOP");
    assert_eq!(c.link_codes, [Some("TOP".to_owned()), None], "no code stays no code");
}

#[test]
fn a_point_with_no_links_stays_out_of_below() {
    let s = bones("Lone", Side::Right, vec![point("P1", None, None, width(number(1.0), number(0.0)))], Vec::new());
    assert!(!s.resolve().unwrap().components[0].points[0].below);
}

// --- targets and marks ---------------------------------------------------

#[test]
fn targets_are_generic_and_must_fit_the_rule() {
    let mut s = bones(
        "Daylight",
        Side::Right,
        vec![{
            let mut p = point("P1", Some("DL"), None, RuleTemplate::SlopeToSurface { cut: number(2.0), fill: number(4.0) });
            p.target = Some("Ground".to_owned());
            p
        }],
        Vec::new(),
    );
    s.targets = vec![TargetDef { name: "Ground".to_owned(), kind: TargetKind::Surface }];
    assert!(s.resolve().is_ok());

    // A surface target on a width rule makes no sense.
    s.points[0].rule = width(number(2.0), number(-4.0));
    let e = s.resolve().expect_err("a width rule does not use the ground");
    assert!(e.to_string().contains("surface target"), "{e}");

    // An offset target needs a horizontal distance.
    s.targets = vec![TargetDef { name: "Ground".to_owned(), kind: TargetKind::Offset }];
    s.points[0].rule = RuleTemplate::DeltaYAngle { dy: number(0.2), angle: number(90.0) };
    let e = s.resolve().expect_err("no horizontal distance to target");
    assert!(e.to_string().contains("no horizontal distance"), "{e}");

    // An elevation target is ignored by a daylight.
    s.targets = vec![TargetDef { name: "Ground".to_owned(), kind: TargetKind::Elevation }];
    s.points[0].rule = RuleTemplate::SlopeToSurface { cut: number(2.0), fill: number(4.0) };
    let e = s.resolve().expect_err("a daylight ignores elevation targets");
    assert!(e.to_string().contains("daylight ignores elevation targets"), "{e}");
}

#[test]
fn an_offset_target_fits_a_width_or_depth_rule() {
    for rule in [width(number(3.5), number(-2.0)), depth(number(0.2))] {
        let mut s = bones(
            "Edge",
            Side::Right,
            vec![{
                let mut p = point("P1", Some("E"), None, rule);
                p.target = Some("Edge".to_owned());
                p
            }],
            Vec::new(),
        );
        s.targets = vec![TargetDef { name: "Edge".to_owned(), kind: TargetKind::Offset }];
        assert!(s.resolve().is_ok());
    }
}

#[test]
fn an_undeclared_target_is_refused() {
    let mut s = bones("Edge", Side::Right, vec![point("P1", None, None, width(number(3.5), number(0.0)))], Vec::new());
    s.points[0].target = Some("Edge".to_owned());
    let e = s.resolve().expect_err("Edge is not declared");
    assert!(e.to_string().contains("uses target 'Edge', which is not declared"), "{e}");
}

#[test]
fn target_problem_names_what_resolve_refuses_and_nothing_else() {
    let mut s = bones("Edge", Side::Right, vec![point("P1", None, None, width(number(3.5), number(0.0)))], Vec::new());
    // A point with no slots is fine, and so is a name that is not in the file.
    assert_eq!(s.target_problem("P1"), None);
    assert_eq!(s.target_problem("P9"), None);

    // Undeclared, as `an_undeclared_target_is_refused` shows for resolve.
    s.points[0].target = Some("Edge".to_owned());
    let problem = s.target_problem("P1").expect("Edge is not declared");
    assert!(problem.contains("uses target 'Edge', which is not declared"), "{problem}");

    // A width rule fits an offset or an elevation target, but not a surface.
    s.targets = vec![TargetDef { name: "Edge".to_owned(), kind: TargetKind::Elevation }];
    assert_eq!(s.target_problem("P1"), None, "an elevation target fits a width rule");

    // An elevation slot must name an elevation target.
    s.points[0].elevation_target = Some("Edge".to_owned());
    s.targets = vec![TargetDef { name: "Edge".to_owned(), kind: TargetKind::Offset }];
    let problem = s.target_problem("P1").expect("an offset target cannot be the elevation slot");
    assert!(problem.contains("declared as an offset target"), "{problem}");

    // And a target the rule cannot use is refused by kind.
    s.points[0].elevation_target = None;
    s.targets = vec![TargetDef { name: "Edge".to_owned(), kind: TargetKind::Surface }];
    let problem = s.target_problem("P1").expect("a width rule does not use the ground");
    assert!(problem.contains("surface target"), "{problem}");

    // The same point and targets are refused by resolve, with the same says.
    let e = s.resolve().expect_err("the surface target is refused");
    assert_eq!(problem, e.to_string());
}

#[test]
fn an_offset_and_an_elevation_target_together_round_trip() {
    let mut s = bones(
        "Lane",
        Side::Right,
        vec![{
            let mut p = point("P1", Some("E"), None, width(named("Width"), number(-2.0)));
            p.target = Some("Edge".to_owned());
            p.elevation_target = Some("Road".to_owned());
            p
        }],
        Vec::new(),
    );
    s.parameters = vec![Parameter::new("Width".to_owned(), ParameterValue::Number(3.5))];
    s.targets = vec![
        TargetDef { name: "Edge".to_owned(), kind: TargetKind::Offset },
        TargetDef { name: "Road".to_owned(), kind: TargetKind::Elevation },
    ];
    s.resolve().unwrap();

    let dir = TempDir::new("subassembly-two-targets");
    let path = dir.join("lane.json");
    s.save(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"elevation_target\": \"Road\""), "{text}");
    let loaded = Subassembly::load(&path).unwrap();
    assert_eq!(loaded, s);
    assert_eq!(loaded.points[0].elevation_target.as_deref(), Some("Road"));
    assert_eq!(loaded.points[0].target.as_deref(), Some("Edge"));
}

#[test]
fn a_point_without_an_elevation_target_writes_no_field() {
    let s = bones("Lane", Side::Right, vec![point("P1", None, None, width(number(1.0), number(0.0)))], Vec::new());
    let dir = TempDir::new("subassembly-no-elevation-target");
    let path = dir.join("lane.json");
    s.save(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("elevation_target"), "absent means absent: {text}");
}

#[test]
fn a_bad_elevation_target_is_refused() {
    let mut s = bones(
        "Lane",
        Side::Right,
        vec![{
            let mut p = point("P1", None, None, width(number(3.5), number(-2.0)));
            p.elevation_target = Some("Road".to_owned());
            p
        }],
        Vec::new(),
    );

    // Not declared.
    let e = s.resolve().expect_err("Road is not declared");
    assert!(e.to_string().contains("uses target 'Road', which is not declared"), "{e}");

    // Declared, but as an offset slot: a point's elevation target must name
    // an elevation slot.
    s.targets = vec![TargetDef { name: "Road".to_owned(), kind: TargetKind::Offset }];
    let e = s.resolve().expect_err("Road is not an elevation slot");
    assert!(e.to_string().contains("as its elevation target, but it is declared as an offset target"), "{e}");
}

#[test]
fn cut_and_fill_marks_are_kept_in_the_file() {
    let s = bones(
        "Curb",
        Side::Right,
        vec![
            {
                let mut p = point("P1", Some("A"), None, width(number(1.0), number(0.0)));
                p.mark = Mark::CutOnly;
                p
            },
            {
                let mut p = point("P2", Some("B"), Some("P1"), depth(number(0.2)));
                p.mark = Mark::FillOnly;
                p
            },
        ],
        vec![{
            let mut l = link("P1", "P2", Some("Top"));
            l.mark = Mark::FillOnly;
            l
        }],
    );
    let dir = TempDir::new("subassembly-marks");
    let path = dir.join("curb.json");
    s.save(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"cut_only\""), "{text}");
    assert!(text.contains("\"fill_only\""), "{text}");
    let loaded = Subassembly::load(&path).unwrap();
    assert_eq!(loaded, s);
    assert_eq!(loaded.points[0].mark, Mark::CutOnly);
    assert_eq!(loaded.points[1].mark, Mark::FillOnly);
    assert_eq!(loaded.links[0].mark, Mark::FillOnly);
}

// --- files ---------------------------------------------------------------

#[test]
fn round_trip_by_path_keeps_geometry_codes_values_targets_and_shapes() {
    let lane = polyline(vec![[10.0, 20.0], [13.5, 20.0], [13.5, 19.93]]);
    let mut s = Subassembly::from_geometry("Lane", Side::Right, [10.0, 20.0], &[lane]).unwrap();
    s.parameters = vec![Parameter::new("Width".to_owned(), ParameterValue::Number(3.5))];
    s.targets = vec![TargetDef { name: "Edge".to_owned(), kind: TargetKind::Offset }];
    s.points[0].rule = width(named("Width"), number(-2.0));
    s.points[0].codes = vec!["ETW".to_owned()];
    s.points[0].target = Some("Edge".to_owned());
    s.points[0].superelevation = true;
    s.points[0].line_by_name = true;
    s.points[1].codes = vec!["ETWB".to_owned()];
    s.points[1].mark = Mark::CutOnly;
    s.links[0].codes = vec!["Top".to_owned()];
    s.links[1].codes = vec!["Datum".to_owned()];
    s.shapes.push(ShapeTemplate { rme: Vec::new(),
        name: "Pave".to_owned(),
        code: Some("Pavement".to_owned()),
        points: vec![ORIGIN.to_owned(), "P1".to_owned(), "P2".to_owned()],
        look: None,
    });

    let dir = TempDir::new("subassembly-round-trip");
    let path = dir.join("nested/lane.json");
    s.save(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"version\": 2"), "{text}");
    assert!(text.contains("\"Width\""), "{text}");
    assert!(text.contains("\"cut_only\""), "{text}");
    assert!(text.contains("\"Datum\""), "{text}");
    assert!(text.contains("\"Polyline\""), "{text}");
    assert!(text.contains("\"line_by_name\": true"), "{text}");

    let loaded = Subassembly::load(&path).unwrap();
    assert_eq!(loaded, s);
    assert_eq!(loaded.resolve().unwrap(), s.resolve().unwrap());
    let shape = &loaded.resolve().unwrap().components[0].shapes[0];
    assert_eq!(shape.material.as_deref(), Some("Pavement"), "a shape's code is its material");
}

#[test]
fn load_refuses_an_unknown_version() {
    let dir = TempDir::new("subassembly-version");
    let path = dir.join("future.json");
    std::fs::write(&path, r#"{"version":4,"name":"X","side":"Right","points":[],"links":[]}"#).unwrap();
    let e = Subassembly::load(&path).expect_err("version 4 is not this build's");
    assert!(e.to_string().contains("version 4"), "{e}");
    assert!(e.to_string().contains(path.to_str().unwrap()), "the error names the file: {e}");
}

#[test]
fn load_reads_the_version_before_the_shape() {
    let dir = TempDir::new("subassembly-version-shape");
    let path = dir.join("future.json");
    // A newer file need not have this build's fields at all; that is still
    // a version error, not a parse error naming a field.
    std::fs::write(&path, r#"{"version":4,"kind":"future","subassemblies":[]}"#).unwrap();
    let e = Subassembly::load(&path).expect_err("version 4 is not this build's");
    let msg = e.to_string();
    assert!(msg.contains("version 4") && msg.contains("not supported"), "{msg}");
    assert!(!msg.contains("missing field"), "a future shape is not a parse error: {msg}");

    std::fs::write(&path, r#"{"name":"X","side":"Right","points":[],"links":[]}"#).unwrap();
    let e = Subassembly::load(&path).expect_err("no version");
    assert!(e.to_string().contains("no version number"), "{e}");
}

#[test]
fn a_logic_block_this_build_does_not_understand_is_refused() {
    let dir = TempDir::new("subassembly-logic");
    let path = dir.join("logic.json");
    let cases = [
        (r#"{"version":2,"name":"X","side":"Right","points":[],"logic":{"if":"cut","then":"P1"}}"#, false),
        (r#"{"version":2,"name":"X","side":"Right","points":[],"logic":{}}"#, true),
        (r#"{"version":2,"name":"X","side":"Right","points":[],"logic":null}"#, true),
        (r#"{"version":2,"name":"X","side":"Right","points":[],"logic":[]}"#, true),
    ];
    for (text, ok) in cases {
        std::fs::write(&path, text).unwrap();
        match Subassembly::load(&path) {
            Ok(_) => assert!(ok, "logic was silently accepted: {text}"),
            Err(e) => {
                assert!(!ok, "{text}: {e}");
                assert!(e.to_string().contains("logic block"), "{e}");
                assert!(e.to_string().contains("does not understand"), "{e}");
            }
        }
    }
}

#[test]
fn unknown_fields_are_refused() {
    let dir = TempDir::new("subassembly-unknown");
    let path = dir.join("bad.json");
    std::fs::write(&path, r#"{"version":2,"name":"X","side":"Right","points":[],"colour":"red"}"#).unwrap();
    let e = Subassembly::load(&path).expect_err("colour is not a field");
    assert!(e.to_string().contains("unknown field"), "{e}");
}

#[test]
fn bad_geometry_is_refused() {
    let origin = [0.0, 0.0];
    let e = Subassembly::from_geometry("Lane", Side::Right, origin, &[]).unwrap_err();
    assert!(e.to_string().contains("no geometry"), "{e}");

    let e = Subassembly::from_geometry("Lane", Side::Right, [f64::INFINITY, 0.0], &[polyline(vec![[0.0, 0.0], [1.0, 0.0]])])
        .unwrap_err();
    assert!(e.to_string().contains("origin is not a finite point"), "{e}");

    let e = Subassembly::from_geometry("Lane", Side::Right, origin, &[polyline(vec![[0.0, 0.0], [0.0, 0.0]])]).unwrap_err();
    assert!(e.to_string().contains("same point twice"), "{e}");

    let e = Subassembly::from_geometry("Lane", Side::Right, origin, &[polyline(vec![[0.0, 0.0], [f64::NAN, 1.0]])]).unwrap_err();
    assert!(e.to_string().contains("not a finite point"), "{e}");

    let e = Subassembly::from_geometry("Lane", Side::Right, origin, &[Entity::Circle { center: [0.0, 0.0], radius: 0.0, segments: 8 }])
        .unwrap_err();
    assert!(e.to_string().contains("radius"), "{e}");

    let e = Subassembly::from_geometry(
        "Lane",
        Side::Right,
        origin,
        &[Entity::Arc { center: [0.0, 0.0], radius: 1.0, start_angle: 30.0, end_angle: 30.0, segments: 8 }],
    )
    .unwrap_err();
    assert!(e.to_string().contains("same angle"), "{e}");

    let e = Subassembly::from_geometry(
        "Lane",
        Side::Right,
        origin,
        &[Entity::Circle { center: [0.0, 0.0], radius: 1.0, segments: 2 }],
    )
    .unwrap_err();
    assert!(e.to_string().contains("at least 3 segment"), "{e}");

    let e = Subassembly::from_geometry(
        "Lane",
        Side::Right,
        origin,
        &[Entity::Circle { center: [0.0, 0.0], radius: 1.0, segments: MAX_CURVE_SEGMENTS + 1 }],
    )
    .unwrap_err();
    assert!(e.to_string().contains("the most is"), "{e}");
}

#[test]
fn bad_bones_are_refused() {
    let s = bones(
        "Bad",
        Side::Right,
        vec![point("P1", None, None, width(number(1.0), number(0.0))), point("P1", None, None, width(number(1.0), number(0.0)))],
        Vec::new(),
    );
    let e = s.resolve().expect_err("two points named P1");
    assert!(e.to_string().contains("Point name 'P1' is used twice"), "{e}");

    let s = bones("Bad", Side::Right, vec![point("P1", None, None, width(number(1.0), number(0.0)))], vec![link("P1", "Gone", None)]);
    let e = s.resolve().expect_err("the link names a point that is not there");
    assert!(e.to_string().contains("unknown point 'Gone'"), "{e}");

    let s = bones("Bad", Side::Right, vec![point("P1", None, None, width(number(1.0), number(0.0)))], vec![link("P1", "P1", None)]);
    let e = s.resolve().expect_err("a link to itself");
    assert!(e.to_string().contains("to itself"), "{e}");

    let s = bones("Bad", Side::Right, vec![point("P2", None, Some("P1"), width(number(1.0), number(0.0)))], Vec::new());
    let e = s.resolve().expect_err("P1 is not defined before P2");
    assert!(e.to_string().contains("not defined before it"), "{e}");

    let mut s = bones("Bad", Side::Right, vec![point("P1", Some(" "), None, width(number(1.0), number(0.0)))], Vec::new());
    let e = s.resolve().expect_err("an empty code");
    assert!(e.to_string().contains("empty code"), "{e}");

    s = bones("Bad", Side::Right, vec![point("P1", None, None, width(number(1.0), number(0.0)))], Vec::new());
    s.shapes = vec![ShapeTemplate { rme: Vec::new(), name: "S".to_owned(), code: None, points: vec!["P1".to_owned(), "P1".to_owned()], look: None }];
    let e = s.resolve().expect_err("a shape needs three points");
    assert!(e.to_string().contains("at least three points"), "{e}");

    s.shapes = vec![ShapeTemplate { rme: Vec::new(), name: "S".to_owned(), code: None, points: vec!["P1".to_owned(), "P1".to_owned(), "Gone".to_owned()], look: None }];
    let e = s.resolve().expect_err("the shape names an unknown point");
    assert!(e.to_string().contains("unknown point 'Gone'"), "{e}");
}

#[test]
fn damaged_files_are_refused() {
    let dir = TempDir::new("subassembly-damaged");
    let path = dir.join("bad.json");
    for (text, what) in [
        ("", "empty file"),
        ("{\"version\":2,\"name\":\"X\"", "truncated"),
        ("null", "null"),
        ("[1,2,3]", "an array"),
        (r#"{"version":2,"name":"X","side":"Sideways","points":[],"links":[]}"#, "unknown side"),
        (r#"{"version":2,"name":"X","side":"Right","points":{},"links":[]}"#, "points not an array"),
        (
            r#"{"version":2,"name":"X","side":"Right","points":[{"name":"P1","rule":{"type":"DeltaXY","dx":1e400,"dy":0}}],"links":[]}"#,
            "number out of range",
        ),
        (
            r#"{"version":2,"name":"X","side":"Right","points":[{"name":"P1","rule":{"type":"DeltaXY","dx":null,"dy":0}}],"links":[]}"#,
            "null offset",
        ),
        (
            r#"{"version":2,"name":"X","side":"Right","points":[{"name":"P1","rule":{"type":"Diagonal","dx":1,"dy":0}}],"links":[]}"#,
            "unknown rule",
        ),
        (
            r#"{"version":2,"name":"X","side":"Right","points":[{"name":"P1","rule":{"type":"DeltaXY","dx":1,"dy":0},"mark":"sometimes"}],"links":[]}"#,
            "unknown mark",
        ),
    ] {
        std::fs::write(&path, text).unwrap();
        let e = Subassembly::load(&path).expect_err(what);
        assert!(e.to_string().contains(path.to_str().unwrap()), "{what} names the file: {e}");
    }
    // No points and no links: a component with only the origin, sound.
    std::fs::write(&path, r#"{"version":2,"name":"X","side":"Right","points":[],"links":[]}"#).unwrap();
    let s = Subassembly::load(&path).expect("an empty component loads");
    assert!(s.resolve().is_ok(), "it resolves to an empty component");
}

#[test]
fn save_refuses_an_invalid_subassembly_and_writes_nothing() {
    let s = bones("Lane", Side::Right, vec![point("P1", None, None, width(number(0.0), number(0.0)))], Vec::new());
    let dir = TempDir::new("subassembly-save-bad");
    let path = dir.join("lane.json");
    let e = s.save(&path).expect_err("a width of zero is refused");
    assert!(e.to_string().contains("width of 0"), "{e}");
    assert!(!path.exists(), "a refused save writes no file");
}

#[test]
fn the_assembly_version_constant_is_separate() {
    assert_eq!(ASSEMBLY_VERSION, 1);
    assert_eq!(VERSION, 2);
}

// --- the shared P-code library ------------------------------------------

#[test]
fn a_new_code_library_has_the_starter_lists() {
    let library = PCodeLibrary::default();
    assert_eq!(library.version, CODES_VERSION);
    library.validate().unwrap();
    assert!(library.find_point("EOP").expect("EOP is there").side, "EOP takes the assigned side");
    assert!(!library.find_point("cl").expect("codes are found ignoring case").side, "CL is the centreline: no side");
    assert!(library.find_point("LOG_TOP").expect("LOG_TOP is there").side);
    assert!(library.find_point("TOP").is_none(), "TOP is a link code, not a point code");
    assert_eq!(library.find_link("top"), Some(TOP_LINK), "link codes are found ignoring case");
    assert_eq!(library.find_link("Datum"), Some(DATUM_LINK));
    assert!(library.find_link("EOP").is_none(), "EOP is a point code, not a link code");
}

#[test]
fn a_code_library_round_trips_by_path() {
    let dir = TempDir::new("codes-round-trip");
    let mut library = PCodeLibrary::default();
    library.add_point(PCode { name: "ETW".to_owned(), side: true }).unwrap();
    library.add_link("SUBGRADE").unwrap();
    let path = PCodeLibrary::path(dir.path());
    assert_eq!(path.file_name().unwrap(), "codes.json");
    library.save(&path).unwrap();
    let loaded = PCodeLibrary::load(&path).unwrap();
    assert_eq!(loaded, library);
    assert!(loaded.find_point("ETW").is_some(), "an added point code is saved");
    assert_eq!(loaded.find_link("SUBGRADE"), Some("SUBGRADE"), "an added link code is saved");
}

#[test]
fn a_code_library_adds_and_refuses_bad_codes() {
    let mut library = PCodeLibrary::default();
    library.add_point(PCode { name: "ETW".to_owned(), side: true }).unwrap();
    assert_eq!(library.find_point("etw").unwrap().name, "ETW");

    let e = library.add_point(PCode { name: "eop".to_owned(), side: true }).expect_err("already there, ignoring case");
    assert!(e.to_string().contains("already in the library"), "{e}");
    let e = library.add_point(PCode { name: "  ".to_owned(), side: true }).expect_err("no name");
    assert!(e.to_string().contains("empty"), "{e}");
    let e = library.add_point(PCode { name: " EOP ".to_owned(), side: true }).expect_err("spaces at its ends");
    assert!(e.to_string().contains("spaces at its ends"), "{e}");

    library.add_link("SUBGRADE").unwrap();
    let e = library.add_link("datum").expect_err("already there, ignoring case");
    assert!(e.to_string().contains("already in the library"), "{e}");
    let e = library.add_link(" ").expect_err("no name");
    assert!(e.to_string().contains("empty"), "{e}");

    library.points.push(PCode { name: "EOP".to_owned(), side: true });
    let e = library.validate().expect_err("a duplicate point code is refused");
    assert!(e.to_string().contains("twice"), "{e}");
    library.points.pop();
    library.links.push("top".to_owned());
    let e = library.validate().expect_err("a duplicate link code is refused");
    assert!(e.to_string().contains("twice"), "{e}");
}

#[test]
fn a_code_library_deletes_codes() {
    let mut library = PCodeLibrary::default();
    let removed = library.remove_point("cl").expect("CL is there");
    assert_eq!(removed, PCode { name: "CL".to_owned(), side: false });
    assert!(library.find_point("CL").is_none());
    let e = library.remove_point("CL").expect_err("it is gone");
    assert!(e.to_string().contains("not in the library"), "{e}");

    assert_eq!(library.remove_link("datum").unwrap(), "DATUM");
    assert!(library.find_link("DATUM").is_none());
    let e = library.remove_link("DATUM").expect_err("it is gone");
    assert!(e.to_string().contains("not in the library"), "{e}");
    library.validate().expect("deleting starter codes leaves a valid library");
}

#[test]
fn a_code_library_renames_codes_in_both_lists() {
    let mut library = PCodeLibrary::default();
    library.rename_point("eop", "EOP_EDGE").expect("the old name is found ignoring case");
    assert!(library.find_point("EOP").is_none());
    let renamed = library.find_point("eop_edge").expect("the new name is there");
    assert_eq!(renamed.name, "EOP_EDGE");
    assert!(renamed.side, "the side setting stays");
    library.rename_point("cl", "CL").expect("a case-only rename is allowed");
    assert_eq!(library.find_point("cl").unwrap().name, "CL");

    let e = library.rename_point("CL", "eop_edge").expect_err("the new name is taken, ignoring case");
    assert!(e.to_string().contains("already in the library"), "{e}");
    let e = library.rename_point("NOPE", "X").expect_err("no such code");
    assert!(e.to_string().contains("not in the library"), "{e}");
    let e = library.rename_point("CL", " ").expect_err("an empty name");
    assert!(e.to_string().contains("empty"), "{e}");
    let e = library.rename_point("CL", " CL").expect_err("spaces at its ends");
    assert!(e.to_string().contains("spaces at its ends"), "{e}");

    library.rename_link("datum", "SUBGRADE").expect("link codes rename too");
    assert_eq!(library.find_link("subgrade"), Some("SUBGRADE"));
    assert!(library.find_link("DATUM").is_none());
    let e = library.rename_link("SUBGRADE", "TOP").expect_err("the new name is taken");
    assert!(e.to_string().contains("already in the library"), "{e}");
    let e = library.rename_link("NOPE", "X").expect_err("no such code");
    assert!(e.to_string().contains("not in the library"), "{e}");
    library.validate().expect("renaming leaves a valid library");
}

#[test]
fn an_old_code_library_without_links_loads_with_the_starter_links() {
    let dir = TempDir::new("codes-old");
    let path = dir.join("codes.json");
    // The #1494 file: version and point codes, before links were added.
    std::fs::write(&path, r#"{"version":1,"points":[{"name":"EOP"},{"name":"CL","side":false}]}"#).unwrap();
    let library = PCodeLibrary::load(&path).expect("an old library loads");
    assert_eq!(library.links, [TOP_LINK.to_owned(), DATUM_LINK.to_owned()], "the starter links are added");
    assert!(library.find_point("EOP").unwrap().side);
    // An empty list written out stays empty: only a missing key gets the starters.
    std::fs::write(&path, r#"{"version":1,"points":[],"links":[]}"#).unwrap();
    assert!(PCodeLibrary::load(&path).unwrap().links.is_empty());
}

#[test]
fn a_code_library_load_refuses_an_unknown_version() {
    let dir = TempDir::new("codes-version");
    let path = dir.join("codes.json");
    for (text, what) in [
        (r#"{"version":2,"points":[],"links":[]}"#, "version 2 is not supported"),
        (r#"{"points":[],"links":[]}"#, "no version number"),
    ] {
        std::fs::write(&path, text).unwrap();
        let e = PCodeLibrary::load(&path).expect_err(what);
        assert!(e.to_string().contains(path.to_str().unwrap()), "{what} names the file: {e}");
    }

    std::fs::write(&path, r#"{"version":1,"points":[{"name":"EOP"},{"name":"eop"}],"links":[]}"#).unwrap();
    let e = PCodeLibrary::load(&path).expect_err("a duplicate in the file");
    assert!(e.to_string().contains("twice"), "{e}");

    std::fs::write(&path, r#"{"version":1,"points":[{"name":"EOP"},{"name":"CL","side":false}],"links":["TOP"]}"#)
        .unwrap();
    let library = PCodeLibrary::load(&path).unwrap();
    assert!(library.find_point("EOP").unwrap().side, "a code's side defaults to true");
    assert!(!library.find_point("CL").unwrap().side);
    assert_eq!(library.find_link("TOP"), Some("TOP"));
}

// --- codes name the feature lines ---------------------------------------

#[test]
fn a_code_with_no_side_takes_no_suffix() {
    let s = bones(
        "Crown",
        Side::Right,
        vec![
            point("P1", Some("CL"), None, width(number(1.0), number(0.0))),
            point("P2", Some("CL"), Some("P1"), width(number(1.0), number(0.0))),
        ],
        Vec::new(),
    );
    let c = &s.resolve().unwrap().components[0];
    assert_eq!(c.points[0].name, "CL", "the centreline code takes no side");
    assert_eq!(c.points[1].name, "CL2", "a second use gets a number, with no underscore");
}

#[test]
fn the_assignment_side_names_the_code() {
    let s = bones(
        "Lane",
        Side::Left,
        vec![point("P1", Some("eop"), None, width(number(3.5), number(-2.0)))],
        Vec::new(),
    );
    let c = &s.resolve().unwrap().components[0];
    assert_eq!(c.points[0].name, "EOP_L", "the library's spelling and the piece's side");
}

#[test]
fn a_loaded_library_can_add_a_sideless_code() {
    let mut library = PCodeLibrary::default();
    library.add_point(PCode { name: "CROWN".to_owned(), side: false }).unwrap();
    let s = bones(
        "Crown",
        Side::Left,
        vec![point("P1", Some("crown"), None, width(number(1.0), number(0.0)))],
        Vec::new(),
    );
    let c = &s.resolve_with(&library).unwrap().components[0];
    assert_eq!(c.points[0].name, "CROWN", "a user's no-side code takes no suffix");
    // Unknown to the default library, the same code takes a side.
    assert_eq!(s.resolve().unwrap().components[0].points[0].name, "crown_L");
}

#[test]
fn a_ticked_point_names_its_line_by_its_point_name() {
    let mut p1 = point("P1", Some("EOP"), None, width(number(3.5), number(-2.0)));
    p1.line_by_name = true;
    let s = bones("Lane", Side::Right, vec![p1], Vec::new());
    assert_eq!(s.resolve().unwrap().components[0].points[0].name, "P1_R", "the tick wins over the code");

    let mut p1 = point("P1", None, None, width(number(3.5), number(-2.0)));
    p1.line_by_name = true;
    let s = bones("Lane", Side::Right, vec![p1], Vec::new());
    assert_eq!(s.resolve().unwrap().components[0].points[0].name, "P1_R", "a point with no code still makes its line");
}

#[test]
fn code_warnings_list_points_and_links_with_no_or_unknown_code() {
    let mut ticked = point("P4", None, Some("P3"), width(number(0.5), number(0.0)));
    ticked.line_by_name = true;
    let s = bones(
        "Lane",
        Side::Right,
        vec![
            point("P1", Some("EOP"), None, width(number(3.5), number(-2.0))),
            point("P2", None, Some("P1"), width(number(1.0), number(0.0))),
            point("P3", Some("XYZ"), Some("P2"), width(number(1.0), number(0.0))),
            ticked,
        ],
        vec![
            link("Origin", "P1", Some("top")), // in the library, in any case
            link("P1", "P2", None),            // no code
            link("P2", "P3", Some("WXYZ")),    // not in the link library
        ],
    );
    let library = PCodeLibrary::default();
    let warnings = s.code_warnings(&library);
    assert_eq!(
        warnings,
        vec![
            CodeWarning::Point { point: "P2".to_owned(), code: None },
            CodeWarning::Point { point: "P3".to_owned(), code: Some("XYZ".to_owned()) },
            CodeWarning::Link { link: 3, code: Some("WXYZ".to_owned()) },
        ],
        "a ticked point needs no code, a known link code is fine in any case, and a link with no code is no warning"
    );
    assert!(warnings[0].message().contains("'P2' has no P-code"), "{}", warnings[0].message());
    assert!(warnings[1].message().contains("'XYZ', which is not in the library"), "{}", warnings[1].message());
    assert!(warnings[2].message().contains("'WXYZ', which is not in the library"), "{}", warnings[2].message());

    // Warnings only: the file still resolves (unknown codes named as
    // written) and saves.
    let assembly = s.resolve_with(&library).expect("a bad code never blocks");
    assert!(assembly.components[0].points.iter().any(|p| p.name == "XYZ_R"));
    let dir = TempDir::new("subassembly-warnings");
    s.save(&dir.join("lane.json")).expect("a bad code never blocks Save");
}

#[test]
fn the_code_warning_is_the_users_text() {
    assert_eq!(CODE_WARNING, "Without proper P-codes, feature lines may not work properly.");
}

#[test]
fn renaming_a_point_follows_every_use_and_keeps_its_targets() {
    let mut p1 = point("P1", Some("EOP"), None, width(number(3.5), number(-2.0)));
    p1.target = Some("Edge".to_owned());
    let mut s = bones(
        "Lane",
        Side::Right,
        vec![
            p1,
            point("P2", Some("CL"), Some("P1"), depth(number(0.07))),
            point("P3", None, Some("P2"), width(number(1.0), number(0.0))),
        ],
        vec![link(ORIGIN, "P1", None), link("P1", "P2", Some("TOP")), link("P2", "P3", None)],
    );
    s.targets = vec![TargetDef { name: "Edge".to_owned(), kind: TargetKind::Offset }];
    s.shapes = vec![ShapeTemplate { rme: Vec::new(),
        name: "Pavement".to_owned(),
        code: None,
        points: vec!["P1".to_owned(), "P2".to_owned(), "P3".to_owned()],
        look: None,
    }];

    let name = s.rename_point("P2", " Crown ").unwrap();
    assert_eq!(name, "Crown", "the stored name is trimmed");
    assert_eq!(s.points.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["P1", "Crown", "P3"]);
    assert_eq!(s.points[2].from.as_deref(), Some("Crown"), "the later point's From follows");
    assert_eq!(s.points[1].from.as_deref(), Some("P1"), "the renamed point's own From stays");
    assert_eq!(
        s.links,
        vec![link(ORIGIN, "P1", None), link("P1", "Crown", Some("TOP")), link("Crown", "P3", None)]
    );
    assert_eq!(s.shapes[0].points, ["P1", "Crown", "P3"]);
    assert_eq!(s.points[0].target.as_deref(), Some("Edge"), "a target slot is its own name, not the point's");
    assert!(s.bones().is_ok(), "the file still checks");
    s.save(&TempDir::new("subassembly-rename").join("Lane.json")).expect("the renamed file saves");
}

#[test]
fn a_point_rename_is_refused_for_a_name_the_file_cannot_use() {
    let mut s = bones(
        "Lane",
        Side::Right,
        vec![
            point("P1", None, None, width(number(1.0), number(0.0))),
            point("P2", None, Some("P1"), width(number(1.0), number(0.0))),
        ],
        Vec::new(),
    );
    assert!(s.rename_point("P1", "").unwrap_err().to_string().contains("empty"));
    assert!(s.rename_point("P1", "   ").unwrap_err().to_string().contains("empty"));
    assert!(s.rename_point("P1", "origin").unwrap_err().to_string().contains("origin"), "the origin's name is taken");
    assert!(s.rename_point("P1", "p2").unwrap_err().to_string().contains("used twice"), "names compare ignoring case");
    assert!(s.rename_point("P9", "P3").unwrap_err().to_string().contains("No point 'P9'"));
    // A case-only rename of the point itself is allowed, and its uses follow.
    assert_eq!(s.rename_point("P1", "p1").unwrap(), "p1");
    assert_eq!(s.points[0].name, "p1");
    assert_eq!(s.points[1].from.as_deref(), Some("p1"));
    // Renaming to its own name changes nothing.
    assert_eq!(s.rename_point("p1", " p1 ").unwrap(), "p1");
    assert_eq!(s.rename_point("p1", "p1").unwrap(), "p1");
}
