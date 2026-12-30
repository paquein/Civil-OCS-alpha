// SPDX-License-Identifier: LGPL-2.1-or-later
//! Local rebuilds (Civil-OCS #1092 option C): keep the imported geometry and
//! rebuild only the elements around the PIs an edit changes.
//!
//! The fixtures are chains of lines and 20° arcs whose arcs are not tangent
//! to the lines (each joint is a 10° kink), so they do not round-trip, like
//! every curved alignment in the user's 11th-ave.xml. The figures asserted
//! here are the engine's, computed from the fixtures.

use std::f64::consts::{FRAC_PI_2, PI};

use civil_engine::alignment::build::{
    from_segments, move_pi_around, move_pi_around_with, pi_spans, radius_around, rebuild_around_edited,
    rebuild_around_edited_with, to_pis, AroundEdit, MoveRule, Segment,
};
use civil_engine::alignment::{Alignment, AlignmentData, Element, ElementData};
use civil_engine::edit_session::{max_offset, round_trip, EditSession, RebuildMode, RoundTrip};
use civil_engine::Point;

fn p(n: f64, e: f64) -> Point {
    Point::new(n, e)
}

/// The half-bulge of a 20° arc.
fn b() -> f64 {
    (PI / 36.0).tan()
}

/// Line, a 20° arc that is not tangent to it, line, another such arc, line.
fn kinked_chain() -> AlignmentData {
    let segs = [
        Segment { start: p(0.0, 0.0), end: p(100.0, 0.0), bulge: 0.0 },
        Segment { start: p(100.0, 0.0), end: p(200.0, 0.0), bulge: -b() },
        Segment { start: p(200.0, 0.0), end: p(300.0, 0.0), bulge: 0.0 },
        Segment { start: p(300.0, 0.0), end: p(400.0, 0.0), bulge: -b() },
        Segment { start: p(400.0, 0.0), end: p(500.0, 0.0), bulge: 0.0 },
    ];
    AlignmentData { name: Some("Kinked".into()), coord_geom: from_segments(&segs).expect("the chain builds"), ..Default::default() }
}

/// Line, two arcs that meet directly, line, another arc, line: the middle
/// run is compound, like most curved alignments in the user's file.
fn compound_chain() -> AlignmentData {
    let segs = [
        Segment { start: p(0.0, 0.0), end: p(100.0, 0.0), bulge: 0.0 },
        Segment { start: p(100.0, 0.0), end: p(200.0, 0.0), bulge: -b() },
        Segment { start: p(200.0, 0.0), end: p(300.0, 0.0), bulge: -b() },
        Segment { start: p(300.0, 0.0), end: p(400.0, 0.0), bulge: 0.0 },
        Segment { start: p(400.0, 0.0), end: p(500.0, 0.0), bulge: -b() },
        Segment { start: p(500.0, 0.0), end: p(600.0, 0.0), bulge: 0.0 },
    ];
    AlignmentData { name: Some("Compound".into()), coord_geom: from_segments(&segs).expect("the chain builds"), ..Default::default() }
}

fn build(d: &AlignmentData) -> Alignment {
    Alignment::new(d).expect("the alignment builds")
}

fn new_alignment(d: &AlignmentData, geometry: Vec<ElementData>) -> Alignment {
    Alignment::new(&AlignmentData { coord_geom: geometry, ..d.clone() }).expect("the rebuilt chain builds")
}

fn dirs(e: &Element) -> (f64, f64) {
    match e {
        Element::Line(l) => (l.direction, l.direction),
        Element::Curve(c) => (c.dir_start, c.dir_end),
        Element::Spiral(s) => (s.dir_start, s.dir_end),
    }
}

/// The joint kink in degrees, or `None` for a line-to-line angle point.
fn joint_kink(a: &Element, b: &Element) -> Option<f64> {
    if matches!(a, Element::Line(_)) && matches!(b, Element::Line(_)) {
        return None;
    }
    let turn = (dirs(b).0 - dirs(a).1 + PI).rem_euclid(2.0 * PI) - PI;
    Some(turn.abs().to_degrees())
}

/// Largest kink (degrees) over the alignment's curve/spiral joints.
fn max_kink(a: &Alignment) -> f64 {
    a.elements.windows(2).filter_map(|w| joint_kink(&w[0], &w[1])).fold(0.0, f64::max)
}

/// The untouched elements' largest offset and the new alignment for `edit`.
/// The editor opens one PI at a time, so each edit has one window.
fn untouched(d: &AlignmentData, a: &Alignment, edit: &AroundEdit) -> (f64, Alignment) {
    let new = new_alignment(d, edit.geometry.clone());
    assert_eq!(edit.windows.len(), 1, "one edited PI has one window");
    let (w1, w2) = edit.windows[0];
    let delta = new.elements.len() as isize - a.elements.len() as isize;
    let mut worst: f64 = 0.0;
    for i in 0..w1 {
        worst = worst.max(max_offset(&a.elements[i], &new.elements[i]));
    }
    for i in w2 + 1..a.elements.len() {
        let j = (i as isize + delta) as usize;
        worst = worst.max(max_offset(&a.elements[i], &new.elements[j]));
    }
    (worst, new)
}

#[track_caller]
fn close(what: &str, got: f64, want: f64, tol: f64) {
    assert!((got - want).abs() <= tol, "{what}: {got} vs {want}");
}

#[track_caller]
fn close_point(what: &str, got: Point, want: Point) {
    assert!(got.distance(want) <= 1e-6, "{what}: ({:.9}, {:.9}) vs ({:.9}, {:.9})", got.n, got.e, want.n, want.e);
}

#[test]
fn the_fixture_does_not_round_trip_and_its_kinks_are_ten_degrees() {
    let d = kinked_chain();
    let a = build(&d);
    let RoundTrip::Changes(_) = round_trip(&d) else { panic!("a kinked chain must not round-trip: {:?}", round_trip(&d)) };
    close("max kink", max_kink(&a), 10.0, 1e-9);
    assert_eq!(a.elements.len(), 5);
    let pis = to_pis(&a).expect("the chain converts to PIs");
    assert_eq!(pis.len(), 4);
    close_point("PI 2", pis[1].point, p(150.0, -8.816349035));
    close("PI 2 radius", pis[1].radius.expect("the arc has a radius"), 287.93852415718163, 1e-9);
    assert_eq!(pi_spans(&a).expect("spans"), [None, Some((1, 1)), Some((3, 3)), None]);
}

#[test]
fn a_local_rebuild_with_no_change_returns_the_imported_chain() {
    let d = kinked_chain();
    let pis = to_pis(&build(&d)).expect("the chain converts");
    let edit = rebuild_around_edited(&d, &pis).expect("a rebuild with no change succeeds");
    assert!(edit.windows.is_empty(), "nothing changed, nothing rebuilt: {:?}", edit.windows);
    assert_eq!(edit.geometry, d.coord_geom, "the imported chain, element for element");
    // The same through the one-PI engine function.
    let radius = pis[1].radius.expect("the arc has a radius");
    let edit = radius_around(&d, 1, Some(radius)).expect("setting the same radius builds");
    assert!(edit.windows.is_empty());
    assert_eq!(edit.geometry, d.coord_geom);
}

#[test]
fn a_local_radius_edit_changes_only_its_window() {
    let d = kinked_chain();
    let a = build(&d);
    let new_radius = 292.93852415718163;
    let edit = radius_around(&d, 1, Some(new_radius)).expect("the radius edit builds locally");
    assert_eq!(edit.windows, [(0, 2)], "the arc's group and the line on each side");
    let (worst, new) = untouched(&d, &a, &edit);
    assert!(worst < 1e-9, "the two elements after the window stay put: {worst}");
    // The untouched suffix is the imported data itself.
    assert_eq!(&edit.geometry[3..], &d.coord_geom[3..], "elements 3 and 4 are kept exactly");
    // The arc keeps its PI and tangent directions, so only its radius changes.
    let Element::Curve(curve) = &new.elements[1] else { panic!("element 1 is the arc") };
    close("new radius", curve.radius, new_radius, 1e-9);
    close("arc length", curve.length, 102.254835050, 1e-9);
    // The lines run from their fixed outer ends to the arc's new tangent points.
    close_point("line 1 start", new.elements[0].start(), p(0.0, 0.0));
    close_point("line 1 end", new.elements[0].end(), p(99.131759112, 0.153094294));
    close("line 1 length", new.elements[0].length(), 99.131877327, 1e-9);
    close_point("arc start", new.elements[1].start(), p(99.131759112, 0.153094294));
    close_point("arc end", new.elements[1].end(), p(200.868240888, 0.153094294));
    close_point("line 2 end", new.elements[2].end(), p(300.0, 0.0));
    // The window is continuous and its right joint keeps the imported kink:
    // 10° before, 9.9115° after.
    for w in new.elements.windows(2) {
        assert!(w[0].end().distance(w[1].start()) < 1e-9, "{} -> {}", w[0].type_name(), w[1].type_name());
    }
    let joint = joint_kink(&new.elements[2], &new.elements[3]).expect("two curves are involved here");
    close("right joint kink", joint, 9.911515239516739, 1e-9);
}

#[test]
fn a_local_pi_move_translates_the_curve_and_keeps_the_rest() {
    let d = kinked_chain();
    let a = build(&d);
    let pis = to_pis(&a).expect("the chain converts");
    let dir_in = pis[0].point.angle_to(pis[1].point);
    let to = pis[1].point.polar(dir_in + FRAC_PI_2, 1.0);
    let edit = move_pi_around(&d, 1, to).expect("the PI move builds locally");
    assert_eq!(edit.windows, [(0, 2)]);
    let (worst, new) = untouched(&d, &a, &edit);
    assert!(worst < 1e-9, "the two elements after the window stay put: {worst}");
    assert_eq!(&edit.geometry[3..], &d.coord_geom[3..]);
    // The arc moves with the PI and keeps its shape, radius and directions;
    // the joint kink changes by a fraction of a degree.
    let moved = p(0.058674400, 0.998277173);
    close_point("arc start moved", new.elements[1].start(), p(100.0 + moved.n, moved.e));
    close_point("arc end moved", new.elements[1].end(), p(200.0 + moved.n, moved.e));
    let Element::Curve(curve) = &new.elements[1] else { panic!("element 1 is the arc") };
    close("radius unchanged", curve.radius, 287.93852415718163, 1e-9);
    close("length unchanged", curve.length, 100.509505798, 1e-9);
    let joint = joint_kink(&new.elements[2], &new.elements[3]).expect("two curves are involved here");
    close("right joint kink", joint, 9.42771254684069, 1e-9);
    let Element::Curve(kept) = &new.elements[3] else { panic!("element 3 is the untouched arc") };
    close("the untouched arc keeps its radius", kept.radius, 287.93852415718163, 1e-9);
}

#[test]
fn a_compound_run_is_rebuilt_as_one_and_its_neighbour_keeps_its_shape() {
    let d = compound_chain();
    let a = build(&d);
    assert_eq!(a.elements[1].end().distance(a.elements[2].start()), 0.0, "the two arcs meet directly");
    let edit = radius_around(&d, 1, Some(292.93852415718163)).expect("the compound run rebuilds");
    assert_eq!(edit.windows, [(0, 3)], "both arcs and the line on each side");
    let (worst, new) = untouched(&d, &a, &edit);
    assert!(worst < 1e-9, "the elements after the run stay put: {worst}");
    assert_eq!(&edit.geometry[4..], &d.coord_geom[4..]);
    // The edited arc grows; its unchanged neighbour keeps its radius and
    // length and is only shifted so the joint stays closed.
    let Element::Curve(edited) = &new.elements[1] else { panic!("element 1 is the edited arc") };
    close("edited radius", edited.radius, 292.93852415718163, 1e-9);
    close("edited length", edited.length, 102.254835050, 1e-9);
    let Element::Curve(neighbour) = &new.elements[2] else { panic!("element 2 is the neighbouring arc") };
    close("neighbour radius", neighbour.radius, 287.93852415718163, 1e-9);
    close("neighbour length", neighbour.length, 100.509505798, 1e-9);
    close_point("neighbour moved", neighbour.start, p(200.868240888, 0.153094294));
    assert!(edited.end.distance(neighbour.start) < 1e-9, "the compound joint stays closed");
    let joint = joint_kink(&new.elements[3], &new.elements[4]).expect("a curve is involved here");
    close("right joint kink", joint, 9.911515239516739, 1e-9);
}

#[test]
fn local_edits_refuse_ends_and_a_changed_pi_count() {
    let d = kinked_chain();
    let pis = to_pis(&build(&d)).expect("the chain converts");
    let e = radius_around(&d, 0, Some(10.0)).expect_err("an end PI has no window");
    assert!(e.to_string().contains("alignment end"), "{e}");
    let e = move_pi_around(&d, 3, p(600.0, 0.0)).expect_err("an end PI has no window");
    assert!(e.to_string().contains("alignment end"), "{e}");
    let e = rebuild_around_edited(&d, &pis[..3]).expect_err("one PI fewer than the alignment");
    assert!(e.to_string().contains("PI count"), "{e}");
    let e = radius_around(&d, 1, Some(-1.0)).expect_err("a negative radius");
    assert!(e.to_string().contains("not a length"), "{e}");
    let e = radius_around(&d, 9, Some(10.0)).expect_err("no such PI");
    assert!(e.to_string().contains("not in the table"), "{e}");
    // A compound run puts two PIs in one window; moving one onto the other
    // leaves no leg to build between them.
    let d = compound_chain();
    let pis = to_pis(&build(&d)).expect("the compound chain converts");
    let e = move_pi_around(&d, 1, pis[2].point).expect_err("two PIs on one point");
    assert!(e.to_string().contains("one point"), "{e}");
}

#[test]
fn a_leg_rule_move_turns_the_curve_onto_the_new_legs() {
    let d = kinked_chain();
    let a = build(&d);
    let pis = to_pis(&a).expect("the chain converts");
    let dir_in = pis[0].point.angle_to(pis[1].point);
    let to = pis[1].point.polar(dir_in + FRAC_PI_2, 1.0);
    let edit = move_pi_around_with(&d, 1, to, MoveRule::FollowLegs).expect("the leg rule builds");
    assert_eq!(edit.windows, [(0, 2)]);
    let (worst, new) = untouched(&d, &a, &edit);
    assert!(worst < 1e-9, "the two elements after the window stay put: {worst}");
    assert_eq!(&edit.geometry[3..], &d.coord_geom[3..]);
    close_point("the new PI", to, p(150.058674400, -7.818071862));
    // The curve's entry and exit directions are the legs from the fixed
    // neighbouring PIs to the moved PI, and its radius is kept.
    let Element::Curve(curve) = &new.elements[1] else { panic!("element 1 is the arc") };
    close("entry direction", curve.dir_start, -0.052053035570116, 1e-12);
    close("exit direction", curve.dir_end, -0.004992809141646, 1e-12);
    close("radius kept", curve.radius, 287.938524157182, 1e-9);
    // The angle between the new legs is much smaller than the imported 20°,
    // so the curve is shorter: the leg rule does not keep its old shape.
    close("length", curve.length, 13.550452144316, 1e-9);
    close_point("curve start", curve.start, p(143.291376068, -7.465494946));
    close_point("curve end", curve.end, p(156.835066691, -7.851905377));
    // The line before the curve is tangent to it (0° kink); the line after
    // it runs from the curve's exit to its fixed window anchor, so it keeps
    // a small kink to the curve.
    let j0 = joint_kink(&new.elements[0], &new.elements[1]).expect("a line meets the curve");
    close("first joint kink", j0, 0.0, 1e-9);
    let j1 = joint_kink(&new.elements[1], &new.elements[2]).expect("the curve meets a line");
    close("second joint kink", j1, 3.425318673132, 1e-9);
    close_point("line 1 start", new.elements[0].start(), p(0.0, 0.0));
    close_point("line 2 end", new.elements[2].end(), p(300.0, 0.0));
    // The window's right joint with the kept chain keeps its imported kink
    // (10° before the edit), slightly changed by the new line direction.
    let j2 = joint_kink(&new.elements[2], &new.elements[3]).expect("a line meets the kept arc");
    close("right window joint", j2, 13.139251781401, 1e-9);
}

#[test]
fn a_leg_rule_move_refuses_when_the_tangents_do_not_fit() {
    let d = kinked_chain();
    let pis = to_pis(&build(&d)).expect("the chain converts");
    // 5 m perpendicular from the next PI: a short outgoing leg and a ~90°
    // deflection, so the exit tangent is far longer than the leg.
    let short = pis[2].point.polar(pis[1].point.angle_to(pis[2].point) + FRAC_PI_2, 5.0);
    let e = move_pi_around_with(&d, 1, short, MoveRule::FollowLegs).expect_err("the curve cannot fit");
    assert!(e.to_string().contains("does not fit its new legs"), "{e}");
    assert!(e.to_string().contains("(350.021 m, 5.000 m)"), "{e}");
}

#[test]
fn a_move_with_a_radius_change_keeps_the_imported_tangent_directions() {
    let d = kinked_chain();
    let a = build(&d);
    let mut pis = to_pis(&a).expect("the chain converts");
    pis[1].point = pis[1].point.polar(pis[0].point.angle_to(pis[1].point) + FRAC_PI_2, 1.0);
    pis[1].radius = Some(300.0);
    let leg = rebuild_around_edited_with(&d, &pis, MoveRule::FollowLegs).expect("the edit builds");
    let plain = rebuild_around_edited(&d, &pis).expect("the edit builds");
    assert_eq!(leg, plain, "the leg rule applies only to a move that keeps the radius");
}

#[test]
fn a_curve_at_the_alignment_start_refuses_growth_but_not_shrinking() {
    // No line before the arc: its new start tangent point cannot be given
    // the imported chain's first point when the radius grows.
    let d = AlignmentData {
        coord_geom: from_segments(&[
            Segment { start: p(0.0, 0.0), end: p(100.0, 0.0), bulge: -b() },
            Segment { start: p(100.0, 0.0), end: p(200.0, 0.0), bulge: 0.0 },
        ])
        .expect("the chain builds"),
        ..Default::default()
    };
    let pis = to_pis(&build(&d)).expect("the chain converts");
    assert_eq!(pis.len(), 3);
    let radius = pis[1].radius.expect("the arc has a radius");
    let e = radius_around(&d, 1, Some(radius + 5.0)).expect_err("the start would move back");
    assert!(e.to_string().contains("doubles back"), "{e}");
    radius_around(&d, 1, Some(radius - 5.0)).expect("shrinking the arc builds");
}

#[test]
fn an_edit_session_opens_locally_on_a_chain_that_does_not_round_trip() {
    let d = kinked_chain();
    // The whole-chain rebuild shifts elements at once, which is what the
    // local mode avoids.
    let full = EditSession::open(&d).expect("the chain rebuilds from its PIs");
    assert!(!full.changed_elements().is_empty(), "the full rebuild moves the chain");
    assert_eq!(full.mode(), RebuildMode::Full);

    let mut s = EditSession::open_around(&d).expect("the chain opens in the local mode");
    assert_eq!(s.mode(), RebuildMode::AroundEdited);
    assert!(s.changed_elements().is_empty(), "opened as imported, nothing changed yet");
    s.set_radius(1, Some(292.93852415718163)).expect("the radius edit applies locally");
    let changed: Vec<usize> = s.changed_elements().iter().filter_map(|c| c.original_index()).collect();
    assert_eq!(changed, [0, 1, 2], "only the window's elements are listed");
    for i in 3..5 {
        assert!(max_offset(&s.saved().elements[i], &s.alignment().elements[i]) < 1e-9, "element {i} stays put");
    }
    // The stored form is the local chain, not a full PI rebuild.
    let stored = s.data().expect("the edited chain stores");
    assert_eq!(stored.coord_geom.len(), 5);
    let Element::Curve(curve) = &build(&stored).elements[1] else { panic!("the stored arc") };
    close("stored radius", curve.radius, 292.93852415718163, 1e-9);
    close("stored length", curve.length, 102.254835050, 1e-9);
    // Undo restores the imported chain; redo puts the edit back.
    assert!(s.undo());
    assert!(s.changed_elements().is_empty());
    assert!(s.redo());
    assert_eq!(s.changed_elements().len(), 3);
    assert!(s.undo());
    // Adding a PI would make the table longer than the alignment's own.
    let e = s.add_pi(0, p(75.0, -4.4081745175)).expect_err("the local mode keeps the PI count");
    assert!(e.contains("PI count"), "{e}");
}

#[test]
fn stored_data_does_not_add_a_kind_the_file_did_not_have() {
    // Both rebuild helpers set `kind` for their own use; Save must write the
    // stored form only, with no field the opened file did not have (#1153).
    let d = kinked_chain();
    assert_eq!(d.kind, None);
    let mut s = EditSession::open_around(&d).expect("the chain opens");
    s.set_radius(1, Some(292.93852415718163)).expect("the radius edit applies");
    assert_eq!(s.data().expect("the edit stores").kind, None);
}

#[test]
fn an_edit_session_opens_locally_with_the_leg_rule() {
    let d = kinked_chain();
    let a = build(&d);
    let pis = to_pis(&a).expect("the chain converts");
    let dir_in = pis[0].point.angle_to(pis[1].point);
    let to = pis[1].point.polar(dir_in + FRAC_PI_2, 1.0);

    let mut s = EditSession::open_around_with(&d, MoveRule::FollowLegs).expect("the chain opens");
    assert_eq!(s.mode(), RebuildMode::AroundEdited);
    assert_eq!(s.move_rule(), MoveRule::FollowLegs);
    assert!(s.changed_elements().is_empty(), "opened as imported, nothing changed yet");

    s.move_pi(1, to).expect("the move builds");
    let Element::Curve(curve) = &s.alignment().elements[1] else { panic!("element 1 is the arc") };
    close("entry direction", curve.dir_start, -0.052053035570116, 1e-12);
    close("radius kept", curve.radius, 287.938524157182, 1e-9);
    // The stored form is the same locally rebuilt chain.
    let stored = s.data().expect("the edit stores");
    let Element::Curve(stored_curve) = &build(&stored).elements[1] else { panic!("the stored arc") };
    close("stored entry direction", stored_curve.dir_start, -0.052053035570116, 1e-12);

    // The plain local session keeps the translate rule.
    let plain = EditSession::open_around(&d).expect("the chain opens");
    assert_eq!(plain.move_rule(), MoveRule::Translate);
}
