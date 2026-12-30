// SPDX-License-Identifier: LGPL-2.1-or-later
//! Alignment crossings (Civil 3D's crossing marks in profile views; Road has
//! none, so these are checked against plain geometry).

use civil_engine::alignment::build::{alignment_crossings, from_pis, Pi};
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::Point;

fn al(pis: &[(f64, f64, Option<f64>)]) -> Alignment {
    let pis: Vec<Pi> = pis.iter().map(|&(n, e, r)| Pi::new(Point::new(n, e), r)).collect();
    Alignment::new(&AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
}

/// The crossing lies on both alignments at the stations given.
fn on_both(a: &Alignment, b: &Alignment, (sa, sb, p): (f64, f64, Point)) {
    assert!(a.point_at_station(sa).unwrap().distance(p) < 1e-8, "on A at {sa}");
    assert!(b.point_at_station(sb).unwrap().distance(p) < 1e-8, "on B at {sb}");
}

#[test]
fn tangents_cross() {
    // A east along n = 0; B north-east through (0, 20).
    let a = al(&[(0.0, -100.0, None), (0.0, 100.0, None)]);
    let b = al(&[(-50.0, -30.0, None), (50.0, 70.0, None)]);
    let x = alignment_crossings(&a, &b).unwrap();
    assert_eq!(x.len(), 1);
    let (sa, sb, p) = x[0];
    assert!(p.distance(Point::new(0.0, 20.0)) < 1e-9, "{p:?}");
    assert!((sa - 120.0).abs() < 1e-9 && (sb - 50.0 * 2f64.sqrt()).abs() < 1e-9, "{sa} {sb}");
    // The other way round swaps the stations.
    let y = alignment_crossings(&b, &a).unwrap();
    assert!((y[0].0 - sb).abs() < 1e-9 && (y[0].1 - sa).abs() < 1e-9);
}

#[test]
fn crossing_on_a_curve_is_exact() {
    // A curves (R 150 at its middle PI); B runs across it at n = 60.
    let a = al(&[(0.0, -300.0, None), (0.0, 0.0, Some(150.0)), (300.0, 200.0, None)]);
    let b = al(&[(60.0, -200.0, None), (60.0, 200.0, None)]);
    let x = alignment_crossings(&a, &b).unwrap();
    assert_eq!(x.len(), 1, "{x:?}");
    assert!((x[0].2.n - 60.0).abs() < 1e-9);
    assert!(matches!(a.element_at_station(x[0].0), Some(civil_engine::alignment::Element::Curve(_))), "on the curve");
    on_both(&a, &b, x[0]);
}

#[test]
fn no_crossing() {
    let a = al(&[(0.0, -100.0, None), (0.0, 100.0, None)]);
    let parallel = al(&[(30.0, -100.0, None), (30.0, 100.0, None)]);
    let short = al(&[(10.0, 0.0, None), (80.0, 10.0, None)]);
    assert!(alignment_crossings(&a, &parallel).unwrap().is_empty());
    assert!(alignment_crossings(&a, &short).unwrap().is_empty());
}

#[test]
fn several_crossings_in_order_along_a() {
    let a = al(&[(0.0, -100.0, None), (0.0, 100.0, None)]);
    // A zigzag over A at e = 20, −20, −60, entered from A's far end.
    let b = al(&[(50.0, 40.0, None), (-50.0, 0.0, None), (50.0, -40.0, None), (-50.0, -80.0, None)]);
    let x = alignment_crossings(&a, &b).unwrap();
    let sa: Vec<f64> = x.iter().map(|q| q.0).collect();
    assert_eq!(sa.len(), 3, "{x:?}");
    for (s, want) in sa.iter().zip([40.0, 80.0, 120.0]) {
        assert!((s - want).abs() < 1e-9, "{sa:?}");
    }
    assert!(x[0].1 > x[1].1 && x[1].1 > x[2].1, "B's stations run the other way");
    for q in x {
        on_both(&a, &b, q);
    }
    // Through A's PI (two chords meet there): one crossing, not two.
    let bent = al(&[(0.0, -100.0, None), (0.0, 0.0, None), (50.0, 100.0, None)]);
    let across = al(&[(-50.0, 0.0, None), (50.0, 0.0, None)]);
    let x = alignment_crossings(&bent, &across).unwrap();
    assert_eq!(x.len(), 1, "{x:?}");
    assert!(x[0].2.distance(Point::new(0.0, 0.0)) < 1e-9 && (x[0].0 - 100.0).abs() < 1e-9);
}
