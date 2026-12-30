// SPDX-License-Identifier: GPL-3.0-or-later
//! A chain of layout entities built into an alignment: hand-made chains of
//! every entity kind, saved and loaded through the project, and the joins
//! checked for gaps and tangent breaks (also at UTM coordinates).

mod common;

use civil_engine::alignment::data::{AlignmentData, ElementData, Rotation};
use civil_engine::alignment::layout_entities::*;
use civil_engine::alignment::{Alignment, Element};
use civil_engine::Point;

/// Easting x, northing y, moved by (de, dn).
fn p(x: f64, y: f64, off: (f64, f64)) -> Point {
    Point::new(y + off.1, x + off.0)
}

const LOCAL: (f64, f64) = (0.0, 0.0);
const UTM: (f64, f64) = (512_345.678, 4_512_345.123);

/// Save, load, and build the loaded data: same data, same elements.
fn roundtrip(tag: &str, data: &AlignmentData) -> Alignment {
    let pr = common::temp(tag);
    pr.save_alignment(data).unwrap();
    let loaded = pr.alignment(data.name.as_deref().unwrap()).unwrap();
    // The project's JSON can differ from memory in the last digit.
    let (a, b) = (Alignment::new(data).unwrap(), Alignment::new(&loaded).unwrap());
    assert_eq!(a.elements.len(), b.elements.len());
    assert_eq!(loaded.coord_geom.len(), data.coord_geom.len());
    for (x, y) in a.elements.iter().zip(&b.elements) {
        assert_eq!(x.type_name(), y.type_name());
        assert!(x.start().distance(y.start()) < 1e-9 && x.end().distance(y.end()) < 1e-9);
        assert!((x.length() - y.length()).abs() < 1e-9);
    }
    assert_eq!(loaded.sta_start, data.sta_start);
    b
}

/// The elements run end to start within a millimetre and the stations add up.
fn contiguous(a: &Alignment, sta_start: f64) {
    let mut sta = sta_start;
    for w in a.elements.windows(2) {
        assert!(w[0].end().distance(w[1].start()) < 1e-3, "{:?} / {:?}", w[0].end(), w[1].start());
    }
    for e in &a.elements {
        assert!((e.sta_start() - sta).abs() < 1e-6, "{} vs {sta}", e.sta_start());
        sta += e.length();
    }
}

/// Spirals reach their stored end at their length.
fn spirals_close(a: &Alignment) {
    for e in &a.elements {
        if let Element::Spiral(s) = e {
            let q = s.point_at(s.length).unwrap();
            assert!(q.distance(s.end) < 1e-3, "spiral end {:?} vs {:?}", q, s.end);
        }
    }
}

fn kinds(a: &Alignment) -> Vec<&'static str> {
    a.elements.iter().map(Element::type_name).collect()
}

fn left_normal_dir(c: &LayoutCurve, at: Point) -> (f64, f64) {
    let (rx, ry) = (at.e - c.center.e, at.n - c.center.n);
    let l = rx.hypot(ry);
    match c.turn {
        Rotation::Ccw => (-ry / l, rx / l),
        Rotation::Cw => (ry / l, -rx / l),
    }
}

#[test]
fn line_free_curve_line() {
    for (tag, off) in [("lcl", LOCAL), ("lcl_utm", UTM)] {
        let a = fixed_line(p(0.0, 0.0, off), p(300.0, 0.0, off)).unwrap();
        let b = fixed_line(p(300.0, 0.0, off), p(500.0, 250.0, off)).unwrap();
        let c = free_curve(&a, &b, 150.0, Rotation::Ccw).unwrap();
        let data = alignment_from_chain("A", 1000.0, &[a.into(), c.into(), b.into()]).unwrap();
        assert_eq!(data.sta_start, Some(1000.0));
        let al = roundtrip(tag, &data);
        assert_eq!(kinds(&al), ["Line", "Curve", "Line"]);
        contiguous(&al, 1000.0);
        // The lines were trimmed to the tangent points.
        assert!(al.elements[0].end().distance(c.start) < 1e-6);
        assert!(al.elements[2].start().distance(c.end) < 1e-6);
        assert!(al.elements[0].length() < 300.0);
        assert!((al.elements[1].length() - c.length()).abs() < 1e-6);
    }
}

#[test]
fn floating_curve_then_line() {
    for off in [LOCAL, UTM] {
        let a = fixed_line(p(0.0, 0.0, off), p(200.0, 0.0, off)).unwrap();
        let c = floating_curve(&a, p(300.0, 60.0, off), FloatRadius::Auto).unwrap();
        let d = left_normal_dir(&c, c.end);
        let b = fixed_line(c.end, Point::new(c.end.n + 100.0 * d.1, c.end.e + 100.0 * d.0)).unwrap();
        let data = alignment_from_chain("F", 0.0, &[a.into(), c.into(), b.into()]).unwrap();
        let al = roundtrip("float", &data);
        assert_eq!(kinds(&al), ["Line", "Curve", "Line"]);
        contiguous(&al, 0.0);
    }
}

#[test]
fn free_scs_between_lines_and_beside_an_arc() {
    for off in [LOCAL, UTM] {
        let a = fixed_line(p(0.0, 0.0, off), p(300.0, 0.0, off)).unwrap();
        let b = fixed_line(p(300.0, 0.0, off), p(500.0, 250.0, off)).unwrap();
        let s = free_scs(&a, &b, 250.0, 80.0, 60.0, Rotation::Ccw).unwrap();
        let data = alignment_from_chain("S", 50.0, &[a.into(), s.into(), b.into()]).unwrap();
        let al = roundtrip("scs", &data);
        assert_eq!(kinds(&al), ["Line", "Spiral", "Curve", "Spiral", "Line"]);
        contiguous(&al, 50.0);
        spirals_close(&al);
        assert!((al.elements[1].length() - 80.0).abs() < 1e-9);
        assert!((al.elements[3].length() - 60.0).abs() < 1e-9);

        // A spiral beside an arc of the same turn is a compound spiral.
        let (c, r) = (p(400.0, -300.0, off), 400.0);
        let at = |deg: f64| Point::new(c.n + r * deg.to_radians().sin(), c.e + r * deg.to_radians().cos());
        let arc = arc_entity(c, r, Rotation::Cw, at(60.0), at(-30.0)).unwrap();
        let line = fixed_line(p(0.0, 0.0, off), p(300.0, 0.0, off)).unwrap();
        let s2 = free_scs(&line, &arc, 250.0, 60.0, 60.0, Rotation::Cw).unwrap();
        let data = alignment_from_chain("S2", 0.0, &[line.into(), s2.into(), arc.into()]).unwrap();
        let al = roundtrip("scs2", &data);
        assert_eq!(kinds(&al), ["Line", "Spiral", "Curve", "Spiral", "Curve"]);
        contiguous(&al, 0.0);
        spirals_close(&al);
        let ElementData::Spiral(sp) = &data.coord_geom[3] else { panic!() };
        assert!((sp.radius_start - 250.0).abs() < 1e-9 && (sp.radius_end - 400.0).abs() < 1e-9);
    }
}

#[test]
fn best_fit_line_and_arc() {
    for off in [LOCAL, UTM] {
        // Points near the x axis, then a curve to a fixed line.
        let pts: Vec<Point> = (0..6).map(|i| p(i as f64 * 50.0, [0.01, -0.02, 0.0, 0.015, -0.01, 0.0][i], off)).collect();
        let fl = best_fit_line(&pts).unwrap();
        let b = fixed_line(p(300.0, 0.0, off), p(500.0, 250.0, off)).unwrap();
        let c = free_curve(&fl.entity, &b, 150.0, Rotation::Ccw).unwrap();
        let data = alignment_from_chain("B", 0.0, &[fl.into(), c.into(), b.into()]).unwrap();
        let al = roundtrip("bfl", &data);
        assert_eq!(kinds(&al), ["Line", "Curve", "Line"]);
        contiguous(&al, 0.0);

        // A fitted arc at the end, joined by a free curve.
        let line = fixed_line(p(0.0, 0.0, off), p(300.0, 0.0, off)).unwrap();
        let on = |deg: f64| p(400.0 + 400.0 * deg.to_radians().cos(), -300.0 + 400.0 * deg.to_radians().sin(), off);
        let apts: Vec<Point> = (0..8).map(|i| on(60.0 - i as f64 * 10.0)).collect();
        let fa = best_fit_arc(&apts, Rotation::Cw).unwrap();
        let c2 = free_curve(&line, &fa.entity, 120.0, Rotation::Cw).unwrap();
        let data = alignment_from_chain("B2", 0.0, &[line.into(), c2.into(), fa.into()]).unwrap();
        let al = roundtrip("bfa", &data);
        assert_eq!(kinds(&al), ["Line", "Curve", "Curve"]);
        contiguous(&al, 0.0);
    }
}

#[test]
fn a_gap_is_refused_with_its_size() {
    let a = fixed_line(p(0.0, 0.0, LOCAL), p(300.0, 0.0, LOCAL)).unwrap();
    let b = fixed_line(p(300.0, 0.0, LOCAL), p(500.0, 250.0, LOCAL)).unwrap();
    let c = free_curve(&a, &b, 150.0, Rotation::Ccw).unwrap();
    // A second line that starts 5 cm from where the curve ends.
    let d = fixed_line(Point::new(c.end.n + 0.05, c.end.e), Point::new(c.end.n + 100.0, c.end.e + 100.0)).unwrap();
    let e = alignment_from_chain("G", 0.0, &[a.into(), c.into(), d.into()]).unwrap_err().0;
    assert!(e.contains("off it") || e.contains("gap"), "{e}");
    // Two separate lines with a gap between them.
    let l1 = fixed_line(p(0.0, 0.0, LOCAL), p(100.0, 0.0, LOCAL)).unwrap();
    let l2 = fixed_line(p(100.5, 0.0, LOCAL), p(200.0, 0.0, LOCAL)).unwrap();
    let e = alignment_from_chain("G", 0.0, &[l1.into(), l2.into()]).unwrap_err().0;
    assert!(e.contains("gap between piece 1 (line) and piece 2 (line)") && e.contains("0.5000 m"), "{e}");
}

#[test]
fn a_tangent_break_is_refused_with_its_size() {
    let l1 = fixed_line(p(0.0, 0.0, UTM), p(100.0, 0.0, UTM)).unwrap();
    let l2 = fixed_line(p(100.0, 0.0, UTM), p(200.0, 10.0, UTM)).unwrap();
    let e = alignment_from_chain("T", 0.0, &[l1.into(), l2.into()]).unwrap_err().0;
    assert!(e.contains("tangent break between piece 1 (line) and piece 2 (line)") && e.contains("5.7106 degrees"), "{e}");
    // Collinear lines meeting at a point are accepted.
    let l3 = fixed_line(p(100.0, 0.0, UTM), p(200.0, 0.0, UTM)).unwrap();
    assert!(alignment_from_chain("T", 0.0, &[l1.into(), l3.into()]).is_ok());
}

#[test]
fn a_reverse_spiral_and_other_bad_chains_are_refused() {
    assert!(alignment_from_chain("E", 0.0, &[]).unwrap_err().0.contains("empty"));
    // Curve opposite to the arc entity: the spiral would cross zero curvature.
    let arc = arc_entity(p(0.0, 100.0, LOCAL), 100.0, Rotation::Cw, p(0.0, 0.0, LOCAL), p(100.0, 100.0, LOCAL)).unwrap();
    let line = fixed_line(p(300.0, 100.0, LOCAL), p(300.0, 400.0, LOCAL)).unwrap();
    let s = free_scs(&arc, &line, 150.0, 40.0, 40.0, Rotation::Ccw).expect("the geometry of this case solves");
    let e = alignment_from_chain("R", 0.0, &[arc.into(), s.into(), line.into()]).unwrap_err().0;
    assert!(e.contains("reverse spiral"), "{e}");
    // A curve that leaves no length for the line between two curves.
    let a = fixed_line(p(0.0, 0.0, LOCAL), p(300.0, 0.0, LOCAL)).unwrap();
    let b = fixed_line(p(300.0, 0.0, LOCAL), p(500.0, 250.0, LOCAL)).unwrap();
    let c = free_curve(&a, &b, 150.0, Rotation::Ccw).unwrap();
    let e = alignment_from_chain("N", f64::NAN, &[a.into(), c.into(), b.into()]).unwrap_err().0;
    assert!(e.contains("start station"), "{e}");
}
