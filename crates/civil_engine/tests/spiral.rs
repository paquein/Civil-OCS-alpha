//! Spiral checks that don't rely on Road (its spiral code has known bugs,
//! see spiral.rs): smooth joins, curvature, textbook clothoid values, and a
//! compound spiral walked both ways.

use civil_engine::alignment::{Alignment, AlignmentData, Element, ElementData, Rotation, Spiral, SpiralData};
use civil_engine::Point;
use serde_json::Value;

fn golden(name: &str) -> Alignment {
    let path = format!("{}/tests/golden/{name}.json", env!("CARGO_MANIFEST_DIR"));
    let g: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    Alignment::new(&serde_json::from_value::<AlignmentData>(g["input"].clone()).unwrap()).unwrap()
}

fn spiral(d: SpiralData) -> Spiral {
    let a = Alignment::new(&AlignmentData { coord_geom: vec![ElementData::Spiral(d)], ..Default::default() }).unwrap();
    match &a.elements[0] {
        Element::Spiral(s) => s.clone(),
        _ => unreachable!(),
    }
}

fn data(start: Point, pi: Point, end: Point, length: f64, r1: f64, r2: f64, rot: Rotation) -> SpiralData {
    SpiralData {
        name: None, desc: None, sta_start: None, spi_type: None, rot, start, pi, end, length,
        radius_start: r1, radius_end: r2, theta: None, total_x: None, total_y: None, tan_long: None,
        tan_short: None, dir_start: None, dir_end: None, constant: None, chord: None,
    }
}

/// Curvature at `s` from the change of direction, signed by rotation (cw +).
fn curvature(sp: &Spiral, s: f64) -> f64 {
    let h = 1e-3;
    let (a, b) = ((s - h).max(0.0), (s + h).min(sp.length));
    (sp.direction_at(b) - sp.direction_at(a)) / (b - a)
}

#[test]
fn spiral_curve_spiral_joins_smoothly() {
    for name in ["scs_cw", "scs_ccw_two"] {
        let a = golden(name);
        for w in a.elements.windows(2) {
            let end = w[0].point_at(w[0].length()).unwrap();
            assert!(end.distance(w[1].start()) < 1e-6, "{name}: gap {}", end.distance(w[1].start()));
            let dir = |e: &Element, s: f64| {
                let (_, n) = e.orthogonal(s, civil_engine::alignment::Side::Right).unwrap();
                n.e.atan2(n.n)
            };
            let turn = (dir(&w[0], w[0].length()) - dir(&w[1], 0.0)).rem_euclid(std::f64::consts::TAU);
            assert!(turn.min(std::f64::consts::TAU - turn) < 1e-6, "{name}: kink {turn}");
        }
        for e in &a.elements {
            if let Element::Spiral(sp) = e {
                let (k0, k1) = (curvature(sp, 0.0).abs(), curvature(sp, sp.length).abs());
                let want = |r: f64| if r.is_infinite() { 0.0 } else { 1.0 / r };
                assert!((k0 - want(sp.radius_start)).abs() < 1e-4, "{name}: k0 {k0}");
                assert!((k1 - want(sp.radius_end)).abs() < 1e-4, "{name}: k1 {k1}");
            }
        }
    }
}

#[test]
fn textbook_clothoid_values() {
    // Entry spiral L = 60, R = 200 heading north from the origin.
    let sp = spiral(data(Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(0.0, 0.0), 60.0, f64::INFINITY, 200.0, Rotation::Cw));
    let (l, t): (f64, f64) = (60.0, 60.0 / 400.0);
    let x = l * (1.0 - t.powi(2) / 10.0 + t.powi(4) / 216.0 - t.powi(6) / 9360.0);
    let y = l * (t / 3.0 - t.powi(3) / 42.0 + t.powi(5) / 1320.0);
    assert!((sp.theta - t).abs() < 1e-12);
    assert!((sp.total_x - x).abs() < 1e-8, "{} vs {x}", sp.total_x);
    assert!((sp.total_y - y).abs() < 1e-8, "{} vs {y}", sp.total_y);
    assert!((sp.tan_long - (x - y / t.tan())).abs() < 1e-8);
    assert!((sp.tan_short - y / t.sin()).abs() < 1e-8);
    assert!((sp.chord - x.hypot(y)).abs() < 1e-8);
    // Cw in the (N, E) frame turns towards +E.
    assert!(sp.point_at(60.0).unwrap().e > 0.0);
    assert!((sp.direction_at(60.0) - t).abs() < 1e-12);
    // Projection of a point square to the spiral at s = 25, 4 m off.
    let (p, n) = sp.orthogonal(25.0, civil_engine::alignment::Side::Left).unwrap();
    let q = Point::new(p.n + 4.0 * n.n, p.e + 4.0 * n.e);
    assert!((sp.project(q).unwrap() - 25.0).abs() < 1e-7);
    assert!(sp.project(Point::new(-5.0, 0.0)).is_none());
}

#[test]
fn compound_spiral_both_ways() {
    // R 400 → 200, cw, 50 m. Its end point comes from the spiral itself.
    let (r1, r2, len) = (400.0, 200.0, 50.0);
    let o = Point::new(1000.0, 500.0);
    let probe = spiral(data(o, Point::new(1010.0, 500.0), o, len, r1, r2, Rotation::Cw));
    let end = probe.point_at(len).unwrap();
    let fwd = spiral(data(o, Point::new(1010.0, 500.0), end, len, r1, r2, Rotation::Cw));
    let want_theta = len / 2.0 * (1.0 / r1 + 1.0 / r2);
    assert!((fwd.theta - want_theta).abs() < 1e-12);
    assert!((fwd.direction_at(len) - fwd.direction_at(0.0) - want_theta).abs() < 1e-9);
    assert!((curvature(&fwd, 0.0) - 1.0 / r1).abs() < 1e-5);
    assert!((curvature(&fwd, len) - 1.0 / r2).abs() < 1e-5);

    // The same piece walked backwards: radius grows, rotation flips.
    let back_dir = fwd.direction_at(len) + std::f64::consts::PI;
    let back = spiral(data(end, end.polar(back_dir, 10.0), o, len, r2, r1, Rotation::Ccw));
    for i in 0..=10 {
        let s = len * i as f64 / 10.0;
        let d = back.point_at(s).unwrap().distance(fwd.point_at(len - s).unwrap());
        assert!(d < 1e-6, "s={s}: {d}");
    }
    assert!((curvature(&back, 0.0) + 1.0 / r2).abs() < 1e-5);
}

#[test]
fn infinite_radius_json() {
    let d = data(Point::new(0.0, 0.0), Point::new(1.0, 0.0), Point::new(0.0, 0.0), 30.0, f64::INFINITY, 100.0, Rotation::Ccw);
    let text = serde_json::to_string(&ElementData::Spiral(d.clone())).unwrap();
    assert!(text.contains(r#""radiusStart":"INF""#), "{text}");
    let back: ElementData = serde_json::from_str(&text).unwrap();
    assert_eq!(back, ElementData::Spiral(d));
}

/// Panels of 2 m over a billion kilometres are 5e11 panels: the loop never
/// finished. The panel count is capped; a flat heading still integrates to
/// its length.
#[test]
fn integrating_a_huge_length_takes_a_capped_number_of_panels() {
    let l = 1e12;
    let (x, y) = civil_engine::alignment::integrate_heading(l, |_| 0.0);
    assert!((x - l).abs() < 1e-3 * l && y.abs() < 1e-3, "{x} {y}");
}
