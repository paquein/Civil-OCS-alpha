// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bloss, cosine, sine and biquadratic spirals: no oracle in Road (it draws
//! them all as clothoids), so they are checked against their definitions.

use civil_engine::alignment::data::{ElementData, Rotation, SpiralData};
use civil_engine::alignment::{integrate_heading, Alignment, AlignmentData, Element, SpiralKind};
use civil_engine::Point;

fn spiral(kind: &str, r1: f64, r2: f64, rot: Rotation) -> civil_engine::Result<Alignment> {
    let d = SpiralData {
        name: None,
        desc: None,
        sta_start: Some(0.0),
        spi_type: Some(kind.into()),
        rot,
        start: Point::new(0.0, 0.0),
        pi: Point::new(0.0, 100.0),
        end: Point::new(5.0, 80.0),
        length: 80.0,
        radius_start: r1,
        radius_end: r2,
        theta: None,
        total_x: None,
        total_y: None,
        tan_long: None,
        tan_short: None,
        dir_start: None,
        dir_end: None,
        constant: None,
        chord: None,
    };
    Alignment::new(&AlignmentData { name: Some(kind.into()), sta_start: Some(0.0), coord_geom: vec![ElementData::Spiral(d)], ..Default::default() })
}

fn element(a: &Alignment) -> &civil_engine::alignment::Spiral {
    match &a.elements[0] {
        Element::Spiral(s) => s,
        _ => unreachable!(),
    }
}

#[test]
fn integrator_matches_fresnel() {
    let a = spiral("clothoid", f64::INFINITY, 200.0, Rotation::Cw).unwrap();
    let s = element(&a);
    for l in [5.0, 33.3, 80.0] {
        let (x, y) = integrate_heading(l, |u| u * u / (2.0 * 200.0 * 80.0));
        // The spiral starts heading east (azimuth 90°) and turns clockwise:
        // local x is east, local y south.
        let p = s.point_at(l).unwrap();
        assert!((p.e - x).abs() < 1e-9 && (-p.n - y).abs() < 1e-9, "{l}: {p:?} vs ({x}, {y})");
    }
}

#[test]
fn each_kind_follows_its_curvature_law() {
    let r = 200.0;
    for name in ["clothoid", "bloss", "cosine", "sine", "biquadratic"] {
        let kind = SpiralKind::parse(name).unwrap();
        assert!((kind.turn(1.0) - 0.5).abs() < 1e-12, "{name} turns L/2R");
        for (r1, r2, rot) in [(f64::INFINITY, r, Rotation::Cw), (f64::INFINITY, r, Rotation::Ccw), (r, f64::INFINITY, Rotation::Cw)] {
            let a = spiral(name, r1, r2, rot).unwrap();
            let s = element(&a);
            let entry = r1.is_infinite();
            let sign = if matches!(rot, Rotation::Cw) { 1.0 } else { -1.0 };
            // Total turn L/2R.
            assert!(((s.direction_at(80.0) - s.direction_at(0.0)) - sign * 80.0 / (2.0 * r)).abs() < 1e-9, "{name}");
            // Curvature (heading derivative) is f(t)/R, t from the flat end.
            for t in [0.1, 0.3, 0.5, 0.7, 0.95] {
                let sta = 80.0 * t;
                let h = 1e-4;
                let k = (s.direction_at(sta + h) - s.direction_at(sta - h)) / (2.0 * h) * sign;
                let flat_t = if entry { t } else { 1.0 - t };
                assert!((k - kind.curvature(flat_t) / r).abs() < 1e-7, "{name} entry={entry} t={t}: {k}");
            }
            // Positions are the integral of the heading.
            let steps = 4000;
            let mut p = s.point_at(0.0).unwrap();
            for i in 0..steps {
                let (u0, u1) = (80.0 * i as f64 / steps as f64, 80.0 * (i + 1) as f64 / steps as f64);
                let d = s.direction_at((u0 + u1) / 2.0);
                p = Point::new(p.n + d.cos() * (u1 - u0), p.e + d.sin() * (u1 - u0));
            }
            let end = s.point_at(80.0).unwrap();
            assert!(p.distance(end) < 1e-5, "{name} entry={entry}: {p:?} vs {end:?}");
        }
    }
}

#[test]
fn shapes_differ_and_errors() {
    let end = |k: &str| element(&spiral(k, f64::INFINITY, 200.0, Rotation::Cw).unwrap()).point_at(80.0).unwrap();
    // Same turn, different offsets from the tangent: bloss and the others
    // stay closer to it than the clothoid.
    let (c, b) = (end("clothoid"), end("bloss"));
    assert!(b.n.abs() < c.n.abs() && c.distance(b) > 0.1);
    assert!(spiral("bloss", 300.0, 200.0, Rotation::Cw).is_err());
    assert!(spiral("cubic", f64::INFINITY, 200.0, Rotation::Cw).is_err());
    assert!(spiral("clothoid", 300.0, 200.0, Rotation::Cw).is_ok());
}
