// SPDX-License-Identifier: LGPL-2.1-or-later
//! Assembly files: pieces stacked from the centreline, attach points,
//! values, Mirror and resolution to the corridor's assembly.

use civil_engine::corridor::Side;
use civil_engine::subassembly::{
    AssemblyFile, LinkTemplate, Mark, ParamValue, Parameter, ParameterValue, PCodeLibrary, Piece, PointTemplate, RuleTemplate,
    Subassembly, TargetKind, ASSEMBLY_VERSION, VERSION,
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

/// A lane 3.5 m wide, 2 % down, with a 0.07 m pavement depth.
fn lane() -> Subassembly {
    Subassembly {
        version: VERSION,
        name: "Lane".to_owned(),
        side: Side::Right,
        parameters: vec![Parameter::new("Width".to_owned(), ParameterValue::Number(3.5))],
        targets: Vec::new(),
        geometry: Vec::new(),
        points: vec![
            point("P1", Some("ETW"), None, RuleTemplate::WidthSlope { width: named("Width"), slope: number(-2.0) }),
            point("P2", Some("ETWB"), Some("P1"), RuleTemplate::Depth { depth: number(0.07) }),
        ],
        links: vec![link("Origin", "P1", Some("Top")), link("P1", "P2", Some("Datum"))],
        shapes: Vec::new(),
        logic: None,
    }
}

/// A 1 m shoulder at 4 % down.
fn shoulder() -> Subassembly {
    Subassembly {
        version: VERSION,
        name: "Shoulder".to_owned(),
        side: Side::Right,
        parameters: Vec::new(),
        targets: Vec::new(),
        geometry: Vec::new(),
        points: vec![point("S", Some("SH"), None, RuleTemplate::WidthSlope { width: number(1.0), slope: number(-4.0) })],
        links: vec![link("Origin", "S", Some("Top"))],
        shapes: Vec::new(),
        logic: None,
    }
}

fn assembly(name: &str, pieces: Vec<Piece>) -> AssemblyFile {
    AssemblyFile { version: ASSEMBLY_VERSION, name: name.to_owned(), pieces }
}

fn piece(subassembly: &str, attach: Option<&str>, mirror: bool) -> Piece {
    Piece {
        subassembly: subassembly.to_owned(),
        side: None,
        attach: attach.map(str::to_owned),
        values: Vec::new(),
        mirror,
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn pieces_stack_from_their_attach_points() {
    let file = assembly(
        "Road",
        vec![piece("Lane", None, false), piece("Shoulder", Some("ETW_R"), false)],
    );
    let a = file.resolve(&[lane(), shoulder()]).unwrap();
    assert_eq!(a.name, "Road");
    assert_eq!(a.components.len(), 2);
    assert_eq!(a.components[0].side, Side::Right);
    assert_eq!(a.components[1].side, Side::Right);
    let placed = a.place(None).unwrap();
    assert_eq!(placed.get("Origin"), Some((0.0, 0.0)));
    let (x, y) = placed.get("ETW_R").unwrap();
    assert!(close(x, 3.5) && close(y, -0.07), "({x}, {y})");
    let (x, y) = placed.get("ETWB_R").unwrap();
    assert!(close(x, 3.5) && close(y, -0.14), "({x}, {y})");
    let (x, y) = placed.get("SH_R").expect("the shoulder starts at the lane edge");
    assert!(close(x, 4.5) && close(y, -0.11), "({x}, {y})");
}

#[test]
fn a_piece_marked_mirror_is_copied_to_the_other_side() {
    let file = assembly("Road", vec![piece("Lane", None, true)]);
    let a = file.resolve(&[lane()]).unwrap();
    assert_eq!(a.components.len(), 2);
    assert_eq!(a.components[0].side, Side::Right);
    assert_eq!(a.components[1].side, Side::Left, "the copy takes the other side");
    let placed = a.place(None).unwrap();
    let (x, y) = placed.get("ETW_R").unwrap();
    assert!(close(x, 3.5) && close(y, -0.07), "({x}, {y})");
    let (x, y) = placed.get("ETW_L").unwrap();
    assert!(close(x, -3.5) && close(y, -0.07), "({x}, {y})");
    let (x, y) = placed.get("ETWB_L").unwrap();
    assert!(close(x, -3.5) && close(y, -0.14), "({x}, {y})");
}

#[test]
fn mirrored_pieces_attach_to_the_mirrored_chain() {
    let file = assembly(
        "Road",
        vec![piece("Lane", None, true), piece("Shoulder", Some("ETW_R"), true)],
    );
    let a = file.resolve(&[lane(), shoulder()]).unwrap();
    assert_eq!(a.components.len(), 4);
    let placed = a.place(None).unwrap();
    // The mirrored shoulder follows the mirrored lane, not the right one.
    let (x, y) = placed.get("SH_L").expect("the mirrored shoulder is placed");
    assert!(close(x, -4.5) && close(y, -0.11), "({x}, {y})");
    let (x, y) = placed.get("SH_R").unwrap();
    assert!(close(x, 4.5) && close(y, -0.11), "({x}, {y})");
}

#[test]
fn an_unmirrored_piece_copies_to_the_other_side_of_its_own_attach_point() {
    let file = assembly(
        "Road",
        vec![piece("Lane", None, false), piece("Shoulder", Some("ETW_R"), true)],
    );
    let a = file.resolve(&[lane(), shoulder()]).unwrap();
    let placed = a.place(None).unwrap();
    // There is no mirrored lane, so the copy starts at the same right edge
    // and extends the other way (its side's outward direction).
    let (x, y) = placed.get("SH_L").expect("the mirrored shoulder is placed");
    assert!(close(x, 2.5) && close(y, -0.11), "({x}, {y})");
}

#[test]
fn piece_values_override_the_subassembly_defaults() {
    let mut lane = lane();
    let file = assembly(
        "Road",
        vec![Piece {
            subassembly: "Lane".to_owned(),
            side: None,
            attach: None,
            values: vec![Parameter::new("Width".to_owned(), ParameterValue::Number(4.0))],
            mirror: false,
        }],
    );
    let placed = file.resolve(&[lane.clone()]).unwrap().place(None).unwrap();
    let (x, _) = placed.get("ETW_R").unwrap();
    assert!(close(x, 4.0), "the assembly's value wins: {x}");
    // The library file is untouched.
    lane.parameters[0].value = ParameterValue::Number(3.5);
    assert_eq!(lane.resolve().unwrap().components[0].points[0].rule, civil_engine::corridor::Rule::DeltaXSlope { dx: 3.5, slope: -2.0 });
}

#[test]
fn an_unknown_subassembly_or_attach_point_is_refused() {
    let file = assembly("Road", vec![piece("Gone", None, false)]);
    let e = file.resolve(&[lane()]).expect_err("Gone is not in the library");
    assert!(e.to_string().contains("No subassembly named 'Gone'"), "{e}");
    assert!(e.to_string().contains("Lane"), "the error lists what there is: {e}");

    let file = assembly("Road", vec![piece("Lane", Some("Nope"), false)]);
    let e = file.resolve(&[lane()]).expect_err("Nope is not placed");
    assert!(e.to_string().contains("attaches to 'Nope'"), "{e}");
    assert!(e.to_string().contains("points so far: Origin"), "{e}");

    // A piece cannot attach to one of its own points.
    let file = assembly("Road", vec![piece("Shoulder", Some("SH_R"), false)]);
    let e = file.resolve(&[shoulder()]).expect_err("its own point is not placed before it");
    assert!(e.to_string().contains("not a point before it"), "{e}");
}

#[test]
fn a_piece_value_must_name_a_real_named_number() {
    let file = assembly(
        "Road",
        vec![Piece {
            subassembly: "Lane".to_owned(),
            side: None,
            attach: None,
            values: vec![Parameter::new("Depth".to_owned(), ParameterValue::Number(0.2))],
            mirror: false,
        }],
    );
    let e = file.resolve(&[lane()]).expect_err("Lane has no Depth");
    assert!(e.to_string().contains("has no Subassembly Parameter 'Depth'"), "{e}");
    assert!(e.to_string().contains("Piece 1"), "{e}");
}

/// A piece's value may be an expression over the piece's other named
/// numbers, as a subassembly's own values may, and the subassembly's own
/// expressions follow the piece's value. With Factor 2 the piece's Width is
/// Factor*1.25 = 2.5, so the lane's Edge = Width/2 = 1.25, and the edge
/// moves to 1.25.
#[test]
fn a_piece_value_may_be_an_expression_over_the_other_parameters() {
    let mut with_factor = lane();
    with_factor.parameters.push(Parameter::new("Factor".to_owned(), ParameterValue::Number(2.0)));
    with_factor.parameters.push(Parameter::new("Edge".to_owned(), ParameterValue::Expression("Width/2".to_owned())));
    with_factor.points[0].rule = RuleTemplate::WidthSlope { width: named("Edge"), slope: number(-2.0) };
    let file = assembly(
        "Road",
        vec![Piece {
            subassembly: "Lane".to_owned(),
            side: None,
            attach: None,
            values: vec![Parameter::new("Width".to_owned(), ParameterValue::Expression("Factor*1.25".to_owned()))],
            mirror: false,
        }],
    );
    let placed = file.resolve(&[with_factor]).unwrap().place(None).unwrap();
    let (x, _) = placed.get("ETW_R").unwrap();
    assert!(close(x, 1.25), "the piece's expression feeds the subassembly's: {x}");

    // A cycle in a piece's value is refused, naming the parameter.
    let file = assembly(
        "Road",
        vec![Piece {
            subassembly: "Lane".to_owned(),
            side: None,
            attach: None,
            values: vec![Parameter::new("Width".to_owned(), ParameterValue::Expression("Width*2".to_owned()))],
            mirror: false,
        }],
    );
    let e = file.resolve(&[lane()]).expect_err("Width needs itself");
    assert!(e.to_string().contains("Parameter 'Width' is in a cycle"), "{e}");
    assert!(e.to_string().contains("Piece 1"), "{e}");
}

#[test]
fn subassemblies_are_found_ignoring_case_when_one_matches() {
    let mut upper = lane();
    upper.name = "LANE".to_owned();
    let file = assembly("Road", vec![piece("lane", None, false)]);
    assert!(file.resolve(&[upper]).is_ok(), "one match ignoring case is enough");

    let mut lower = lane();
    lower.name = "lane".to_owned();
    let file = assembly("Road", vec![piece("LANE", None, false)]);
    let e = file.resolve(&[lane(), lower]).expect_err("two matches ignoring case");
    assert!(e.to_string().contains("Two subassemblies are named 'LANE'"), "{e}");
}

#[test]
fn round_trip_by_path_keeps_pieces_values_and_mirror() {
    let file = assembly(
        "Road",
        vec![
            Piece {
                subassembly: "Lane".to_owned(),
                side: None,
                attach: None,
                values: vec![Parameter::new("Width".to_owned(), ParameterValue::Number(3.75))],
                mirror: true,
            },
            piece("Shoulder", Some("ETW_R"), true),
        ],
    );
    let dir = TempDir::new("assembly-round-trip");
    let path = dir.join("nested/road.json");
    file.save(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"version\": 1"), "{text}");
    assert!(text.contains("\"mirror\": true"), "{text}");
    assert!(text.contains("\"attach\": \"ETW_R\""), "{text}");
    assert!(text.contains("\"Width\""), "{text}");
    let loaded = AssemblyFile::load(&path).unwrap();
    assert_eq!(loaded, file);
    assert_eq!(loaded.resolve(&[lane(), shoulder()]).unwrap(), file.resolve(&[lane(), shoulder()]).unwrap());
}

#[test]
fn load_refuses_an_unknown_version() {
    let dir = TempDir::new("assembly-version");
    let path = dir.join("future.json");
    std::fs::write(&path, r#"{"version":2,"name":"X","pieces":[]}"#).unwrap();
    let e = AssemblyFile::load(&path).expect_err("version 2 is not this build's");
    assert!(e.to_string().contains("Assembly version 2"), "{e}");
    assert!(e.to_string().contains(path.to_str().unwrap()), "the error names the file: {e}");

    std::fs::write(&path, r#"{"name":"X","pieces":[]}"#).unwrap();
    let e = AssemblyFile::load(&path).expect_err("no version");
    assert!(e.to_string().contains("no version number"), "{e}");
}

#[test]
fn the_assembly_file_checks_its_structure() {
    let dir = TempDir::new("assembly-bad");
    let path = dir.join("bad.json");
    for (text, what) in [
        ("", "empty file"),
        ("{\"version\":1,\"name\":\"X\"", "truncated"),
        ("null", "null"),
        (r#"{"version":1,"name":"X","pieces":[]}"#, "no pieces"),
        (r#"{"version":1,"name":"","pieces":[{"subassembly":"Lane"}]}"#, "empty name"),
        (r#"{"version":1,"name":"X","pieces":[{"subassembly":" "}]}"#, "empty subassembly"),
        (r#"{"version":1,"name":"X","pieces":[{"subassembly":"Lane","attach":""}]}"#, "empty attach"),
        (
            r#"{"version":1,"name":"X","pieces":[{"subassembly":"Lane","values":[{"name":"Width","value":3.5},{"name":"width","value":4}]}]}"#,
            "two values for one named number",
        ),
        (r#"{"version":1,"name":"X","pieces":[],"colour":"red"}"#, "unknown field"),
    ] {
        std::fs::write(&path, text).unwrap();
        let e = AssemblyFile::load(&path).expect_err(what);
        assert!(e.to_string().contains(path.to_str().unwrap()), "{what} names the file: {e}");
    }
}

#[test]
fn a_non_finite_piece_value_is_refused() {
    let file = assembly(
        "Road",
        vec![Piece {
            subassembly: "Lane".to_owned(),
            side: None,
            attach: None,
            values: vec![Parameter::new("Width".to_owned(), ParameterValue::Number(f64::INFINITY))],
            mirror: false,
        }],
    );
    let e = file.validate().expect_err("infinity is not a value");
    assert!(e.to_string().contains("not a finite number"), "{e}");
}

#[test]
fn a_piece_may_declare_generic_targets_through_its_subassembly() {
    // Targets are piece-level in the file (a subassembly's), and values
    // choose them; this keeps the door open without binding a line here.
    let mut edge = lane();
    edge.targets = vec![civil_engine::subassembly::TargetDef {
        name: "Edge".to_owned(),
        kind: TargetKind::Offset,
    }];
    edge.points[0].target = Some("Edge".to_owned());
    let file = assembly("Road", vec![piece("Lane", None, false)]);
    assert!(file.resolve(&[edge]).is_ok());
}

// --- the piece's assigned side ------------------------------------------

#[test]
fn a_piece_may_be_assigned_the_other_side() {
    let mut p = piece("Lane", None, false);
    p.side = Some(Side::Left);
    let a = assembly("Road", vec![p]).resolve(&[lane()]).unwrap();
    assert_eq!(a.components[0].side, Side::Left, "the assignment overrides the subassembly's side");
    let placed = a.place(None).unwrap();
    let (x, y) = placed.get("ETW_L").expect("the assignment side names the line");
    assert!(close(x, -3.5) && close(y, -0.07), "({x}, {y})");
    assert!(placed.get("ETW_R").is_none(), "the piece is not placed on its old side");
}

#[test]
fn mirror_swaps_the_assigned_side() {
    let mut p = piece("Lane", None, true);
    p.side = Some(Side::Left);
    let a = assembly("Road", vec![p]).resolve(&[lane()]).unwrap();
    assert_eq!(a.components.len(), 2);
    assert_eq!(a.components[0].side, Side::Left);
    assert_eq!(a.components[1].side, Side::Right, "Mirror swaps the assignment");
    let placed = a.place(None).unwrap();
    assert!(placed.get("ETW_L").is_some());
    assert!(placed.get("ETW_R").is_some());
}

#[test]
fn a_piece_side_is_kept_in_the_file() {
    let mut p = piece("Lane", None, false);
    p.side = Some(Side::Left);
    let file = assembly("Road", vec![p]);
    let dir = TempDir::new("assembly-side");
    let path = dir.join("road.json");
    file.save(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"side\": \"Left\""), "{text}");
    let loaded = AssemblyFile::load(&path).unwrap();
    assert_eq!(loaded, file);
    assert_eq!(loaded.resolve(&[lane()]).unwrap().components[0].side, Side::Left);
}

#[test]
fn an_assembly_resolves_with_the_loaded_code_library() {
    let mut crown = lane();
    crown.name = "Crown".to_owned();
    crown.points[0].codes = vec!["CL".to_owned()];
    crown.points[1].codes = vec!["CL".to_owned()];
    let file = assembly("Road", vec![piece("Crown", None, true)]);
    let a = file.resolve_with(&[crown], &PCodeLibrary::default()).unwrap();
    let names: Vec<&str> = a.components.iter().flat_map(|c| c.points.iter()).map(|p| p.name.as_str()).collect();
    assert!(names.contains(&"CL"), "the centreline code takes no side: {names:?}");
    assert!(names.contains(&"CL2"), "a second use gets a number: {names:?}");
    assert!(!names.iter().any(|n| n.ends_with("_L") || n.ends_with("_R")), "{names:?}");

    // A code the library does not hold is a warning, not a refusal.
    let mut odd = lane();
    odd.points[0].codes = vec!["XYZ".to_owned()];
    assert!(odd.resolve_with(&PCodeLibrary::default()).is_ok());
}
