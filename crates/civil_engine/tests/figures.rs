// SPDX-License-Identifier: GPL-3.0-or-later
//! Survey figures from coded point descriptions, on hand-worked points.
//! Road has no figures, so there are no golden values.

use civil_engine::figures::{build, parse_code_set, CodeSet, Figure, Figures};
use civil_engine::points::CogoPoint;

fn pt(number: u32, n: f64, e: f64, z: Option<f64>, desc: &str) -> CogoPoint {
    CogoPoint { number, name: None, northing: n, easting: e, elevation: z, desc: desc.into(), layer: None }
}

fn built(points: &[CogoPoint], codes: Option<&[String]>) -> Figures {
    let refs: Vec<&CogoPoint> = points.iter().collect();
    build(&refs, codes, &CodeSet::default()).unwrap()
}

fn numbers(f: &Figure) -> Vec<u32> {
    f.points.iter().map(|p| p.number).collect()
}

#[track_caller]
fn near(got: f64, want: f64) {
    assert!((got - want).abs() < 1e-6, "{got} vs {want}");
}

#[test]
fn one_code_joins_in_point_number_order() {
    // Given out of order: the figure follows point numbers, not file order.
    let points = [
        pt(30, 30.0, 0.0, Some(3.0), "EP"),
        pt(10, 0.0, 0.0, Some(1.0), "EP"),
        pt(20, 10.0, 10.0, Some(2.0), "EP"),
    ];
    let r = built(&points, None);
    assert!(r.short.is_empty());
    assert_eq!(r.figures.len(), 1);
    let f = &r.figures[0];
    assert_eq!(f.code, "EP");
    assert_eq!(numbers(f), [10, 20, 30]);
    assert!(!f.closed);
    assert_eq!(f.points[0].position, [0.0, 0.0, 1.0]);
    // (0,0) to (10,10) to (30,0): plan 14.1421356 + 22.3606798.
    near(f.plan_length(), 36.502_815_60);
    // The same legs with a rise of 1 m each.
    near(f.length3d(), (201.0f64).sqrt() + (501.0f64).sqrt());
}

#[test]
fn beg_starts_a_new_figure_and_end_ends_it() {
    let points = [
        pt(1, 0.0, 0.0, None, "EP BEG"),
        pt(2, 10.0, 0.0, None, "EP"),
        pt(3, 20.0, 0.0, None, "EP BEG"),
        pt(4, 20.0, 10.0, None, "EP END"),
        pt(5, 30.0, 10.0, None, "EP"),
    ];
    let r = built(&points, None);
    assert_eq!(r.figures.len(), 2, "{r:?}");
    assert_eq!(numbers(&r.figures[0]), [1, 2]);
    assert_eq!(numbers(&r.figures[1]), [3, 4]);
    // The last point starts a third figure, which ends one short.
    assert_eq!(r.short.len(), 1);
    assert_eq!((r.short[0].code.as_str(), r.short[0].numbers.as_slice()), ("EP", &[5u32][..]));
}

#[test]
fn cls_closes_the_figure() {
    // A 3-4-5 triangle: (0,0), (3,0), (3,4).
    let points = [pt(1, 0.0, 0.0, None, "EP"), pt(2, 0.0, 3.0, None, "EP"), pt(3, 4.0, 3.0, None, "EP CLS")];
    let r = built(&points, None);
    assert!(r.short.is_empty());
    let f = &r.figures[0];
    assert!(f.closed);
    assert_eq!(numbers(f), [1, 2, 3]);
    near(f.plan_length(), 12.0);
    near(f.length3d(), 12.0);
    // Without CLS the closing leg is not counted.
    let points = [pt(1, 0.0, 0.0, None, "EP"), pt(2, 0.0, 3.0, None, "EP"), pt(3, 4.0, 3.0, None, "EP END")];
    let f = &built(&points, None).figures[0];
    assert!(!f.closed);
    near(f.plan_length(), 7.0);
}

#[test]
fn a_second_word_that_is_not_a_command_is_a_note() {
    let points = [pt(1, 0.0, 0.0, None, "EP"), pt(2, 10.0, 0.0, None, "EP STA 5"), pt(3, 10.0, 10.0, None, "EP WALK")];
    let r = built(&points, None);
    assert_eq!(r.figures.len(), 1);
    assert_eq!(numbers(&r.figures[0]), [1, 2, 3]);
    // The commands are read in any case.
    let points = [pt(1, 0.0, 0.0, None, "ep beg"), pt(2, 10.0, 0.0, None, "Ep cls")];
    let f = &built(&points, None).figures[0];
    assert_eq!(f.code, "ep");
    assert!(f.closed);
}

#[test]
fn a_figure_under_two_points_is_reported_not_made() {
    let points = [pt(1, 0.0, 0.0, None, "EP END"), pt(2, 10.0, 0.0, None, "FL CLS")];
    let r = built(&points, None);
    assert!(r.figures.is_empty());
    assert_eq!(r.short.len(), 2);
    assert_eq!((r.short[0].code.as_str(), r.short[0].numbers.as_slice()), ("EP", &[1u32][..]));
    assert_eq!((r.short[1].code.as_str(), r.short[1].numbers.as_slice()), ("FL", &[2u32][..]));
    // END then a later plain point starts a new figure with it.
    let points = [pt(1, 0.0, 0.0, None, "EP END"), pt(2, 10.0, 0.0, None, "EP"), pt(3, 20.0, 0.0, None, "EP")];
    let r = built(&points, None);
    assert_eq!(numbers(&r.figures[0]), [2, 3]);
    assert_eq!(r.short[0].numbers, [1]);
    // BEG ends a one-point figure before starting the next.
    let points = [pt(1, 0.0, 0.0, None, "EP"), pt(2, 10.0, 0.0, None, "EP BEG"), pt(3, 20.0, 0.0, None, "EP")];
    let r = built(&points, None);
    assert_eq!(r.figures.len(), 1);
    assert_eq!(numbers(&r.figures[0]), [2, 3]);
    assert_eq!(r.short[0].numbers, [1]);
}

#[test]
fn codes_are_kept_apart_and_follow_their_own_order() {
    let points = [
        pt(1, 0.0, 0.0, None, "EP"),
        pt(2, 10.0, 0.0, None, "FL"),
        pt(3, 20.0, 0.0, None, "EP"),
        pt(4, 10.0, 10.0, None, "FL CLS"),
    ];
    let r = built(&points, None);
    assert_eq!(r.figures.len(), 2);
    assert_eq!(r.figures[0].code, "EP");
    assert_eq!(numbers(&r.figures[0]), [1, 3]);
    assert_eq!(r.figures[1].code, "FL");
    assert_eq!(numbers(&r.figures[1]), [2, 4]);
    assert!(r.figures[1].closed);
}

#[test]
fn code_filter_keeps_the_codes_named_in_any_case() {
    let points = [
        pt(1, 0.0, 0.0, None, "EP"),
        pt(2, 10.0, 0.0, None, "FL"),
        pt(3, 20.0, 0.0, None, "EP"),
        pt(4, 10.0, 10.0, None, "FL"),
    ];
    let r = built(&points, Some(&["fl".into()]));
    assert_eq!(r.figures.len(), 1);
    assert_eq!(r.figures[0].code, "FL");
    let r = built(&points, Some(&["EP".into(), "fl".into()]));
    assert_eq!(r.figures.len(), 2);
    let err = {
        let refs: Vec<&CogoPoint> = points.iter().collect();
        build(&refs, Some(&["XX".into()]), &CodeSet::default()).unwrap_err().to_string()
    };
    assert!(err.contains("No figure code 'XX'") && err.contains("codes: EP, FL"), "{err}");
}

#[test]
fn points_with_no_description_make_no_figure() {
    let points = [pt(1, 0.0, 0.0, None, ""), pt(2, 10.0, 0.0, None, "   ")];
    let refs: Vec<&CogoPoint> = points.iter().collect();
    let err = build(&refs, None, &CodeSet::default()).unwrap_err().to_string();
    assert!(err.contains("No point description gives a figure code"), "{err}");
}

#[test]
fn a_point_without_an_elevation_sits_at_zero_and_is_listed_per_figure() {
    let points = [
        pt(1, 0.0, 0.0, None, "EP"),
        pt(2, 0.0, 10.0, Some(5.0), "EP"),
        pt(3, 5.0, 0.0, Some(2.0), "FL"),
        pt(4, 5.0, 10.0, None, "FL CLS"),
    ];
    let r = built(&points, None);
    let ep = &r.figures[0];
    assert_eq!(ep.points[0].position[2], 0.0);
    assert_eq!(ep.points[1].position[2], 5.0);
    near(ep.plan_length(), 10.0);
    // The z of 0 gives a 3D length that isn't the real slope distance.
    near(ep.length3d(), (125.0f64).sqrt());
    assert_eq!(ep.points_without_elevation(), [1]);
    // Each figure lists its own points, not the other figure's.
    assert_eq!(r.figures[1].points_without_elevation(), [4]);
    // All elevations given: nothing is unreliable.
    let points = [pt(1, 0.0, 0.0, Some(1.0), "EP"), pt(2, 0.0, 10.0, Some(5.0), "EP")];
    assert!(built(&points, None).figures[0].points_without_elevation().is_empty());
}

fn built_with(points: &[CogoPoint], set: &CodeSet) -> Figures {
    let refs: Vec<&CogoPoint> = points.iter().collect();
    build(&refs, None, set).unwrap()
}

/// A quarter circle of radius 10 about the origin, from east (E10) through
/// the 45 degree point to north (N10), between a lead-in and a lead-out.
fn curve_points() -> Vec<CogoPoint> {
    let h = 10.0 * std::f64::consts::FRAC_1_SQRT_2;
    vec![
        pt(1, 0.0, -10.0, Some(5.0), "CB BEG"),
        pt(2, 0.0, 10.0, Some(5.0), "CB BCV"),
        pt(3, h, h, Some(5.0), "CB"),
        pt(4, 10.0, 0.0, Some(5.0), "CB ECV"),
        pt(5, 20.0, 0.0, Some(5.0), "CB END"),
    ]
}

#[test]
fn bcv_to_ecv_is_one_true_arc_and_the_figure_goes_on() {
    let r = built(&curve_points(), None);
    assert!(r.notes.is_empty(), "{:?}", r.notes);
    let f = &r.figures[0];
    // The middle point shapes the arc and is not a vertex.
    assert_eq!(numbers(f), [1, 2, 4, 5]);
    assert_eq!(f.curves.len(), 1);
    let c = &f.curves[0];
    assert_eq!(c.from, 1);
    assert_eq!(c.between, [3]);
    near(c.radius, 10.0);
    near(c.center[0], 0.0);
    near(c.center[1], 0.0);
    // East to north is a counter-clockwise quarter turn.
    near(c.start_angle, 0.0);
    near(c.end_angle, std::f64::consts::FRAC_PI_2);
    near(c.sweep, std::f64::consts::FRAC_PI_2);
    // 20 m of lead-in, a 10 m quarter arc of 5 pi / ... = 10 * pi / 2, and a 10 m lead-out.
    near(f.plan_length(), 20.0 + 5.0 * std::f64::consts::PI + 10.0);
    near(f.length3d(), f.plan_length());
}

#[test]
fn a_curve_run_clockwise_sweeps_the_same_angle() {
    // The same points the other way round: north to east, clockwise.
    let h = 10.0 * std::f64::consts::FRAC_1_SQRT_2;
    let points = [pt(1, 10.0, 0.0, None, "CB BCV"), pt(2, h, h, None, "CB"), pt(3, 0.0, 10.0, None, "CB ECV")];
    let f = &built(&points, None).figures[0];
    let c = &f.curves[0];
    near(c.sweep, std::f64::consts::FRAC_PI_2);
    // The arc entity runs counter-clockwise, so it starts at the east end.
    near(c.start_angle, 0.0);
    near(c.end_angle, std::f64::consts::FRAC_PI_2);
    near(f.plan_length(), 5.0 * std::f64::consts::PI);
}

#[test]
fn a_curve_of_more_than_three_points_uses_the_middle_one_and_names_strays() {
    let h = 10.0 * std::f64::consts::FRAC_1_SQRT_2;
    let points = [
        pt(1, 0.0, 10.0, None, "CB BCV"),
        pt(2, 3.0, 9.0, None, "CB"), // inside the circle: off the arc
        pt(3, h, h, None, "CB"),
        pt(4, 10.0, 0.0, None, "CB ECV"),
    ];
    let r = built(&points, None);
    // The middle of 4 points is index 2, point 3, which is on the circle.
    near(r.figures[0].curves[0].radius, 10.0);
    assert!(r.notes.iter().any(|n| n.contains("point 2 is more than 0.05 m off the arc")), "{:?}", r.notes);
}

#[test]
fn bad_curves_join_straight_and_are_named() {
    // Collinear.
    let line = [pt(1, 0.0, 0.0, None, "CB BCV"), pt(2, 5.0, 0.0, None, "CB"), pt(3, 10.0, 0.0, None, "CB ECV")];
    let r = built(&line, None);
    assert!(r.figures[0].curves.is_empty());
    assert_eq!(numbers(&r.figures[0]), [1, 2, 3]);
    assert!(r.notes[0].contains("runs in a straight line"), "{:?}", r.notes);
    // BCV straight into ECV.
    let pair = [pt(1, 0.0, 0.0, None, "CB BCV"), pt(2, 5.0, 0.0, None, "CB ECV")];
    let r = built(&pair, None);
    assert!(r.figures[0].curves.is_empty());
    assert!(r.notes[0].contains("no point between"), "{:?}", r.notes);
    // A curve never ended.
    let open = [pt(1, 0.0, 0.0, None, "CB BCV"), pt(2, 5.0, 3.0, None, "CB"), pt(3, 9.0, 3.0, None, "CB END")];
    let r = built(&open, None);
    assert_eq!(numbers(&r.figures[0]), [1, 2, 3]);
    assert!(r.figures[0].curves.is_empty());
    assert!(r.notes[0].contains("curve from point 1 has no end code"), "{:?}", r.notes);
    // ECV with no BCV is a plain point.
    let lone = [pt(1, 0.0, 0.0, None, "CB"), pt(2, 5.0, 0.0, None, "CB ECV")];
    let r = built(&lone, None);
    assert_eq!(numbers(&r.figures[0]), [1, 2]);
    assert!(r.notes[0].contains("never begun"), "{:?}", r.notes);
}

#[test]
fn a_closed_figure_can_close_back_over_a_curve() {
    // Half circle of radius 5 about the origin, then the chord back to its
    // start (point 4 is the first point again, so the closing leg is 0).
    let points = [
        pt(1, 0.0, 5.0, None, "PD BCV"),
        pt(2, 5.0, 0.0, None, "PD"),
        pt(3, 0.0, -5.0, None, "PD ECV"),
        pt(4, 0.0, 5.0, None, "PD CLS"),
    ];
    let f = &built(&points, None).figures[0];
    assert!(f.closed);
    assert_eq!(f.curves.len(), 1);
    near(f.curves[0].sweep, std::f64::consts::PI);
    near(f.plan_length(), 5.0 * std::f64::consts::PI + 10.0);
}

#[test]
fn rect_makes_a_closed_rectangle_from_three_points() {
    // Side (0,0) to (N0,E10); the third point (N4,E6) sets a width of 4 on
    // its side of the line, so the corners are N 0..4 by E 0..10.
    let points = [pt(1, 0.0, 0.0, Some(1.0), "BLD BEG"), pt(2, 0.0, 10.0, Some(2.0), "BLD"), pt(3, 4.0, 6.0, Some(3.0), "BLD RECT")];
    let r = built(&points, None);
    assert!(r.notes.is_empty(), "{:?}", r.notes);
    let f = &r.figures[0];
    assert!(f.closed);
    let xy: Vec<[f64; 2]> = f.points.iter().map(|p| [p.position[0], p.position[1]]).collect();
    assert_eq!(xy, [[0.0, 0.0], [0.0, 10.0], [4.0, 10.0], [4.0, 0.0]]);
    // The new corners take the third point's elevation.
    assert_eq!(f.points[2].position[2], 3.0);
    assert_eq!(f.points[3].position[2], 3.0);
    near(f.plan_length(), 28.0);
    // The other side of the line gives the other way.
    let points = [pt(1, 0.0, 0.0, None, "B BEG"), pt(2, 0.0, 10.0, None, "B"), pt(3, -3.0, 6.0, None, "B RECT")];
    let f = &built(&points, None).figures[0];
    assert_eq!(f.points[2].position[..2], [-3.0, 10.0]);
    assert_eq!(f.points[3].position[..2], [-3.0, 0.0]);
}

#[test]
fn rect_after_a_curve_is_refused_and_the_curve_kept() {
    let h = 10.0 * std::f64::consts::FRAC_1_SQRT_2;
    let points = [
        pt(1, 10.0, 0.0, None, "B BCV"),
        pt(2, h, h, None, "B"),
        pt(3, 0.0, 10.0, None, "B ECV"),
        pt(4, 0.0, 20.0, None, "B RECT"),
    ];
    let r = built(&points, None);
    assert_eq!(r.figures.len(), 1);
    assert!(!r.figures[0].closed);
    assert_eq!(r.figures[0].points.len(), 3);
    assert_eq!(r.figures[0].curves.len(), 1);
    assert!(r.notes.iter().any(|n| n.contains("curve can't be a rectangle")), "{:?}", r.notes);
}

#[test]
fn rect_that_cannot_be_made_just_ends_the_figure() {
    let four = [
        pt(1, 0.0, 0.0, None, "B"),
        pt(2, 0.0, 10.0, None, "B"),
        pt(3, 4.0, 6.0, None, "B"),
        pt(4, 4.0, 0.0, None, "B RECT"),
    ];
    let r = built(&four, None);
    assert_eq!(numbers(&r.figures[0]), [1, 2, 3, 4]);
    assert!(!r.figures[0].closed);
    assert!(r.notes[0].contains("takes 3 points, this has 4"), "{:?}", r.notes);
    let flat = [pt(1, 0.0, 0.0, None, "B"), pt(2, 0.0, 10.0, None, "B"), pt(3, 0.0, 6.0, None, "B RECT")];
    assert!(built(&flat, None).notes[0].contains("on the line of its first side"));
    let same = [pt(1, 0.0, 0.0, None, "B"), pt(2, 0.0, 0.0, None, "B"), pt(3, 4.0, 6.0, None, "B RECT")];
    assert!(built(&same, None).notes[0].contains("the same place"));
    // A rectangle point after a new BEG is its own figure: 2 points, then RECT of 2.
    let two = [pt(1, 0.0, 0.0, None, "B"), pt(2, 0.0, 10.0, None, "B RECT")];
    let r = built(&two, None);
    assert!(r.notes[0].contains("takes 3 points, this has 2"), "{:?}", r.notes);
}

#[test]
fn the_code_set_file_renames_the_codes() {
    let (set, bad) = parse_code_set("# my codes\nbeg = START\nCLS=Z\n\nbcv=CVB  # curve\n");
    assert!(bad.is_empty(), "{bad:?}");
    assert_eq!(set.words().to_vec(), ["START", "END", "Z", "CVB", "ECV", "RECT"]);
    let points = [
        pt(1, 0.0, 0.0, None, "EP start"),
        pt(2, 0.0, 10.0, None, "EP"),
        pt(3, 5.0, 10.0, None, "EP z"),
        // The old words are plain notes now.
        pt(4, 50.0, 0.0, None, "EP BEG"),
        pt(5, 60.0, 0.0, None, "EP CLS"),
    ];
    let r = built_with(&points, &set);
    assert_eq!(r.figures.len(), 2);
    assert!(r.figures[0].closed);
    assert_eq!(numbers(&r.figures[0]), [1, 2, 3]);
    assert_eq!(numbers(&r.figures[1]), [4, 5]);
    assert!(!r.figures[1].closed, "CLS is no longer a command");
}

#[test]
fn bad_code_set_lines_are_named_and_the_defaults_stay() {
    let text = "BEG\nXYZ=foo\nEND=two words\nCLS=\nBCV=END\nECV=ok\nrect=OK\n";
    let (set, bad) = parse_code_set(text);
    assert_eq!(bad.len(), 6, "{bad:?}");
    assert!(bad[0].starts_with("line 1 'BEG'") && bad[0].contains("NAME=word"));
    assert!(bad[1].starts_with("line 2") && bad[1].contains("unknown command 'XYZ'"));
    assert!(bad[2].starts_with("line 3") && bad[2].contains("one word"));
    assert!(bad[3].starts_with("line 4") && bad[3].contains("one word"));
    assert!(bad[4].starts_with("line 5") && bad[4].contains("already another command's word"));
    assert!(bad[5].starts_with("line 7") && bad[5].contains("already"));
    // The one good line took effect and everything else kept its default.
    assert_eq!(set.words().to_vec(), ["BEG", "END", "CLS", "BCV", "ok", "RECT"]);
    // Nothing at all is the defaults.
    assert_eq!(parse_code_set("").0, CodeSet::default());
}

#[test]
fn rect_without_elevation_lists_its_third_point_once() {
    let points = [pt(1, 0.0, 0.0, None, "B BEG"), pt(2, 0.0, 10.0, None, "B"), pt(3, -3.0, 6.0, None, "B RECT")];
    assert_eq!(built(&points, None).figures[0].points_without_elevation(), [1, 2, 3]);
}

#[test]
fn a_curve_whose_ends_differ_in_elevation_is_noted() {
    let mut points = curve_points();
    points[3].elevation = Some(5.5);
    let r = built(&points, None);
    assert!(r.notes.iter().any(|n| n.contains("point 2 to 4") && n.contains("0.500 m")), "{:?}", r.notes);
    // Equal ends, or an end with no elevation: no note.
    assert!(!built(&curve_points(), None).notes.iter().any(|n| n.contains("differ")));
    points[3].elevation = None;
    assert!(!built(&points, None).notes.iter().any(|n| n.contains("differ")));
}
