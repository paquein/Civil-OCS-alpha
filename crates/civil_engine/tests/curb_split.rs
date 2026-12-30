// SPDX-License-Identifier: GPL-3.0-or-later
//! Curb returns, split and join (Civil 3D's; Road has none of them).

use civil_engine::alignment::build::{curb_return, from_pis, join_alignments, split_alignment, Pi};
use civil_engine::alignment::{Alignment, AlignmentData, AlignmentKind, DesignSpeed, Element};
use civil_engine::Point;
use std::f64::consts::FRAC_PI_2;

fn al(name: &str, pis: &[(f64, f64, Option<f64>)]) -> AlignmentData {
    let pis: Vec<Pi> = pis.iter().map(|&(n, e, r)| Pi::new(Point::new(n, e), r)).collect();
    AlignmentData { name: Some(name.into()), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }
}

fn build(d: &AlignmentData) -> Alignment {
    Alignment::new(d).unwrap()
}

#[test]
fn curb_return_between_perpendicular_streets() {
    // A runs east along n = 0, B north along e = 0; they cross at the origin.
    let a = build(&al("A", &[(0.0, -100.0, None), (0.0, 100.0, None)]));
    let b = build(&al("B", &[(-100.0, 0.0, None), (100.0, 0.0, None)]));
    // North-east corner: curb lines n = 5 and e = 4, radius 10: centre (15, 14).
    let c = curb_return(&a, &b, 5.0, 4.0, 10.0, Point::new(30.0, 30.0)).unwrap();
    assert!(c.center.distance(Point::new(15.0, 14.0)) < 1e-9, "{:?}", c.center);
    assert!(c.ta.distance(Point::new(5.0, 14.0)) < 1e-9 && c.tb.distance(Point::new(15.0, 4.0)) < 1e-9);
    assert!((c.sta_a - 114.0).abs() < 1e-9 && (c.sta_b - 115.0).abs() < 1e-9);
    assert!((c.delta - FRAC_PI_2).abs() < 1e-9);
    let r = build(&AlignmentData { coord_geom: c.geom.clone(), ..Default::default() });
    assert!((r.length - 5.0 * std::f64::consts::PI).abs() < 1e-9, "a quarter circle of radius 10");
    // The south-west corner gives the mirror image.
    let c = curb_return(&a, &b, 5.0, 4.0, 10.0, Point::new(-30.0, -30.0)).unwrap();
    assert!(c.center.distance(Point::new(-15.0, -14.0)) < 1e-9, "{:?}", c.center);
}

#[test]
fn curb_return_on_a_curved_street() {
    // A curves (R 150 at its middle PI); B is straight across it.
    let a = build(&al("A", &[(0.0, -300.0, None), (0.0, 0.0, Some(150.0)), (300.0, 200.0, None)]));
    let b = build(&al("B", &[(-200.0, 60.0, None), (200.0, 60.0, None)]));
    let corner = Point::new(-30.0, 90.0);
    let c = curb_return(&a, &b, 6.0, 5.0, 12.0, corner).unwrap();
    // The centre is exactly off + R from both, on the corner's side.
    let (_, oa) = a.station_offset(c.center).unwrap();
    let (_, ob) = b.station_offset(c.center).unwrap();
    let (_, qa) = a.station_offset(corner).unwrap();
    let (_, qb) = b.station_offset(corner).unwrap();
    assert!((oa.abs() - 18.0).abs() < 1e-8 && (ob.abs() - 17.0).abs() < 1e-8, "{oa} {ob}");
    assert!(oa.signum() == qa.signum() && ob.signum() == qb.signum());
    // Tangent points: on the curb lines, R from the centre.
    for (t, x, off) in [(c.ta, &a, 6.0), (c.tb, &b, 5.0)] {
        assert!((t.distance(c.center) - 12.0).abs() < 1e-8);
        let (_, o) = x.station_offset(t).unwrap();
        assert!((o.abs() - off).abs() < 1e-8, "{o}");
    }
    let r = build(&AlignmentData { coord_geom: c.geom, ..Default::default() });
    assert!(matches!(r.elements[0], Element::Curve(_)));
}

#[test]
fn curb_return_refusals() {
    let a = build(&al("A", &[(0.0, -100.0, None), (0.0, 100.0, None)]));
    let b = build(&al("B", &[(-100.0, 0.0, None), (100.0, 0.0, None)]));
    let near_end = build(&al("C", &[(-100.0, 0.0, None), (8.0, 0.0, None)]));
    let parallel = build(&al("D", &[(30.0, -100.0, None), (30.0, 100.0, None)]));
    let q = Point::new(3.0, 3.0);
    assert!(curb_return(&a, &parallel, 5.0, 5.0, 10.0, Point::new(10.0, 0.0)).unwrap_err().0.contains("don't meet"));
    let e = curb_return(&a, &near_end, 5.0, 4.0, 10.0, q).unwrap_err().0;
    assert!(e.contains("doesn't fit") || e.contains("don't meet") || e.contains("off the end"), "{e}");
    assert!(curb_return(&a, &b, 5.0, 4.0, 10.0, Point::new(0.0, 50.0)).unwrap_err().0.contains("on alignment A"));
    assert!(curb_return(&a, &b, 5.0, 4.0, 0.0, q).is_err());
    assert!(curb_return(&a, &b, -1.0, 4.0, 10.0, q).is_err());
}

#[test]
fn split_on_a_tangent_and_a_curve() {
    let mut d = al("Main", &[(0.0, 0.0, None), (0.0, 300.0, Some(200.0)), (300.0, 500.0, None)]);
    d.sta_start = Some(1000.0);
    d.kind = Some(AlignmentKind::Rail);
    d.design_speeds = vec![DesignSpeed { station: 1000.0, speed_kmh: 60.0 }, DesignSpeed { station: 1250.0, speed_kmh: 80.0 }];
    let whole = build(&d);
    for sta in [1100.0, 1250.0] {
        let (one, two) = split_alignment(&d, sta).unwrap();
        let (x, y) = (build(&one), build(&two));
        assert_eq!((one.name.as_deref(), two.name.as_deref()), (Some("Main 1"), Some("Main 2")));
        assert_eq!((x.sta_start, y.sta_start), (1000.0, sta), "the second keeps the split's station");
        assert!((x.length + y.length - whole.length).abs() < 1e-9);
        assert!(x.end().distance(whole.point_at_station(sta).unwrap()) < 1e-9 && y.start.distance(x.end()) < 1e-9);
        assert!((y.sta_end() - whole.sta_end()).abs() < 1e-9, "stations carry on unchanged");
        assert_eq!((x.kind, y.kind), (AlignmentKind::Rail, AlignmentKind::Rail));
        assert!(y.speed_at(y.internal_start()).is_some(), "the speed in force carries over");
    }
    // 1250 is inside the curve (it runs about 1239 to 1357): both halves keep R 200.
    let (one, two) = split_alignment(&d, 1250.0).unwrap();
    for part in [one, two] {
        assert!(build(&part).elements.iter().any(|e| matches!(e, Element::Curve(c) if (c.radius - 200.0).abs() < 1e-9)));
    }
    assert!(split_alignment(&d, 1000.0).unwrap_err().0.contains("not inside"));
    assert!(split_alignment(&d, 5000.0).is_err());
}

#[test]
fn split_refuses_a_spiral() {
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi { point: Point::new(0.0, 300.0), radius: Some(200.0), spiral_in: 60.0, spiral_out: 60.0, ..Default::default() }, Pi::new(Point::new(300.0, 500.0), None)];
    let d = AlignmentData { name: Some("S".into()), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
    let a = build(&d);
    let sp = a.elements.iter().find(|e| e.type_name() == "Spiral").unwrap();
    let e = split_alignment(&d, sp.sta_start() + 10.0).unwrap_err().0;
    assert!(e.contains("inside a spiral"), "{e}");
}

#[test]
fn split_then_join_gives_it_back() {
    let mut d = al("Main", &[(0.0, 0.0, None), (0.0, 300.0, Some(200.0)), (300.0, 500.0, None)]);
    d.sta_start = Some(1000.0);
    d.design_speeds = vec![DesignSpeed { station: 1000.0, speed_kmh: 60.0 }];
    let whole = build(&d);
    let (one, two) = split_alignment(&d, 1100.0).unwrap();
    let (joined, dropped) = join_alignments(&one, &two).unwrap();
    assert_eq!(dropped, 0);
    let j = build(&joined);
    // The split was on the first tangent: the join merges it back into one line.
    assert_eq!(joined.coord_geom.len(), d.coord_geom.len(), "no 0° vertex left at the split");
    for (e, w) in j.elements.iter().zip(&whole.elements) {
        assert_eq!(e.type_name(), w.type_name());
        assert!((e.sta_start() - w.sta_start()).abs() < 1e-9 && (e.length() - w.length()).abs() < 1e-9);
    }
    assert_eq!(joined.name.as_deref(), Some("Main 1"), "the first's name");
    assert_eq!(j.sta_start, 1000.0);
    assert!((j.length - whole.length).abs() < 1e-9 && (j.sta_end() - whole.sta_end()).abs() < 1e-9);
    assert!(j.end().distance(whole.end()) < 1e-9);
    // Its second part's speed moved with it.
    assert!(joined.design_speeds.iter().any(|s| (s.station - 1100.0).abs() < 1e-9));
}

#[test]
fn join_refusals() {
    let a = al("A", &[(0.0, 0.0, None), (0.0, 100.0, None)]);
    let gap = al("B", &[(0.0, 100.01, None), (0.0, 200.0, None)]);
    let e = join_alignments(&a, &gap).unwrap_err().0;
    assert!(e.contains("0.0100 m from the end"), "{e}");
    let bent = al("C", &[(0.0, 100.0, None), (10.0, 200.0, None)]);
    let e = join_alignments(&a, &bent).unwrap_err().0;
    assert!(e.contains("direction changes by") && e.contains("5.711"), "{e}");
    let ok = al("D", &[(0.0, 100.0005, None), (0.0, 200.0, None)]);
    let (j, _) = join_alignments(&a, &ok).unwrap();
    assert_eq!(j.coord_geom.len(), 1, "within 1 mm, and the two lines become one");
    assert!((build(&j).length - 200.0).abs() < 1e-9);
}

#[test]
fn join_keeps_a_kink_as_two_lines() {
    // 0.05° is inside the join's 0.1° turn tolerance, but on 2×500 m the
    // joint sits ~0.22 m off the line start→end, so the lines stay apart.
    let a = al("A", &[(0.0, 0.0, None), (0.0, 500.0, None)]);
    let t = 0.05_f64.to_radians();
    let b = al("B", &[(0.0, 500.0, None), (500.0 * t.sin(), 500.0 + 500.0 * t.cos(), None)]);
    let (j, _) = join_alignments(&a, &b).unwrap();
    assert_eq!(j.coord_geom.len(), 2);
    assert!((build(&j).length - 1000.0).abs() < 1e-9);
}
