// SPDX-License-Identifier: LGPL-2.1-or-later
//! Tests of copy/paste, mirror and reorder on hand-made pieces.

use super::super::{
    CodeWarning, LinkTemplate, Logic, Mark, ParamValue, Parameter, ParameterValue, PCodeLibrary, PointTemplate, RuleTemplate, ShapeTemplate,
    Subassembly, WhenEntry, LOGIC_VERSION, VERSION,
};
use crate::corridor::Side;

fn n(v: f64) -> ParamValue {
    ParamValue::Number(v)
}

fn name(text: &str) -> ParamValue {
    ParamValue::Name(text.to_owned())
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

fn xy(dx: f64, dy: f64) -> RuleTemplate {
    RuleTemplate::DeltaXY { dx: n(dx), dy: n(dy) }
}

fn link(from: &str, to: &str) -> LinkTemplate {
    LinkTemplate { rme: Vec::new(), from: from.to_owned(), to: to.to_owned(), codes: Vec::new(), mark: Mark::Always, auxiliary: false }
}

fn piece(points: Vec<PointTemplate>, links: Vec<LinkTemplate>) -> Subassembly {
    Subassembly {
        version: VERSION,
        name: "Piece".to_owned(),
        side: Side::Right,
        parameters: vec![
            Parameter::new("Width".to_owned(), ParameterValue::Number(2.0)),
            Parameter::new("Fall".to_owned(), ParameterValue::Number(-2.0)),
        ],
        targets: Vec::new(),
        geometry: Vec::new(),
        points,
        links,
        shapes: Vec::new(),
        logic: None,
    }
}

/// A lane edge P1, a curb P2..P4 hanging from it, and P5 from the origin.
fn curb() -> Subassembly {
    let mut sub = piece(
        vec![
            point("P1", None, RuleTemplate::WidthSlope { width: name("Width"), slope: name("Fall") }),
            point("P2", Some("P1"), RuleTemplate::Depth { depth: n(-0.15) }),
            point("P3", Some("P2"), RuleTemplate::DeltaXY { dx: n(0.3), dy: name("P1.Y - P2.Y") }),
            point("P4", Some("P1"), RuleTemplate::DeltaXY { dx: name("P3.X - P1.X"), dy: n(-0.2) }),
            point("P5", None, xy(1.0, -0.5)),
        ],
        vec![link("Origin", "P1"), link("P1", "P2"), link("P2", "P3"), link("P3", "P4")],
    );
    sub.shapes.push(ShapeTemplate { rme: Vec::new(), name: "S1".to_owned(), code: Some("Concrete".to_owned()), points: vec!["P2".into(), "P3".into(), "P4".into()], look: None });
    sub
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

fn at(sub: &Subassembly, point: &str) -> (f64, f64) {
    sub.bones().unwrap().get(point).unwrap_or_else(|| panic!("{point} is placed"))
}

fn close(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
}

#[test]
fn a_paste_keeps_the_structure_under_fresh_names() {
    let sub = curb();
    let clip = sub.copy_selection(&names(&["P2", "P3", "P4"]), &[], &[]).unwrap();
    assert_eq!(clip.anchor, "P1");
    assert_eq!(clip.links.len(), 2, "the links between copied points come along");
    assert_eq!(clip.shapes.len(), 1);
    // The clip travels as text (the system clipboard).
    let text = serde_json::to_string(&clip).unwrap();
    let read: super::Clip = serde_json::from_str(&text).unwrap();
    assert_eq!((read.points.len(), &read.links, &read.shapes, &read.anchor), (3, &clip.links, &clip.shapes, &clip.anchor));

    let pasted = sub.paste(&clip, Some("P5")).unwrap();
    assert_eq!(pasted.points, names(&["P6", "P7", "P8"]));
    assert_eq!((pasted.links.clone(), pasted.shapes.clone()), (vec![5, 6], vec![2]));
    let new = &pasted.sub;
    let p = |name: &str| new.points.iter().find(|p| p.name == name).unwrap();
    // P2 started from the anchor: its rule is as it was, from the base.
    assert_eq!((p("P6").from.as_deref(), &p("P6").rule), (Some("P5"), &RuleTemplate::Depth { depth: n(-0.15) }));
    // P3 started from a copied point and reads one; P1 was not copied.
    assert_eq!(p("P7").from.as_deref(), Some("P6"));
    assert_eq!(p("P7").rule, RuleTemplate::DeltaXY { dx: n(0.3), dy: name("P1.Y - P6.Y") });
    assert_eq!(p("P8").rule, RuleTemplate::DeltaXY { dx: name("P7.X - P1.X"), dy: n(-0.2) });
    assert_eq!((new.links[4].from.as_str(), new.links[4].to.as_str()), ("P6", "P7"));
    assert_eq!(new.shapes[1], ShapeTemplate { rme: Vec::new(), name: "S2".to_owned(), code: Some("Concrete".to_owned()), points: names(&["P6", "P7", "P8"]), look: None });
    assert!(close(at(new, "P6"), (1.0, -0.35)), "{:?}", at(new, "P6"));
    assert_eq!(&new.points[..5], &sub.points[..], "the piece's own points are untouched");
    assert!(pasted.notes.is_empty(), "{:?}", pasted.notes);

    // A selected link at the origin brings the link from the base.
    let clip = sub.copy_selection(&[], &[1], &[]).unwrap();
    assert_eq!((clip.anchor.as_str(), clip.points.len(), clip.links.len()), ("Origin", 1, 1));
    let pasted = sub.paste(&clip, Some("P5")).unwrap();
    let last = pasted.sub.links.last().unwrap();
    assert_eq!((last.from.as_str(), last.to.as_str()), ("P5", "P6"));
    assert_eq!(pasted.sub.points[5].rule, sub.points[0].rule, "names of the piece's own parameters stay");

    assert!(sub.copy_selection(&[], &[], &[]).unwrap_err().0.contains("Select"));
    assert!(sub.paste(&clip, Some("Nope")).unwrap_err().0.contains("no point 'Nope'"));
}

#[test]
fn a_paste_between_pieces_turns_what_the_piece_lacks_into_numbers() {
    let mut sub = curb();
    sub.points[3].target = Some("Edge".to_owned());
    sub.targets.push(serde_json::from_str(r#"{"name":"Edge","kind":"offset"}"#).unwrap());
    sub.version = LOGIC_VERSION;
    sub.set_logic(Logic::new(vec![WhenEntry { point: "P3".to_owned(), condition: "P1.Y < 0".to_owned() }]));
    // P1 (reads Width and Fall), P3 (a start that is not copied) and P4.
    let clip = sub.copy_selection(&names(&["P1", "P3", "P4"]), &[], &[]).unwrap();
    let mut other = piece(vec![point("A", None, xy(5.0, 1.0))], Vec::new());
    other.name = "Other".to_owned();
    other.parameters.retain(|p| p.name == "Width");
    let pasted = other.paste(&clip, Some("A")).unwrap();
    let new = &pasted.sub;
    assert_eq!(pasted.points, names(&["P1", "P2", "P3"]));
    // Width is here, Fall is not: the slope is the number it was.
    assert_eq!(new.points[1].rule, RuleTemplate::WidthSlope { width: name("Width"), slope: n(-2.0) });
    // P3's start P2 was not copied: ΔX, ΔY against the anchor (the origin).
    assert_eq!((new.points[2].from.as_deref(), &new.points[2].rule), (Some("A"), &xy(2.3, -0.04)));
    // P4 started from P1 (copied) and read P3 and P1: both copies.
    assert_eq!(new.points[3].from.as_deref(), Some("P1"));
    assert_eq!(new.points[3].rule, RuleTemplate::DeltaXY { dx: name("P2.X - P1.X"), dy: n(-0.2) });
    assert_eq!(new.points[3].target, None);
    let notes = pasted.notes.join("\n");
    for part in ["reads 'Fall'", "started from 'P2', which was not copied", "does not follow target 'Edge'", "condition of 'P3' was not copied"] {
        assert!(notes.contains(part), "{part}: {notes}");
    }
    assert!(close(at(new, "P2"), (7.3, 0.96)), "{:?}", at(new, "P2"));
}

/// One point of every rule type with a fixed place, in a chain.
fn every_rule() -> Subassembly {
    piece(
        vec![
            point("A", None, xy(1.0, 0.2)),
            point("B", Some("A"), RuleTemplate::WidthSlope { width: name("Width"), slope: name("Fall") }),
            point("C", Some("B"), RuleTemplate::Depth { depth: n(0.3) }),
            point("D", Some("C"), RuleTemplate::DeltaXSlope { dx: n(0.5), slope: n(10.0) }),
            point("E", Some("D"), RuleTemplate::DeltaYSlope { dy: n(0.2), slope: name("Fall*-10") }),
            point("F", Some("E"), RuleTemplate::DeltaXAngle { dx: n(0.4), angle: n(30.0) }),
            point("G", Some("F"), RuleTemplate::DeltaYAngle { dy: n(0.3), angle: n(200.0) }),
            point("H", Some("G"), RuleTemplate::DistanceAngle { distance: name("Width/4"), angle: name("Width*20") }),
            point("I", Some("H"), RuleTemplate::DeltaXY { dx: name("H.X - A.X"), dy: name("A.Y") }),
            PointTemplate { reverse: true, ..point("J", Some("I"), RuleTemplate::DeltaXSlope { dx: n(0.5), slope: n(4.0) }) },
        ],
        vec![link("Origin", "A"), link("A", "B"), link("B", "C")],
    )
}

#[test]
fn a_mirror_about_the_origin_puts_every_rule_type_on_its_mirrored_place() {
    let sub = every_rule();
    let all: Vec<String> = sub.points.iter().map(|p| p.name.clone()).collect();
    for copy in [false, true] {
        let done = sub.mirror_selection(&all, &[], &[], None, copy).unwrap();
        assert!(done.notes.is_empty(), "{:?}", done.notes);
        for (i, old) in all.iter().enumerate() {
            let (x, y) = at(&sub, old);
            assert!(close(at(&done.sub, &done.points[i]), (-x, y)), "{old} (copy {copy}): {:?} from {:?}", at(&done.sub, &done.points[i]), (x, y));
            if copy {
                assert!(close(at(&done.sub, old), (x, y)), "{old} stays");
            }
        }
        let p = |i: usize| &done.sub.points[if copy { all.len() + i } else { i }].rule;
        // Names stay, in a sign: the PKT importer's left-side mirror.
        assert_eq!(p(1), &RuleTemplate::WidthSlope { width: name("-Width"), slope: name("-Fall") });
        assert_eq!(p(2), &RuleTemplate::Depth { depth: n(0.3) });
        assert_eq!(p(4), &RuleTemplate::DeltaYSlope { dy: n(0.2), slope: name("-(Fall*-10)") });
        assert_eq!(p(5), &RuleTemplate::DeltaXAngle { dx: n(0.4), angle: n(150.0) });
        assert_eq!(p(6), &RuleTemplate::DeltaYAngle { dy: n(0.3), angle: n(340.0) });
        assert_eq!(p(7), &RuleTemplate::DistanceAngle { distance: name("Width/4"), angle: name("180-(Width*20)") });
        let (h, a) = if copy { ("P8", "P1") } else { ("H", "A") };
        assert_eq!(p(8), &RuleTemplate::DeltaXY { dx: name(&format!("-((-{h}.X) - (-{a}.X))")), dy: name(&format!("{a}.Y")) });
        if copy {
            assert_eq!(done.points[0], "P1");
            assert_eq!(done.sub.points[all.len() + 1].from.as_deref(), Some("P1"));
            // The link from the origin (on the line) and those between.
            let made: Vec<(&str, &str)> = done.links.iter().map(|n| (done.sub.links[n - 1].from.as_str(), done.sub.links[n - 1].to.as_str())).collect();
            assert_eq!(made, vec![("Origin", "P1"), ("P1", "P2"), ("P2", "P3")]);
        } else {
            assert_eq!(done.sub.links, sub.links);
        }
    }
}

#[test]
fn a_mirror_about_a_point_moves_part_of_a_chain_and_leaves_the_rest_in_place() {
    let mut sub = curb();
    sub.shapes.clear();
    // About P1 (x = 2): P2 is under it, P3 and P4 go to its other side.
    let done = sub.mirror_selection(&names(&["P2", "P3"]), &[], &[], Some("P1"), false).unwrap();
    assert!(close(at(&done.sub, "P2"), at(&sub, "P2")));
    let (x, y) = at(&sub, "P3");
    assert!(close(at(&done.sub, "P3"), (4.0 - x, y)));
    assert_eq!(done.sub.points[2].rule, RuleTemplate::DeltaXY { dx: n(-0.3), dy: name("P1.Y - P2.Y") });
    // P4 reads P3.X but is not selected: it moved with what it reads.
    assert!(close(at(&done.sub, "P4"), (4.0 - x, at(&sub, "P4").1)));

    // P5 alone, about P1: its start (the origin) is not on the line.
    let done = sub.mirror_selection(&names(&["P5"]), &[], &[], Some("P1"), true).unwrap();
    assert_eq!(done.points, names(&["P6"]));
    assert_eq!((done.sub.points[5].from.as_deref(), &done.sub.points[5].rule), (None, &xy(3.0, -0.5)));

    // A follower outside the selection keeps its place; a depth cannot
    // reach across, so the mirrored point is placed by ΔX, ΔY.
    let done = sub.mirror_selection(&names(&["P2"]), &[], &[], None, false).unwrap();
    assert!(close(at(&done.sub, "P2"), (-2.0, at(&sub, "P2").1)));
    assert!(close(at(&done.sub, "P3"), at(&sub, "P3")), "{:?}", done.notes);
    assert_eq!(done.sub.points[1].rule, xy(-4.0, 0.15));
    assert_eq!(done.sub.points[2].rule, RuleTemplate::DeltaXY { dx: n(4.3), dy: name("P1.Y - P2.Y") }, "the name that still fits stays");
    assert!(done.notes.len() == 1 && done.notes[0].contains("placed by \u{394}X"), "{:?}", done.notes);

    // An x read of a mirrored point about a line off the origin.
    let done = sub.mirror_selection(&names(&["P2", "P3", "P4"]), &[], &[], Some("P1"), true).unwrap();
    assert_eq!(done.sub.points[7].rule, RuleTemplate::DeltaXY { dx: name("-((4-P7.X) - P1.X)"), dy: n(-0.2) });
    let (x, y) = at(&sub, "P4");
    assert!(close(at(&done.sub, "P8"), (4.0 - x, y)));

    assert!(sub.mirror_selection(&names(&["P1"]), &[], &[], Some("P1"), true).unwrap_err().0.contains("stays where it is"));
    // A daylight is left as it is, with a note.
    let mut day = sub.clone();
    day.points.push(point("D", Some("P4"), RuleTemplate::SlopeToSurface { cut: n(50.0), fill: n(50.0) }));
    let done = day.mirror_selection(&names(&["P4", "D"]), &[], &[], Some("P1"), true).unwrap();
    assert_eq!(done.sub.points.last().unwrap().rule, day.points.last().unwrap().rule);
    assert!(done.notes.iter().any(|n| n.contains("placed by the ground")), "{:?}", done.notes);
}

#[test]
fn a_point_moves_up_or_down_only_past_points_it_does_not_read() {
    let mut sub = curb();
    sub.version = LOGIC_VERSION;
    sub.set_logic(Logic::new(vec![WhenEntry { point: "P5".to_owned(), condition: "P4.Y < 0".to_owned() }]));
    let order = |s: &Subassembly| s.points.iter().map(|p| p.name.clone()).collect::<Vec<_>>().join(" ");
    // P4 starts from P1 and reads P3.
    let e = sub.shift_point("P4", true).unwrap_err().0;
    assert!(e.contains("cannot go above 'P3'") && e.contains("the \u{394}X of 'P4' reads 'P3'"), "{e}");
    let e = sub.shift_point("P2", true).unwrap_err().0;
    assert!(e.contains("'P2' starts from 'P1'"), "{e}");
    let e = sub.shift_point("P2", false).unwrap_err().0;
    assert!(e.contains("cannot go below 'P3'") && e.contains("'P3' starts from 'P2'"), "{e}");
    let e = sub.shift_point("P5", true).unwrap_err().0;
    assert!(e.contains("the condition of 'P5' reads 'P4'"), "{e}");
    assert!(sub.shift_point("P1", true).unwrap_err().0.contains("first already"));
    assert!(sub.shift_point("P5", false).unwrap_err().0.contains("last already"));

    sub.set_logic(Logic::new(Vec::new()));
    let up = sub.shift_point("P5", true).unwrap().sub;
    assert_eq!(order(&up), "P1 P2 P3 P5 P4");
    let top = sub.reorder_point("P5", 0).unwrap().sub;
    assert_eq!(order(&top), "P5 P1 P2 P3 P4");
    assert_eq!(top.bones().unwrap().get("P4"), sub.bones().unwrap().get("P4"), "the order alone changes no place");
    assert_eq!(order(&top.shift_point("P5", false).unwrap().sub), "P1 P5 P2 P3 P4");
    assert!(sub.reorder_point("P1", 4).unwrap_err().0.contains("cannot go below 'P2'"));
}

#[test]
fn a_shape_code_the_library_lacks_is_a_save_warning() {
    let sub = curb();
    let mut codes = PCodeLibrary::default();
    let shape = |codes: &PCodeLibrary| sub.code_warnings(codes).into_iter().filter(|w| matches!(w, CodeWarning::Shape { .. })).collect::<Vec<_>>();
    assert!(shape(&codes).is_empty(), "a library with no shape codes does not track them");
    codes.add_shape("Asphalt").unwrap();
    let found = shape(&codes);
    assert_eq!(found, vec![CodeWarning::Shape { shape: "S1".to_owned(), code: "Concrete".to_owned() }]);
    assert_eq!(found[0].message(), "Shape 'S1' has the shape code 'Concrete', which is not in the library");
    codes.add_shape("concrete").unwrap();
    assert!(shape(&codes).is_empty());
    let mut bare = sub.clone();
    bare.shapes[0].code = None;
    assert!(bare.code_warnings(&codes).iter().all(|w| !matches!(w, CodeWarning::Shape { .. })), "no code is no warning");
}
