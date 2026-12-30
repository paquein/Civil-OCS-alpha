// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunt 21 (docs/grips-hunt.md): the in-drawing grips of `grip_pis.rs`
//! against the engine's edit session — station equations and a held start
//! station, two-curve PIs, one-sided spirals, very short legs, undo/redo and
//! the save path's followers.

use civil_engine::alignment::build::{self, Pi};
use civil_engine::alignment::data::StaEquationData;
use civil_engine::alignment::{Alignment, AlignmentData, Element};
use civil_engine::edit_session::{round_trip, EditSession, Grip, RoundTrip};
use civil_engine::Point;

/// Three PIs and two straight legs (north, then east), with a 90° R 50
/// curve at the middle PI.
fn curve_pis() -> [Pi; 3] {
    [pi(0.0, 0.0, None), pi(0.0, 100.0, Some(50.0)), pi(100.0, 100.0, None)]
}

fn pi(n: f64, e: f64, radius: Option<f64>) -> Pi {
    Pi::new(Point::new(n, e), radius)
}

fn data(pis: &[Pi]) -> AlignmentData {
    AlignmentData { name: Some("Test".into()), coord_geom: build::from_pis(pis).expect("test PIs build"), ..Default::default() }
}

/// The curve element at `index` (0-based among Curve elements).
fn curve_at(a: &Alignment, index: usize) -> &civil_engine::alignment::Curve {
    a.elements
        .iter()
        .filter_map(|e| match e {
            Element::Curve(c) => Some(c),
            _ => None,
        })
        .nth(index)
        .unwrap_or_else(|| panic!("no curve {index} in {:?}", a.elements.iter().map(Element::type_name).collect::<Vec<_>>()))
}

/// A line PI table with a start station and one station equation.
fn station_data() -> AlignmentData {
    let pis = [pi(0.0, 0.0, None), pi(0.0, 100.0, None), pi(100.0, 100.0, None)];
    AlignmentData {
        name: Some("Test".into()),
        sta_start: Some(1000.0),
        sta_equations: vec![StaEquationData { sta_back: 1050.0, sta_ahead: 1150.0, sta_internal: None, desc: None }],
        coord_geom: build::from_pis(&pis).expect("the lines build"),
        ..Default::default()
    }
}

#[test]
fn a_start_drag_holds_the_start_station_with_station_equations() {
    let d = station_data();
    assert_eq!(round_trip(&d), RoundTrip::Exact);
    let mut s = EditSession::open(&d).unwrap();
    let before = Alignment::new(&d).unwrap();
    assert!((before.length - 200.0).abs() < 1e-9);
    // The start drag moves the first leg's start 20 m back: the alignment
    // grows to 220 m and every station shifts 20 m from the held start.
    s.drag(Grip::Start, Point::new(0.0, -20.0)).expect("the start can move back");
    assert!(s.commit_drag());
    let data = s.data().expect("the edited alignment saves");
    assert_eq!(data.sta_start, Some(1000.0), "the start station is held");
    assert_eq!(data.sta_equations.len(), 1, "the equation stays");
    let a = Alignment::new(&data).unwrap();
    assert!(a.elements[0].start().distance(Point::new(0.0, -20.0)) < 1e-9, "{:?}", a.elements[0].start());
    assert!((a.length - 220.0).abs() < 1e-9, "the alignment grew by 20 m: {}", a.length);
    assert!((a.sta_end() - 1320.0).abs() < 1e-9, "end station {}", a.sta_end());
    // The equation is a station, so it stays at station 1+050 and moves 20 m
    // back along the ground with the rest of the stationing; 1+050 is 50 m
    // from the new start.
    assert!((a.station_to_internal(1050.0) - 1050.0).abs() < 1e-9);
    assert!((a.internal_to_station(1050.0) - 1150.0).abs() < 1e-9);
    assert!((a.internal_to_station(1070.0) - 1170.0).abs() < 1e-9);
    let at_eq = a.point_at_station(1050.0).unwrap();
    assert!(at_eq.distance(Point::new(0.0, 30.0)) < 1e-6, "{at_eq:?}");
}

/// PI 2 is a stored two-curve PI (radius 100 turning 30°, radius 60 turning
/// 15°); PI 3 is a simple 80 m curve after it.
fn two_curve_data() -> AlignmentData {
    let pis = [
        pi(0.0, 0.0, None),
        Pi { point: Point::new(0.0, 200.0), radius: Some(100.0), radius2: Some(60.0), turn1: 30f64.to_radians(), ..Default::default() },
        pi(200.0, 400.0, Some(80.0)),
        pi(400.0, 400.0, None),
    ];
    data(&pis)
}

#[test]
fn a_radius_grip_after_a_two_curve_pi_sits_on_its_own_curve() {
    let d = two_curve_data();
    assert_eq!(round_trip(&d), RoundTrip::Exact, "the two-curve PI round trips");
    let s = EditSession::open(&d).unwrap();
    let kinds: Vec<&str> = s.alignment().elements.iter().map(Element::type_name).collect();
    assert_eq!(kinds, ["Line", "Curve", "Curve", "Line", "Curve", "Line"], "{kinds:?}");
    // The session splits the stored two-curve PI into two PIs; the simple
    // curve after them is PI 4 (index 3) in that table.
    let pis = s.pis();
    assert_eq!(pis.len(), 5, "{pis:?}");
    assert!(pis[1].radius2.is_none() && pis[2].radius2.is_none(), "to_pis splits the pair");
    let mid = curve_at(s.alignment(), 2).point_at(curve_at(s.alignment(), 2).length / 2.0).unwrap();
    let grip = s.grip_point(Grip::Radius { index: 3 }).expect("the simple curve has a radius grip");
    assert!(grip.distance(mid) < 1e-6, "the radius grip sits on the simple curve: {grip:?} vs {mid:?}");
    // The compound pair's own radius grips sit on their two curves.
    for (index, element) in [(1usize, 0usize), (2, 1)] {
        let c = curve_at(s.alignment(), element);
        let m = c.point_at(c.length / 2.0).unwrap();
        let g = s.grip_point(Grip::Radius { index }).expect("the split PI has its radius grip");
        assert!(g.distance(m) < 1e-6, "PI {}'s radius grip: {g:?} vs {m:?}", index + 1);
    }
}

// ── One-sided spirals ──────────────────────────────────────────────────────

/// A 90° curve at R 100 on 300 m legs with only the given sides' spirals.
fn one_sided(spiral_in: f64, spiral_out: f64) -> AlignmentData {
    let pis = [
        pi(0.0, 0.0, None),
        Pi { point: Point::new(0.0, 300.0), radius: Some(100.0), spiral_in, spiral_out, ..Default::default() },
        pi(300.0, 300.0, None),
    ];
    data(&pis)
}

#[test]
fn one_sided_spirals_drag_along_their_own_leg() {
    for (spiral_in, spiral_out) in [(20.0, 0.0), (0.0, 20.0)] {
        let what = format!("entry {spiral_in}, exit {spiral_out}");
        let d = one_sided(spiral_in, spiral_out);
        assert_eq!(round_trip(&d), RoundTrip::Exact, "{what}");
        let mut s = EditSession::open(&d).unwrap();
        let (grip, absent) = if spiral_in > 0.0 {
            (Grip::SpiralIn { index: 1 }, Grip::SpiralOut { index: 1 })
        } else {
            (Grip::SpiralOut { index: 1 }, Grip::SpiralIn { index: 1 })
        };
        assert!(s.grip_point(absent).is_err(), "{what}: the absent spiral has no grip");
        let pi_pt = s.pis()[1].point;
        let neighbour = if spiral_in > 0.0 { s.pis()[0].point } else { s.pis()[2].point };
        let direction = pi_pt.angle_to(neighbour);
        let here = s.grip_point(grip).unwrap();
        // 10 m further from the PI along the leg: the spiral grows.
        let to = here.polar(direction, 10.0);
        let values = s.drag(grip, to).expect(what.as_str());
        let length = values.length.expect("the spiral length is read out");
        assert!(length > 20.0 + 1e-6, "{what}: the spiral grew to {length}");
        let landed = s.grip_point(grip).unwrap();
        assert!(landed.distance(to) < 1e-6, "{what}: the grip lands on the pointer: {landed:?} vs {to:?}");
        if spiral_in > 0.0 {
            assert!(s.pis()[1].spiral_in > 20.0 && s.pis()[1].spiral_out == 0.0);
        } else {
            assert!(s.pis()[1].spiral_out > 20.0 && s.pis()[1].spiral_in == 0.0);
        }
        // 5 m toward the PI: the spiral shrinks.
        let back = pi_pt.polar(direction, pi_pt.distance(here) - 5.0);
        let values = s.drag(grip, back).expect(what.as_str());
        assert!(values.length.unwrap() < 20.0, "{what}: the spiral shrank: {values:?}");
        assert!(s.commit_drag());
        // A drag in front of the PI (the other way along the leg) is refused.
        let wrong_side = pi_pt.polar(direction + std::f64::consts::PI, 5.0);
        let err = s.drag(grip, wrong_side).expect_err("the other way is off the leg");
        assert!(err.contains("not on the leg"), "{what}: {err}");
    }
}

// ── Very short legs ────────────────────────────────────────────────────────

#[test]
fn a_very_short_leg_is_edited_or_refused_cleanly() {
    // 2 m first leg, then 100 m: the start can slide to within 1 mm of PI 2.
    let d = data(&[pi(0.0, 0.0, None), pi(0.0, 2.0, None), pi(100.0, 2.0, None)]);
    assert_eq!(round_trip(&d), RoundTrip::Exact);
    let mut s = EditSession::open(&d).unwrap();
    s.drag(Grip::Start, Point::new(0.0, 1.5)).expect("the start moves to 0.5 m");
    assert!(s.commit_drag());
    let a = Alignment::new(&s.data().unwrap()).unwrap();
    assert!((a.length - 100.5).abs() < 1e-9, "{}", a.length);
    // Within the 1 mm guard of PI 2 it is refused, and the preview stays.
    let after = s.alignment().clone();
    let err = s.drag(Grip::Start, Point::new(0.0, 1.9995)).expect_err("the start cannot sit on PI 2");
    assert!(err.contains("cannot sit on PI 2"), "{err}");
    assert_eq!(s.alignment().elements.len(), after.elements.len());
    assert!(s.alignment().end().distance(after.end()) < 1e-9);

    // A curve whose entry tangent no longer fits the shortened leg: the drag
    // is refused with the rebuild's reason and nothing changes.
    let d = data(&[
        pi(0.0, 0.0, None),
        pi(0.0, 2.0, Some(0.5)),
        pi(100.0, 2.0, None),
    ]);
    let mut s = EditSession::open(&d).unwrap();
    let before = s.alignment().clone();
    let err = s.drag(Grip::Start, Point::new(0.0, 1.6)).expect_err("the curve no longer fits");
    assert!(err.contains("too large"), "{err}");
    assert!(s.alignment().end().distance(before.end()) < 1e-9);
    // The same drag leaving enough room (0.6 m) is accepted.
    s.drag(Grip::Start, Point::new(0.0, 1.4)).expect("0.6 m leaves the 0.5 m tangent room");
    assert!(s.commit_drag());
}

// ── Undo, then a drag ──────────────────────────────────────────────────────

#[test]
fn an_undone_drag_is_the_state_the_next_drag_starts_from() {
    let d = data(&[pi(0.0, 0.0, None), pi(0.0, 100.0, None), pi(100.0, 100.0, None)]);
    let mut s = EditSession::open(&d).unwrap();
    s.drag(Grip::Pi { index: 1 }, Point::new(10.0, 100.0)).unwrap();
    assert!(s.commit_drag());
    assert!(s.can_undo());
    assert!(s.undo(), "the drag is undone");
    assert!(!s.can_undo(), "nothing else was on the stack");
    let a = Alignment::new(&s.data().unwrap()).unwrap();
    assert!(a.elements[0].end().distance(Point::new(0.0, 100.0)) < 1e-9, "the PI is back");
    // The next drag starts from the undone state, not from the preview that
    // was discarded, and commits one step.
    s.drag(Grip::Pi { index: 1 }, Point::new(20.0, 100.0)).unwrap();
    assert!(s.commit_drag());
    let a = Alignment::new(&s.data().unwrap()).unwrap();
    assert!(a.elements[0].end().distance(Point::new(20.0, 100.0)) < 1e-9);
    assert!(s.undo());
    let a = Alignment::new(&s.data().unwrap()).unwrap();
    assert!(a.elements[0].end().distance(Point::new(0.0, 100.0)) < 1e-9, "undo goes to the saved state");
}

#[test]
fn undo_with_an_open_preview_cancels_it_and_keeps_the_stack() {
    let d = data(&[pi(0.0, 0.0, None), pi(0.0, 100.0, None), pi(100.0, 100.0, None)]);
    let mut s = EditSession::open(&d).unwrap();
    s.drag(Grip::Pi { index: 1 }, Point::new(10.0, 100.0)).unwrap();
    assert!(s.commit_drag());
    s.drag(Grip::Pi { index: 1 }, Point::new(30.0, 100.0)).unwrap();
    assert!(s.undo(), "the open preview counts as the last edit");
    assert!(s.can_undo(), "the committed drag is still on the stack");
    let a = Alignment::new(&s.data().unwrap()).unwrap();
    assert!(a.elements[0].end().distance(Point::new(10.0, 100.0)) < 1e-9, "the preview was dropped");
}

// ── End and spiral drags: offsets and profiles follow ──────────────────────

mod common;
use common::temp;

use civil_engine::alignment::OffsetOf;
use civil_engine::history;
use civil_engine::profile::{ProfileData, Pvi, Source};
use civil_engine::project::Project;
use civil_engine::surface::{Definition, SurfaceData, SurfaceStyle, Tin};

/// A straight alignment from `(northing, easting)` `from` to `to`.
fn line_alignment(name: &str, from: (f64, f64), to: (f64, f64)) -> AlignmentData {
    let pis = vec![Pi::new(Point::new(from.0, from.1), None), Pi::new(Point::new(to.0, to.1), None)];
    AlignmentData { name: Some(name.into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
}

/// The plane z = 100 + 0.02 × northing over the 0..400 m square, stored as
/// the surface `Ground`.
fn write_ground(p: &Project) {
    let tin = Tin {
        vertices: vec![[0.0, 0.0, 100.0], [0.0, 400.0, 100.0], [400.0, 400.0, 108.0], [400.0, 0.0, 108.0]],
        triangles: vec![[0, 1, 2], [0, 2, 3]],
    };
    let s = SurfaceData {
        name: "Ground".into(),
        desc: None,
        definition: Definition::Tin,
        style: SurfaceStyle::default(),
        edits: Vec::new(),
        boundaries: Vec::new(),
        base: None,
        tin,
    };
    let dir = p.dir.join("surface");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Ground.json"), serde_json::to_string(&s).unwrap()).unwrap();
}

fn surface_profile(name: &str, alignment: &str, surface: &str, offset: f64) -> ProfileData {
    ProfileData {
        name: name.into(),
        alignment: alignment.into(),
        source: Source::Surface { surface: surface.into(), offset },
        pvis: vec![Pvi::new(0.0, 0.0), Pvi::new(100.0, 0.0)],
        ..Default::default()
    }
}

/// A project with Main, a 5 m offset of it and a surface profile of Main.
fn follower_project(tag: &str, main: &AlignmentData) -> Project {
    let p = temp(tag);
    write_ground(&p);
    p.save_alignment(main).unwrap();
    let a = Alignment::new(main).unwrap();
    let mut off = line_alignment(
        "Main Offset",
        (a.elements[0].start().n, a.elements[0].start().e + 5.0),
        (a.end().n, a.end().e + 5.0),
    );
    off.offset_of = Some(OffsetOf { parent: "Main".into(), offset: 5.0, ..Default::default() });
    p.save_alignment(&off).unwrap();
    p.save_profile(&surface_profile("EG", "Main", "Ground", 0.0)).unwrap();
    p
}

fn eg_last_station(p: &Project) -> f64 {
    let eg = p.profiles("Main").into_iter().find(|q| q.name == "EG").expect("EG is saved");
    eg.pvis.iter().map(|q| q.station).fold(f64::NEG_INFINITY, f64::max)
}

#[test]
fn an_end_drag_saves_the_offset_and_resamples_the_ground_profile() {
    let main = line_alignment("Main", (10.0, 100.0), (310.0, 100.0));
    let p = follower_project("grips-end", &main);
    let mut s = EditSession::open(&main).unwrap();
    let start = s.pis()[0].point;
    let dir = start.angle_to(s.pis()[1].point);
    // 200 m along instead of 300: the end comes back 100 m.
    let to = start.polar(dir, 200.0);
    s.drag(Grip::End, to).unwrap();
    assert!(s.commit_drag());
    let new = s.data().unwrap();
    let recorded = history::apply_drawn(&p, "Main", &new, "Move end").unwrap();
    assert!(!recorded.applied.resampled.is_empty(), "the ground profile is re-sampled");
    let a = Alignment::new(&p.alignment("Main").unwrap()).unwrap();
    assert!((a.length - 200.0).abs() < 1e-6, "Main is 200 m: {}", a.length);
    let off = Alignment::new(&p.alignment("Main Offset").unwrap()).unwrap();
    assert!((off.length - 200.0).abs() < 1e-6, "the offset follows: {}", off.length);
    let main_start = a.elements[0].start();
    let want = Point::new(main_start.n, main_start.e + 5.0);
    assert!(off.elements[0].start().distance(want) < 0.01, "the offset starts beside Main's start: {:?} vs {want:?}", off.elements[0].start());
    assert!(eg_last_station(&p) > 199.999 && eg_last_station(&p) < 200.001, "EG ends at the new end: {}", eg_last_station(&p));
}

#[test]
fn a_spiral_drag_saves_the_offset_and_resamples_the_ground_profile() {
    let pis = [
        pi(0.0, 0.0, None),
        Pi { point: Point::new(0.0, 300.0), radius: Some(100.0), spiral_in: 20.0, spiral_out: 20.0, ..Default::default() },
        pi(300.0, 300.0, None),
    ];
    let main = AlignmentData { name: Some("Main".into()), ..data(&pis) };
    let p = follower_project("grips-spiral", &main);
    let before = Alignment::new(&main).unwrap();
    let mut s = EditSession::open(&main).unwrap();
    let grip = Grip::SpiralIn { index: 1 };
    let pi_pt = s.pis()[1].point;
    let neighbour = s.pis()[0].point;
    let direction = pi_pt.angle_to(neighbour);
    let here = s.grip_point(grip).unwrap();
    let to = here.polar(direction, 10.0);
    let values = s.drag(grip, to).unwrap();
    assert!(values.length.unwrap() > 20.0);
    assert!(s.commit_drag());
    let new = s.data().unwrap();
    let recorded = history::apply_drawn(&p, "Main", &new, "Set entry spiral").unwrap();
    assert!(!recorded.applied.resampled.is_empty(), "the ground profile is re-sampled");
    let a = Alignment::new(&p.alignment("Main").unwrap()).unwrap();
    assert!((a.length - before.length).abs() > 1e-3, "the alignment's length changed: {} vs {}", a.length, before.length);
    let off = Alignment::new(&p.alignment("Main Offset").unwrap()).unwrap();
    // Five metres to the right of Main's own start and end.
    let (p0, n0) = a.elements[0].orthogonal(0.0, civil_engine::alignment::Side::Right).unwrap();
    let (p1, n1) = a.elements.last().unwrap().orthogonal(a.elements.last().unwrap().length(), civil_engine::alignment::Side::Right).unwrap();
    let want0 = Point::new(p0.n + 5.0 * n0.n, p0.e + 5.0 * n0.e);
    let want1 = Point::new(p1.n + 5.0 * n1.n, p1.e + 5.0 * n1.e);
    assert!(off.elements[0].start().distance(want0) < 0.01, "the offset start follows: {:?} vs {want0:?}", off.elements[0].start());
    assert!(off.end().distance(want1) < 0.01, "the offset end follows: {:?} vs {want1:?}", off.end());
    assert!((eg_last_station(&p) - a.length).abs() < 1e-3, "EG ends at the new end: {} vs {}", eg_last_station(&p), a.length);
}

// ── Non-round-trip alignments ──────────────────────────────────────────────

#[test]
fn a_local_session_lists_no_end_grips_and_refuses_them() {
    use civil_engine::alignment::build::MoveRule;
    use civil_engine::alignment::ElementData;
    use civil_engine::edit_session::RebuildMode;
    // A 3-PI curve alignment whose first line is 0.5 m off the curve: it
    // converts to PIs but does not rebuild to the same shape, so it is
    // edited as it is (a local rebuild, which keeps the ends put).
    let mut d = data(&[pi(0.0, 0.0, None), pi(0.0, 100.0, Some(50.0)), pi(100.0, 100.0, None)]);
    if let ElementData::Line(l) = &mut d.coord_geom[0] {
        l.end = Point::new(l.end.n + 0.5, l.end.e);
    }
    assert!(matches!(round_trip(&d), RoundTrip::Changes(_)), "the data is kinked");
    let mut s = EditSession::open_around_with(&d, MoveRule::FollowLegs).expect("it opens around");
    assert_eq!(s.mode(), RebuildMode::AroundEdited);
    let grips = s.grips();
    assert!(grips.iter().all(|g| !matches!(g.grip, Grip::Start | Grip::End)), "no end grips: {grips:?}");
    assert!(grips.iter().any(|g| matches!(g.grip, Grip::Pi { .. })), "the PI grips stay");
    // The engine still refuses a direct end drag, so nothing can move the
    // ends by accident.
    let start = s.grip_point(Grip::Start).unwrap();
    let dir = start.angle_to(s.pis()[1].point);
    let err = s.drag(Grip::Start, start.polar(dir, 5.0)).expect_err("a local session keeps the start");
    assert!(err.contains("alignment end"), "{err}");
    // A full session lists both ends.
    let exact = data(&[pi(0.0, 0.0, None), pi(0.0, 100.0, None), pi(100.0, 100.0, None)]);
    let exact = EditSession::open(&exact).unwrap();
    let listed: Vec<Grip> = exact.grips().into_iter().map(|g| g.grip).collect();
    assert!(listed.contains(&Grip::Start) && listed.contains(&Grip::End), "{listed:?}");
}

// ── Drags that don't move the grip ─────────────────────────────────────────

/// A pointer across a projected grip (or a sub-millimetre wobble on any
/// grip) must not write: the engine's 1 mm "unchanged" tolerance applies.
#[test]
fn a_drag_within_the_tolerance_writes_nothing() {
    use std::f64::consts::FRAC_PI_2;
    let d = data(&[pi(0.0, 0.0, None), pi(0.0, 100.0, None), pi(100.0, 100.0, None)]);
    let mut s = EditSession::open(&d).unwrap();
    // Start: 10 m across the first leg.
    let start = s.grip_point(Grip::Start).unwrap();
    let dir = start.angle_to(s.pis()[1].point);
    s.drag(Grip::Start, start.polar(dir + FRAC_PI_2, 0.0005)).unwrap();
    assert!(!s.commit_drag(), "a sub-millimetre start drag moves nothing");
    // End: 10 m across the last leg.
    let end = s.grip_point(Grip::End).unwrap();
    let dir = s.pis()[s.pis().len() - 2].point.angle_to(end);
    s.drag(Grip::End, end.polar(dir + FRAC_PI_2, 0.0005)).unwrap();
    assert!(!s.commit_drag(), "a sub-millimetre end drag moves nothing");

    // A spiral grip: half a millimetre along the leg.
    let mut s = EditSession::open(&one_sided(20.0, 0.0)).unwrap();
    let grip = Grip::SpiralIn { index: 1 };
    let here = s.grip_point(grip).unwrap();
    let dir = s.pis()[1].point.angle_to(s.pis()[0].point);
    s.drag(grip, here.polar(dir, 0.0005)).unwrap();
    assert!(!s.commit_drag(), "a sub-millimetre spiral drag moves nothing");

    // A radius grip: half a millimetre on the bisector.
    let mut s = EditSession::open(&data(&curve_pis())).unwrap();
    let grip = Grip::Radius { index: 1 };
    let here = s.grip_point(grip).unwrap();
    let centre = s.pis()[1].point;
    let to = centre.polar(centre.angle_to(here), centre.distance(here) + 0.0005);
    s.drag(grip, to).unwrap();
    assert!(!s.commit_drag(), "a sub-millimetre radius drag moves nothing");
}

/// The mask the plugin uses to leave a stored two-curve PI's halves out of
/// single-curve tools: both halves are marked, the PI after them is not.
#[test]
fn the_two_curve_mask_marks_both_halves_of_a_stored_pair() {
    let d = two_curve_data();
    let a = Alignment::new(&d).unwrap();
    let mask = build::two_curve_pis(&a).unwrap();
    assert_eq!(mask, [false, true, true, false, false], "start, the pair's halves, the simple curve, the end");
}

/// A file that carries `Start` (a LandXML import) keeps that field on the
/// rebuilt chain's first point: a start drag that moves the geometry must
/// move it too, or an export would name the old start.
#[test]
fn a_start_drag_updates_a_stored_start_point() {
    let mut d = station_data();
    d.start = Some(Point::new(0.0, 0.0));
    let mut s = EditSession::open(&d).unwrap();
    s.drag(Grip::Start, Point::new(0.0, -20.0)).unwrap();
    assert!(s.commit_drag());
    let data = s.data().unwrap();
    let a = Alignment::new(&data).unwrap();
    assert!(a.elements[0].start().distance(Point::new(0.0, -20.0)) < 1e-9, "{:?}", a.elements[0].start());
    let start = data.start.expect("the file keeps its Start");
    assert!(start.distance(Point::new(0.0, -20.0)) < 1e-9, "the stored Start follows: {start:?}");
    // An alignment that stored no Start does not gain one.
    let d = station_data();
    assert_eq!(d.start, None);
    let mut s = EditSession::open(&d).unwrap();
    s.drag(Grip::Start, Point::new(0.0, -20.0)).unwrap();
    assert!(s.commit_drag());
    assert_eq!(s.data().unwrap().start, None);
}

/// A start drag can shorten the alignment past a station equation on a later
/// leg. The equation stays stored at its station, outside the new end; it is
/// harmless (no marker is drawn, no station past the end exists) but stale,
/// listed in the hunt's "left as it is".
#[test]
fn a_start_drag_can_leave_a_station_equation_past_the_new_end() {
    let pis = [pi(0.0, 0.0, None), pi(0.0, 100.0, None), pi(100.0, 100.0, None)];
    let d = AlignmentData {
        name: Some("Test".into()),
        sta_start: Some(1000.0),
        // 150 m along the alignment: on the second leg.
        sta_equations: vec![StaEquationData { sta_back: 1150.0, sta_ahead: 1250.0, sta_internal: None, desc: None }],
        coord_geom: build::from_pis(&pis).unwrap(),
        ..Default::default()
    };
    let mut s = EditSession::open(&d).unwrap();
    // 90 m forward along the first leg (it runs east): 110 m left.
    s.drag(Grip::Start, Point::new(0.0, 90.0)).unwrap();
    assert!(s.commit_drag());
    let data = s.data().unwrap();
    let a = Alignment::new(&data).unwrap();
    assert!((a.length - 110.0).abs() < 1e-9, "{}", a.length);
    assert!((a.sta_end() - 1110.0).abs() < 1e-9, "{}", a.sta_end());
    assert_eq!(data.sta_equations.len(), 1, "the equation stays stored");
    assert!((a.station_equations[0].sta_internal - 1150.0).abs() < 1e-9);
}
