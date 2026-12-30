// SPDX-License-Identifier: LGPL-2.1-or-later
//! The `logic` block of a subassembly file (RP5 part 1): conditions that
//! leave a point out of a section, read at placement.

use std::collections::HashMap;

use civil_engine::corridor::{Assembly, Ground, Placed, Side};
use civil_engine::subassembly::{
    AssemblyFile, Logic, Mark, ParamValue, Parameter, ParameterValue, Piece, PointTemplate, RuleTemplate,
    ShapeTemplate, Subassembly, TargetDef, TargetKind, WhenEntry, ASSEMBLY_VERSION, LOGIC_VERSION, VERSION,
};
use civil_engine::subassembly::LinkTemplate;
use civil_engine::test_support::TempDir;

fn pt(name: &str, from: Option<&str>, dx: f64, dy: f64) -> PointTemplate {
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

fn when(point: &str, condition: &str) -> WhenEntry {
    WhenEntry { point: point.to_owned(), condition: condition.to_owned() }
}

/// P1 (3, 0) from the origin, P2 (3, 0) from P1, P3 (3, 0) from P2; links
/// P1-P2 and P2-P3; a shape P1 P2 P3; `entries` as the logic block.
fn piece(side: Side, entries: Vec<WhenEntry>) -> Subassembly {
    let mut s = Subassembly {
        version: VERSION,
        name: "S".to_owned(),
        side,
        parameters: Vec::new(),
        targets: Vec::new(),
        geometry: Vec::new(),
        points: vec![pt("P1", None, 3.0, 0.0), pt("P2", Some("P1"), 3.0, 0.0), pt("P3", Some("P2"), 3.0, 0.0)],
        links: vec![
            LinkTemplate { rme: Vec::new(), from: "P1".into(), to: "P2".into(), codes: Vec::new(), mark: Mark::Always, auxiliary: false },
            LinkTemplate { rme: Vec::new(), from: "P2".into(), to: "P3".into(), codes: Vec::new(), mark: Mark::Always, auxiliary: false },
        ],
        shapes: vec![ShapeTemplate { rme: Vec::new(), name: "Sh".into(), code: None, points: vec!["P1".into(), "P2".into(), "P3".into()], look: None }],
        logic: None,
    };
    s.set_logic(Logic::new(entries));
    s
}

fn placed(s: &Subassembly, ground: Option<&dyn Fn(f64) -> Option<f64>>, targets: &HashMap<String, f64>) -> Placed {
    s.resolve().unwrap().place_targeted(ground, targets, &HashMap::new()).unwrap()
}

fn names(p: &Placed) -> Vec<String> {
    p.points.iter().map(|q| q.0.clone()).filter(|n| n != "Origin").collect()
}

fn refused(s: &Subassembly) -> String {
    s.resolve().expect_err("the logic should be refused").to_string()
}

// --- every name kind -----------------------------------------------------

#[test]
fn a_point_elevation_and_offset_are_read() {
    let s = piece(Side::Right, vec![when("P2", "P1.Y == 0 and P1.OFFSET > 2.9"), when("P3", "P1.Y > 0")]);
    let p = placed(&s, None, &HashMap::new());
    assert_eq!(names(&p), ["P1_R", "P2_R"], "P3's condition fails, P2's holds");
}

#[test]
fn origin_can_be_read() {
    let s = piece(Side::Right, vec![when("P1", "Origin.Y == 0 and Origin.OFFSET == 0")]);
    assert_eq!(names(&placed(&s, None, &HashMap::new())), ["P1_R", "P2_R", "P3_R"]);
}

#[test]
fn cut_and_fill_read_the_ground_at_the_point() {
    // P1 is at y = 0. CUT = ground - point, FILL = point - ground.
    let s = piece(Side::Right, vec![when("P2", "P1.CUT > 0"), when("P3", "P1.FILL > 0")]);
    let above = |_: f64| Some(1.0);
    let below = |_: f64| Some(-1.0);
    let in_cut = placed(&s, Some(&above), &HashMap::new());
    assert_eq!(names(&in_cut), ["P1_R", "P2_R"], "ground above: cut");
    let in_fill = placed(&s, Some(&below), &HashMap::new());
    // P2 needs cut; P3's own FILL test would hold, but it starts from the missing P2.
    assert_eq!(names(&in_fill), ["P1_R"], "ground below: fill");
    // With no ground neither can be worked out: both are left out.
    let none = placed(&s, None, &HashMap::new());
    assert_eq!(names(&none), ["P1_R"]);
}

#[test]
fn cut_and_fill_values_are_signed() {
    // In cut (ground 1 above the point) CUT is +1 and FILL -1; in fill the reverse.
    let s = piece(Side::Right, vec![when("P2", "P1.CUT == 1 and P1.FILL == -1")]);
    let above = |_: f64| Some(1.0);
    assert!(placed(&s, Some(&above), &HashMap::new()).get("P2_R").is_some());
    let s = piece(Side::Right, vec![when("P2", "P1.CUT == -1 and P1.FILL == 1")]);
    let below = |_: f64| Some(-1.0);
    assert!(placed(&s, Some(&below), &HashMap::new()).get("P2_R").is_some());
}

#[test]
fn cut_under_a_parameter_matches_the_bench_guard() {
    // Road's `ABS(AP1.Y) < MaxCut + ABS(P1.Y)` with AP1 on the ground.
    let mut s = piece(Side::Right, vec![when("P2", "P1.CUT < MaxCut")]);
    s.parameters = vec![Parameter::new("MaxCut", ParameterValue::Number(2.0))];
    let shallow = |_: f64| Some(1.5);
    let deep = |_: f64| Some(2.5);
    assert!(placed(&s, Some(&shallow), &HashMap::new()).get("P2_R").is_some());
    assert!(placed(&s, Some(&deep), &HashMap::new()).get("P2_R").is_none());
}

#[test]
fn a_parameter_that_is_an_expression_is_read() {
    let mut s = piece(Side::Right, vec![when("P2", "P1.OFFSET < Half * 2")]);
    s.parameters = vec![
        Parameter::new("W", ParameterValue::Number(2.0)),
        Parameter::new("Half", ParameterValue::Expression("W + 1".into())),
    ];
    assert!(placed(&s, None, &HashMap::new()).get("P2_R").is_some(), "3 < 6");
}

#[test]
fn a_target_offset_is_read() {
    let mut s = piece(Side::Right, vec![when("P3", "Edge.OFFSET < 0")]);
    s.targets = vec![TargetDef { name: "Edge".into(), kind: TargetKind::Offset }];
    s.points[1].target = Some("Edge".into());
    // The target is bound to P2: its offset is the one P2 must reach.
    let bound = |v: f64| HashMap::from([("P2_R".to_owned(), v)]);
    assert!(placed(&s, None, &bound(-4.0)).get("P3_R").is_some());
    assert!(placed(&s, None, &bound(8.0)).get("P3_R").is_none());
    // Unbound: no offset to read, so P3 is left out.
    assert!(placed(&s, None, &HashMap::new()).get("P3_R").is_none());
}

#[test]
fn side_is_read_with_the_words_left_and_right() {
    for (side, left_only, right_only) in [(Side::Left, true, false), (Side::Right, false, true)] {
        let s = piece(side, vec![when("P1", "side = left"), when("P2", "side == right"), when("P3", "side != left")]);
        let n = names(&placed(&s, None, &HashMap::new()));
        // P1 only on the left; P2 hangs on P1, so on the left nothing past P1 is placed.
        assert_eq!(n.contains(&format!("P1_{}", if left_only { "L" } else { "R" })), left_only, "{n:?}");
        assert_eq!(n.len(), if right_only { 0 } else { 1 }, "{n:?}");
    }
}

#[test]
fn side_can_be_a_number_too() {
    let s = piece(Side::Left, vec![when("P2", "side < 0")]);
    assert!(placed(&s, None, &HashMap::new()).get("P2_L").is_some());
}

// --- the cascade ----------------------------------------------------------

#[test]
fn a_failed_point_takes_its_links_shapes_and_followers_with_it() {
    let s = piece(Side::Right, vec![when("P2", "P1.Y > 5")]);
    let p = placed(&s, None, &HashMap::new());
    assert_eq!(names(&p), ["P1_R"], "P2 is out, so P3 (started from P2) is out");
    assert!(p.links.is_empty(), "both links use a missing point");
    assert!(p.shapes.is_empty(), "the shape needs all three points");
    // And with the condition true, everything is there.
    let s = piece(Side::Right, vec![when("P2", "P1.Y < 5")]);
    let p = placed(&s, None, &HashMap::new());
    assert_eq!((p.points.len(), p.links.len(), p.shapes.len()), (4, 2, 1));
}

#[test]
fn a_condition_naming_an_unplaced_point_fails() {
    // P3's condition reads P2.Y, and P2 is conditional.
    let s = piece(Side::Right, vec![when("P2", "P1.Y > 5"), when("P3", "P2.Y == 0")]);
    assert_eq!(names(&placed(&s, None, &HashMap::new())), ["P1_R"]);
}

// --- stacking, sides, values and slots ------------------------------------

/// One assembly file with the pieces given.
fn assembly(pieces: Vec<Piece>) -> AssemblyFile {
    AssemblyFile { version: ASSEMBLY_VERSION, name: "A".to_owned(), pieces }
}

/// A piece of subassembly `name`, attached to `attach` (the centreline when
/// absent), with `values` on top of the subassembly's own, and mirroring.
fn stacked(name: &str, attach: Option<&str>, mirror: bool, values: Vec<Parameter>) -> Piece {
    Piece { subassembly: name.to_owned(), side: None, attach: attach.map(str::to_owned), values, mirror }
}

/// A stacked piece reads `Origin` as the point it attaches to: its offset
/// and elevation there, not the centreline's (0, 0).
#[test]
fn origin_is_the_stacked_pieces_attach_point() {
    let base = piece(Side::Right, vec![]);
    let mut stack = piece(Side::Right, vec![when("P1", "Origin.OFFSET == 9 and Origin.Y == 0")]);
    stack.name = "Stack".to_owned();
    let asm = assembly(vec![stacked("S", None, false, vec![]), stacked("Stack", Some("P3_R"), false, vec![])])
        .resolve(&[base, stack])
        .unwrap();
    let p = asm.place_targeted(None, &HashMap::new(), &HashMap::new()).unwrap();
    // The first piece ends at 9 m; the second starts there, not at 0.
    assert_eq!(p.get("P3_R"), Some((9.0, 0.0)), "{:?}", names(&p));
    assert_eq!(p.get("P1_R2"), Some((12.0, 0.0)), "{:?}", names(&p));

    // Reading the centreline (offset 0) instead would fail at 9 m.
    let base = piece(Side::Right, vec![]);
    let mut stack = piece(Side::Right, vec![when("P1", "Origin.OFFSET == 0")]);
    stack.name = "Stack".to_owned();
    let asm = assembly(vec![stacked("S", None, false, vec![]), stacked("Stack", Some("P3_R"), false, vec![])])
        .resolve(&[base, stack])
        .unwrap();
    let p = asm.place_targeted(None, &HashMap::new(), &HashMap::new()).unwrap();
    assert!(p.get("P1_R2").is_none(), "Origin is the attach point, not the centreline: {:?}", names(&p));

    // A mirrored stack reads its own copy's attach point: the copy of the
    // point it attaches to (P3_L, -9), not the right one (P3_R, 9).
    let base = piece(Side::Right, vec![]);
    let mut stack = piece(
        Side::Right,
        vec![when("P1", "(side = right and Origin.OFFSET == 9) or (side = left and Origin.OFFSET == -9)")],
    );
    stack.name = "Stack".to_owned();
    let asm = assembly(vec![stacked("S", None, true, vec![]), stacked("Stack", Some("P3_R"), true, vec![])])
        .resolve(&[base, stack])
        .unwrap();
    let p = asm.place_targeted(None, &HashMap::new(), &HashMap::new()).unwrap();
    assert_eq!(p.get("P1_R2"), Some((12.0, 0.0)), "{:?}", names(&p));
    assert_eq!(p.get("P1_L2"), Some((-12.0, 0.0)), "{:?}", names(&p));
}

/// A mirrored copy reads its own side and signed offsets: `side = left`
/// holds only on the copy, and a left point's OFFSET is negative.
#[test]
fn a_mirrored_copy_reads_its_own_side_and_signed_offsets() {
    let s = piece(Side::Right, vec![when("P2", "side = left"), when("P3", "P1.OFFSET < 0")]);
    let asm = assembly(vec![stacked("S", None, true, vec![])]).resolve(&[s]).unwrap();
    let p = asm.place_targeted(None, &HashMap::new(), &HashMap::new()).unwrap();
    // The right copy keeps P1 only; the left copy places all three.
    assert_eq!(names(&p), ["P1_R", "P1_L", "P2_L", "P3_L"]);
    assert_eq!(p.get("P1_L"), Some((-3.0, 0.0)));
    assert_eq!(p.get("P2_L"), Some((-6.0, 0.0)));
    assert_eq!(p.get("P3_L"), Some((-9.0, 0.0)));
}

/// Each side reads its own slot: `Slot.OFFSET` is the target's signed
/// offset from the centreline (right positive), so a bound left target is
/// negative and a bound right one positive.
#[test]
fn a_slot_offset_is_signed_and_read_per_side() {
    let mut s = piece(Side::Right, vec![when("P3", "Edge.OFFSET < 0")]);
    s.targets = vec![TargetDef { name: "Edge".into(), kind: TargetKind::Offset }];
    s.points[1].target = Some("Edge".into());
    let asm = assembly(vec![stacked("S", None, true, vec![])]).resolve(&[s]).unwrap();
    let targets = HashMap::from([("P2_R".to_owned(), 4.0), ("P2_L".to_owned(), -4.0)]);
    let p = asm.place_targeted(None, &targets, &HashMap::new()).unwrap();
    // The targeted point follows its slot on each side ...
    assert_eq!(p.get("P2_R"), Some((4.0, 0.0)));
    assert_eq!(p.get("P2_L"), Some((-4.0, 0.0)));
    // ... and only the left slot's negative offset lets P3 be placed.
    assert!(p.get("P3_R").is_none(), "{:?}", names(&p));
    assert_eq!(p.get("P3_L"), Some((-7.0, 0.0)), "{:?}", names(&p));
}

/// A piece's values replace the subassembly's for its conditions too.
#[test]
fn a_piece_value_override_reaches_its_conditions() {
    let mut s = piece(Side::Right, vec![when("P2", "P1.CUT < MaxCut")]);
    s.parameters = vec![Parameter::new("MaxCut", ParameterValue::Number(2.0))];
    let ground = |_: f64| Some(0.4); // P1 at 0: CUT 0.4
    let value = |v: f64| vec![Parameter::new("MaxCut", ParameterValue::Number(v))];
    for (v, want) in [(2.0, true), (0.5, true), (0.1, false)] {
        let asm = assembly(vec![stacked("S", None, false, value(v))]).resolve(std::slice::from_ref(&s)).unwrap();
        let p = asm.place_targeted(Some(&ground), &HashMap::new(), &HashMap::new()).unwrap();
        assert_eq!(p.get("P2_R").is_some(), want, "MaxCut {v}: {:?}", names(&p));
    }
}

/// A point with a surface slot is in cut or fill against its own surface,
/// not the corridor's ground.
#[test]
fn a_surface_slots_own_ground_feeds_cut_and_fill() {
    let s = piece(Side::Right, vec![when("P2", "P1.CUT > 0.5")]);
    let asm = assembly(vec![stacked("S", None, false, vec![])]).resolve(&[s]).unwrap();
    let corridor = |_: f64| Some(0.4); // CUT 0.4: not enough
    let own = |_: f64| Some(1.0); // the point's surface: CUT 1.0
    let grounds: HashMap<String, Ground> = HashMap::from([("P1_R".to_owned(), &own as Ground)]);
    let p = asm.place_section_on(Some(&corridor), &grounds, &HashMap::new(), &HashMap::new(), None).unwrap();
    assert!(p.get("P2_R").is_some(), "the slot's surface makes the cut: {:?}", names(&p));
    // Without its own surface the corridor ground decides: 0.4 < 0.5.
    let p = asm.place_targeted(Some(&corridor), &HashMap::new(), &HashMap::new()).unwrap();
    assert!(p.get("P2_R").is_none(), "{:?}", names(&p));
}

/// The resolved assembly carries its conditions through JSON unchanged, so
/// a corridor saved and read back places the same points.
#[test]
fn an_assembly_with_conditions_round_trips_through_json() {
    let mut s = piece(Side::Right, vec![when("P2", "P1.Y == 0"), when("P3", "Edge.OFFSET < 0")]);
    s.targets = vec![TargetDef { name: "Edge".into(), kind: TargetKind::Offset }];
    s.points[1].target = Some("Edge".into());
    let asm = assembly(vec![stacked("S", None, true, vec![])]).resolve(&[s]).unwrap();
    let text = serde_json::to_string(&asm).unwrap();
    let back: Assembly = serde_json::from_str(&text).unwrap();
    // `link_marks` of `Always` is not written (empty reads as Always), so
    // compare what the conditions carry and what both place, not the structs.
    let whens = |a: &Assembly| -> Vec<Option<civil_engine::corridor::Condition>> {
        a.components.iter().flat_map(|c| c.points.iter()).map(|p| p.when.clone()).collect()
    };
    assert_eq!(whens(&asm), whens(&back), "{text}");
    let targets = HashMap::from([("P2_R".to_owned(), 4.0), ("P2_L".to_owned(), -4.0)]);
    let a = asm.place_targeted(None, &targets, &HashMap::new()).unwrap();
    let b = back.place_targeted(None, &targets, &HashMap::new()).unwrap();
    assert_eq!(a, b);
    assert_eq!(names(&b), ["P1_R", "P2_R", "P1_L", "P2_L", "P3_L"]);
}

/// Tricky text the lexical name scan and the reader must read alike: a
/// name with digits and underscores, an uppercase name where only the
/// lowercase word is a keyword, an exponent, and `min`/`if` used as names
/// because no `(` follows.
#[test]
fn the_reader_and_the_name_scan_read_alike() {
    let mut s = piece(
        Side::Right,
        vec![when("P1", "M_2 > 1E3 and Left < 0"), when("P2", "min + 1 > 0 and if + 1 > 0")],
    );
    s.parameters = vec![
        Parameter::new("M_2", ParameterValue::Number(2000.0)),
        Parameter::new("Left", ParameterValue::Number(-1.0)),
        Parameter::new("min", ParameterValue::Number(1.0)),
        Parameter::new("if", ParameterValue::Number(1.0)),
    ];
    assert_eq!(names(&placed(&s, None, &HashMap::new())), ["P1_R", "P2_R", "P3_R"]);
}

// --- refused on load -------------------------------------------------------

#[test]
fn an_unknown_point_is_refused() {
    let e = refused(&piece(Side::Right, vec![when("Nope", "P1.Y > 0")]));
    assert!(e.contains("Nope") && e.contains("not a point"), "{e}");
}

#[test]
fn a_forward_reference_is_refused() {
    let e = refused(&piece(Side::Right, vec![when("P2", "P3.Y > 0")]));
    assert!(e.contains("P3") && e.contains("earlier"), "{e}");
    let e = refused(&piece(Side::Right, vec![when("P2", "P2.Y > 0")]));
    assert!(e.contains("earlier"), "a point cannot read itself: {e}");
}

#[test]
fn bad_syntax_is_refused() {
    for text in ["P1.Y >", "P1.Y > 0 > 1", "(P1.Y > 0", "P1.Y @ 3", "", "  "] {
        let e = refused(&piece(Side::Right, vec![when("P2", text)]));
        assert!(e.contains("Condition of point 'P2'"), "{text:?}: {e}");
    }
}

#[test]
fn unknown_names_are_refused() {
    for (text, word) in [("Speed > 1", "Speed"), ("P1 > 1", "P1"), ("P1.Z > 0", "P1.Z"), ("Q9.Y > 0", "Q9"), ("P1.Y.Y > 0", "P1")] {
        let e = refused(&piece(Side::Right, vec![when("P2", text)]));
        assert!(e.contains(word), "{text:?}: {e}");
    }
}

#[test]
fn a_target_with_no_follower_or_the_wrong_kind_is_refused() {
    let mut s = piece(Side::Right, vec![when("P3", "Edge.OFFSET < 0")]);
    s.targets = vec![TargetDef { name: "Edge".into(), kind: TargetKind::Offset }];
    assert!(refused(&s).contains("followed by no point"));
    s.points[1].target = Some("Edge".into());
    s.resolve().unwrap();
    let mut s = piece(Side::Right, vec![when("P3", "Edge.Y < 0")]);
    s.targets = vec![TargetDef { name: "Edge".into(), kind: TargetKind::Offset }];
    s.points[1].target = Some("Edge".into());
    assert!(refused(&s).contains("Edge.Y") || refused(&s).contains("OFFSET"));
}

/// A parameter named `side` (or `left`, `right`) in a condition is
/// refused rather than silently read as the side word: the two meanings
/// can't both be carried, and picking one hides a mistake.
#[test]
fn a_parameter_named_like_the_side_word_is_refused_in_a_condition() {
    for name in ["side", "left", "right"] {
        let mut s = piece(Side::Right, vec![when("P2", &format!("{name} = 0"))]);
        s.parameters = vec![Parameter::new(name, ParameterValue::Number(1.0))];
        let e = refused(&s);
        assert!(e.contains(&format!("'{name}'")) && e.contains("rename"), "{name}: {e}");
    }
    // The name is fine elsewhere: it can still value a point, as before,
    // and a condition that does not write the word still loads.
    let mut s = piece(Side::Right, vec![when("P2", "P1.Y > -1")]);
    s.parameters = vec![Parameter::new("side", ParameterValue::Number(1.0))];
    s.points[0].rule = RuleTemplate::DeltaXY { dx: ParamValue::Name("side".into()), dy: ParamValue::Number(0.0) };
    s.resolve().unwrap();
}

#[test]
fn two_conditions_for_one_point_are_refused() {
    let e = refused(&piece(Side::Right, vec![when("P2", "P1.Y > 0"), when("P2", "P1.Y < 9")]));
    assert!(e.contains("two conditions"), "{e}");
}

#[test]
fn a_block_this_build_cannot_read_is_refused() {
    let mut s = piece(Side::Right, vec![]);
    s.logic = Some(serde_json::json!({"version": 2, "when": []}));
    assert!(refused(&s).contains("version 2"));
    s.logic = Some(serde_json::json!({"version": 1, "when": [{"point": "P2"}]}));
    assert!(refused(&s).contains("logic block"));
    s.logic = Some(serde_json::json!({"version": 1, "when": [], "extra": 1}));
    assert!(refused(&s).contains("logic block"));
}

#[test]
fn a_version_2_file_cannot_carry_logic() {
    let mut s = piece(Side::Right, vec![when("P2", "P1.Y > 0")]);
    s.version = VERSION;
    assert!(refused(&s).contains("file version 3"));
}

// --- the value boxes stay closed ------------------------------------------

#[test]
fn point_references_stay_refused_in_value_boxes() {
    for text in ["P1.Y", "P1.CUT * 2", "side"] {
        let mut s = piece(Side::Right, vec![]);
        s.parameters = vec![Parameter::new("V", ParameterValue::Expression(text.into()))];
        s.points[0].rule = RuleTemplate::DeltaXY { dx: ParamValue::Name("V".into()), dy: ParamValue::Number(0.0) };
        assert!(s.resolve().is_err(), "{text:?} must not read in a value box");
    }
}

#[test]
fn a_lone_equals_stays_refused_in_value_boxes() {
    let mut s = piece(Side::Right, vec![]);
    s.parameters = vec![Parameter::new("V", ParameterValue::Expression("if(1 = 1, 2, 3)".into()))];
    s.points[0].rule = RuleTemplate::DeltaXY { dx: ParamValue::Name("V".into()), dy: ParamValue::Number(0.0) };
    assert!(s.resolve().is_err());
}

// --- files ----------------------------------------------------------------

#[test]
fn old_files_load_unchanged() {
    let dir = TempDir::new("logic-old");
    let path = dir.join("old.json");
    std::fs::write(&path, r#"{"version":2,"name":"X","side":"Right","points":[{"name":"P1","rule":{"type":"DeltaXY","dx":3.0,"dy":0.0}}]}"#).unwrap();
    let s = Subassembly::load(&path).unwrap();
    assert_eq!(s.version, VERSION);
    assert!(s.logic().unwrap().is_none());
    // Empty logic blocks of any shape still count as none.
    for empty in ["null", "{}", "[]"] {
        std::fs::write(&path, format!(r#"{{"version":2,"name":"X","side":"Right","points":[],"logic":{empty}}}"#)).unwrap();
        assert!(Subassembly::load(&path).is_ok(), "{empty}");
    }
}

#[test]
fn logic_round_trips_through_a_version_3_file() {
    let dir = TempDir::new("logic-round");
    let path = dir.join("logic.json");
    let mut s = piece(Side::Right, vec![when("P2", "P1.CUT > 0 and side = right")]);
    s.parameters = vec![Parameter::new("MaxCut", ParameterValue::Number(2.0))];
    assert_eq!(s.version, LOGIC_VERSION);
    s.save(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"version\": 3") && text.contains("\"when\""), "{text}");
    let back = Subassembly::load(&path).unwrap();
    assert_eq!(back, s);
    assert_eq!(back.logic().unwrap().unwrap().when, vec![when("P2", "P1.CUT > 0 and side = right")]);
    assert_eq!(back.resolve().unwrap(), s.resolve().unwrap());
    // Clearing the block returns the file to version 2.
    let mut cleared = back.clone();
    cleared.set_logic(Logic::new(Vec::new()));
    assert_eq!((cleared.version, cleared.logic.is_none()), (VERSION, true));
}

#[test]
fn a_file_with_a_bad_condition_is_not_saved() {
    let dir = TempDir::new("logic-bad-save");
    let path = dir.join("bad.json");
    let s = piece(Side::Right, vec![when("P2", "P9.Y > 0")]);
    assert!(s.save(&path).is_err());
    assert!(!path.exists());
}

// --- renames and readers ---------------------------------------------------

#[test]
fn a_point_rename_follows_conditions_whole_names_only() {
    use civil_engine::subassembly::ConditionName;
    let mut s = piece(Side::Right, vec![when("P3", "P1.Y > 0 and P10.Y < 1 and P1.OFFSET > P1.Y")]);
    assert_eq!(s.condition_readers(ConditionName::Point, "P1"), ["P3"]);
    assert!(s.condition_readers(ConditionName::Point, "P2").is_empty());
    s.rename_point("P1", "Edge").unwrap();
    let logic = s.logic().unwrap().unwrap();
    assert_eq!(logic.when[0].condition, "Edge.Y > 0 and P10.Y < 1 and Edge.OFFSET > Edge.Y", "P10 is another name");
    // A name a condition cannot spell is refused while a condition reads it.
    let error = s.rename_point("Edge", "Edge 1").unwrap_err().to_string();
    assert!(error.contains("P3"), "{error}");
    // The point's own entry follows a rename.
    s.rename_point("P3", "End").unwrap();
    assert_eq!(s.logic().unwrap().unwrap().when[0].point, "End");
    assert_eq!(s.version, LOGIC_VERSION);
}

#[test]
fn a_point_cannot_take_the_name_of_a_target_a_condition_reads() {
    use civil_engine::subassembly::ConditionName;
    let mut s = piece(Side::Right, vec![when("P3", "Edge.OFFSET < 20")]);
    s.targets = vec![TargetDef { name: "Edge".into(), kind: TargetKind::Offset }];
    s.points[1].target = Some("Edge".into());
    let error = s.rename_point("P1", "Edge").unwrap_err().to_string();
    assert!(error.contains("P3") && error.contains("target"), "{error}");
    assert_eq!(s.points[0].name, "P1");
    // Once a point of that name is there, a reading is the point's.
    s.targets.push(TargetDef { name: "P1".into(), kind: TargetKind::Offset });
    assert!(s.condition_readers(ConditionName::Target, "P1").is_empty());
    // Unread target names are free for a point.
    s.rename_point("P2", "Road").unwrap();
}
