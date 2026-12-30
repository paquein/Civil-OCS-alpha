// SPDX-License-Identifier: LGPL-2.1-or-later
//! The composer's shape, drag and measure tools: `subassembly/shape_edit.rs`.

use civil_engine::corridor::Side;
use civil_engine::subassembly::{
    point_in_polygon, polygon_area, triangulate, LinkTemplate, Mark, Measure, PCodeLibrary, ParamValue, Parameter, ParameterValue,
    PointTemplate, RuleKind, RuleTemplate, Subassembly, VERSION,
};

fn number(v: f64) -> ParamValue {
    ParamValue::Number(v)
}

fn named(v: &str) -> ParamValue {
    ParamValue::Name(v.to_owned())
}

fn deltas(dx: f64, dy: f64) -> RuleTemplate {
    RuleTemplate::DeltaXY { dx: number(dx), dy: number(dy) }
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

fn link(from: &str, to: &str) -> LinkTemplate {
    LinkTemplate { rme: Vec::new(), from: from.to_owned(), to: to.to_owned(), codes: Vec::new(), mark: Mark::Always, auxiliary: false }
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|n| (*n).to_owned()).collect()
}

/// A lane box: P1 on the origin, P2 3 m out, P3 and P4 0.2 m under them,
/// and P5 a dead end 1 m further out. The loop is closed through the
/// origin, which P1 sits on.
fn lane() -> Subassembly {
    Subassembly {
        version: VERSION,
        name: "Lane".to_owned(),
        side: Side::Right,
        parameters: vec![Parameter::new("Width".to_owned(), ParameterValue::Number(3.0))],
        targets: Vec::new(),
        geometry: Vec::new(),
        points: vec![
            point("P1", None, deltas(0.0, 0.0)),
            point("P2", Some("P1"), deltas(3.0, -0.06)),
            point("P3", Some("P2"), deltas(0.0, -0.2)),
            point("P4", Some("P1"), deltas(0.0, -0.2)),
            point("P5", Some("P2"), deltas(1.0, 0.0)),
        ],
        links: vec![link("P1", "P2"), link("P2", "P3"), link("P3", "P4"), link("P4", "Origin"), link("P2", "P5")],
        shapes: Vec::new(),
        logic: None,
    }
}

fn rule_of<'a>(sub: &'a Subassembly, name: &str) -> &'a RuleTemplate {
    &sub.points.iter().find(|p| p.name == name).unwrap().rule
}

fn close(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
}

#[test]
fn an_l_shaped_outline_has_its_area_and_fills_by_triangles() {
    let l = [(0.0, 0.0), (2.0, 0.0), (2.0, 1.0), (1.0, 1.0), (1.0, 2.0), (0.0, 2.0)];
    assert!((polygon_area(&l) - 3.0).abs() < 1e-12);
    let mut clockwise = l;
    clockwise.reverse();
    assert!((polygon_area(&clockwise) + 3.0).abs() < 1e-12);
    assert!(point_in_polygon(&l, (0.5, 1.5)));
    assert!(!point_in_polygon(&l, (1.5, 1.5)), "the hollow corner is outside");
    for outline in [&l[..], &clockwise[..]] {
        let triangles = triangulate(outline);
        assert_eq!(triangles.len(), 4);
        let filled: f64 = triangles.iter().map(|t| polygon_area(&[outline[t[0]], outline[t[1]], outline[t[2]]]).abs()).sum();
        assert!((filled - 3.0).abs() < 1e-12, "the triangles cover the L and nothing else: {filled}");
    }
    assert!(triangulate(&l[..2]).is_empty());
}

#[test]
fn a_measure_gives_deltas_distance_slope_and_angle() {
    let m = Measure::between((1.0, 1.0), (4.0, 5.0));
    assert_eq!((m.dx, m.dy, m.distance), (3.0, 4.0, 5.0));
    assert!((m.slope.unwrap() - 133.333_333_333).abs() < 1e-6);
    assert!((m.angle - 53.130_102_354).abs() < 1e-6);
    assert_eq!(m.text(), "\u{394}X 3.000  \u{394}Y 4.000  distance 5.000  slope 133.33%  angle 53.13\u{b0}");
    let down = Measure::between((0.0, 0.0), (0.0, -0.2));
    assert_eq!(down.slope, None);
    assert_eq!(down.angle, -90.0);
    assert!(down.text().contains("slope vertical"));
    let back = Measure::between((0.0, 0.0), (-2.0, 0.04));
    assert!((back.slope.unwrap() + 2.0).abs() < 1e-9);
}

#[test]
fn a_shape_is_made_from_points_in_order_and_reaches_the_corridor_with_its_code() {
    let sub = lane();
    let made = sub.add_shape(None, Some("Pavement"), &names(&["P1", "P2", "P3", "P4", "P1"])).unwrap().sub;
    assert_eq!(made.shapes.len(), 1);
    assert_eq!(made.shapes[0].name, "S1");
    assert_eq!(made.shapes[0].points, ["P1", "P2", "P3", "P4"], "the closing click is dropped");
    assert_eq!(made.free_shape_name(), "S2");
    // The corridor reads the code as the quantity material.
    let shape = &made.resolve().unwrap().components[0].shapes[0];
    assert_eq!(shape.material(), "Pavement");
    assert_eq!(shape.points, ["P1_R", "P2_R", "P3_R", "P4_R"]);
    // With no code the name is the material.
    let plain = sub.add_shape(Some("Base"), None, &names(&["Origin", "P2", "P3"])).unwrap().sub;
    assert_eq!(plain.resolve().unwrap().components[0].shapes[0].material(), "Base");

    let refused = |name: Option<&str>, code: Option<&str>, points: &[&str]| made.add_shape(name, code, &names(points)).unwrap_err().to_string();
    assert!(refused(None, None, &["P1", "P2"]).contains("at least three points"));
    assert!(refused(None, None, &["P1", "P2", "Gone"]).contains("unknown point 'Gone'"));
    assert!(refused(None, None, &["P1", "P2", "P3", "P2"]).contains("'P2' twice"));
    assert!(refused(Some("s1"), None, &["P1", "P2", "P3"]).contains("used twice"));
    assert!(refused(Some(" "), None, &["P1", "P2", "P3"]).contains("name is empty"));
    assert!(refused(None, Some(" "), &["P1", "P2", "P3"]).contains("empty code"));
    let mut flat = lane();
    flat.points.push(point("P6", Some("P5"), deltas(1.0, 0.0)));
    assert!(flat.add_shape(None, None, &names(&["P2", "P5", "P6"])).unwrap_err().to_string().contains("no area"));
}

#[test]
fn the_loop_around_a_place_is_the_smallest_closed_ring_of_links() {
    let sub = lane();
    // P1 sits on the origin, so the ring closes through that one corner;
    // the dead end to P5 is on no loop.
    let ring = sub.loop_around((1.5, -0.1)).unwrap();
    assert_eq!(ring.len(), 4);
    for name in ["P1", "P2", "P3", "P4"] {
        assert!(ring.iter().any(|n| n == name), "{name} in {ring:?}");
    }
    let made = sub.add_shape(None, None, &ring).unwrap().sub;
    let bones = made.bones().unwrap();
    assert!((polygon_area(&made.shape_outline(&bones, 1).unwrap()).abs() - 0.6).abs() < 1e-9);
    assert!(sub.loop_around((3.5, 0.5)).unwrap_err().to_string().contains("No closed loop"));
    assert!(sub.loop_around((1.5, 1.0)).is_err());

    // A divider makes two rooms: each click takes its own, not the box.
    let mut split = lane();
    split.points.push(point("P6", Some("P1"), deltas(1.0, -0.02)));
    split.points.push(point("P7", Some("P6"), deltas(0.0, -0.2)));
    split.links = vec![
        link("P1", "P6"),
        link("P6", "P2"),
        link("P2", "P3"),
        link("P3", "P7"),
        link("P7", "P4"),
        link("P4", "P1"),
        link("P6", "P7"),
    ];
    let mut left = split.loop_around((0.5, -0.1)).unwrap();
    left.sort();
    assert_eq!(left, ["P1", "P4", "P6", "P7"]);
    let mut right = split.loop_around((2.0, -0.1)).unwrap();
    right.sort();
    assert_eq!(right, ["P2", "P3", "P6", "P7"]);
}

#[test]
fn a_shape_is_renamed_coded_grown_shrunk_found_and_deleted() {
    let sub = lane().add_shape(None, None, &names(&["P1", "P2", "P4"])).unwrap().sub;
    let edited = sub.set_shape(1, " Pave ", Some("Pavement")).unwrap().sub;
    assert_eq!((edited.shapes[0].name.as_str(), edited.shapes[0].code.as_deref()), ("Pave", Some("Pavement")));
    assert_eq!(edited.set_shape(1, "Pave", None).unwrap().sub.shapes[0].code, None);
    assert!(sub.set_shape(2, "X", None).is_err());
    assert!(sub.set_shape(1, "", None).is_err());

    // P3 goes in between P2 and P4, where the outline grows least.
    let grown = edited.shape_add_point(1, "P3").unwrap().sub;
    assert_eq!(grown.shapes[0].points, ["P1", "P2", "P3", "P4"]);
    assert!(grown.shape_add_point(1, "P3").unwrap_err().to_string().contains("already goes through"));
    assert!(grown.shape_add_point(1, "Gone").is_err());
    let shrunk = grown.shape_remove_point(1, "P2").unwrap().sub;
    assert_eq!(shrunk.shapes[0].points, ["P1", "P3", "P4"]);
    assert!(shrunk.shape_remove_point(1, "P1").unwrap_err().to_string().contains("at least three points"));
    assert!(shrunk.shape_remove_point(1, "P2").unwrap_err().to_string().contains("does not go through"));

    let bones = grown.bones().unwrap();
    assert_eq!(grown.shape_at(&bones, (1.5, -0.1)), Some(1));
    assert_eq!(grown.shape_at(&bones, (1.5, 0.5)), None);

    // Shapes go with points and links in one delete.
    let two = grown.add_shape(None, None, &names(&["P1", "P2", "P3"])).unwrap().sub;
    let gone = two.delete_selection(&names(&["P5"]), &[1], &[1]).unwrap().sub;
    assert_eq!(gone.shapes.len(), 1);
    assert_eq!(gone.shapes[0].name, "S1");
    assert_eq!(gone.links.len(), 3);
    assert!(!gone.points.iter().any(|p| p.name == "P5"));
    assert_eq!(two.delete_selection(&[], &[], &[2]).unwrap().sub.shapes[0].name, "Pave");
    assert!(two.delete_selection(&[], &[], &[3]).is_err());
    assert_eq!(two.delete_selection(&[], &[], &[3]).unwrap_err().to_string(), "Subassembly 'Lane' has no shape 3");
}

#[test]
fn the_code_library_keeps_shape_codes_and_a_library_without_them_is_unchanged() {
    let mut codes = PCodeLibrary::default();
    let plain = serde_json::to_string(&codes).unwrap();
    assert!(!plain.contains("shapes"), "no shape code: the file is as before");
    codes.add_shape("Pavement").unwrap();
    assert_eq!(codes.find_shape(" pavement "), Some("Pavement"));
    assert!(codes.add_shape("PAVEMENT").unwrap_err().to_string().contains("already in the library"));
    assert!(codes.add_shape(" ").is_err());
    codes.validate().unwrap();
    let back: PCodeLibrary = serde_json::from_str(&serde_json::to_string(&codes).unwrap()).unwrap();
    assert_eq!(back, codes);
    assert_eq!(serde_json::from_str::<PCodeLibrary>(&plain).unwrap().shapes, Vec::<String>::new());
    codes.shapes.push("pavement".to_owned());
    assert!(codes.validate().unwrap_err().to_string().contains("twice"));
}

#[test]
fn a_moved_point_keeps_its_rule_type_and_its_followers_come_along() {
    let sub = lane();
    let moved = sub.move_point("P2", 3.5, -0.07, false).unwrap();
    assert_eq!(rule_of(&moved.sub, "P2"), &deltas(3.5, -0.07));
    assert!(close(moved.at, (3.5, -0.07)));
    assert!(moved.unbound.is_empty() && moved.limited.is_none());
    let bones = moved.sub.bones().unwrap();
    assert!(close(bones.get("P3").unwrap(), (3.5, -0.27)), "P3 starts from P2");
    assert!(close(bones.get("P5").unwrap(), (4.5, -0.07)));
    assert!(close(bones.get("P4").unwrap(), (0.0, -0.2)));
    assert!(sub.move_point("Gone", 0.0, 0.0, false).is_err());
    assert!(sub.move_point("P2", f64::NAN, 0.0, false).is_err());

    // Every rule type that has a fixed place follows the pointer.
    for kind in [
        RuleKind::WidthSlope,
        RuleKind::DeltaXSlope,
        RuleKind::DeltaYSlope,
        RuleKind::DeltaXAngle,
        RuleKind::DeltaYAngle,
        RuleKind::DistanceAngle,
    ] {
        let mut typed = lane();
        typed.points[1].rule = typed.rule_as("P2", kind).unwrap().rule;
        for target in [(2.0, 0.4), (4.0, -0.5), (-1.0, 0.3), (-0.5, -0.4)] {
            let moved = typed.move_point("P2", target.0, target.1, false).unwrap();
            assert_eq!(rule_of(&moved.sub, "P2").kind(), kind);
            assert!(close(moved.at, target), "{kind:?} to {target:?} landed on {:?}", moved.at);
        }
    }
    let mut slope = lane();
    slope.points[1].rule = RuleTemplate::WidthSlope { width: number(3.0), slope: number(-2.0) };
    let moved = slope.move_point("P2", 4.0, -0.04, false).unwrap();
    assert_eq!(rule_of(&moved.sub, "P2"), &RuleTemplate::WidthSlope { width: number(4.0), slope: number(-1.0) });
    assert!(slope.move_point("P2", 0.0, -0.5, false).unwrap_err().to_string().contains("cannot place it there"));
}

#[test]
fn a_reversed_point_and_a_depth_move_as_their_rules_allow() {
    let mut sub = lane();
    sub.points[1].reverse = true;
    let was = sub.bones().unwrap().get("P2").unwrap();
    assert!(close(was, (-3.0, 0.06)));
    let moved = sub.move_point("P2", -2.0, 0.1, false).unwrap();
    assert_eq!(rule_of(&moved.sub, "P2"), &deltas(2.0, -0.1));
    assert!(close(moved.at, (-2.0, 0.1)));

    // A depth only goes up and down under its start.
    let mut depth = lane();
    depth.points[3].rule = RuleTemplate::Depth { depth: number(0.2) };
    let moved = depth.move_point("P4", 0.4, -0.35, false).unwrap();
    assert_eq!(rule_of(&moved.sub, "P4"), &RuleTemplate::Depth { depth: number(0.35) });
    assert!(close(moved.at, (0.0, -0.35)));

    let mut ground = lane();
    ground.points[4].rule = RuleTemplate::SlopeToSurface { cut: number(50.0), fill: number(50.0) };
    assert!(ground.move_point("P5", 5.0, 0.0, false).unwrap_err().to_string().contains("placed by the ground"));
}

#[test]
fn a_bound_value_limits_a_move_refuses_it_or_is_unbound_on_request() {
    // The width follows a parameter: the drag changes the slope only.
    let mut sub = lane();
    sub.points[1].rule = RuleTemplate::WidthSlope { width: named("Width"), slope: number(-2.0) };
    let moved = sub.move_point("P2", 3.4, -0.03, false).unwrap();
    assert_eq!(rule_of(&moved.sub, "P2"), &RuleTemplate::WidthSlope { width: named("Width"), slope: number(-1.0) });
    assert!(close(moved.at, (3.0, -0.03)));
    let limited = moved.limited.unwrap();
    assert!(limited.contains("follows 'Width'") && limited.contains("only up and down"), "{limited}");
    // Straight up or down needs no limit, and keeps the name.
    let straight = sub.move_point("P2", 3.0, -0.09, false).unwrap();
    assert_eq!(straight.limited, None);
    assert_eq!(rule_of(&straight.sub, "P2"), &RuleTemplate::WidthSlope { width: named("Width"), slope: number(-3.0) });

    // Shift: the name becomes a number and the point goes all the way.
    let free = sub.move_point("P2", 3.4, -0.03, true).unwrap();
    assert!(close(free.at, (3.4, -0.03)));
    assert_eq!(free.unbound.len(), 1);
    assert!(free.unbound[0].contains("(Width)"), "{:?}", free.unbound);
    assert!(rule_of(&free.sub, "P2").values().iter().all(|v| matches!(v, ParamValue::Number(_))));

    // ΔY follows an expression over an earlier point: sideways only.
    let mut expr = lane();
    expr.points[2].from = Some("P1".to_owned());
    expr.points[2].rule = RuleTemplate::DeltaXY { dx: number(3.0), dy: named("P2.Y - 0.2") };
    let moved = expr.move_point("P3", 2.5, -0.5, false).unwrap();
    assert_eq!(rule_of(&moved.sub, "P3"), &RuleTemplate::DeltaXY { dx: number(2.5), dy: named("P2.Y - 0.2") });
    assert!(moved.limited.unwrap().contains("only sideways"));

    // Both values bound: nothing a drag may change.
    let mut both = lane();
    both.parameters.push(Parameter::new("Slope".to_owned(), ParameterValue::Number(-2.0)));
    both.points[1].rule = RuleTemplate::WidthSlope { width: named("Width"), slope: named("Slope") };
    let refused = both.move_point("P2", 3.4, -0.03, false).unwrap_err().to_string();
    assert!(refused.contains("follows 'Width'") && refused.contains("Shift-drag"), "{refused}");
    assert_eq!(both.move_point("P2", 3.4, -0.03, true).unwrap().unbound.len(), 2);
}

#[test]
fn a_drag_snaps_to_other_points_then_to_the_grid() {
    let sub = lane();
    let bones = sub.bones().unwrap();
    // P4 is 0.2 under the origin: near it, the drag lands on it.
    let (at, on) = sub.drag_snap(&bones, "P2", (0.01, -0.21), 0.05, 0.5);
    assert!(close(at, (0.0, -0.2)));
    assert_eq!(on.as_deref(), Some("P4"));
    // The origin (and P1 on it) is a place too.
    let (at, on) = sub.drag_snap(&bones, "P2", (0.01, 0.01), 0.05, 0.5);
    assert!(close(at, (0.0, 0.0)));
    assert!(on.is_some());
    // P3 and P5 start from P2 and move with it: never snapped to, nor P2.
    let (at, on) = sub.drag_snap(&bones, "P2", (3.01, -0.25), 0.05, 0.0);
    assert!(close(at, (3.01, -0.25)));
    assert_eq!(on, None);
    let (at, on) = sub.drag_snap(&bones, "P2", (2.26, -0.13), 0.05, 0.5);
    assert!(close(at, (2.5, 0.0)));
    assert_eq!(on, None);
}

/// F3.4: a shape's colour and fill, kept through a save and checked.
#[test]
fn a_shape_takes_a_colour_and_fill_and_bad_ones_are_refused() {
    use civil_engine::corridor::{swatch_rgb, ShapeLook, SHAPE_SWATCHES};
    let sub = lane().add_shape(None, None, &names(&["P1", "P2", "P4"])).unwrap().sub;
    let look = ShapeLook { color: 30, pattern: Some("GRAVEL".into()) };
    let edited = sub.set_shape_look(1, Some(look.clone())).unwrap().sub;
    assert_eq!(edited.shapes[0].look, Some(look.clone()));
    let back: Subassembly = serde_json::from_str(&serde_json::to_string(&edited).unwrap()).unwrap();
    assert_eq!(back.shapes[0].look, Some(look));
    assert_eq!(edited.set_shape_look(1, None).unwrap().sub.shapes[0].look, None);
    assert!(sub.set_shape_look(1, Some(ShapeLook { color: 0, pattern: None })).unwrap_err().to_string().contains("ACI"));
    assert!(sub.set_shape_look(1, Some(ShapeLook { color: 3, pattern: Some("PLAID".into()) })).unwrap_err().to_string().contains("GRAVEL"));
    assert!(sub.set_shape_look(2, None).is_err());
    assert_eq!(swatch_rgb(30), Some([255, 127, 0]));
    assert_eq!(swatch_rgb(77), None);
    assert!(SHAPE_SWATCHES.iter().all(|(i, ..)| (1..=255).contains(i)));
}
