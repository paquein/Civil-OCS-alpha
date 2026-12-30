// SPDX-License-Identifier: GPL-3.0-or-later
//! The Daylight starter's side slope (`Rule::SideSlope`). Road has no
//! daylight formula (its "Slope to Terrain" is empty), so there are no Road
//! golden values: these check Civil 3D's documented BasicSideSlopeCutDitch
//! behaviour by hand-worked geometry.

use civil_engine::corridor::*;

fn rule(cut: f64, fill: f64, max_width: f64, ditch_width: f64, ditch_depth: f64) -> Rule {
    Rule::SideSlope { cut, fill, max_width, ditch_width, ditch_depth, foreslope: 4.0 }
}

/// One component on `side`: a 2 m flat edge `E`, then the side slope `DL`
/// from it, linked Origin–E–DL.
fn assembly(rule: Rule, side: Side) -> Assembly {
    let pt = |name: &str, from: Option<&str>, rule: Rule| ComponentPoint {
        name: name.into(),
        from: from.map(str::to_owned),
        rule,
        reverse: false,
        below: false,
        superelevation: false,
        shoulder: false,
        mark: Default::default(),
        when: None,
        values: Vec::new(),
        auxiliary: false,
    };
    Assembly {
        name: "A".into(),
        components: vec![Component { rme: Vec::new(), also: Vec::new(), link_more_codes: Vec::new(),
            name: "C".into(),
            side,
            points: vec![pt("E", None, Rule::DeltaXY { dx: 2.0, dy: 0.0 }), pt("DL", Some("E"), rule)],
            links: vec![[ORIGIN.into(), "E".into()], ["E".into(), "DL".into()]],
            link_codes: vec![Some(TOP_CODE.into()), Some(TOP_CODE.into())],
            link_marks: vec![],
            shapes: vec![],
        }],
    }
}

fn close(got: (f64, f64), want: (f64, f64)) {
    assert!((got.0 - want.0).abs() < 1e-6 && (got.1 - want.1).abs() < 1e-6, "got {got:?}, want {want:?}");
}

fn names(p: &Placed) -> Vec<&str> {
    p.points.iter().map(|q| q.0.as_str()).collect()
}

/// The links as point-name pairs.
fn links(p: &Placed) -> Vec<(&str, &str)> {
    p.links.iter().map(|&(a, b)| (p.points[a].0.as_str(), p.points[b].0.as_str())).collect()
}

#[test]
fn fill_falls_at_the_fill_slope_to_the_ground() {
    // Ground 2 m below grade, flat: 3:1 down from (2, 0) meets it 6 m out.
    let ground = |_x: f64| Some(-2.0);
    let p = assembly(rule(2.0, 3.0, 50.0, 0.0, 0.0), Side::Right).place(Some(&ground)).unwrap();
    close(p.get("DL").unwrap(), (8.0, -2.0));
    assert_eq!(p.sides[1], Some(true), "the right side is in fill");
    // Mirrored on the left.
    let p = assembly(rule(2.0, 3.0, 50.0, 0.0, 0.0), Side::Left).place(Some(&ground)).unwrap();
    close(p.get("DL").unwrap(), (-8.0, -2.0));
}

#[test]
fn cut_rises_at_the_cut_slope_to_the_ground() {
    // Ground 1.5 m above grade: 2:1 up from (2, 0) meets it 3 m out.
    let ground = |_x: f64| Some(1.5);
    let p = assembly(rule(2.0, 3.0, 50.0, 0.0, 0.0), Side::Right).place(Some(&ground)).unwrap();
    close(p.get("DL").unwrap(), (5.0, 1.5));
    assert_eq!(p.sides[1], Some(false), "the right side is in cut");
    // No ditch asked for: no ditch points.
    assert_eq!(names(&p), ["Origin", "E", "DL"]);
    assert_eq!(links(&p), [("Origin", "E"), ("E", "DL")]);
}

#[test]
fn sloping_ground_is_met_where_it_crosses() {
    // Ground rising 10 % outwards from 0.2 m above grade at the hinge:
    // 0.2 + 0.1·d = 0.5·d at d = 0.5, so (2.5, 0.25).
    let ground = |x: f64| Some(0.2 + 0.1 * (x - 2.0));
    let p = assembly(rule(2.0, 3.0, 50.0, 0.0, 0.0), Side::Right).place(Some(&ground)).unwrap();
    close(p.get("DL").unwrap(), (2.5, 0.25));
}

#[test]
fn a_slope_that_never_meets_the_ground_stops_at_the_max_width() {
    // Fill: the ground falls faster (1:1) than the 3:1 fill slope, so they
    // never meet; the slope stops 10 m out, 10/3 m down.
    let ground = |x: f64| Some(-0.5 - (x - 2.0));
    let p = assembly(rule(2.0, 3.0, 10.0, 0.0, 0.0), Side::Right).place(Some(&ground)).unwrap();
    close(p.get("DL").unwrap(), (12.0, -10.0 / 3.0));
    // Cut: the ground rises faster (1:1) than 2:1: stopped 10 m out, 5 m up.
    let ground = |x: f64| Some(0.5 + (x - 2.0));
    let p = assembly(rule(2.0, 3.0, 10.0, 0.0, 0.0), Side::Right).place(Some(&ground)).unwrap();
    close(p.get("DL").unwrap(), (12.0, 5.0));
    // Within the limit it is still met.
    let ground = |_x: f64| Some(-2.0);
    let p = assembly(rule(2.0, 3.0, 10.0, 0.0, 0.0), Side::Right).place(Some(&ground)).unwrap();
    close(p.get("DL").unwrap(), (8.0, -2.0));
}

#[test]
fn no_ground_leaves_the_daylight_out() {
    let p = assembly(rule(2.0, 3.0, 50.0, 1.0, 0.5), Side::Right).place(None).unwrap();
    assert_eq!(names(&p), ["Origin", "E"]);
    // The ground running out before the slope meets it does too.
    let ground = |x: f64| if x < 4.0 { Some(-2.0) } else { None };
    let p = assembly(rule(2.0, 3.0, 50.0, 0.0, 0.0), Side::Right).place(Some(&ground)).unwrap();
    assert_eq!(names(&p), ["Origin", "E"]);
}

#[test]
fn cut_digs_the_ditch_and_the_backslope_rises_from_its_outer_corner() {
    // Ground 1 m above grade. Ditch 0.5 m deep with a 4:1 foreslope: its
    // inner corner is 2 m out of the hinge at (4, -0.5); a 1 m bottom puts
    // the outer corner at (5, -0.5); 2:1 up from there meets the ground
    // 1.5 m higher, 3 m out: (8, 1).
    let ground = |_x: f64| Some(1.0);
    let p = assembly(rule(2.0, 3.0, 50.0, 1.0, 0.5), Side::Right).place(Some(&ground)).unwrap();
    close(p.get("DL_DitchIn").unwrap(), (4.0, -0.5));
    close(p.get("DL_DitchOut").unwrap(), (5.0, -0.5));
    close(p.get("DL").unwrap(), (8.0, 1.0));
    // The link from the hinge runs through the ditch, with its code.
    assert_eq!(links(&p), [("Origin", "E"), ("E", "DL_DitchIn"), ("DL_DitchIn", "DL_DitchOut"), ("DL_DitchOut", "DL")]);
    assert!(p.link_codes.iter().all(|c| c.as_deref() == Some(TOP_CODE)));
    // Mirrored on the left.
    let p = assembly(rule(2.0, 3.0, 50.0, 1.0, 0.5), Side::Left).place(Some(&ground)).unwrap();
    close(p.get("DL_DitchIn").unwrap(), (-4.0, -0.5));
    close(p.get("DL").unwrap(), (-8.0, 1.0));
    // A V ditch (no bottom width) has one corner.
    let p = assembly(rule(2.0, 3.0, 50.0, 0.0, 0.5), Side::Right).place(Some(&ground)).unwrap();
    assert_eq!(names(&p), ["Origin", "E", "DL_DitchIn", "DL"]);
    close(p.get("DL").unwrap(), (7.0, 1.0));
}

#[test]
fn fill_digs_no_ditch() {
    let ground = |_x: f64| Some(-2.0);
    let p = assembly(rule(2.0, 3.0, 50.0, 1.0, 0.5), Side::Right).place(Some(&ground)).unwrap();
    assert_eq!(names(&p), ["Origin", "E", "DL"]);
    close(p.get("DL").unwrap(), (8.0, -2.0));
}

#[test]
fn bad_numbers_are_refused() {
    for (r, want) in [
        (rule(0.0, 3.0, 50.0, 0.0, 0.0), "must be above 0"),
        (rule(2.0, -1.0, 50.0, 0.0, 0.0), "must be above 0"),
        (rule(2.0, 3.0, 0.0, 0.0, 0.0), "maximum width"),
        (rule(2.0, 3.0, 50.0, -1.0, 0.5), "can't be negative"),
        (Rule::SideSlope { cut: 2.0, fill: 3.0, max_width: 50.0, ditch_width: 1.0, ditch_depth: 0.5, foreslope: 0.0 }, "foreslope"),
    ] {
        let e = assembly(r, Side::Right).validate().unwrap_err().to_string();
        assert!(e.contains(want), "{e}");
    }
    assert!(assembly(rule(2.0, 3.0, 50.0, 0.0, 0.0), Side::Right).finds_ground());
}

#[test]
fn a_point_named_like_the_ditch_is_refused() {
    let mut a = assembly(rule(2.0, 3.0, 50.0, 1.0, 0.5), Side::Right);
    a.components[0].points[0].name = "DL_DitchIn".into();
    a.components[0].points[1].from = Some("DL_DitchIn".into());
    let e = a.validate().unwrap_err().to_string();
    assert!(e.contains("DL_DitchIn") && e.contains("ditch"), "{e}");
}

#[test]
fn the_rule_reads_back_from_json() {
    let r = rule(2.0, 3.0, 50.0, 1.0, 0.5);
    let text = serde_json::to_string(&r).unwrap();
    assert!(text.contains("\"type\":\"SideSlope\""), "{text}");
    assert_eq!(serde_json::from_str::<Rule>(&text).unwrap(), r);
}
