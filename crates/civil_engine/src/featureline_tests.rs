// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::test_support::TempDir;

fn close(a: f64, b: f64, tol: f64) {
    assert!((a - b).abs() <= tol, "{a} vs {b} (tol {tol})");
}

/// East along N 0: E 0 → 100 → 200, z 100, 100, 110.
fn east() -> FeatureLine {
    FeatureLine::new("FL", vec![[0.0, 0.0, 100.0], [0.0, 100.0, 100.0], [0.0, 200.0, 110.0]], false).unwrap()
}

fn zs(fl: &FeatureLine) -> Vec<(f64, f64)> {
    fl.nodes().iter().map(|n| (n.station, n.z)).collect()
}

#[test]
fn elevation_points_interpolate_and_take_their_own_elevation() {
    let mut fl = east();
    close(fl.length(), 200.0, 1e-12);
    close(fl.z_at(150.0).unwrap(), 105.0, 1e-12);
    // Inserted without an elevation: the line's own there.
    let k = fl.insert_elevation_point(150.0, None).unwrap();
    assert_eq!(k, 2);
    assert_eq!(fl.nodes()[2].kind, NodeKind::Elev(0));
    close(fl.nodes()[2].z, 105.0, 1e-12);
    // With its own elevation it is a grade break: the grade either side
    // follows it.
    fl.set_elevation(2, 101.0).unwrap();
    close(fl.z_at(125.0).unwrap(), 100.5, 1e-12);
    close(fl.z_at(175.0).unwrap(), 105.5, 1e-12);
    let nodes = fl.profile_nodes();
    close(FeatureLine::grade(&nodes, 1, 2).unwrap(), 0.02, 1e-12);
    close(FeatureLine::grade(&nodes, 2, 3).unwrap(), 0.18, 1e-12);
    // Its plan position is on the segment.
    let n = fl.nodes()[2];
    close(n.n, 0.0, 1e-12);
    close(n.e, 150.0, 1e-12);
    // Refused: on an existing point, off the line.
    assert!(fl.insert_elevation_point(100.0, None).unwrap_err().0.contains("already a point"));
    assert!(fl.insert_elevation_point(250.0, None).is_err());
    // Deleting it puts the old grade back.
    fl.delete_node(2).unwrap();
    close(fl.z_at(150.0).unwrap(), 105.0, 1e-12);
    // A PI's end can't go.
    assert!(fl.delete_node(0).unwrap_err().0.contains("ends"));
}

#[test]
fn grade_between_points_keeps_the_first_and_lays_the_rest_on_the_grade() {
    let mut fl = east();
    fl.insert_elevation_point(50.0, Some(120.0)).unwrap();
    fl.insert_elevation_point(150.0, None).unwrap();
    // Nodes: 0, 50, 100, 150, 200.
    fl.set_grade(0, 4, 0.02).unwrap();
    for ((s, z), want) in zs(&fl).into_iter().zip([100.0, 101.0, 102.0, 103.0, 104.0]) {
        close(z, want, 1e-12);
        close(z, 100.0 + 0.02 * s, 1e-12);
    }
    // Part of the line, falling: node 1 keeps 101, node 3 ends 2 m lower.
    fl.set_grade(1, 3, -0.02).unwrap();
    assert_eq!(zs(&fl).iter().map(|(_, z)| (z * 1e6).round() / 1e6).collect::<Vec<_>>(), vec![100.0, 101.0, 100.0, 99.0, 104.0]);
    assert!(fl.set_grade(2, 2, 0.01).is_err());
    assert!(fl.set_grade(0, 9, 0.01).unwrap_err().0.contains("no point 10"));
}

#[test]
fn raise_moves_all_or_a_station_range() {
    let mut fl = east();
    fl.insert_elevation_point(150.0, None).unwrap();
    assert_eq!(fl.raise(1.5, None).unwrap(), 4);
    assert_eq!(zs(&fl).iter().map(|(_, z)| *z).collect::<Vec<_>>(), vec![101.5, 101.5, 106.5, 111.5]);
    assert_eq!(fl.raise(-0.5, Some((90.0, 160.0))).unwrap(), 2);
    assert_eq!(zs(&fl).iter().map(|(_, z)| *z).collect::<Vec<_>>(), vec![101.5, 101.0, 106.0, 111.5]);
    assert!(fl.raise(1.0, Some((10.0, 20.0))).is_err());
}

#[test]
fn elevations_from_a_surface_with_a_relative_dz() {
    let mut fl = east();
    fl.insert_elevation_point(50.0, None).unwrap();
    // A plane z = 90 + 0.1 e, and nothing east of E 150.
    let ground = |p: Point| (p.e <= 150.0).then_some(90.0 + 0.1 * p.e);
    let (set, off) = fl.from_surface(&ground, 0.25, None);
    assert_eq!((set, off), (3, 1));
    assert_eq!(zs(&fl).iter().map(|(_, z)| *z).collect::<Vec<_>>(), vec![90.25, 95.25, 100.25, 110.0]);
    // A range only.
    let (set, _) = fl.from_surface(&ground, 0.0, Some((40.0, 60.0)));
    assert_eq!(set, 1);
    close(fl.nodes()[1].z, 95.0, 1e-12);
    // By grade from a start elevation, and flat.
    fl.grade_from_start(50.0, -0.01).unwrap();
    close(fl.nodes()[3].z, 48.0, 1e-12);
    fl.set_all(12.0).unwrap();
    assert!(fl.nodes().iter().all(|n| n.z == 12.0));
}

#[test]
fn break_and_join_round_trip() {
    let mut fl = east();
    fl.insert_elevation_point(150.0, Some(108.0)).unwrap();
    let (a, b) = fl.break_at(120.0, "FL 2").unwrap();
    let b = b.unwrap();
    assert_eq!(a.name, "FL");
    assert_eq!(b.name, "FL 2");
    close(a.length(), 120.0, 1e-9);
    close(b.length(), 80.0, 1e-9);
    // The break point carries the line's elevation there.
    close(a.pis[2][2], fl.z_at(120.0).unwrap(), 1e-12);
    close(b.pis[0][2], fl.z_at(120.0).unwrap(), 1e-12);
    // The elevation point went with the second part, at its station.
    assert_eq!(b.elev_points.len(), 1);
    close(b.nodes()[1].station, 30.0, 1e-9);
    close(b.nodes()[1].z, 108.0, 1e-12);
    // Join (either order, either direction): the same profile.
    let j = a.join(&b, 0.01).unwrap();
    for (s, z) in zs(&j) {
        close(z, fl.z_at(s).unwrap(), 1e-9);
    }
    close(j.length(), 200.0, 1e-9);
    let mut rb = b.clone();
    rb.reverse();
    let j2 = a.join(&rb, 0.01).unwrap();
    assert_eq!(zs(&j2), zs(&j));
    let j3 = b.join(&a, 0.01).unwrap();
    assert_eq!(j3.name, "FL 2");
    close(j3.length(), 200.0, 1e-9);
    // Lines that don't meet are refused; an end can't be broken.
    let far = FeatureLine::new("X", vec![[50.0, 0.0, 0.0], [60.0, 0.0, 0.0]], false).unwrap();
    assert!(a.join(&far, 0.01).unwrap_err().0.contains("don't meet"));
    assert!(fl.break_at(0.0, "Y").unwrap_err().0.contains("end"));
    // Both ends meeting closes it.
    let u = FeatureLine::new("U", vec![[0.0, 0.0, 0.0], [0.0, 10.0, 0.0], [10.0, 10.0, 0.0]], false).unwrap();
    let back = FeatureLine::new("V", vec![[10.0, 10.0, 0.0], [10.0, 0.0, 0.0], [0.0, 0.0, 0.0]], false).unwrap();
    let ring = u.join(&back, 0.01).unwrap();
    assert!(ring.closed);
    assert_eq!(ring.pis.len(), 4);
    close(ring.length(), 40.0, 1e-9);
    // Breaking a closed line opens it there.
    let (open, none) = ring.break_at(5.0, "W").unwrap();
    assert!(none.is_none() && !open.closed);
    close(open.length(), 40.0, 1e-9);
    assert_eq!(open.pis[0], *open.pis.last().unwrap());
}

#[test]
fn trim_keeps_a_station_range() {
    let fl = east();
    let t = fl.trim(50.0, 150.0).unwrap();
    close(t.length(), 100.0, 1e-9);
    close(t.pis[0][2], 100.0, 1e-12);
    close(t.pis.last().unwrap()[2], 105.0, 1e-12);
    assert_eq!(t.pis.len(), 3);
    assert!(fl.trim(10.0, 10.0).is_err());
}

#[test]
fn fillet_makes_a_tangent_arc_and_the_elevations_follow() {
    // East 100 m, then north 100 m: a left turn of 90°.
    let mut fl = FeatureLine::new("L", vec![[0.0, 0.0, 0.0], [0.0, 100.0, 10.0], [100.0, 100.0, 20.0]], false).unwrap();
    fl.insert_elevation_point(95.0, None).unwrap();
    let dropped = fl.fillet(1, 10.0).unwrap();
    assert_eq!(dropped, 1, "the elevation point at 95 is on the arc");
    assert_eq!(fl.pis.len(), 4);
    // PC 10 m before the PI, PT 10 m after.
    close(fl.pis[1][1], 90.0, 1e-9);
    close(fl.pis[2][0], 10.0, 1e-9);
    close(fl.pis[1][2], 9.0, 1e-9);
    close(fl.pis[2][2], 11.0, 1e-9);
    close(fl.bulge(1), (std::f64::consts::FRAC_PI_2 / 4.0).tan(), 1e-12);
    let arc = fl.arc(1).unwrap();
    close(arc.r, 10.0, 1e-9);
    close(arc.cx, 90.0, 1e-9);
    close(arc.cy, 10.0, 1e-9);
    close(fl.seg_len(1), 5.0 * std::f64::consts::PI, 1e-9);
    // The arc's middle is 45° round from the PC, about the centre (N 10, E 90).
    let mid = fl.seg_point(1, 0.5);
    close(mid[0], 10.0 - 10.0 / 2f64.sqrt(), 1e-9);
    close(mid[1], 90.0 + 10.0 / 2f64.sqrt(), 1e-9);
    close(fl.length(), 180.0 + 5.0 * std::f64::consts::PI, 1e-9);
    // Too big a radius, or an end, is refused.
    let mut g = FeatureLine::new("L", vec![[0.0, 0.0, 0.0], [0.0, 100.0, 10.0], [100.0, 100.0, 20.0]], false).unwrap();
    assert!(g.fillet(1, 200.0).unwrap_err().0.contains("needs"));
    assert!(g.fillet(0, 5.0).is_err());
    // Drawn points follow the arc.
    let pts = fl.points3d(0.01);
    assert!(pts.len() > 6);
    for p in &pts[2..pts.len() - 2] {
        close((p[0] - 10.0).hypot(p[1] - 90.0), 10.0, 1e-9);
    }
}

#[test]
fn smooth_rounds_every_corner_and_reverse_turns_the_arcs() {
    let mut fl = FeatureLine::new("Z", vec![[0.0, 0.0, 0.0], [0.0, 50.0, 0.0], [50.0, 50.0, 0.0], [50.0, 100.0, 0.0]], false).unwrap();
    assert_eq!(fl.smooth(Some(10.0)).unwrap(), 2);
    assert_eq!(fl.pis.len(), 6);
    assert!(fl.bulge(1) > 0.0 && fl.bulge(3) < 0.0, "left then right: {:?}", fl.bulges);
    let len = fl.length();
    let mut r = fl.clone();
    r.reverse();
    close(r.length(), len, 1e-9);
    assert!(r.bulge(1) > 0.0 && r.bulge(3) < 0.0, "a right turn read backwards is a left: {:?}", r.bulges);
    r.reverse();
    assert_eq!(r, fl);
    // Without a radius, the largest that fits half of each segment.
    let mut big = FeatureLine::new("Z", vec![[0.0, 0.0, 0.0], [0.0, 50.0, 0.0], [50.0, 50.0, 0.0]], false).unwrap();
    big.smooth(None).unwrap();
    close(big.arc(1).unwrap().r, 25.0 * 0.999, 1e-9);
}

#[test]
fn smooth_rounds_a_closed_line_that_already_has_an_arc() {
    // Hunt (Lewvan pad): a closed square with one corner filleted refused
    // SMOOTH=MAX ("vertex 5 is next to an arc").
    let mut fl = FeatureLine::new("Pad", vec![[0.0, 0.0, 1.0], [0.0, 30.0, 1.0], [30.0, 30.0, 1.0], [30.0, 0.0, 1.0]], true).unwrap();
    fl.fillet(2, 5.0).unwrap();
    assert_eq!(fl.smooth(None).unwrap(), 3);
    assert_eq!(fl.pis.len(), 8);
    assert_eq!(fl.bulges.iter().filter(|b| **b != 0.0).count(), 4);
    let square = 4.0 * 30.0;
    assert!(fl.length() < square, "{}", fl.length());
}

#[test]
fn weed_drops_straight_even_grade_vertices_only() {
    let pts = vec![[0.0, 0.0, 100.0], [0.0, 10.0, 100.1], [0.0, 20.0, 100.2], [0.0, 30.0, 101.0], [0.2, 40.0, 101.1], [5.0, 50.0, 101.2]];
    let mut fl = FeatureLine::new("W", pts, false).unwrap();
    // E 10 is straight on an even 1% grade; E 20 breaks the grade (1% →
    // 8%), E 30 deflects by only 1.1° but breaks the grade (8% → 1%), and
    // E 40 deflects by about 24°.
    let gone = fl.weed(2.0, 0.5, 0.0).unwrap();
    assert_eq!(gone, 1, "{:?}", fl.pis);
    assert_eq!(fl.pis.iter().map(|p| p[1]).collect::<Vec<_>>(), vec![0.0, 20.0, 30.0, 40.0, 50.0]);
    // A looser grade rule takes E 20 and E 30 too; E 40's bend stays.
    assert_eq!(fl.weed(2.0, 8.0, 0.0).unwrap(), 2);
    assert_eq!(fl.pis.iter().map(|p| p[1]).collect::<Vec<_>>(), vec![0.0, 40.0, 50.0]);
    // A length rule drops what is closer than it to the vertex kept before.
    let mut g = FeatureLine::new("W", vec![[0.0, 0.0, 0.0], [5.0, 1.0, 0.0], [0.0, 20.0, 9.0], [10.0, 30.0, 0.0]], false).unwrap();
    assert_eq!(g.weed(0.0, 0.0, 6.0).unwrap(), 1);
    assert_eq!(g.pis.len(), 3);
}

#[test]
fn along_an_alignment_follows_the_profile() {
    let chords = vec![(0.0, Point::new(0.0, 0.0)), (100.0, Point::new(0.0, 100.0))];
    // A crest: up 2% to 50, then down 2%.
    let z = |s: f64| Some(if s <= 50.0 { 100.0 + 0.02 * s } else { 101.0 - 0.02 * (s - 50.0) });
    let fl = along_alignment("A", &chords, &z, 20.0, &[50.0]).unwrap();
    // Every 20 m plus the PVI at 50.
    let st: Vec<f64> = fl.nodes().iter().map(|n| (n.station * 1e6).round() / 1e6).collect();
    assert_eq!(st, vec![0.0, 20.0, 40.0, 50.0, 60.0, 80.0, 100.0]);
    close(fl.z_at(50.0).unwrap(), 101.0, 1e-12);
    close(fl.z_at(90.0).unwrap(), 100.2, 1e-12);
    assert!(along_alignment("A", &chords, &|_| None, 20.0, &[]).is_err());
}

#[test]
fn along_an_alignment_cuts_to_a_shorter_profile() {
    // Hunt (Lewvan L102): a design profile starting 7 m in and ending 17 m
    // before the alignment's end was refused; the line now covers the
    // profile's own stations.
    let chords = vec![(0.0, Point::new(0.0, 0.0)), (60.0, Point::new(0.0, 60.0)), (100.0, Point::new(40.0, 60.0))];
    let z = |s: f64| (7.0..=83.0).contains(&s).then_some(100.0 + 0.01 * s);
    let fl = along_alignment("A", &chords, &z, 0.0, &[]).unwrap();
    close(fl.pis[0][1], 7.0, 1e-9);
    close(fl.pis[0][2], 100.07, 1e-9);
    let end = fl.pis[fl.pis.len() - 1];
    close(end[0], 23.0, 1e-9);
    close(end[1], 60.0, 1e-9);
    close(end[2], 100.83, 1e-9);
    close(fl.length(), 76.0, 1e-9);
}

#[test]
fn json_round_trip_and_project_storage() {
    let mut fl = FeatureLine::new("FL", vec![[0.0, 0.0, 100.0], [0.0, 100.0, 100.0], [100.0, 100.0, 110.0]], false).unwrap();
    fl.insert_elevation_point(150.0, Some(104.0)).unwrap();
    fl.fillet(1, 20.0).unwrap();
    fl.site = Some("Site A".into());
    fl.source = Some("polyline #1F".into());
    let text = serde_json::to_string(&fl).unwrap();
    assert!(text.contains("\"elevPoints\"") && text.contains("\"bulges\"") && !text.contains("closed"), "{text}");
    assert_eq!(serde_json::from_str::<FeatureLine>(&text).unwrap(), fl);
    // A plain line writes no optional fields.
    let plain = serde_json::to_string(&east()).unwrap();
    assert_eq!(plain, r#"{"name":"FL","pis":[[0.0,0.0,100.0],[0.0,100.0,100.0],[0.0,200.0,110.0]]}"#);

    let t = TempDir::new("featline-store");
    save(t.path(), &fl).unwrap();
    save(t.path(), &FeatureLine::new("Other line", vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]], false).unwrap()).unwrap();
    assert!(t.path().join("featurelines").join("Site A").join("FL.json").is_file());
    assert!(t.path().join("featurelines").join("default").join("Other line.json").is_file());
    assert_eq!(all(t.path()).len(), 2);
    assert_eq!(find(t.path(), "fl").unwrap(), fl);
    assert_eq!(find(t.path(), "Other_line").unwrap().name, "Other line");
    assert!(find(t.path(), "Nope").unwrap_err().contains("feature lines: "));
    // Moving it to another site moves its file.
    let mut moved = fl.clone();
    moved.site = None;
    save(t.path(), &moved).unwrap();
    assert!(!t.path().join("featurelines").join("Site A").join("FL.json").exists());
    assert_eq!(all(t.path()).len(), 2);
    delete(t.path(), &moved).unwrap();
    assert_eq!(all(t.path()).len(), 1);
    assert!(t.path().join("featurelines").join("deleted").join("default__FL.json").is_file());
    // A bad line is not saved.
    let mut bad = east();
    bad.pis[1][2] = f64::NAN;
    assert!(save(t.path(), &bad).is_err());
}
