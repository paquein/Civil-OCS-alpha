// SPDX-License-Identifier: LGPL-2.1-or-later
//! Rebuild as Tangent (#1140/#1143). The synthetic fixtures are checked
//! against geometry built here; the ignored test measures the shifts on the
//! user's 11th-ave.xml.

use civil_engine::alignment::data::{CurveData, ElementData, LineData, Rotation};
use civil_engine::alignment::tangent_rebuild::{rebuild_as_tangent, BackToBack, TangentRebuild};
use civil_engine::alignment::{Alignment, AlignmentData, Element};
use civil_engine::Point;

fn p(n: f64, e: f64) -> Point {
    Point::new(n, e)
}

fn line(start: Point, end: Point) -> ElementData {
    ElementData::Line(LineData { name: None, desc: None, sta_start: None, start, end, length: None, dir: None })
}

/// A circular arc from `start` heading `dir`, turning `turn` radians in the
/// (N, E) frame (positive is `Cw`), as the engine builds one.
fn arc(start: Point, dir: f64, radius: f64, turn: f64) -> ElementData {
    let (rot, sign) = if turn > 0.0 { (Rotation::Cw, 1.0) } else { (Rotation::Ccw, -1.0) };
    let center = start.polar(dir + sign * std::f64::consts::FRAC_PI_2, radius);
    let (s, c) = turn.sin_cos();
    let v = Point::new(start.n - center.n, start.e - center.e);
    let end = Point::new(center.n + v.n * c - v.e * s, center.e + v.n * s + v.e * c);
    ElementData::Curve(CurveData {
        name: None,
        desc: None,
        sta_start: None,
        rot,
        start,
        center,
        end,
        pi: None,
        crv_type: None,
        length: None,
        delta: None,
        dir_start: None,
        dir_end: None,
        chord: None,
        tangent: None,
        mid_ord: None,
        external: None,
    })
}

fn chase(start: Point, dir: f64, radius: f64, turn: f64) -> (ElementData, Point, f64) {
    let e = arc(start, dir, radius, turn);
    let end = match &e {
        ElementData::Curve(c) => c.end,
        _ => unreachable!(),
    };
    (e, end, dir + turn)
}

fn build(r: &TangentRebuild) -> Alignment {
    Alignment::new(&r.data).expect("the rebuilt alignment builds")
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
    let turn = (dirs(b).0 - dirs(a).1 + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
    Some(turn.abs().to_degrees())
}

#[track_caller]
fn close(what: &str, got: f64, want: f64, tol: f64) {
    assert!((got - want).abs() <= tol, "{what}: {got} vs {want}");
}

#[track_caller]
fn close_point(what: &str, got: Point, want: Point) {
    assert!(got.distance(want) <= 1e-6, "{what}: ({:.9}, {:.9}) vs ({:.9}, {:.9})", got.n, got.e, want.n, want.e);
}

fn data(name: &str, geometry: Vec<ElementData>) -> AlignmentData {
    AlignmentData { name: Some(name.into()), coord_geom: geometry, ..Default::default() }
}

#[test]
fn a_tangent_corner_rebuilds_to_itself() {
    // East along n = 0, a 30 m radius 90° left turn, north along e = 30.
    let (curve, end, _) = chase(p(0.0, 0.0), std::f64::consts::FRAC_PI_2, 30.0, -std::f64::consts::FRAC_PI_2);
    let d = data("Tangent", vec![line(p(0.0, -100.0), p(0.0, 0.0)), curve, line(end, p(230.0, 30.0))]);
    let r = rebuild_as_tangent(&d, &[]).expect("the tangent corner rebuilds");
    assert_eq!(r.corners.len(), 1);
    let c = &r.corners[0];
    assert_eq!((c.index, c.choice), (0, BackToBack::OneCurve));
    assert_eq!(c.old_radii, [30.0]);
    assert_eq!(c.one_curve_radii.as_deref(), Some(&[30.0][..]));
    assert_eq!(c.kept_curve_radii.as_deref(), Some(&[30.0][..]));
    assert!(c.shift_one_curve.expect("one curve builds") < 1e-6, "no shift: {:?}", c.shift_one_curve);
    assert!(c.shift_kept_curves.expect("the curve is kept too") < 1e-6);
    assert!(r.largest_shift < 1e-6);
    let a = build(&r);
    assert_eq!(a.elements.len(), 3, "line, curve, line");
    assert_eq!(a.elements[1].type_name(), "Curve");
    for w in a.elements.windows(2) {
        close("joint kink", joint_kink(&w[0], &w[1]).unwrap_or(0.0), 0.0, 1e-9);
    }
    close("radius", a.elements[1].length(), 30.0 * std::f64::consts::FRAC_PI_2, 1e-9);
}

#[test]
fn a_kinked_corner_becomes_tangent_and_snaps_its_radius() {
    // East along n = 0, then a 90° arc from (0, 0) to (10, 20) (18.43° off
    // tangent at each end, radius 15.8113883008), then north along e = 20.
    // 15.811 is within 0.25 m of 16, so the rebuilt radius is 16.
    let chord = p(10.0, 20.0).distance(p(0.0, 0.0));
    let radius = chord / (2.0 * (std::f64::consts::FRAC_PI_4).sin());
    let half = (std::f64::consts::FRAC_PI_8).tan();
    assert!((radius - 15.811388300841896).abs() < 1e-9, "fixture radius {radius}");
    // from_segments-style arc: centre left of the chord by c(1-b²)/(4b).
    let mid = p(5.0, 10.0);
    let d = chord * (1.0 - half * half) / (4.0 * half);
    let center = mid.polar(p(0.0, 0.0).angle_to(p(10.0, 20.0)) - std::f64::consts::FRAC_PI_2, d);
    let cur = ElementData::Curve(CurveData {
        name: None,
        desc: None,
        sta_start: None,
        rot: Rotation::Ccw,
        start: p(0.0, 0.0),
        center,
        end: p(10.0, 20.0),
        pi: None,
        crv_type: None,
        length: None,
        delta: None,
        dir_start: None,
        dir_end: None,
        chord: None,
        tangent: None,
        mid_ord: None,
        external: None,
    });
    let d = data(
        "Kinked",
        vec![line(p(0.0, -100.0), p(0.0, 0.0)), cur, line(p(10.0, 20.0), p(210.0, 20.0))],
    );
    let r = rebuild_as_tangent(&d, &[]).expect("the kinked corner rebuilds");
    assert_eq!(r.corners.len(), 1);
    let c = &r.corners[0];
    assert_eq!(c.choice, BackToBack::OneCurve);
    assert_eq!(c.one_curve_radii.as_deref(), Some(&[16.0][..]));
    let a = build(&r);
    assert_eq!(a.elements.len(), 3);
    let Element::Curve(cv) = &a.elements[1] else { panic!("element 1 is the curve") };
    close("rebuilt radius", cv.radius, 16.0, 1e-9);
    close_point("entry", cv.start, p(0.0, 4.0));
    close_point("exit", cv.end, p(16.0, 20.0));
    for w in a.elements.windows(2) {
        close("joint kink", joint_kink(&w[0], &w[1]).unwrap_or(0.0), 0.0, 1e-9);
    }
    assert!(c.shift_one_curve.expect("one curve builds") > 0.0, "the kinked arc moves");
}

#[test]
fn a_lane_shift_keeps_its_two_curves_and_parallel_references() {
    // East along n = 0, a 30° right arc, a 30° left arc, east along n = -13.40:
    // an S that shifts the line 13.40 m, one curve cannot do that.
    let (c1, e1, d1) = chase(p(0.0, 0.0), std::f64::consts::FRAC_PI_2, 50.0, std::f64::consts::FRAC_PI_6);
    let (c2, e2, _) = chase(e1, d1, 50.0, -std::f64::consts::FRAC_PI_6);
    let d = data("Lane shift", vec![line(p(0.0, -100.0), p(0.0, 0.0)), c1, c2, line(e2, p(e2.n, 250.0))]);
    let r = rebuild_as_tangent(&d, &[]).expect("the lane shift rebuilds");
    assert_eq!(r.corners.len(), 1);
    let c = &r.corners[0];
    assert_eq!(c.choice, BackToBack::TwoCurves, "one curve cannot join parallel tangents");
    assert!(c.shift_one_curve.is_none());
    assert_eq!(c.kept_curve_radii.as_deref(), Some(&[50.0, 50.0][..]));
    assert!(c.note.is_none(), "the default keeps the curves, so nothing fell back");
    let asked = rebuild_as_tangent(&d, &[BackToBack::OneCurve]).expect("asking for one curve still builds");
    assert_eq!(asked.corners[0].choice, BackToBack::TwoCurves);
    assert!(asked.corners[0].note.as_deref().is_some_and(|n| n.contains("parallel")));
    let kept = c.shift_kept_curves.expect("keeping the curves builds");
    assert!(kept < 1e-6, "the imported S is already tangent: {kept}");
    let a = build(&r);
    assert_eq!(a.elements.len(), 4, "line, two curves, line");
    for w in a.elements.windows(2) {
        close("joint kink", joint_kink(&w[0], &w[1]).unwrap_or(0.0), 0.0, 1e-9);
    }
    let Element::Curve(x) = &a.elements[1] else { panic!("element 1 is a curve") };
    let Element::Curve(y) = &a.elements[2] else { panic!("element 2 is a curve") };
    close("first radius", x.radius, 50.0, 1e-9);
    close("second radius", y.radius, 50.0, 1e-9);
    close("a 30° turn each", x.length, 50.0 * std::f64::consts::FRAC_PI_6, 1e-9);
}

#[test]
fn a_compound_corner_offers_one_curve_or_the_kept_pair() {
    // East along n = 0, a 10 m radius 60° left arc then a 20 m radius 30°
    // left arc (turning 90° in all), north along e = 11.3397.
    let (c1, e1, d1) = chase(p(0.0, 0.0), std::f64::consts::FRAC_PI_2, 10.0, -std::f64::consts::FRAC_PI_3);
    let (c2, e2, _) = chase(e1, d1, 20.0, -std::f64::consts::FRAC_PI_6);
    let d = data("Compound", vec![line(p(0.0, -100.0), p(0.0, 0.0)), c1, c2, line(e2, p(e2.n + 200.0, e2.e))]);
    let default = rebuild_as_tangent(&d, &[]).expect("the compound corner rebuilds");
    assert_eq!(default.corners[0].choice, BackToBack::TwoCurves, "back-to-back curves are kept by default");
    assert_eq!(build(&default).elements.len(), 4, "line, two curves, line");
    let one = rebuild_as_tangent(&d, &[BackToBack::OneCurve]).expect("the compound corner rebuilds as one curve");
    assert_eq!(one.corners.len(), 1);
    assert_eq!(one.corners[0].choice, BackToBack::OneCurve);
    assert_eq!(one.corners[0].old_radii, [10.0, 20.0]);
    assert_eq!(one.corners[0].one_curve_radii.as_deref(), Some(&[10.0][..]), "the 60° curve is the dominant one");
    let one_shift = one.corners[0].shift_one_curve.expect("one curve builds");
    let kept_shift = one.corners[0].shift_kept_curves.expect("the pair builds");
    assert!(kept_shift < 1e-6, "keeping the imported pair reproduces it: {kept_shift}");
    assert!(one_shift > 0.0, "one curve moves the compound corner");
    let a = build(&one);
    assert_eq!(a.elements.len(), 3, "line, one curve, line");
    let Element::Curve(cv) = &a.elements[1] else { panic!("element 1 is the curve") };
    close("one-curve radius", cv.radius, 10.0, 1e-9);
    close("one curve turns the whole 90°", cv.delta, std::f64::consts::FRAC_PI_2, 1e-9);

    // The per-corner switch keeps both curves and both radii.
    let kept = rebuild_as_tangent(&d, &[BackToBack::TwoCurves]).expect("the pair is kept");
    assert_eq!(kept.corners[0].choice, BackToBack::TwoCurves);
    assert_eq!(kept.corners[0].kept_curve_radii.as_deref(), Some(&[10.0, 20.0][..]));
    let a = build(&kept);
    assert_eq!(a.elements.len(), 4, "line, two curves, line");
    for w in a.elements.windows(2) {
        close("kept joint kink", joint_kink(&w[0], &w[1]).unwrap_or(0.0), 0.0, 1e-9);
    }
    close("kept shift", kept.corners[0].shift, kept_shift, 1e-9);
}

#[test]
fn a_short_line_between_two_curves_is_dropped() {
    // Two 30° left arcs, each 50 m, with only 0.3 m of tangent between them:
    // the line is below MIN_TANGENT_LINE, so the corners become one.
    let (c1, e1, d1) = chase(p(0.0, 0.0), std::f64::consts::FRAC_PI_2, 50.0, -std::f64::consts::FRAC_PI_6);
    let e2 = e1.polar(d1, 0.3);
    let (c2, e3, d2) = chase(e2, d1, 50.0, -std::f64::consts::FRAC_PI_6);
    let d = data(
        "Short tangent",
        vec![line(p(0.0, -100.0), p(0.0, 0.0)), c1, line(e1, e2), c2, line(e3, e3.polar(d2, 100.0))],
    );
    let kept = rebuild_as_tangent(&d, &[]).expect("the short line is dropped");
    assert_eq!(kept.corners.len(), 1, "one back-to-back corner");
    assert_eq!(kept.corners[0].choice, BackToBack::TwoCurves, "kept by default");
    assert_eq!(build(&kept).elements.len(), 4, "line, two curves, line");
    let r = rebuild_as_tangent(&d, &[BackToBack::OneCurve]).expect("one curve builds");
    assert_eq!(r.corners[0].old_radii, [50.0, 50.0]);
    assert_eq!(r.corners[0].one_curve_radii.as_deref(), Some(&[50.0][..]));
    let a = build(&r);
    assert_eq!(a.elements.len(), 3, "line, one curve, line");
    let Element::Curve(cv) = &a.elements[1] else { panic!("element 1 is the curve") };
    close("the two 30° turns become one 60° curve", cv.delta, std::f64::consts::FRAC_PI_3, 1e-9);
}

#[test]
fn the_report_is_sorted_by_shift_and_keeps_station_order_indices() {
    // Two corners: one exactly tangent (0 shift), one kinked (moves).
    let (c1, e1, d1) = chase(p(0.0, 0.0), std::f64::consts::FRAC_PI_2, 30.0, -std::f64::consts::FRAC_PI_2);
    let (c2, e2, d2) = chase(e1.polar(d1, 60.0), std::f64::consts::FRAC_PI_2, 20.0, -std::f64::consts::FRAC_PI_4);
    let start2 = e1.polar(d1, 60.0);
    let d = data(
        "Two",
        vec![
            line(p(0.0, -100.0), p(0.0, 0.0)),
            c1,
            line(e1, start2),
            c2,
            line(e2, e2.polar(d2, 100.0)),
        ],
    );
    let r = rebuild_as_tangent(&d, &[]).expect("both corners rebuild");
    assert_eq!(r.corners.len(), 2);
    assert!(r.corners[0].shift >= r.corners[1].shift, "largest shift first");
    let mut indices: Vec<usize> = r.corners.iter().map(|c| c.index).collect();
    indices.sort_unstable();
    assert_eq!(indices, [0, 1], "indices stay in station order");
    close("largest shift", r.largest_shift, r.corners[0].shift, 1e-12);
}

#[test]
fn the_choices_index_is_station_order_not_report_order() {
    // Three corners, the first kinked, then two tangent ones: the report
    // sorts the kinked one first, but choices[0] still picks corner 0.
    let (c1, e1, d1) = chase(p(0.0, 0.0), std::f64::consts::FRAC_PI_2, 20.0, -std::f64::consts::FRAC_PI_4);
    let (c2, e2, d2) = chase(e1.polar(d1, 80.0), std::f64::consts::FRAC_PI_2, 30.0, -std::f64::consts::FRAC_PI_2);
    let (c3, e3, d3) = chase(e2.polar(d2, 80.0), std::f64::consts::FRAC_PI_2, 25.0, -std::f64::consts::FRAC_PI_3);
    let s2 = e1.polar(d1, 80.0);
    let s3 = e2.polar(d2, 80.0);
    let d = data(
        "Three",
        vec![
            line(p(0.0, -100.0), p(0.0, 0.0)),
            c1,
            line(e1, s2),
            c2,
            line(e2, s3),
            c3,
            line(e3, e3.polar(d3, 100.0)),
        ],
    );
    let r = rebuild_as_tangent(&d, &[BackToBack::TwoCurves, BackToBack::OneCurve, BackToBack::OneCurve])
        .expect("the choices rebuild");
    assert_eq!(r.corners.len(), 3);
    for c in &r.corners {
        let want = if c.index == 0 { BackToBack::TwoCurves } else { BackToBack::OneCurve };
        assert_eq!(c.choice, want, "corner {} follows choices[{}]", c.index, c.index);
    }
}

#[test]
fn a_spiral_is_refused() {
    let s = ElementData::Spiral(civil_engine::alignment::data::SpiralData {
        name: None,
        desc: None,
        sta_start: None,
        spi_type: None,
        rot: Rotation::Cw,
        start: p(0.0, 0.0),
        pi: p(10.0, 10.0),
        end: p(20.0, 20.0),
        length: 20.0,
        radius_start: f64::INFINITY,
        radius_end: 30.0,
        theta: None,
        total_x: None,
        total_y: None,
        tan_long: None,
        tan_short: None,
        dir_start: None,
        dir_end: None,
        constant: None,
        chord: None,
    });
    let d = data("Spiral", vec![line(p(0.0, -100.0), p(0.0, 0.0)), s, line(p(20.0, 20.0), p(20.0, 120.0))]);
    let e = rebuild_as_tangent(&d, &[]).expect_err("a spiral is not supported");
    assert!(e.to_string().contains("spiral"), "{e}");
}

#[test]
fn no_long_lines_is_refused() {
    let d = data("Short only", vec![line(p(0.0, 0.0), p(0.0, 2.0)), line(p(0.0, 2.0), p(0.0, 4.0))]);
    let e = rebuild_as_tangent(&d, &[]).expect_err("no reference lines");
    assert!(e.to_string().contains("no long lines"), "{e}");
}

#[test]
fn one_long_line_has_no_corner_to_rebuild() {
    let d = data("Straight", vec![line(p(0.0, 0.0), p(0.0, 100.0))]);
    let e = rebuild_as_tangent(&d, &[]).expect_err("a single tangent has no corner");
    assert!(e.to_string().contains("no tangent corner"), "{e}");
}

#[test]
fn long_lines_turned_from_each_other_split_into_references() {
    // Two long lines meet at 90° with no curve between them: a real corner,
    // not fragments of one tangent. The rebuild keeps the polyline as two
    // lines. Before the split, both were one stretch and the whole alignment
    // was refused.
    let d = data(
        "Polyline",
        vec![
            line(p(0.0, 0.0), p(0.0, 20.0)),
            line(p(0.0, 20.0), p(12.0, 20.0)),
            line(p(12.0, 20.0), p(30.0, 20.0)),
        ],
    );
    let r = rebuild_as_tangent(&d, &[]).expect("a polyline with a corner rebuilds");
    assert_eq!(r.corners.len(), 1, "one corner at (0, 20)");
    assert!(r.corners[0].old_radii.is_empty(), "no imported curve");
    assert!(r.largest_shift < 1e-9);
    let a = build(&r);
    assert_eq!(a.elements.len(), 2, "the two tangents, the second as long as its two pieces");
    match (&a.elements[0], &a.elements[1]) {
        (Element::Line(first), Element::Line(second)) => {
            close_point("first start", first.start, p(0.0, 0.0));
            close_point("first end", first.end, p(0.0, 20.0));
            close_point("second start", second.start, p(0.0, 20.0));
            close_point("second end", second.end, p(30.0, 20.0));
        }
        _ => panic!("two lines: {:?}", a.elements),
    }
}

#[test]
fn a_short_fragment_does_not_split_a_reference_stretch() {
    // The 1.5 m fragment at 45° between two long northward lines is absorbed:
    // the two long lines are one reference stretch, so the alignment has no
    // corner to rebuild (as on 11th Avenue's imported fragments).
    let d = data(
        "Fragments",
        vec![
            line(p(0.0, 0.0), p(0.0, 20.0)),
            line(p(0.0, 20.0), p(1.5, 21.5)),
            line(p(1.5, 21.5), p(1.5, 41.5)),
        ],
    );
    let e = rebuild_as_tangent(&d, &[]).expect_err("one stretch, no corner");
    assert!(e.to_string().contains("no tangent corner"), "{e}");
}

#[test]
#[ignore = "reads .local-test/11th-ave.xml; run explicitly with --ignored --nocapture"]
fn tangent_rebuild_11th_avenue_shifts() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.local-test/11th-ave.xml");
    let xml = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let file = civil_landxml::parse(&xml).expect("11th-ave.xml parses");
    println!(
        "\n{:<16} {:>3} {:>16} {:>16} {:>10} {:>20} {:>10} {:<10}",
        "alignment", "cor", "old radii", "one curve radii", "one shift", "kept curve radii", "keep shift", "choice"
    );
    // (alignment, corner, old radii, one radii, one shift, kept radii, kept shift)
    type Row = (String, usize, Vec<f64>, Option<Vec<f64>>, Option<f64>, Option<Vec<f64>>, Option<f64>);
    let mut actual: Vec<Row> = Vec::new();
    // (alignment, corners, elements in, elements out, length in, length out, largest shift)
    type Sum = (String, usize, usize, usize, f64, f64, f64);
    let mut actual_summary: Vec<Sum> = Vec::new();
    for alt in &file.alignments {
        let name = alt.name.clone().unwrap_or_else(|| "?".into());
        let a = match Alignment::new(alt) {
            Ok(a) => a,
            Err(e) => panic!("{name} does not build: {e}"),
        };
        if a.elements.iter().all(|e| matches!(e, Element::Line(_))) {
            continue;
        }
        let r = rebuild_as_tangent(alt, &[]).unwrap_or_else(|e| panic!("{name}: {e}"));
        let fmt = |v: &Option<Vec<f64>>| v.as_ref().map_or("-".to_owned(), |r| r.iter().map(|x| format!("{x:.3}")).collect::<Vec<_>>().join("/"));
        for c in &r.corners {
            let old: Vec<String> = c.old_radii.iter().map(|v| format!("{v:.3}")).collect();
            println!(
                "{name:<16} {:>3} {:>16} {:>16} {:>10} {:>20} {:>10} {:<10}{}",
                c.index + 1,
                old.join("/"),
                fmt(&c.one_curve_radii),
                c.shift_one_curve.map_or("-".to_owned(), |v| format!("{v:.4}")),
                fmt(&c.kept_curve_radii),
                c.shift_kept_curves.map_or("-".to_owned(), |v| format!("{v:.4}")),
                format!("{:?}", c.choice),
                c.note.as_deref().map_or(String::new(), |n| format!("  ({n})"))
            );
            actual.push((
                name.trim().to_owned(),
                c.index + 1,
                c.old_radii.clone(),
                c.one_curve_radii.clone(),
                c.shift_one_curve,
                c.kept_curve_radii.clone(),
                c.shift_kept_curves,
            ));
        }
        for w in r.corners.windows(2) {
            assert!(w[0].shift >= w[1].shift, "{name}: the report is sorted by shift, largest first");
        }
        let out = build(&r);
        actual_summary.push((name.trim().to_owned(), r.corners.len(), a.elements.len(), out.elements.len(), a.length, out.length, r.largest_shift));
        println!(
            "{name:<16} corners {}, elements {} -> {}, length {:.3} -> {:.3} m, largest shift {:.4} m",
            r.corners.len(), a.elements.len(), out.elements.len(), a.length, out.length, r.largest_shift
        );
    }
    println!("\ntotal corners: {}", actual.len());

    // The doc's A6 figures, hard-coded: one row per corner in report order.
    type ExpectedRow = (usize, &'static [f64], Option<&'static [f64]>, Option<f64>, Option<&'static [f64]>, Option<f64>);
    let expected: &[(&str, &[ExpectedRow])] = &[
        ("Cornwall", &[
            (1, &[90.000, 90.000], None, None, Some(&[90.000, 90.000]), Some(0.4321)),
        ]),
        ("L1000 - North", &[
            (1, &[6.030], Some(&[6.000]), Some(0.3657), Some(&[6.000]), Some(0.3657)),
            (2, &[9.000, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0806)),
            (4, &[9.000, 8.947], None, None, Some(&[9.000, 9.000]), Some(0.0711)),
            (3, &[6.000], Some(&[6.000]), Some(0.0010), Some(&[6.000]), Some(0.0010)),
        ]),
        ("L1000 - South", &[
            (1, &[15.014, 15.618, 9.000], Some(&[15.000]), Some(9.1246), Some(&[15.000, 15.618, 9.000]), Some(0.2104)),
            (2, &[9.015, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0824)),
            (4, &[9.000, 8.919], None, None, Some(&[9.000, 9.000]), Some(0.0056)),
            (3, &[6.000], Some(&[6.000]), Some(0.0001), Some(&[6.000]), Some(0.0001)),
        ]),
        ("L2000 - North", &[
            (1, &[8.340, 9.000], None, None, Some(&[8.340, 9.000]), Some(0.3514)),
            (2, &[6.000], Some(&[6.000]), Some(0.1395), Some(&[6.000]), Some(0.1395)),
            (5, &[5.994], Some(&[6.000]), Some(0.0359), Some(&[6.000]), Some(0.0359)),
            (4, &[9.000, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0035)),
            (3, &[9.000, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0026)),
        ]),
        ("L2000 - South", &[
            (4, &[6.020], Some(&[6.000]), Some(0.2952), Some(&[6.000]), Some(0.2952)),
            (1, &[6.000], Some(&[6.000]), Some(0.1408), Some(&[6.000]), Some(0.1408)),
            (5, &[9.000, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0114)),
            (3, &[9.000, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0006)),
            (2, &[9.000, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0005)),
        ]),
        ("L3000 - North", &[
            (4, &[6.000], Some(&[6.000]), Some(0.0395), Some(&[6.000]), Some(0.0395)),
            (3, &[9.000, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0005)),
            (2, &[9.000, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0000)),
            (1, &[6.000], Some(&[6.000]), Some(0.0000), Some(&[6.000]), Some(0.0000)),
        ]),
        ("L3000 - South", &[
            (6, &[9.000, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.1120)),
            (5, &[6.000], Some(&[6.000]), Some(0.0338), Some(&[6.000]), Some(0.0338)),
            (4, &[9.196, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0248)),
            (1, &[9.000, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0042)),
            (3, &[9.000, 8.999], None, None, Some(&[9.000, 9.000]), Some(0.0001)),
            (2, &[6.000], Some(&[6.000]), Some(0.0000), Some(&[6.000]), Some(0.0000)),
        ]),
        ("L4000 - North", &[
            (1, &[9.000, 8.983, 6.000], Some(&[6.000]), Some(10.8865), Some(&[9.000, 9.000, 6.000]), Some(1.5040)),
            (6, &[6.000], Some(&[6.000]), Some(0.1002), Some(&[6.000]), Some(0.1002)),
            (7, &[9.000, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0599)),
            (4, &[9.000, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0017)),
            (2, &[9.000, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0010)),
            (5, &[9.001, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0003)),
            (3, &[9.000, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0002)),
        ]),
        ("L4000 - South", &[
            (2, &[10.000, 50.000], Some(&[10.000]), Some(6.7432), Some(&[10.000, 50.000]), Some(0.0002)),
            (1, &[9.000, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.1302)),
            (4, &[6.000], Some(&[6.000]), Some(0.1054), Some(&[6.000]), Some(0.1054)),
            (3, &[8.998, 9.015], None, None, Some(&[9.000, 9.000]), Some(0.1000)),
        ]),
        ("L5000 - South", &[
            (1, &[9.000, 6.000], Some(&[6.000]), Some(8.3307), Some(&[9.000, 6.000]), Some(0.0038)),
            (3, &[9.043, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.2292)),
            (6, &[6.000], Some(&[6.000]), Some(0.1503), Some(&[6.000]), Some(0.1503)),
            (7, &[9.000, 9.120], None, None, Some(&[9.000, 9.000]), Some(0.0178)),
            (5, &[9.020, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0040)),
            (2, &[9.000, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0001)),
            (4, &[9.000, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0000)),
        ]),
        ("L6000 - North", &[
            (4, &[9.000, 9.000, 6.000], Some(&[6.000]), Some(12.0857), Some(&[9.000, 9.000, 6.000]), Some(3.2921)),
            (1, &[9.000, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.2804)),
            (2, &[5.999], Some(&[6.000]), Some(0.1191), Some(&[6.000]), Some(0.1191)),
            (5, &[9.000, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0802)),
            (3, &[9.000, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.0000)),
        ]),
        ("L6000 - South", &[
            (1, &[6.000, 9.000, 9.000], Some(&[6.000]), Some(12.1415), Some(&[6.000, 9.000, 9.000]), Some(3.3746)),
            (2, &[8.936, 8.861, 6.000], Some(&[6.000]), Some(12.0780), Some(&[9.000, 9.000, 6.000]), Some(3.1292)),
            (3, &[9.010, 8.987], None, None, Some(&[9.000, 9.000]), Some(0.1133)),
        ]),
        ("L7000 - North", &[
            (2, &[6.059], Some(&[6.000]), Some(0.7153), Some(&[6.000]), Some(0.7153)),
            (1, &[9.000, 9.026], None, None, Some(&[9.000, 9.000]), Some(0.3943)),
        ]),
        ("L7000 - South", &[
            (3, &[10.010], Some(&[10.000]), Some(0.9827), Some(&[10.000]), Some(0.9827)),
            (4, &[9.000, 9.271], None, None, Some(&[9.000, 9.271]), Some(0.3350)),
            (2, &[6.000], Some(&[6.000]), Some(0.1616), Some(&[6.000]), Some(0.1616)),
            (1, &[8.977, 9.000], None, None, Some(&[9.000, 9.000]), Some(0.1046)),
        ]),
    ];
    let expected_summary: &[(&str, usize, usize, usize, f64, f64, f64)] = &[
        ("Cornwall", 1, 4, 4, 75.000, 75.000, 0.4321),
        ("L1000 - North", 4, 12, 11, 131.997, 131.858, 0.3657),
        ("L1000 - South", 4, 13, 11, 139.162, 137.127, 9.1246),
        ("L2000 - North", 5, 17, 17, 146.479, 146.472, 0.3514),
        ("L2000 - South", 5, 17, 17, 146.498, 146.497, 0.2952),
        ("L3000 - North", 4, 20, 19, 141.235, 141.235, 0.0395),
        ("L3000 - South", 6, 19, 17, 153.528, 153.529, 0.1120),
        ("L4000 - North", 7, 24, 20, 369.041, 365.871, 10.8865),
        ("L4000 - South", 4, 15, 14, 151.537, 152.078, 6.7432),
        ("L5000 - South", 7, 21, 20, 250.641, 247.613, 8.3307),
        ("L6000 - North", 5, 22, 14, 180.595, 177.496, 12.0857),
        ("L6000 - South", 3, 17, 11, 152.340, 146.688, 12.1415),
        ("L7000 - North", 2, 12, 10, 145.207, 145.182, 0.7153),
        ("L7000 - South", 4, 12, 11, 156.955, 156.949, 0.9827),
    ];
    assert_eq!(actual_summary.len(), expected_summary.len(), "14 curved alignments");
    for (got, want) in actual_summary.iter().zip(expected_summary) {
        assert_eq!((got.0.as_str(), got.1, got.2, got.3), (want.0, want.1, want.2, want.3), "{}: corners and elements", want.0);
        close("length in", got.4, want.4, 1e-3);
        close("length out", got.5, want.5, 5e-2);
        close("largest shift", got.6, want.6, 1e-3);
    }
    let expected_rows: usize = expected.iter().map(|(_, rows)| rows.len()).sum();
    assert_eq!(actual.len(), expected_rows, "one row per corner");
    for (name, rows) in expected {
        for &(corner, old, one_r, one_shift, kept_r, kept_shift) in rows.iter() {
            let row = actual.iter().find(|r| r.0 == *name && r.1 == corner).unwrap_or_else(|| panic!("{name} corner {corner} is missing"));
            assert_eq!(row.2.len(), old.len(), "{name} corner {corner}: old radii count");
            for (got, want) in row.2.iter().zip(old) {
                close(&format!("{name} corner {corner}: old radius"), *got, *want, 5e-4);
            }
            let got_one: &[f64] = row.3.as_deref().unwrap_or(&[]);
            let want_one: &[f64] = one_r.unwrap_or(&[]);
            assert_eq!(row.3.is_some(), one_r.is_some(), "{name} corner {corner}: one-curve radii presence");
            for (got, want) in got_one.iter().zip(want_one) {
                close(&format!("{name} corner {corner}: one-curve radius"), *got, *want, 5e-4);
            }
            let got_kept: &[f64] = row.5.as_deref().unwrap_or(&[]);
            let want_kept: &[f64] = kept_r.unwrap_or(&[]);
            assert_eq!(row.5.is_some(), kept_r.is_some(), "{name} corner {corner}: kept radii presence");
            for (got, want) in got_kept.iter().zip(want_kept) {
                close(&format!("{name} corner {corner}: kept radius"), *got, *want, 5e-4);
            }
            match (row.4, one_shift) {
                (Some(got), Some(want)) => close(&format!("{name} corner {corner}: one shift"), got, want, 1e-3),
                (None, None) => {}
                _ => panic!("{name} corner {corner}: one-curve presence differs"),
            }
            match (row.6, kept_shift) {
                (Some(got), Some(want)) => close(&format!("{name} corner {corner}: kept shift"), got, want, 1e-3),
                (None, None) => {}
                _ => panic!("{name} corner {corner}: kept-curves presence differs"),
            }
        }
    }
}

/// Recursively copy a folder; the test runs on a copy so the user's project
/// is never written.
fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let src = e.path();
        let dst = to.join(e.file_name());
        if src.is_dir() {
            copy_tree(&src, &dst);
        } else {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
}

/// One alignment's rebuild outcome, as the table in
/// `docs/editor-window-step1.md` A7 shows it.
#[derive(Debug, PartialEq, Clone)]
struct Outcome {
    corners: usize,
    elements_in: usize,
    elements_out: usize,
    length_in: f64,
    length_out: f64,
    largest_shift: f64,
}

fn outcome(alt: &AlignmentData) -> Result<Outcome, String> {
    match rebuild_as_tangent(alt, &[]) {
        Ok(r) => {
            let out = Alignment::new(&r.data).map_err(|e| format!("rebuilt data does not build: {e}"))?;
            let before = Alignment::new(alt).map_err(|e| format!("imported data does not build: {e}"))?;
            Ok(Outcome {
                corners: r.corners.len(),
                elements_in: alt.coord_geom.len(),
                elements_out: out.elements.len(),
                length_in: before.length,
                length_out: out.length,
                largest_shift: r.largest_shift,
            })
        }
        Err(e) => Err(format!("refused: {e}")),
    }
}

/// What converting the alignment to PIs and back gives, for the doc table:
/// Rebuild as Tangent is only offered where the round trip is not exact.
fn trip_label(alt: &AlignmentData) -> String {
    use civil_engine::edit_session::{round_trip, RoundTrip};
    match round_trip(alt) {
        RoundTrip::Exact => "exact".into(),
        RoundTrip::Changes(changes) => format!("changes {}", changes.len()),
        RoundTrip::Refuses(e) => format!("refuses: {e}"),
    }
}

#[test]
#[ignore = "reads ~/CivilProjects/{TEST,AA} and tests/fixtures/sample.xml; run explicitly with --ignored --nocapture"]
fn tangent_rebuild_other_real_files() {
    use civil_engine::project::Project;
    use civil_engine::test_support::TempDir;

    let home = std::env::var_os("HOME").expect("HOME is set");
    let mut rows: Vec<(&str, String, String, Result<Outcome, String>)> = Vec::new();
    for project in ["TEST", "AA"] {
        let src = std::path::Path::new(&home).join("CivilProjects").join(project);
        let dir = TempDir::new(&format!("tangent-rebuild-{project}"));
        let copy = dir.join(project);
        // A fresh copy: the user's project is only read, never written.
        copy_tree(&src, &copy);
        let p = Project::new(project, &copy);
        for alt in p.alignments() {
            let name = alt.name.clone().unwrap_or_else(|| "?".into());
            rows.push((project, name, trip_label(&alt), outcome(&alt)));
        }
    }
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/sample.xml");
    let xml = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let file = civil_landxml::parse(&xml).expect("sample.xml parses");
    for alt in &file.alignments {
        let name = alt.name.clone().unwrap_or_else(|| "?".into());
        rows.push(("sample.xml", name, trip_label(alt), outcome(alt)));
    }
    println!("\n{:<10} {:<14} {:<8} result", "file", "alignment", "round trip");
    for (source, name, trip, result) in &rows {
        match result {
            Ok(o) => println!(
                "{source:<10} {name:<14} {trip:<8} built: {} corners, {} -> {} elements, length {:.3} -> {:.3} m, largest shift {:.4} m",
                o.corners, o.elements_in, o.elements_out, o.length_in, o.length_out, o.largest_shift
            ),
            Err(e) => println!("{source:<10} {name:<14} {trip:<8} {e}"),
        }
    }

    let ok = |corners, elements_in, elements_out, length_in, length_out, largest_shift| {
        Ok(Outcome { corners, elements_in, elements_out, length_in, length_out, largest_shift })
    };
    let no_corner = Err("refused: The alignment has no tangent corner to rebuild".to_owned());
    let spiral = Err("refused: Element 2 is a spiral: a tangent rebuild does not support spirals yet".to_owned());
    let expected: &[(&str, &str, &str, Result<Outcome, String>)] = &[
        ("TEST", "Alignment 1", "exact", ok(2, 6, 5, 34.521746, 34.222683, 0.0)),
        ("TEST", "Alignment 2", "exact", ok(2, 5, 5, 45.095257, 45.095257, 0.0)),
        ("TEST", "Alignment 3", "exact", ok(3, 4, 4, 162.698833, 162.698833, 0.0)),
        ("TEST", "Alignment 4", "exact", no_corner.clone()),
        ("TEST", "Alignment 5", "exact", no_corner.clone()),
        ("TEST", "Alignment 6", "exact", no_corner.clone()),
        ("TEST", "Main Road", "exact", ok(1, 3, 3, 409.626340, 409.626340, 0.0)),
        ("TEST", "Ramp A", "exact", no_corner.clone()),
        ("TEST", "www", "exact", no_corner.clone()),
        ("AA", "Alignment 1", "exact", no_corner.clone()),
        ("sample.xml", "Main Road", "exact", ok(1, 3, 3, 409.626340, 409.626340, 0.0)),
        ("sample.xml", "Ramp A", "exact", no_corner.clone()),
        ("sample.xml", "Spiral Road", "exact", spiral.clone()),
        ("sample.xml", "Bloss Road", "refuses: Element 2 is a spiral without a curve after it", spiral.clone()),
    ];
    assert_eq!(rows.len(), expected.len(), "one row per alignment");
    for ((source, name, trip, got), (want_source, want_name, want_trip, want)) in rows.iter().zip(expected) {
        assert_eq!((*source, name.as_str()), (*want_source, *want_name), "row order");
        assert_eq!(trip, want_trip, "{source} {name}: round trip");
        match (got, want) {
            (Ok(got), Ok(want)) => {
                assert_eq!(
                    (got.corners, got.elements_in, got.elements_out),
                    (want.corners, want.elements_in, want.elements_out),
                    "{source} {name}: corners and elements"
                );
                close(&format!("{source} {name}: length in"), got.length_in, want.length_in, 1e-6);
                close(&format!("{source} {name}: length out"), got.length_out, want.length_out, 1e-6);
                close(&format!("{source} {name}: largest shift"), got.largest_shift, want.largest_shift, 1e-6);
            }
            (Err(got), Err(want)) => assert_eq!(got, want, "{source} {name}: refusal"),
            _ => panic!("{source} {name}: built/refused differs: {got:?} vs {want:?}"),
        }
    }
}
