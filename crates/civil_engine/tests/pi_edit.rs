// SPDX-License-Identifier: GPL-3.0-or-later
//! PI editing by position (Civil 3D's Insert/Delete/Move PI, Road has no
//! such tools): independent checks on a 3-PI alignment.

use civil_engine::alignment::build::{delete_pi, from_pis, insert_pi, move_pi, set_pi_curve, Pi};
use civil_engine::Point;

/// A (0,0) → B (0,100) → C (100,200), a 45° turn at B with R 50.
fn three() -> Vec<Pi> {
    vec![Pi::new(Point::new(0.0, 0.0), None), Pi { point: Point::new(0.0, 100.0), radius: Some(50.0), spiral_in: 10.0, spiral_out: 10.0, ..Default::default() }, Pi::new(Point::new(100.0, 200.0), None)]
}

#[test]
fn insert_splits_the_nearest_leg() {
    let (pis, i) = insert_pi(&three(), Point::new(3.0, 40.0)).unwrap();
    assert_eq!((pis.len(), i), (4, 1));
    assert_eq!(pis[1], Pi::new(Point::new(3.0, 40.0), None), "at the pick, no curve");
    assert_eq!(pis[2], three()[1], "B keeps its curve");
    from_pis(&pis).unwrap();
    // Near the second leg (B → C).
    let (pis, i) = insert_pi(&three(), Point::new(52.0, 148.0)).unwrap();
    assert_eq!(i, 2);
    assert_eq!(pis[2].point, Point::new(52.0, 148.0));
    // Not on top of an existing PI.
    assert!(insert_pi(&three(), Point::new(0.0, 100.0)).unwrap_err().0.contains("already a PI"));
}

#[test]
fn delete_takes_the_nearest_interior_pi_and_its_curve() {
    // Nearest to C, but C is an end: B goes.
    let (pis, i) = delete_pi(&three(), Point::new(99.0, 199.0)).unwrap();
    assert_eq!((i, pis.len()), (1, 2));
    assert_eq!(pis, [three()[0], three()[2]]);
    let g = from_pis(&pis).unwrap();
    assert_eq!(g.len(), 1, "a single tangent");
    assert!(delete_pi(&pis, Point::new(0.0, 0.0)).unwrap_err().0.contains("only its two end PIs"));
}

#[test]
fn move_keeps_the_curve_and_can_move_an_end() {
    let (pis, i) = move_pi(&three(), Point::new(1.0, 99.0), Point::new(-10.0, 110.0)).unwrap();
    assert_eq!(i, 1);
    assert_eq!(pis[1].point, Point::new(-10.0, 110.0));
    assert_eq!((pis[1].radius, pis[1].spiral_in, pis[1].spiral_out), (Some(50.0), 10.0, 10.0));
    from_pis(&pis).unwrap();
    let (pis, i) = move_pi(&three(), Point::new(0.0, -5.0), Point::new(0.0, -50.0)).unwrap();
    assert_eq!((i, pis[0].point), (0, Point::new(0.0, -50.0)));
    assert!(move_pi(&three(), Point::new(0.0, 0.0), Point::new(0.0, 100.0)).unwrap_err().0.contains("already a PI"));
}

#[test]
fn set_and_remove_a_curve() {
    let (pis, i) = set_pi_curve(&three(), Point::new(0.0, 0.0), Some(80.0), Some(20.0)).unwrap();
    assert_eq!(i, 1, "the end PI is skipped for the nearest interior one");
    assert_eq!((pis[1].radius, pis[1].spiral_in, pis[1].spiral_out), (Some(80.0), 20.0, 20.0));
    from_pis(&pis).unwrap();
    // A radius alone keeps the spirals.
    let (pis, _) = set_pi_curve(&three(), Point::new(0.0, 100.0), Some(60.0), None).unwrap();
    assert_eq!((pis[1].radius, pis[1].spiral_in), (Some(60.0), 10.0));
    // R=- removes the curve and its spirals: an angle point.
    let (pis, _) = set_pi_curve(&three(), Point::new(0.0, 100.0), None, None).unwrap();
    assert_eq!(pis[1], Pi::new(Point::new(0.0, 100.0), None));
    assert_eq!(from_pis(&pis).unwrap().len(), 2, "two tangents meeting at B");
}

#[test]
fn refusals() {
    assert!(set_pi_curve(&three(), Point::new(0.0, 100.0), Some(0.0), None).is_err());
    assert!(set_pi_curve(&three(), Point::new(0.0, 100.0), None, Some(10.0)).unwrap_err().0.contains("needs a curve"));
    let two = vec![three()[0], three()[2]];
    assert!(set_pi_curve(&two, Point::new(0.0, 0.0), Some(50.0), None).is_err());
    // A radius whose tangents don't fit between the PIs: the build refuses it, naming the PI as the PI table numbers it (from 1).
    let (pis, _) = set_pi_curve(&three(), Point::new(0.0, 100.0), Some(5000.0), Some(0.0)).unwrap();
    let e = from_pis(&pis).unwrap_err().0;
    assert!(e.contains("Radius 5000 at PI 2 is too large"), "{e}");
}
