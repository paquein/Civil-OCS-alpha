// SPDX-License-Identifier: GPL-3.0-or-later
//! COGO intersection points (RD_POINTINT). No Road equivalent; expected
//! values by hand.

use civil_engine::points::{intersect, pick_intersections, IntLeg, IntPick};
use civil_engine::Point;

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

fn at(p: &Point, n: f64, e: f64) -> bool {
    near(p.n, n) && near(p.e, e)
}

fn dir(n: f64, e: f64, az_deg: f64, offset: f64) -> IntLeg {
    IntLeg::Dir { base: Point::new(n, e), azimuth: az_deg.to_radians(), offset }
}

fn dist(n: f64, e: f64, radius: f64, offset: f64) -> IntLeg {
    IntLeg::Dist { base: Point::new(n, e), radius, offset }
}

#[test]
fn dir_dir_crossing() {
    // North from (0,0), east from (10,-5): cross at (10, 0).
    let s = intersect(&dir(0.0, 0.0, 0.0, 0.0), &dir(10.0, -5.0, 90.0, 0.0)).unwrap();
    assert_eq!(s.len(), 1);
    assert!(at(&s[0], 10.0, 0.0), "{s:?}");
    // 45° from (0,0) and 135° from (10,0): cross at (5,5).
    let s = intersect(&dir(0.0, 0.0, 45.0, 0.0), &dir(10.0, 0.0, 135.0, 0.0)).unwrap();
    assert!(at(&s[0], 5.0, 5.0), "{s:?}");
}

#[test]
fn dir_dir_parallel_refused() {
    assert!(intersect(&dir(0.0, 0.0, 30.0, 0.0), &dir(5.0, 5.0, 30.0, 0.0)).is_err());
    // Opposite directions are parallel too.
    assert!(intersect(&dir(0.0, 0.0, 0.0, 0.0), &dir(5.0, 5.0, 180.0, 0.0)).is_err());
}

#[test]
fn dir_offsets_move_lines_right() {
    // North from (0,0) offset 2 right → e = 2; east from (10,-5) offset 3
    // right → n = 7 (right of east is south).
    let s = intersect(&dir(0.0, 0.0, 0.0, 2.0), &dir(10.0, -5.0, 90.0, 3.0)).unwrap();
    assert!(at(&s[0], 7.0, 2.0), "{s:?}");
    // Negative = left.
    let s = intersect(&dir(0.0, 0.0, 0.0, -2.0), &dir(10.0, -5.0, 90.0, -3.0)).unwrap();
    assert!(at(&s[0], 13.0, -2.0), "{s:?}");
}

#[test]
fn dist_dist_zero_one_two() {
    // Centres 10 apart along east.
    assert!(intersect(&dist(0.0, 0.0, 4.0, 0.0), &dist(0.0, 10.0, 5.0, 0.0)).unwrap().is_empty(), "too far apart");
    assert!(intersect(&dist(0.0, 0.0, 20.0, 0.0), &dist(0.0, 10.0, 5.0, 0.0)).unwrap().is_empty(), "one inside the other");
    let s = intersect(&dist(0.0, 0.0, 4.0, 0.0), &dist(0.0, 10.0, 6.0, 0.0)).unwrap();
    assert_eq!(s.len(), 1, "touching");
    assert!(at(&s[0], 0.0, 4.0), "{s:?}");
    // Internal tangent: r 15 and 5, 10 apart → (0, 15).
    let s = intersect(&dist(0.0, 0.0, 15.0, 0.0), &dist(0.0, 10.0, 5.0, 0.0)).unwrap();
    assert_eq!(s.len(), 1);
    assert!(at(&s[0], 0.0, 15.0), "{s:?}");
    // 3-4-5: r 5 and 5 from (0,0) and (0,8) → (±3, 4); left of the east-going line first.
    let s = intersect(&dist(0.0, 0.0, 5.0, 0.0), &dist(0.0, 8.0, 5.0, 0.0)).unwrap();
    assert_eq!(s.len(), 2);
    assert!(at(&s[0], 3.0, 4.0) && at(&s[1], -3.0, 4.0), "{s:?}");
}

#[test]
fn dist_refusals_and_offsets() {
    assert!(intersect(&dist(0.0, 0.0, 5.0, 0.0), &dist(0.0, 0.0, 6.0, 0.0)).is_err(), "same centre");
    assert!(intersect(&dist(0.0, 0.0, 5.0, -5.0), &dist(0.0, 8.0, 5.0, 0.0)).is_err(), "no radius left");
    // Offsets add to the radius: 4+1 and 6-1 → 3-4-5 again.
    let s = intersect(&dist(0.0, 0.0, 4.0, 1.0), &dist(0.0, 8.0, 6.0, -1.0)).unwrap();
    assert!(at(&s[0], 3.0, 4.0) && at(&s[1], -3.0, 4.0), "{s:?}");
}

#[test]
fn dir_dist() {
    // East from (3,-10) against r 5 about (0,0) → (3, ±4), west one first.
    let s = intersect(&dir(3.0, -10.0, 90.0, 0.0), &dist(0.0, 0.0, 5.0, 0.0)).unwrap();
    assert_eq!(s.len(), 2);
    assert!(at(&s[0], 3.0, -4.0) && at(&s[1], 3.0, 4.0), "{s:?}");
    // Order of legs doesn't matter.
    let t = intersect(&dist(0.0, 0.0, 5.0, 0.0), &dir(3.0, -10.0, 90.0, 0.0)).unwrap();
    assert_eq!(s, t);
    // Tangent and missing.
    let s = intersect(&dir(5.0, -10.0, 90.0, 0.0), &dist(0.0, 0.0, 5.0, 0.0)).unwrap();
    assert_eq!(s.len(), 1);
    assert!(at(&s[0], 5.0, 0.0), "{s:?}");
    assert!(intersect(&dir(6.0, -10.0, 90.0, 0.0), &dist(0.0, 0.0, 5.0, 0.0)).unwrap().is_empty());
    // Line offset 3 to the right of east from (6,-10) → n = 3.
    let s = intersect(&dir(6.0, -10.0, 90.0, 3.0), &dist(0.0, 0.0, 5.0, 0.0)).unwrap();
    assert!(at(&s[0], 3.0, -4.0) && at(&s[1], 3.0, 4.0), "{s:?}");
}

#[test]
fn pick_both_near_left_right() {
    let from = Point::new(0.0, 0.0);
    let to = Point::new(0.0, 8.0);
    let sols = || vec![Point::new(3.0, 4.0), Point::new(-3.0, 4.0)];
    assert_eq!(pick_intersections(sols(), IntPick::Both, from, to).unwrap().len(), 2);
    let s = pick_intersections(sols(), IntPick::Near(Point::new(-10.0, 0.0)), from, to).unwrap();
    assert!(s.len() == 1 && at(&s[0], -3.0, 4.0), "{s:?}");
    // Going east, left is north.
    let s = pick_intersections(sols(), IntPick::Left, from, to).unwrap();
    assert!(s.len() == 1 && at(&s[0], 3.0, 4.0), "{s:?}");
    let s = pick_intersections(sols(), IntPick::Right, from, to).unwrap();
    assert!(s.len() == 1 && at(&s[0], -3.0, 4.0), "{s:?}");
    // Both on one side: LEFT/RIGHT refused.
    let same = vec![Point::new(3.0, 4.0), Point::new(5.0, 4.0)];
    assert!(pick_intersections(same, IntPick::Left, from, to).is_err());
    // A single solution passes through whatever the pick.
    let one = vec![Point::new(-3.0, 4.0)];
    assert_eq!(pick_intersections(one, IntPick::Left, from, to).unwrap().len(), 1);
}
