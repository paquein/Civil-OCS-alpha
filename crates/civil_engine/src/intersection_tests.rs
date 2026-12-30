// SPDX-License-Identifier: GPL-3.0-or-later
//! Intersections and cul-de-sacs: geometry of the returns, their profiles,
//! the region split, and whole builds on a temp project.

use super::*;
use crate::alignment::build::{from_pis, Pi};
use crate::profile::Profile;
use crate::test_support::TempDir;

fn al(name: &str, pis: &[(f64, f64)]) -> AlignmentData {
    let pis: Vec<Pi> = pis.iter().map(|&(n, e)| Pi::new(Point::new(n, e), None)).collect();
    AlignmentData { name: Some(name.into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }
}

fn flat_profile(len: f64, z0: f64, z1: f64) -> Profile {
    Profile::new(&[Pvi::new(0.0, z0), Pvi::new(len, z1)]).unwrap()
}

fn basic_split() -> RoadSplit {
    let (file, subs) = crate::starter::assembly("Basic Road").unwrap();
    split_assembly(&file, &subs, &PCodeLibrary::default()).unwrap()
}

#[test]
fn basic_road_splits_at_its_lane_edges() {
    let s = basic_split();
    assert!((s.edges.left - 3.5).abs() < 1e-9 && (s.edges.right - 3.5).abs() < 1e-9, "{:?}", s.edges);
    assert!((s.edges.fall_right + 0.07).abs() < 1e-9 && (s.edges.fall_left + 0.07).abs() < 1e-9, "{:?}", s.edges);
    assert_eq!(s.lanes.pieces.len(), 1);
    let r = s.roadside.unwrap();
    assert_eq!(r.name, "Basic Road - Roadside");
    assert_eq!(r.pieces.len(), 2);
    assert_eq!(r.pieces[0].attach, None, "the shoulder now hangs off the origin");
    assert_eq!(r.pieces[1].attach.as_deref(), Some("ShoulderEdge_R"));
    assert!(r.pieces.iter().all(|p| !p.mirror && p.side == Some(Side::Right)));
    // The roadside places on its own: shoulder at 1.5 m, -4 %.
    let (_, subs) = crate::starter::assembly("Basic Road").unwrap();
    let placed = r.resolve_with(&subs, &PCodeLibrary::default()).unwrap().place(None).unwrap();
    let (x, y) = placed.get("ShoulderEdge_R").unwrap();
    assert!((x - 1.5).abs() < 1e-9 && (y + 0.06).abs() < 1e-9, "{x} {y}");
}

#[test]
fn hermite_meets_its_ends_and_grades() {
    let p = hermite_pvis(20.0, 100.0, 0.02, 101.0, -0.01, 1.0);
    assert_eq!(p.len(), 21);
    assert!((p[0].elevation - 100.0).abs() < 1e-12 && (p[20].elevation - 101.0).abs() < 1e-12);
    // End slopes, from the first and last 1 m steps (cubic: O(h) error).
    assert!(((p[1].elevation - p[0].elevation) - 0.02).abs() < 0.01);
    assert!(((p[20].elevation - p[19].elevation) + 0.01).abs() < 0.01);
}

/// A runs east along n = 0 (stations 0-200, crossing at 100), B north
/// along e = 0 (stations 0-200, crossing at 100).
fn cross() -> (Alignment, Alignment) {
    (Alignment::new(&al("A", &[(0.0, -100.0), (0.0, 100.0)])).unwrap(), Alignment::new(&al("B", &[(-100.0, 0.0), (100.0, 0.0)])).unwrap())
}

#[test]
fn four_curb_returns_at_a_crossing() {
    let (a, b) = cross();
    let (pa, pb) = (flat_profile(200.0, 100.0, 104.0), flat_profile(200.0, 100.0, 100.0));
    let e = Edges { left: 3.5, right: 3.5, fall_left: -0.07, fall_right: -0.07 };
    let d = design(&Road { alignment: &a, profile: &pa, edges: e, name: "A" }, &Road { alignment: &b, profile: &pb, edges: e, name: "B" }, 10.0, None).unwrap();
    assert!((d.sta_primary - 100.0).abs() < 1e-9 && (d.sta_secondary - 100.0).abs() < 1e-9);
    assert_eq!(d.returns.len(), 4, "{:?}", d.skipped);
    for r in &d.returns {
        // A quarter circle of 10 m, its ends on the edges 13.5 m from the crossing.
        assert!((r.length - 5.0 * std::f64::consts::PI).abs() < 1e-6, "{}", r.length);
        assert!(((r.sta_primary - 100.0).abs() - 13.5).abs() < 1e-6 && ((r.sta_secondary - 100.0).abs() - 13.5).abs() < 1e-6);
        // Roadside on the right: the arc turns clockwise (Cw curve).
        let ra = Alignment::new(&AlignmentData { coord_geom: r.geom.clone(), ..Default::default() }).unwrap();
        match &r.geom[0] {
            crate::alignment::ElementData::Curve(c) => assert_eq!(c.rot, Rotation::Cw),
            _ => panic!("an arc"),
        }
        // Profile ends: each road's edge elevation where the return touches it.
        let start = ra.point_at_station(0.0).unwrap();
        let on_a = a.station_offset(start).unwrap().1.abs() > 3.4 && a.station_offset(start).unwrap().1.abs() < 3.6;
        let za = 100.0 + 0.02 * r.sta_primary - 0.07;
        let zb = 100.0 - 0.07;
        let (z0, z1) = (r.pvis[0].elevation, r.pvis.last().unwrap().elevation);
        if on_a {
            assert!((z0 - za).abs() < 1e-9 && (z1 - zb).abs() < 1e-9, "{z0} {z1} {za} {zb}");
        } else {
            assert!((z0 - zb).abs() < 1e-9 && (z1 - za).abs() < 1e-9, "{z0} {z1} {za} {zb}");
        }
    }
    let es = d.edge_stations.map(Option::unwrap);
    assert!((es[0] - 96.5).abs() < 1e-6 && (es[1] - 103.5).abs() < 1e-6, "{es:?}");
}

#[test]
fn a_tee_has_two_returns_and_cuts_to_the_end() {
    let a = Alignment::new(&al("A", &[(0.0, -100.0), (0.0, 100.0)])).unwrap();
    // B starts on A and runs north.
    let b = Alignment::new(&al("B", &[(0.0, 0.0), (100.0, 0.0)])).unwrap();
    let (pa, pb) = (flat_profile(200.0, 100.0, 100.0), flat_profile(100.0, 100.0, 100.0));
    let e = Edges::flat(4.0);
    let d = design(&Road { alignment: &a, profile: &pa, edges: e, name: "A" }, &Road { alignment: &b, profile: &pb, edges: e, name: "B" }, 8.0, None).unwrap();
    assert_eq!(d.returns.len(), 2, "{:?}", d.skipped);
    assert!(d.skipped.is_empty(), "a T tries only the side it arrives from: {:?}", d.skipped);
    assert_eq!(d.tee, Some(TeeEnd::Start));
    assert!(d.returns.iter().all(|r| r.quadrant[0] < 0), "both corners north of A (its left)");
    assert_eq!(d.edge_stations[0], None);
    assert!((d.edge_stations[1].unwrap() - 4.0).abs() < 1e-6);
    // The secondary corridor: nothing to the edge, lanes from there to the returns' ends.
    let mut c = CorridorData {
        name: "B".into(),
        alignment: "B".into(),
        profile: "FG".into(),
        assembly: "Road".into(),
        surface: None,
        start: None,
        end: None,
        frequency: 10.0,
        targets: vec![],
        elevation_targets: vec![],
        regions: vec![],
        slots: Default::default(),
        curve_frequency: None,
    };
    split_secondary(&mut c, &b, &d, Some("Lanes")).unwrap();
    let r: Vec<(f64, f64, &str)> = c.regions.iter().map(|r| (r.start, r.end, r.assembly.as_str())).collect();
    assert_eq!(r.len(), 2, "{r:?}");
    assert!((r[0].0 - 4.0).abs() < 1e-6 && (r[0].1 - 12.0).abs() < 1e-6 && r[0].2 == "Lanes", "{r:?}");
    assert!((r[1].0 - 12.0).abs() < 1e-6 && (r[1].1 - 100.0).abs() < 1e-6 && r[1].2 == "Road", "{r:?}");
}

#[test]
fn four_way_split_leaves_lanes_and_a_gap() {
    let (a, b) = cross();
    let (pa, pb) = (flat_profile(200.0, 100.0, 100.0), flat_profile(200.0, 100.0, 100.0));
    let e = Edges::flat(3.5);
    let d = design(&Road { alignment: &a, profile: &pa, edges: e, name: "A" }, &Road { alignment: &b, profile: &pb, edges: e, name: "B" }, 10.0, None).unwrap();
    let mut c = CorridorData {
        name: "B".into(),
        alignment: "B".into(),
        profile: "FG".into(),
        assembly: "Road".into(),
        surface: None,
        start: None,
        end: None,
        frequency: 10.0,
        targets: vec![],
        elevation_targets: vec![],
        regions: vec![],
        slots: Default::default(),
        curve_frequency: None,
    };
    split_secondary(&mut c, &b, &d, Some("Lanes")).unwrap();
    let r: Vec<String> = c.regions.iter().map(|r| format!("{:.1}-{:.1} {}", r.start, r.end, r.assembly)).collect();
    assert_eq!(r, ["0.0-86.5 Road", "86.5-96.5 Lanes", "103.5-113.5 Lanes", "113.5-200.0 Road"]);
}

#[test]
fn bulb_loop_is_continuous_and_meets_the_edges() {
    let a = Alignment::new(&al("A", &[(0.0, 0.0), (0.0, 100.0)])).unwrap();
    let p = flat_profile(100.0, 50.0, 51.0);
    let e = Edges { left: 3.5, right: 3.5, fall_left: -0.07, fall_right: -0.07 };
    let b = design_bulb(&Road { alignment: &a, profile: &p, edges: e, name: "A" }, 12.0, 8.0, -0.24).unwrap();
    let l = Alignment::new(&AlignmentData { coord_geom: b.geom.clone(), ..Default::default() }).unwrap();
    // s = sqrt(20² − 11.5²) before the end.
    let s = (400.0f64 - 11.5 * 11.5).sqrt();
    assert!((b.sta_road - (100.0 - s)).abs() < 1e-9, "{}", b.sta_road);
    let start = l.point_at_station(0.0).unwrap();
    let end = l.point_at_station(l.sta_end()).unwrap();
    // East-running road: right is south (n = -3.5), left north.
    assert!(start.distance(Point::new(-3.5, 100.0 - s)) < 1e-9, "{start:?}");
    assert!(end.distance(Point::new(3.5, 100.0 - s)) < 1e-9, "{end:?}");
    // The bulb's far point: 12 m past the end.
    let far = l.chords(0.0, 0.5).unwrap().into_iter().map(|(_, p)| p.e).fold(f64::MIN, f64::max);
    assert!((far - 112.0).abs() < 0.01, "{far}");
    // Profile: road edge at both ends, bulb at the end's crown + fall.
    let z_edge = 50.0 + 0.01 * (100.0 - s) - 0.07;
    assert!((b.pvis[0].elevation - z_edge).abs() < 1e-9);
    assert!((b.pvis.last().unwrap().elevation - z_edge).abs() < 1e-9);
    let mid = b.pvis.iter().find(|q| (q.station - b.length / 2.0).abs() < 1.5).unwrap();
    assert!((mid.elevation - (51.0 - 0.24)).abs() < 1e-9, "{}", mid.elevation);
    Profile::new(&b.pvis).unwrap();
}

#[test]
fn bulb_needs_room() {
    let a = Alignment::new(&al("A", &[(0.0, 0.0), (0.0, 10.0)])).unwrap();
    let p = flat_profile(10.0, 50.0, 50.0);
    let r = Road { alignment: &a, profile: &p, edges: Edges::flat(3.5), name: "A" };
    assert!(design_bulb(&r, 12.0, 8.0, 0.0).unwrap_err().0.contains("needs"));
    assert!(design_bulb(&r, 3.0, 8.0, 0.0).unwrap_err().0.contains("more than"));
    // The edge offset is written to the centimetre.
    let r = Road { edges: Edges { left: 24.402258292, right: 3.0, fall_left: 0.0, fall_right: 0.0 }, ..r };
    let e = design_bulb(&r, 15.0, 8.0, 0.0).unwrap_err().0;
    assert!(e.ends_with("edge offset 24.40 m"), "{e}");
}

// ── Whole builds on a temp project ──────────────────────────────────────

/// "Main" east and "Side" north crossing at their 100 m stations, design
/// profiles "FG", Basic Road copies and a corridor on each.
fn project(tag: &str) -> (TempDir, Project) {
    let t = TempDir::new(tag);
    let p = Project::new("P", t.path());
    p.copy_library_assembly(&t.join("no-library"), "Basic Road").unwrap();
    p.save_alignment(&al("Main", &[(0.0, -100.0), (0.0, 100.0)])).unwrap();
    p.save_alignment(&al("Side", &[(-100.0, 0.0), (100.0, 0.0)])).unwrap();
    for (a, z1) in [("Main", 104.0), ("Side", 100.0)] {
        p.save_profile(&ProfileData { name: "FG".into(), alignment: a.into(), pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(200.0, z1)], ..Default::default() }).unwrap();
        let c = CorridorData {
            name: a.into(),
            alignment: a.into(),
            profile: "FG".into(),
            assembly: "Basic Road".into(),
            surface: None,
            start: None,
            end: None,
            frequency: 10.0,
            targets: vec![],
            elevation_targets: vec![],
            regions: vec![],
            slots: Default::default(),
            curve_frequency: None,
        };
        crate::project::write_json(&p.corridor_path(a), &c).unwrap();
    }
    (t, p)
}

#[test]
fn intersection_builds_and_follows_its_roads() {
    let (_t, p) = project("intersection-build");
    let b = p.create_intersection(&IntersectionRequest { primary: "Main".into(), secondary: "Side".into(), radius: 10.0, ..Default::default() }).unwrap();
    assert_eq!(b.name, "Intersection 1");
    let x = &p.intersections()[0];
    assert_eq!(x.returns.len(), 4);
    assert_eq!(x.offsets, ["Intersection 1 - Main Left Edge", "Intersection 1 - Main Right Edge", "Intersection 1 - Side Left Edge", "Intersection 1 - Side Right Edge"]);
    // Only over the reach: the curb returns' ends (86.5-113.5), a metre more.
    for o in &x.offsets {
        let l = p.alignment_stored(o).unwrap().offset_of.unwrap();
        assert_eq!((l.start, l.end, l.offset.abs()), (Some(85.5), Some(114.5), 3.5), "{o}");
    }
    assert_eq!(x.return_assembly.as_deref(), Some("Basic Road - Roadside"));
    assert!(p.assembly_copies().iter().any(|n| n == "Basic Road - Lanes"));
    // Each return has an alignment, a profile and a corridor that builds.
    for r in &x.returns {
        let ad = p.alignment_stored(&r.alignment).unwrap();
        assert_eq!(ad.kind, Some(AlignmentKind::CurbReturn));
        assert_eq!(p.profiles(&r.alignment).len(), 1);
        let c = p.corridor_stored(r.corridor.as_deref().unwrap()).unwrap();
        let inp = p.corridor_inputs(&c, &[]).unwrap();
        let secs = inp.build(&Alignment::new(&ad).unwrap(), &c).unwrap();
        assert!(secs.len() > 10, "{}", secs.len());
        // The shoulder runs along the outside of the return.
        assert!(secs[0].placed.get("ShoulderEdge_R").is_some());
    }
    // The secondary corridor is cut; the primary keeps its lanes through
    // the mouth, its roadside stops there (both sides: a four-way).
    let side = p.corridor_stored("Side").unwrap();
    assert_eq!(side.regions.len(), 4);
    let main: Vec<String> = p.corridor_stored("Main").unwrap().regions.iter().map(|r| format!("{:.1}-{:.1} {}", r.start, r.end, r.assembly)).collect();
    assert_eq!(main, ["0.0-86.5 Basic Road", "86.5-113.5 Basic Road - Lanes", "113.5-200.0 Basic Road"]);
    assert!(crate::corridor_state::read(&p.dir, "Side").out_of_date.is_some());
    assert!(crate::corridor_state::read(&p.dir, "Main").out_of_date.is_some());

    // Move the secondary 5 m east: the returns follow.
    let before = x.returns[0].sta_primary;
    p.save_alignment(&al("Side", &[(-100.0, 5.0), (100.0, 5.0)])).unwrap();
    let y = &p.intersections()[0];
    assert!((y.returns[0].sta_primary - before - 5.0).abs() < 1e-6, "{} → {}", before, y.returns[0].sta_primary);
    assert_eq!(p.corridor_stored("Side").unwrap().regions.len(), 4, "cut again from the regions before, not twice");
    // Raise the primary's profile 1 m: the return profiles follow.
    let r = &y.returns[0];
    let ends = || {
        let pv = p.profiles(&r.alignment).remove(0).pvis;
        (pv[0].elevation, pv.last().unwrap().elevation)
    };
    let (s0, e0) = ends();
    p.save_profile(&ProfileData { name: "FG".into(), alignment: "Main".into(), pvis: vec![Pvi::new(0.0, 101.0), Pvi::new(200.0, 105.0)], ..Default::default() }).unwrap();
    let (s1, e1) = ends();
    // One end is on Main (up 1 m), the other on Side (unchanged).
    let (ds, de) = (s1 - s0, e1 - e0);
    assert!(((ds - 1.0).abs() < 1e-9 && de.abs() < 1e-9) || (ds.abs() < 1e-9 && (de - 1.0).abs() < 1e-9), "{ds} {de}");

    // Delete: pieces go, the secondary corridor gets its regions back.
    p.delete_intersection("intersection 1").unwrap();
    assert!(p.intersections().is_empty());
    let side = p.corridor_stored("Side").unwrap();
    assert!(side.regions.is_empty());
    assert_eq!(side.profile, "FG", "back on the user's profile");
    assert!(p.corridor_stored("Main").unwrap().regions.is_empty());
    assert!(p.alignment_stored(&r.alignment).is_err());
    assert!(r.edge.as_ref().is_some_and(|e| p.alignment_stored(e).is_err()), "the corner edge goes too");
    assert!(p.profiles("Side").iter().all(|q| q.name == "FG"), "the tied profile goes");
    assert!(x.offsets.iter().all(|o| p.alignment_stored(o).is_err()), "its own edge offsets go");
}

/// Copies hunt: a design profile whose name holds `_` (`L104 FG_RP`, beside
/// a second design profile) could not be named: the typed line reads `_` as
/// a space and the lookup compared names exactly but for case.
#[test]
fn a_profile_name_with_an_underscore_can_be_named() {
    let (_t, p) = project("culdesac-underscore");
    let fg = p.profiles("Main").remove(0);
    p.save_profile(&ProfileData { name: "Main FG_RP".into(), ..fg.clone() }).unwrap();
    for typed in ["Main FG RP", "main fg_rp", "Main FG_RP"] {
        let c = p.design_profile("Main", Some(typed)).unwrap_or_else(|e| panic!("{typed}: {e}"));
        assert_eq!(c.name, "Main FG_RP", "{typed}");
    }
    assert_eq!(p.design_profile("Main", Some("fg")).unwrap().name, "FG");
    assert!(p.design_profile("Main", Some("Nope")).unwrap_err().to_string().contains("has no profile 'Nope'"));
    let b = p.create_culdesac(&CulDeSacRequest { alignment: "Main".into(), profile: Some("Main FG RP".into()), radius: 12.0, return_radius: 8.0, ..Default::default() }).unwrap();
    assert_eq!(p.culdesacs()[0].profile, "Main FG_RP", "{}", b.name);
}

#[test]
fn intersection_with_typed_offset_and_no_corridors() {
    let (_t, p) = project("intersection-typed");
    std::fs::remove_file(p.corridor_path("Side")).unwrap();
    let b = p.create_intersection(&IntersectionRequest { name: Some("X".into()), primary: "Main".into(), secondary: "Side".into(), radius: 9.0, offset: Some(4.0), ..Default::default() }).unwrap();
    let x = &p.intersections()[0];
    assert_eq!(x.primary_edges, Edges::flat(4.0));
    assert!(x.return_assembly.is_none() && x.returns.iter().all(|r| r.corridor.is_none()));
    assert_eq!(b.alignments.len(), 8, "4 offsets + 4 returns: {:?}", b.alignments);
    // The same name again is refused.
    assert!(p.create_intersection(&IntersectionRequest { name: Some("x".into()), primary: "Main".into(), secondary: "Side".into(), radius: 9.0, offset: Some(4.0), ..Default::default() }).is_err());
}

#[test]
fn culdesac_builds_and_follows_its_road() {
    let (_t, p) = project("culdesac-build");
    let b = p.create_culdesac(&CulDeSacRequest { alignment: "Main".into(), radius: 12.0, return_radius: 8.0, ..Default::default() }).unwrap();
    assert_eq!(b.name, "Cul-de-sac 1");
    let c = &p.culdesacs()[0];
    assert_eq!(c.loop_alignment, "Cul-de-sac 1 - Bulb");
    // The road's edge fall over its edge, carried over the radius.
    assert!((c.fall - (-0.07 / 3.5 * 12.0)).abs() < 1e-9);
    let road = p.corridor_stored("Main").unwrap();
    assert_eq!(road.regions.len(), 2);
    assert_eq!(road.regions[1].assembly, "Basic Road - Lanes");
    let lc = p.corridor_stored(c.loop_corridor.as_deref().unwrap()).unwrap();
    let ad = p.alignment_stored(&c.loop_alignment).unwrap();
    let secs = p.corridor_inputs(&lc, &[]).unwrap().build(&Alignment::new(&ad).unwrap(), &lc).unwrap();
    assert!(secs.len() > 20);
    // Lengthen the road 20 m: the bulb moves with its end.
    p.save_alignment(&al("Main", &[(0.0, -100.0), (0.0, 120.0)])).unwrap();
    p.save_profile(&ProfileData { name: "FG".into(), alignment: "Main".into(), pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(220.0, 104.0)], ..Default::default() }).unwrap();
    let far = Alignment::new(&p.alignment_stored(&c.loop_alignment).unwrap()).unwrap().chords(0.0, 0.5).unwrap().into_iter().map(|(_, q)| q.e).fold(f64::MIN, f64::max);
    assert!((far - 132.0).abs() < 0.01, "{far}");
    p.delete_culdesac("Cul-de-sac 1").unwrap();
    assert!(p.corridor_stored("Main").unwrap().regions.is_empty());
}

/// Day plan: a rebuild keeps the secondary corridor's regions the user
/// edited since the cut, as they were, and cuts the rest again; a second
/// rebuild still keeps them, and an intersection file from before the cut
/// was remembered (no `made`) keeps a content edit too.
#[test]
fn a_rebuild_keeps_hand_edited_secondary_regions() {
    let (_t, p) = project("intersection-keep-edits");
    p.create_intersection(&IntersectionRequest { primary: "Main".into(), secondary: "Side".into(), radius: 10.0, ..Default::default() }).unwrap();
    let cut = p.corridor_stored("Side").unwrap().regions;
    assert_eq!(cut.len(), 4);
    assert!(p.intersections()[0].secondary_corridor.as_ref().unwrap().made.is_some());
    let lanes = |rs: &[Region]| rs.iter().filter(|r| r.assembly == "Basic Road - Lanes").map(|r| r.start).collect::<Vec<_>>();
    let lanes0 = lanes(&cut);
    assert_eq!(lanes0.len(), 2);
    // The user sets the first region's frequency.
    let mut side = p.corridor_stored("Side").unwrap();
    side.regions[0].frequency = Some(5.0);
    crate::project::write_json(&p.corridor_path("Side"), &side).unwrap();

    // Main moves 5 m east: the crossing moves 5 m up Side.
    p.save_alignment(&al("Main", &[(5.0, -100.0), (5.0, 100.0)])).unwrap();
    let after = p.corridor_stored("Side").unwrap().regions;
    assert_eq!(after[0].frequency, Some(5.0), "{after:?}");
    assert_eq!((after[0].start, after[0].end), (cut[0].start, cut[0].end), "kept as it was");
    let moved: Vec<f64> = lanes0.iter().map(|s| s + 5.0).collect();
    let now = lanes(&after);
    assert!(now.len() == 2 && now.iter().zip(&moved).all(|(a, b)| (a - b).abs() < 1e-6), "{now:?} vs {moved:?}");
    // The cut's own regions, plus the remnant after the kept one.
    assert_eq!(after.len(), 5, "{after:?}");

    // A second rebuild still keeps it.
    p.rebuild_intersection("Intersection 1").unwrap();
    assert_eq!(p.corridor_stored("Side").unwrap().regions, after);

    // An old file (no `made`): a content edit is still told apart.
    let path = p.intersection_path("Intersection 1");
    let mut x = p.intersections().remove(0);
    x.secondary_corridor.as_mut().unwrap().made = None;
    x.primary_corridor.as_mut().unwrap().made = None;
    crate::project::write_json(&path, &x).unwrap();
    assert!(!std::fs::read_to_string(&path).unwrap().contains("\"made\""));
    p.rebuild_intersection("Intersection 1").unwrap();
    assert_eq!(p.corridor_stored("Side").unwrap().regions[0].frequency, Some(5.0));

    // With no edit left, the rebuild cuts as before.
    let mut side = p.corridor_stored("Side").unwrap();
    side.regions.retain(|r| r.frequency.is_none());
    side.regions[0].start = cut[0].start;
    crate::project::write_json(&p.corridor_path("Side"), &side).unwrap();
    p.save_alignment(&al("Main", &[(0.0, -100.0), (0.0, 100.0)])).unwrap();
    assert_eq!(p.corridor_stored("Side").unwrap().regions, cut);
}

/// A cul-de-sac rebuild keeps the road corridor's hand-edited region too.
#[test]
fn a_culdesac_rebuild_keeps_hand_edited_road_regions() {
    let (_t, p) = project("culdesac-keep-edits");
    p.create_culdesac(&CulDeSacRequest { alignment: "Main".into(), radius: 12.0, return_radius: 8.0, ..Default::default() }).unwrap();
    let mut road = p.corridor_stored("Main").unwrap();
    assert_eq!(road.regions.len(), 2);
    road.regions[0].frequency = Some(2.5);
    crate::project::write_json(&p.corridor_path("Main"), &road).unwrap();
    let b = p.rebuild_culdesac("Cul-de-sac 1").unwrap();
    assert!(b.notes.iter().any(|n| n.contains("keeps 1 hand-edited region")), "{:?}", b.notes);
    let after = p.corridor_stored("Main").unwrap();
    assert_eq!(after.regions, road.regions);
}

// ── Corner pavement, the primary's mouth, the tie, out of date ──────────

/// The corner inside a curb return is paved: the return corridor's lanes
/// on its left reach the two roads' edges (no width at the return's ends,
/// R(√2 − 1) at its middle on a square crossing), at their elevations,
/// with the pavement layers.
#[test]
fn the_corner_inside_a_curb_return_is_paved() {
    let (_t, p) = project("intersection-corner");
    p.create_intersection(&IntersectionRequest { primary: "Main".into(), secondary: "Side".into(), radius: 10.0, ..Default::default() }).unwrap();
    let x = &p.intersections()[0];
    assert!(p.assembly_copies().iter().any(|n| n == "Basic Road - Roadside + Corner"));
    for r in &x.returns {
        let c = p.corridor_stored(r.corridor.as_deref().unwrap()).unwrap();
        assert_eq!(c.assembly, "Basic Road - Roadside + Corner");
        let edge = r.edge.as_deref().unwrap();
        assert_eq!(c.targets, [crate::corridor::Target { point: "EOP_L".into(), alignment: edge.into() }]);
        assert_eq!(c.elevation_targets.len(), 1);
        let ad = p.alignment_stored(&r.alignment).unwrap();
        let ra = Alignment::new(&ad).unwrap();
        let secs = p.corridor_inputs(&c, &[]).unwrap().build(&ra, &c).unwrap();
        let width = |s: &crate::corridor::CorridorSection| -s.placed.get("EOP_L").unwrap().0;
        let (first, last) = (&secs[0], secs.last().unwrap());
        assert!(width(first).abs() < 1e-3 && width(last).abs() < 1e-3, "{} {}", width(first), width(last));
        let mid = secs.iter().min_by(|a, b| (a.station - ra.length / 2.0).abs().total_cmp(&(b.station - ra.length / 2.0).abs())).unwrap();
        // The ray from the return's centre at angle φ along the arc meets
        // the nearer edge R / cos φ out (φ from that edge's tangent point):
        // R(√2 − 1) at the middle.
        let phi = (mid.station - ra.sta_start) / 10.0;
        let expect = 10.0 / phi.min(std::f64::consts::FRAC_PI_2 - phi).cos() - 10.0;
        let w = width(mid);
        assert!((w - expect).abs() < 1e-3 && (expect - 10.0 * (2f64.sqrt() - 1.0)).abs() < 0.3, "{w} vs {expect}");
        for s in &secs {
            let phi = (s.station - ra.sta_start) / 10.0;
            let expect = 10.0 / phi.min(std::f64::consts::FRAC_PI_2 - phi).cos() - 10.0;
            assert!((width(s) - expect).abs() < 1e-3, "{}: {} vs {expect}", s.station, width(s));
        }
        // The corner's outer point sits on a road's edge, at its elevation.
        let i = mid.placed.points.iter().position(|q| q.0 == "EOP_L").unwrap();
        let (pt, z) = mid.world[i];
        let edge_z = |road: &str, z0: f64, z1: f64| {
            let a = Alignment::new(&p.alignment_stored(road).unwrap()).unwrap();
            let (s, o) = a.station_offset(pt).unwrap();
            (o.abs(), z0 + (z1 - z0) * s / 200.0 - 0.07)
        };
        let (om, zm) = edge_z("Main", 100.0, 104.0);
        let (os, _) = edge_z("Side", 100.0, 100.0);
        assert!((om - 3.5).abs() < 0.02 || (os - 3.5).abs() < 0.02, "{om} {os}");
        if (om - 3.5).abs() < 0.02 {
            assert!((z - zm).abs() < 0.01, "{z} vs {zm}");
        }
        // The pavement layers come with the lane.
        assert!(mid.placed.shapes.iter().any(|s| s.1 == "Pavement" && s.2.iter().all(|q| q.0 < 1e-9)), "{:?}", mid.placed.shapes);
    }
}

/// The primary's roadside stops across the secondary's mouth: on a tee,
/// only on the side the secondary leaves from.
#[test]
fn a_tee_cuts_the_primary_roadside_on_its_side_only() {
    let a = Alignment::new(&al("A", &[(0.0, -100.0), (0.0, 100.0)])).unwrap();
    let b = Alignment::new(&al("B", &[(0.0, 0.0), (100.0, 0.0)])).unwrap();
    let (pa, pb) = (flat_profile(200.0, 100.0, 100.0), flat_profile(100.0, 100.0, 100.0));
    let e = Edges::flat(4.0);
    let d = design(&Road { alignment: &a, profile: &pa, edges: e, name: "A" }, &Road { alignment: &b, profile: &pb, edges: e, name: "B" }, 8.0, None).unwrap();
    let mut c = CorridorData {
        name: "A".into(),
        alignment: "A".into(),
        profile: "FG".into(),
        assembly: "Road".into(),
        surface: None,
        start: None,
        end: None,
        frequency: 10.0,
        targets: vec![],
        elevation_targets: vec![],
        regions: vec![],
        slots: Default::default(),
        curve_frequency: None,
    };
    split_primary(&mut c, &a, &d, "Lanes", "No Left", "No Right").unwrap();
    let r: Vec<String> = c.regions.iter().map(|r| format!("{:.1}-{:.1} {}", r.start, r.end, r.assembly)).collect();
    assert_eq!(r, ["0.0-88.0 Road", "88.0-112.0 No Left", "112.0-200.0 Road"]);
}

#[test]
fn without_roadside_keeps_the_lanes_and_the_other_side() {
    let (file, subs) = crate::starter::assembly("Basic Road").unwrap();
    let codes = PCodeLibrary::default();
    let nl = without_roadside(&file, &subs, -1);
    assert_eq!(nl.name, "Basic Road - No Left Roadside");
    let placed = nl.resolve_with(&subs, &codes).unwrap().place(None).unwrap();
    assert!(placed.get("EOP_L").is_some() && placed.get("EOP_R").is_some(), "lanes both sides");
    assert!(placed.get("ShoulderEdge_R").is_some() && placed.get("ShoulderEdge_L").is_none());
    let nr = without_roadside(&file, &subs, 1);
    let placed = nr.resolve_with(&subs, &codes).unwrap().place(None).unwrap();
    assert!(placed.get("ShoulderEdge_L").is_some() && placed.get("ShoulderEdge_R").is_none());
    // The daylight follows its shoulder to the side that stays.
    assert!(nr.pieces.iter().any(|q| q.attach.as_deref() == Some("ShoulderEdge_L")));
}

/// The secondary's profile meets the primary's surface at the primary's
/// edges and is the user's own outside the curb returns; the secondary
/// corridor runs on it; the user's profile is left as it was.
#[test]
fn the_secondary_profile_is_tied_to_the_primary_crown() {
    let (_t, p) = project("intersection-tie");
    p.create_intersection(&IntersectionRequest { primary: "Main".into(), secondary: "Side".into(), radius: 10.0, ..Default::default() }).unwrap();
    let x = p.intersections().remove(0);
    assert_eq!(x.tie_profile.as_deref(), Some("FG - Tied"));
    assert_eq!(p.corridor_stored("Side").unwrap().profile, "FG - Tied");
    let user = p.profiles("Side").into_iter().find(|q| q.name == "FG").unwrap();
    assert_eq!(user.pvis.len(), 2, "the user's profile is not touched");
    let tied = p.profiles("Side").into_iter().find(|q| q.name == "FG - Tied").unwrap().profile().unwrap();
    // Main rises 2 %: crown 102 at the crossing, its edges 7 cm lower.
    let z = |s: f64| tied.elevation_at(s).unwrap();
    assert!((z(100.0) - 102.0).abs() < 1e-6, "{}", z(100.0));
    assert!((z(96.5) - 101.93).abs() < 1e-6 && (z(103.5) - 101.93).abs() < 1e-6, "{} {}", z(96.5), z(103.5));
    // The user's profile outside the curb returns' ends (86.5, 113.5).
    for s in [0.0, 50.0, 86.5, 113.5, 150.0, 200.0] {
        assert!((z(s) - 100.0).abs() < 1e-6, "{s}: {}", z(s));
    }
    // Smooth into the user's profile: no step in grade at the reach's end.
    let g = |s: f64| (z(s + 0.5) - z(s - 0.5)) / 1.0;
    // (the blend climbs 1.93 m over 10 m: 19 % on average, 29 % at most)
    assert!(g(86.5).abs() < 0.03 && g(85.5).abs() < 1e-9, "{}", g(86.5));
    // The curb returns follow the tied profile at the secondary's end.
    let r = &x.returns[0];
    let pv = p.profiles(&r.alignment).remove(0).pvis;
    let ends = [pv[0].elevation, pv.last().unwrap().elevation];
    assert!(ends.iter().any(|e| (e - (100.0 - 0.07)).abs() < 1e-6), "{ends:?}");
    // A new intersection with no profile named still finds the user's.
    assert_eq!(p.design_profile("Side", None).unwrap().name, "FG");
}

/// Old intersection files (before the corner, the mouth cut and the tie)
/// still read, and their next rebuild adds all three.
#[test]
fn an_old_intersection_file_reads_and_rebuilds() {
    let (_t, p) = project("intersection-old-file");
    p.create_intersection(&IntersectionRequest { primary: "Main".into(), secondary: "Side".into(), radius: 10.0, ..Default::default() }).unwrap();
    let path = p.intersection_path("Intersection 1");
    let mut v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let o = v.as_object_mut().unwrap();
    for k in ["primary_corridor", "tie", "tie_profile", "inputs", "out_of_date"] {
        o.remove(k);
    }
    o.get_mut("secondary_corridor").unwrap().as_object_mut().unwrap().remove("profile");
    for r in o.get_mut("returns").unwrap().as_array_mut().unwrap() {
        r.as_object_mut().unwrap().remove("edge");
    }
    std::fs::write(&path, v.to_string()).unwrap();
    // As an old build left them: the primary uncut, the secondary on its
    // own profile, no tied profile.
    let mut main = p.corridor_stored("Main").unwrap();
    main.regions.clear();
    crate::project::write_json(&p.corridor_path("Main"), &main).unwrap();
    let mut side = p.corridor_stored("Side").unwrap();
    side.profile = "FG".into();
    crate::project::write_json(&p.corridor_path("Side"), &side).unwrap();
    p.delete_profile("Side", "FG - Tied").unwrap();
    let x = p.intersections().remove(0);
    assert!(x.primary_corridor.is_none() && x.tie.is_empty() && x.returns.iter().all(|r| r.edge.is_none()));
    assert_eq!(p.intersection_out_of_date(&x), None, "no inputs kept: taken as up to date");
    p.rebuild_intersection("Intersection 1").unwrap();
    let x = p.intersections().remove(0);
    assert!(x.primary_corridor.is_some() && !x.tie.is_empty() && x.returns.iter().all(|r| r.edge.is_some()));
    assert_eq!(x.secondary_corridor.unwrap().profile.as_deref(), Some("FG"), "the corridor's own profile, not the tied one");
}

/// An assembly edit makes the intersection out of date; it is rebuilt
/// when its corridors rebuild after a save (and waits when none does),
/// and its edges follow the new lane width.
#[test]
fn an_assembly_change_makes_the_intersection_out_of_date() {
    let (_t, p) = project("intersection-stale");
    p.create_intersection(&IntersectionRequest { primary: "Main".into(), secondary: "Side".into(), radius: 10.0, ..Default::default() }).unwrap();
    let x = p.intersections().remove(0);
    assert_eq!(p.intersection_out_of_date(&x), None);
    // The lanes widen to 4 m in the project's Basic Road.
    let (mut file, _) = p.load_assembly_copy("Basic Road").unwrap();
    file.pieces[0].values.push(crate::subassembly::Parameter::new("Width".to_owned(), crate::subassembly::ParameterValue::Number(4.0)));
    p.save_derived_assembly(&file).unwrap();
    let x = p.intersections().remove(0);
    assert!(p.intersection_out_of_date(&x).unwrap().contains("changed"));
    // No corridor of it rebuilds after a save: it waits.
    let run = p.rebuild_stale_intersections(&|_| false);
    assert!(run.rebuilt.is_empty() && run.waiting.len() == 1, "{run:?}");
    let run = p.rebuild_stale_intersections(&|c| c == "Side");
    assert_eq!(run.rebuilt.len(), 1, "{run:?}");
    let x = p.intersections().remove(0);
    assert_eq!(p.intersection_out_of_date(&x), None);
    assert!((x.primary_edges.right - 4.0).abs() < 1e-9 && (x.secondary_edges.left - 4.0).abs() < 1e-9, "{:?}", x.secondary_edges);
    let off = |n: &str| p.alignment_stored(n).unwrap().offset_of.unwrap().offset;
    assert_eq!(off("Intersection 1 - Main Right Edge"), 4.0, "{:?}", x.offsets);
    assert_eq!(x.offsets.len(), 4);
    // The curb returns moved out with the edges: 14 m from the crossing.
    assert!(x.returns.iter().all(|r| ((r.sta_primary - 100.0).abs() - 14.0).abs() < 1e-6));
    // A save whose rebuild fails marks it, with why.
    let mut prof = p.profiles("Side").into_iter().find(|q| q.name == "FG").unwrap();
    prof.pvis = vec![Pvi::new(0.0, 100.0), Pvi::new(50.0, 100.0)];
    p.save_profile(&prof).unwrap();
    let x = p.intersections().remove(0);
    assert!(p.intersection_out_of_date(&x).is_some_and(|w| w.contains("no elevation")), "{:?}", x.out_of_date);
}

/// The primary's corridor given another assembly after the cut (typed
/// `RD_CORRIDOR … ASSEMBLY=`): the intersection reads out of date, and its
/// rebuild cuts the new assembly (not the old one) and keeps it as the
/// corridor's; deleting the intersection gives the corridor back with it.
#[test]
fn a_changed_corridor_assembly_is_kept_and_recut() {
    let (_t, p) = project("intersection-base-assembly");
    p.create_intersection(&IntersectionRequest { primary: "Main".into(), secondary: "Side".into(), radius: 10.0, ..Default::default() }).unwrap();
    // "Wide Road": Basic Road with 4 m lanes.
    let (mut file, _) = p.load_assembly_copy("Basic Road").unwrap();
    file.name = "Wide Road".into();
    file.pieces[0].values.push(crate::subassembly::Parameter::new("Width".to_owned(), crate::subassembly::ParameterValue::Number(4.0)));
    p.save_derived_assembly(&file).unwrap();
    let mut c = p.corridor_stored("Main").unwrap();
    c.assembly = "Wide Road".into();
    crate::project::write_json(&p.corridor_path("Main"), &c).unwrap();
    let x = p.intersections().remove(0);
    assert!(p.intersection_out_of_date(&x).is_some(), "the base assembly changed");
    p.rebuild_intersection(&x.name).unwrap();
    let c = p.corridor_stored("Main").unwrap();
    assert_eq!(c.assembly, "Wide Road");
    let r: Vec<&str> = c.regions.iter().map(|r| r.assembly.as_str()).collect();
    assert!(r.iter().all(|a| a.starts_with("Wide Road")) && r.iter().any(|a| a.contains(" - ")), "{r:?}");
    let x = p.intersections().remove(0);
    assert!((x.primary_edges.right - 4.0).abs() < 1e-9, "{:?}", x.primary_edges);
    assert_eq!(p.intersection_out_of_date(&x), None);
    p.delete_intersection(&x.name).unwrap();
    let c = p.corridor_stored("Main").unwrap();
    assert_eq!((c.assembly.as_str(), c.regions.len()), ("Wide Road", 0));
}

// ── T-intersections ─────────────────────────────────────────────────────

fn tee_design(b: &[(f64, f64)]) -> Result<Design> {
    let a = Alignment::new(&al("A", &[(0.0, -100.0), (0.0, 100.0)])).unwrap();
    let b = Alignment::new(&al("B", b)).unwrap();
    let (pa, pb) = (flat_profile(200.0, 100.0, 100.0), flat_profile(200.0, 100.0, 100.0));
    let e = Edges::flat(4.0);
    design(&Road { alignment: &a, profile: &pa, edges: e, name: "A" }, &Road { alignment: &b, profile: &pb, edges: e, name: "B" }, 8.0, None)
}

fn corridor_on(name: &str) -> CorridorData {
    CorridorData {
        name: name.into(),
        alignment: name.into(),
        profile: "FG".into(),
        assembly: "Road".into(),
        surface: None,
        start: None,
        end: None,
        frequency: 10.0,
        targets: vec![],
        elevation_targets: vec![],
        regions: vec![],
        slots: Default::default(),
        curve_frequency: None,
    }
}

/// A secondary that ends near the primary meets it as a T: short of its
/// centreline or past it, within the tolerance (here the 4 m edge).
#[test]
fn a_secondary_ending_near_the_primary_is_a_tee() {
    // B runs south from n = 100 and stops 0.3 m short of A, on it, 1 m past it.
    for stop in [0.3, 0.0, -1.0] {
        let d = tee_design(&[(100.0, 0.0), (stop, 0.0)]).unwrap_or_else(|e| panic!("{stop}: {e}"));
        assert_eq!(d.tee, Some(TeeEnd::End), "{stop}");
        assert_eq!(d.returns.len(), 2, "{stop}: {:?}", d.skipped);
        assert!(d.returns.iter().all(|r| r.quadrant[0] < 0), "both on A's left (north)");
        assert!((d.sta_primary - 100.0).abs() < 1e-6, "{}", d.sta_primary);
        // Returns end 12 m from A's centreline: B station 88 (B starts at n = 100).
        for r in &d.returns {
            assert!((r.sta_secondary - 88.0).abs() < 1e-6 && ((r.sta_primary - 100.0).abs() - 12.0).abs() < 1e-6, "{stop}: {} {}", r.sta_secondary, r.sta_primary);
        }
        // B meets A's north edge (n = 4) at station 96; nothing past A.
        assert!((d.edge_stations[0].unwrap() - 96.0).abs() < 1e-6 && d.edge_stations[1].is_none(), "{:?}", d.edge_stations);
        let mut c = corridor_on("B");
        let b = Alignment::new(&al("B", &[(100.0, 0.0), (stop, 0.0)])).unwrap();
        split_secondary(&mut c, &b, &d, Some("Lanes")).unwrap();
        let r: Vec<String> = c.regions.iter().map(|r| format!("{:.1}-{:.1} {}", r.start, r.end, r.assembly)).collect();
        let (s0, s1) = (88.0, 96.0);
        assert_eq!(r, [format!("0.0-{s0:.1} Road"), format!("{s0:.1}-{s1:.1} Lanes")], "{stop}: the corridor ends at A's edge");
        // The primary's roadside stops on the north only.
        let a = Alignment::new(&al("A", &[(0.0, -100.0), (0.0, 100.0)])).unwrap();
        let mut c = corridor_on("A");
        split_primary(&mut c, &a, &d, "Lanes", "No Left", "No Right").unwrap();
        let r: Vec<String> = c.regions.iter().map(|r| format!("{:.1}-{:.1} {}", r.start, r.end, r.assembly)).collect();
        assert_eq!(r, ["0.0-88.0 Road", "88.0-112.0 No Left", "112.0-200.0 Road"], "{stop}");
    }
}

/// A secondary that starts near the primary, and one at a skew.
#[test]
fn a_tee_from_the_start_and_at_a_skew() {
    // B starts 0.4 m south of A and runs south: the corners are on A's right.
    let d = tee_design(&[(-0.4, 0.0), (-100.0, 0.0)]).unwrap();
    assert_eq!(d.tee, Some(TeeEnd::Start));
    assert_eq!(d.returns.len(), 2, "{:?}", d.skipped);
    assert!(d.returns.iter().all(|r| r.quadrant[0] > 0 && r.sta_secondary > 0.0));
    assert!(d.edge_stations[0].is_none() && (d.edge_stations[1].unwrap() - 3.6).abs() < 1e-6, "{:?}", d.edge_stations);
    // B arrives at 60° and stops on A.
    let d = tee_design(&[(100.0, 100.0 / 3f64.sqrt()), (0.0, 0.0)]).unwrap();
    assert_eq!(d.tee, Some(TeeEnd::End));
    assert_eq!(d.returns.len(), 2, "{:?}", d.skipped);
    assert!(d.returns.iter().all(|r| r.quadrant[0] < 0));
    // The north edge (n = 4) is 4 / sin 60° back along B from its end.
    let len = (100.0f64.powi(2) + (100.0 / 3f64.sqrt()).powi(2)).sqrt();
    assert!((d.edge_stations[0].unwrap() - (len - 4.0 / (60f64.to_radians().sin()))).abs() < 1e-6, "{:?}", d.edge_stations);
}

/// Too far from the primary, past the primary's end, end to end in line,
/// or at a corner: refused, each with its reason.
#[test]
fn a_tee_needs_the_secondary_end_on_the_primary() {
    // 16 m short: past T_EXTEND_MAX.
    let e = tee_design(&[(100.0, 0.0), (16.0, 0.0)]).unwrap_err().to_string();
    assert!(e.contains("don't cross") && e.contains("within 4.00 m") && e.contains("within 15 m"), "{e}");
    // 10 m from A but heading along it: its end line never reaches A.
    let e = tee_design(&[(10.0, -60.0), (10.0, 20.0)]).unwrap_err().to_string();
    assert!(e.contains("don't cross"), "{e}");
    // Ends 0.2 m from the line A would make carried on past its end.
    let e = tee_design(&[(100.0, 120.0), (0.2, 120.0)]).unwrap_err().to_string();
    assert!(e.contains("don't cross"), "{e}");
    // B carries on from A's end, in line: one road.
    let e = tee_design(&[(0.0, 100.3), (0.0, 200.0)]).unwrap_err().to_string();
    assert!(e.contains("continues 'A' end to end") && e.contains("one road"), "{e}");
    // B leaves A's end at a right angle: a corner.
    let e = tee_design(&[(0.0, 100.0), (100.0, 100.0)]).unwrap_err().to_string();
    assert!(e.contains("meet at their ends") && e.contains("90°"), "{e}");
    // B leaves beside A's end heading back along it (13°): side by side,
    // not a corner.
    let e = tee_design(&[(3.9, 100.0), (30.0, -10.0)]).unwrap_err().to_string();
    assert!(e.contains("side by side") && e.contains("13°") && !e.contains("corner"), "{e}");
    // A ends on B's middle: the roles are swapped.
    let a = Alignment::new(&al("A", &[(0.0, -100.0), (0.0, 0.0)])).unwrap();
    let b = Alignment::new(&al("B", &[(-100.0, 0.0), (100.0, 0.0)])).unwrap();
    let pr = flat_profile(200.0, 100.0, 100.0);
    let e = design(&Road { alignment: &a, profile: &pr, edges: Edges::flat(4.0), name: "A" }, &Road { alignment: &b, profile: &pr, edges: Edges::flat(4.0), name: "B" }, 8.0, None)
        .unwrap_err()
        .to_string();
    assert!(e.contains("make 'B' the primary"), "{e}");
}

#[test]
fn t_tolerance_is_the_narrower_edge_or_half_a_metre() {
    assert_eq!(t_tolerance(&Edges::flat(3.5)), 3.5);
    assert_eq!(t_tolerance(&Edges { left: 3.0, right: 5.0, fall_left: 0.0, fall_right: 0.0 }), 3.0);
    assert_eq!(t_tolerance(&Edges::flat(0.0)), T_TOLERANCE_MIN);
}

/// A whole T build: Side runs south and stops 0.3 m short of Main. Two
/// curb returns north of Main; Side's corridor stops at Main's north edge;
/// Main's roadside is cut on the north only; corners paved; Side tied to
/// Main's crown up to its end.
#[test]
fn a_tee_intersection_builds() {
    let (_t, p) = project("intersection-tee");
    p.save_alignment(&al("Side", &[(100.0, 0.0), (0.3, 0.0)])).unwrap();
    let b = p.create_intersection(&IntersectionRequest { primary: "Main".into(), secondary: "Side".into(), radius: 10.0, ..Default::default() }).unwrap();
    let x = p.intersections().remove(0);
    assert_eq!(x.tee, Some(TeeEnd::End));
    assert_eq!(x.returns.len(), 2, "{:?}", b.notes);
    assert!(!b.notes.iter().any(|n| n.contains("No curb return") || n.contains("not")), "{:?}", b.notes);
    assert!(x.returns.iter().all(|r| r.quadrant[0] < 0 && r.edge.is_some() && r.corridor.is_some()), "{:?}", x.returns);
    let main: Vec<String> = p.corridor_stored("Main").unwrap().regions.iter().map(|r| format!("{:.1}-{:.1} {}", r.start, r.end, r.assembly)).collect();
    assert_eq!(main, ["0.0-86.5 Basic Road", "86.5-113.5 Basic Road - No Left Roadside", "113.5-200.0 Basic Road"]);
    let side = p.corridor_stored("Side").unwrap();
    assert_eq!(side.profile, "FG - Tied");
    let r: Vec<String> = side.regions.iter().map(|r| format!("{:.1}-{:.1} {}", r.start, r.end, r.assembly)).collect();
    assert_eq!(r, ["0.0-86.5 Basic Road", "86.5-96.5 Basic Road - Lanes"], "ends at Main's edge (station 96.5)");
    // The tie: Main's surface at its edge and at Side's end.
    let tied = p.profiles("Side").into_iter().find(|q| q.name == "FG - Tied").unwrap().profile().unwrap();
    let z = |s: f64| tied.elevation_at(s).unwrap();
    assert!((z(96.5) - 101.93).abs() < 1e-6, "{}", z(96.5));
    assert!((z(99.7) - (102.0 - 0.07 * 0.3 / 3.5)).abs() < 1e-6, "{}", z(99.7));
    assert!((z(50.0) - 100.0).abs() < 1e-9);
    // Each return's corridor builds.
    for r in &x.returns {
        let c = p.corridor_stored(r.corridor.as_deref().unwrap()).unwrap();
        let secs = p.corridor_inputs(&c, &[]).unwrap().build(&Alignment::new(&p.alignment_stored(&r.alignment).unwrap()).unwrap(), &c).unwrap();
        assert!(secs.len() > 10);
    }
    // Moving Side 2 m east rebuilds it, a T still.
    p.save_alignment(&al("Side", &[(100.0, 2.0), (0.3, 2.0)])).unwrap();
    let y = p.intersections().remove(0);
    assert_eq!(y.tee, Some(TeeEnd::End));
    assert!(y.out_of_date.is_none() && y.returns.len() == 2 && y.returns.iter().all(|r| r.quadrant[0] < 0));
    assert!((y.station - 102.0).abs() < 1e-6, "{}", y.station);
    // An old file (no `tee`) reads.
    let mut v = serde_json::to_value(&y).unwrap();
    v.as_object_mut().unwrap().remove("tee");
    let old: IntersectionData = serde_json::from_value(v).unwrap();
    assert_eq!(old.tee, None);
}

/// A secondary ending too far from the primary is refused with the real
/// T tolerance (the primary's 3.5 m edge, or the typed OFFSET=), not the
/// probe's 0.5 m, and the refusal leaves no split assemblies behind.
#[test]
fn a_refused_tee_names_its_tolerance_and_saves_nothing() {
    let (_t, p) = project("intersection-tee-refused");
    let req = |offset: Option<f64>| IntersectionRequest { primary: "Main".into(), secondary: "Side".into(), radius: 10.0, offset, ..Default::default() };
    // 16 m short: past every probe and past T_EXTEND_MAX.
    p.save_alignment(&al("Side", &[(100.0, 0.0), (16.0, 0.0)])).unwrap();
    let e = p.create_intersection(&req(None)).unwrap_err().to_string();
    assert!(e.contains("within 3.50 m") && e.contains("within 15 m"), "{e}");
    assert!(!p.assembly_copies().iter().any(|n| n.contains(" - ")), "{:?}", p.assembly_copies());
    let e = p.create_intersection(&req(Some(4.0))).unwrap_err().to_string();
    assert!(e.contains("within 4.00 m"), "{e}");
    assert!(p.intersections().is_empty() && !p.assembly_copies().iter().any(|n| n.contains(" - ")));
}

/// A T whose end is within the tolerance but whose carried-on line misses
/// the primary, and a crossing whose edge offset can't be built, are
/// refused before any edge offset alignment or split assembly is saved.
#[test]
fn a_refused_intersection_leaves_no_edge_offsets() {
    let (_t, p) = project("intersection-refused-offsets");
    let names = |p: &Project| p.alignments().into_iter().filter_map(|a| a.name).collect::<Vec<_>>();
    let before = names(&p);
    // Side ends 2 m from Main heading along it (parallel): within the 4 m
    // tolerance, but carried on it never crosses.
    p.save_alignment(&al("Side", &[(2.0, -60.0), (2.0, 20.0)])).unwrap();
    let e = p.create_intersection(&IntersectionRequest { primary: "Main".into(), secondary: "Side".into(), radius: 10.0, offset: Some(4.0), ..Default::default() }).unwrap_err().to_string();
    assert!(e.contains("carried on"), "{e}");
    assert_eq!(names(&p), before, "{e}");
    // Main with a 3 m curve inside the reach (just past the curb returns'
    // ends): its 3.5 m edge offset can't be built; the message names the road.
    p.save_alignment(&al("Side", &[(-100.0, 0.0), (100.0, 0.0)])).unwrap();
    let pis = [Pi::new(Point::new(0.0, -100.0), None), Pi::new(Point::new(0.0, 16.0), Some(3.0)), Pi::new(Point::new(-60.0, 16.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Main".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    let e = p.create_intersection(&IntersectionRequest { primary: "Main".into(), secondary: "Side".into(), radius: 10.0, ..Default::default() }).unwrap_err().to_string();
    assert!(e.contains("edge offset of 'Main'") && e.contains("too tight"), "{e}");
    assert_eq!(names(&p), before);
    assert!(!p.assembly_copies().iter().any(|n| n.contains(" - ")), "{:?}", p.assembly_copies());
}

/// A tight curve on a road far from the intersection doesn't refuse it:
/// the edge offsets are made and checked over the intersection's reach.
#[test]
fn a_tight_curve_elsewhere_on_a_road_is_fine() {
    let (_t, p) = project("intersection-tight-elsewhere");
    // A 3 m curve at Main's station ~180, 80 m from the crossing.
    let pis = [Pi::new(Point::new(0.0, -100.0), None), Pi::new(Point::new(0.0, 80.0), Some(3.0)), Pi::new(Point::new(20.0, 100.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Main".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    let b = p.create_intersection(&IntersectionRequest { primary: "Main".into(), secondary: "Side".into(), radius: 10.0, ..Default::default() }).unwrap();
    let x = p.intersections().remove(0);
    assert_eq!(x.returns.len(), 4, "{:?}", b.notes);
    assert!(!b.notes.iter().any(|n| n.contains("not paved")), "{:?}", b.notes);
    let l = p.alignment_stored("Intersection 1 - Main Right Edge").unwrap().offset_of.unwrap();
    assert!((l.start.unwrap() - 85.5).abs() < 1e-6 && (l.end.unwrap() - 114.5).abs() < 1e-6, "{l:?}");
    // An existing whole-length offset of Side is reused, not doubled.
    let link = OffsetOf { parent: "Side".into(), offset: 3.5, ..Default::default() };
    let sa = Alignment::new(&p.alignment_stored("Side").unwrap()).unwrap();
    let geom = build::offset_of(&sa, &link).unwrap();
    p.save_alignment(&AlignmentData { name: Some("Side Right".into()), sta_start: Some(0.0), coord_geom: geom, offset_of: Some(link), ..Default::default() }).unwrap();
    p.rebuild_intersection("Intersection 1").unwrap();
    let x = p.intersections().remove(0);
    assert!(x.offsets.iter().any(|o| o == "Side Right"), "{:?}", x.offsets);
    assert!(p.alignment_stored("Intersection 1 - Side Right Edge").is_err(), "its own one no longer used goes");
}

/// User (Lewvan): side roads drawn to stop ~11 m short of the main road.
/// An end within T_EXTEND_MAX whose end line carried on reaches the
/// primary is a T, the secondary extended to the primary's centreline.
#[test]
fn a_tee_that_stops_short_is_extended_to_the_primary() {
    // B runs south from n = 100 and stops 11 m short of A; as if it ran on
    // to A (station 100): returns at 88, A's north edge at 96.
    let d = tee_design(&[(100.0, 0.0), (11.0, 0.0)]).unwrap();
    assert_eq!(d.tee, Some(TeeEnd::End));
    assert_eq!(d.returns.len(), 2, "{:?}", d.skipped);
    assert!((d.sta_primary - 100.0).abs() < 1e-6);
    assert!(d.returns.iter().all(|r| (r.sta_secondary - 88.0).abs() < 1e-6), "{:?}", d.returns.iter().map(|r| r.sta_secondary).collect::<Vec<_>>());
    assert!((d.edge_stations[0].unwrap() - 96.0).abs() < 1e-6, "{:?}", d.edge_stations);
    // From its start, at a skew: B starts 12 m off A along a 60° line.
    let (s, c) = (60f64.to_radians().sin(), 60f64.to_radians().cos());
    // (Its curb return ends on the extension: the profile reaches there.)
    let a = Alignment::new(&al("A", &[(0.0, -100.0), (0.0, 100.0)])).unwrap();
    let b = Alignment::new(&al("B", &[(-12.0 * s, -12.0 * c), (-100.0 * s, -100.0 * c)])).unwrap();
    let (pa, pb) = (flat_profile(200.0, 100.0, 100.0), Profile::new(&[Pvi::new(-20.0, 100.0), Pvi::new(100.0, 100.0)]).unwrap());
    let e = Edges::flat(4.0);
    let d = design(&Road { alignment: &a, profile: &pa, edges: e, name: "A" }, &Road { alignment: &b, profile: &pb, edges: e, name: "B" }, 8.0, None).unwrap();
    assert_eq!(d.tee, Some(TeeEnd::Start));
    assert!(d.returns.iter().all(|r| r.quadrant[0] > 0), "on A's right (south)");
    assert_eq!(d.returns.len(), 2, "{:?}", d.skipped);

    // The whole build: Side stops 11 m short; its own profile ends there.
    let (_t, p) = project("intersection-tee-short");
    p.save_alignment(&al("Side", &[(100.0, 0.0), (11.0, 0.0)])).unwrap();
    p.save_profile(&ProfileData { name: "FG".into(), alignment: "Side".into(), pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(89.0, 100.89)], ..Default::default() }).unwrap();
    let req = IntersectionRequest { primary: "Main".into(), secondary: "Side".into(), radius: 10.0, ..Default::default() };
    let b = p.create_intersection(&req).unwrap();
    let x = p.intersections().remove(0);
    assert_eq!(x.tee, Some(TeeEnd::End));
    assert_eq!(x.returns.len(), 2, "{:?}", b.notes);
    let ext = x.extension.unwrap();
    assert!(ext.line[0].distance(Point::new(11.0, 0.0)) < 1e-9 && ext.line[1].distance(Point::new(0.0, 0.0)) < 1e-6, "{ext:?}");
    let side = Alignment::new(&p.alignment_stored("Side").unwrap()).unwrap();
    assert!((side.length - 100.0).abs() < 1e-6, "extended to Main's centreline: {}", side.length);
    assert!(b.alignments.iter().any(|a| a == "Side"), "{:?}", b.alignments);
    // The corridor runs over the extension to Main's north edge.
    let r: Vec<String> = p.corridor_stored("Side").unwrap().regions.iter().map(|r| format!("{:.1}-{:.1} {}", r.start, r.end, r.assembly)).collect();
    assert_eq!(r, ["0.0-86.5 Basic Road", "86.5-96.5 Basic Road - Lanes"]);
    // The tie too: Main's surface on the extension; the user's profile
    // (its file unchanged) outside the reach.
    let tied = p.profiles("Side").into_iter().find(|q| q.name == "FG - Tied").unwrap().profile().unwrap();
    assert!((tied.elevation_at(96.5).unwrap() - 101.93).abs() < 1e-6, "{:?}", tied.elevation_at(96.5));
    assert!((tied.elevation_at(99.0).unwrap() - (102.0 - 0.07 / 3.5)).abs() < 1e-6, "{:?}", tied.elevation_at(99.0));
    assert!((tied.elevation_at(50.0).unwrap() - 100.5).abs() < 1e-9);
    assert_eq!(p.profiles("Side").into_iter().find(|q| q.name == "FG").unwrap().pvis.len(), 2);
    // A rebuild lays the same extension, not a second one.
    p.rebuild_intersection("Intersection 1").unwrap();
    assert!((Alignment::new(&p.alignment_stored("Side").unwrap()).unwrap().length - 100.0).abs() < 1e-6);
    assert_eq!(p.alignment_stored("Side").unwrap().coord_geom.len(), 2);
    // Delete takes it off again.
    p.delete_intersection("Intersection 1").unwrap();
    let side = p.alignment_stored("Side").unwrap();
    assert_eq!(side.coord_geom.len(), 1);
    assert!((Alignment::new(&side).unwrap().length - 89.0).abs() < 1e-6);
    // The close tolerance still works: 0.3 m short needs no extension.
    p.save_alignment(&al("Side", &[(100.0, 0.0), (0.3, 0.0)])).unwrap();
    p.create_intersection(&req).unwrap();
    assert_eq!(p.intersections().remove(0).extension, None);
    assert_eq!(p.alignment_stored("Side").unwrap().coord_geom.len(), 1);
}

#[test]
fn extend_pvis_carries_the_end_grade() {
    let v = [Pvi::new(0.0, 100.0), Pvi::new(50.0, 101.0)];
    let e = extend_pvis(&v, true, 60.0);
    assert_eq!(e.len(), 3);
    assert!((e[2].elevation - 101.2).abs() < 1e-12 && e[2].station == 60.0);
    let s = extend_pvis(&v, false, -10.0);
    assert!((s[0].elevation - 99.8).abs() < 1e-12 && s[0].station == -10.0);
    assert_eq!(extend_pvis(&v, true, 40.0), v.to_vec(), "already covered");
}

/// A secondary whose whole corridor lies inside the intersection: the
/// refusal names the corridor, not a bare region error.
#[test]
fn a_secondary_corridor_inside_the_cut_is_named() {
    let (_t, p) = project("intersection-short-secondary");
    let a = Alignment::new(&p.alignment_stored("Side").unwrap()).unwrap();
    let mut c = p.corridor_stored("Side").unwrap();
    let mut before = CorridorBefore::of(&c);
    // A cut taking the whole length.
    let e = before.recut(&mut c, &a, |c| c.set_region(&a, 0.0, 200.0, None, None)).unwrap_err().to_string();
    assert_eq!(e, "Corridor 'Side' can't be cut here: That would leave the corridor with no region (the cut covers all of it)");
}

#[test]
fn a_continuation_is_refused_by_create() {
    let (_t, p) = project("intersection-continuation");
    p.save_alignment(&al("Side", &[(0.0, 100.0), (0.0, 250.0)])).unwrap();
    let e = p.create_intersection(&IntersectionRequest { primary: "Main".into(), secondary: "Side".into(), radius: 10.0, ..Default::default() }).unwrap_err().to_string();
    assert!(e.contains("one road"), "{e}");
    assert!(p.intersections().is_empty());
}

// ── Hand edits of the tied profile ──────────────────────────────────────

/// Edits outside the tie's reach survive a rebuild; edits inside it are
/// replaced by the tie, with a warning; a user-profile change still shows
/// where nothing was edited.
#[test]
fn hand_edits_to_the_tied_profile_outside_the_tie_are_kept() {
    let (_t, p) = project("intersection-tie-edits");
    p.create_intersection(&IntersectionRequest { primary: "Main".into(), secondary: "Side".into(), radius: 10.0, ..Default::default() }).unwrap();
    let mut td = p.profiles("Side").into_iter().find(|q| q.name == "FG - Tied").unwrap();
    for pv in td.pvis.iter_mut() {
        if (pv.station - 30.0).abs() < 1e-6 {
            pv.elevation = 105.0;
        }
        if (pv.station - 100.0).abs() < 1e-6 {
            pv.elevation = 110.0;
        }
    }
    p.save_profile(&td).unwrap();
    let b = p.rebuild_intersection("Intersection 1").unwrap();
    let tied = || p.profiles("Side").into_iter().find(|q| q.name == "FG - Tied").unwrap().profile().unwrap();
    let t = tied();
    let z = |s: f64| t.elevation_at(s).unwrap();
    assert!((z(30.0) - 105.0).abs() < 1e-9, "kept: {}", z(30.0));
    assert!((z(28.0) - 100.0).abs() < 1e-9 && (z(32.0) - 100.0).abs() < 1e-9);
    assert!((z(100.0) - 102.0).abs() < 1e-6, "the tie wins: {}", z(100.0));
    assert!(b.notes.iter().any(|n| n.contains("keeps your edits at 30.0")), "{:?}", b.notes);
    assert!(b.notes.iter().any(|n| n.contains("the tie replaced them")), "{:?}", b.notes);
    // Rebuilt again: the edit stays (still told), nothing replaced now.
    let b = p.rebuild_intersection("Intersection 1").unwrap();
    assert!(!b.notes.iter().any(|n| n.contains("replaced")) && b.notes.iter().any(|n| n.contains("keeps your edits")), "{:?}", b.notes);
    // The user's own profile changes past the edit (its save rebuilds):
    // the change shows there, the edit stays.
    p.save_profile(&ProfileData { name: "FG".into(), alignment: "Side".into(), pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(150.0, 100.0), Pvi::new(200.0, 101.0)], ..Default::default() }).unwrap();
    let t = tied();
    assert!((t.elevation_at(30.0).unwrap() - 105.0).abs() < 1e-9);
    assert!((t.elevation_at(200.0).unwrap() - 101.0).abs() < 1e-9, "the user's change: {}", t.elevation_at(200.0).unwrap());
}

#[test]
fn keep_hand_edits_without_edits_is_fresh() {
    let made = vec![Pvi::new(0.0, 1.0), Pvi::new(10.0, 2.0)];
    let fresh = vec![Pvi::new(0.0, 3.0), Pvi::new(10.0, 4.0)];
    let (p, e) = keep_hand_edits(&fresh, &made, &made, &[]);
    assert_eq!(p, fresh);
    assert_eq!(e, EditsKept::default());
}

/// The corner pavement meets both roads with no step or ridge: its outer
/// point is the nearer road's edge elevation, its edge of pavement (the
/// curb return's profile) the nearer road's lane carried on at its cross
/// slope outside the blend across the middle, both within 1 mm; the
/// profile starts and ends at the roads' edges and has no jump.
#[test]
fn the_corner_pavement_meets_both_roads_without_a_step() {
    let (_t, p) = project("intersection-corner-seams");
    // A graded side road, so the two roads' lanes differ.
    p.save_profile(&ProfileData { name: "FG".into(), alignment: "Side".into(), pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(200.0, 104.5)], ..Default::default() }).unwrap();
    p.create_intersection(&IntersectionRequest { primary: "Main".into(), secondary: "Side".into(), radius: 12.0, ..Default::default() }).unwrap();
    let x = &p.intersections()[0];
    let main = Alignment::new(&p.alignment_stored("Main").unwrap()).unwrap();
    let side = Alignment::new(&p.alignment_stored("Side").unwrap()).unwrap();
    let prof = |a: &str, n: &str| p.profiles(a).into_iter().find(|q| q.name == n).unwrap().profile().unwrap();
    let mp = prof("Main", "FG");
    let sp = prof("Side", x.tie_profile.as_deref().unwrap());
    let e = Edges { left: 3.5, right: 3.5, fall_left: -0.07, fall_right: -0.07 };
    let mut checked = [0usize; 2];
    for r in &x.returns {
        let q = r.quadrant;
        let ra = Alignment::new(&p.alignment_stored(&r.alignment).unwrap()).unwrap();
        let crp = p.profiles(&r.alignment).remove(0);
        let crz = crp.profile().unwrap();
        // Ends: each road's edge elevation.
        let edge_z = |pt: Point| {
            let (zm, dm) = lane_plane(&main, &mp, &e, q[0], pt).unwrap();
            let (zs, ds) = lane_plane(&side, &sp, &e, q[1], pt).unwrap();
            if dm <= ds { zm } else { zs }
        };
        for st in [0.0, ra.length] {
            let pt = ra.point_at_station(st).unwrap();
            let z = crz.elevation_at(st).unwrap();
            assert!((z - edge_z(pt)).abs() < 1e-3, "{} end {st}: {z} vs {}", r.alignment, edge_z(pt));
        }
        // No step along the return: every point between the two roads'
        // lanes carried on, and no jump from one metre to the next (the
        // tie makes the side road steep near the primary, about 8 %).
        for v in &crp.pvis {
            let pt = ra.point_at_station(v.station).unwrap();
            let (zm, _) = lane_plane(&main, &mp, &e, q[0], pt).unwrap();
            let (zs, _) = lane_plane(&side, &sp, &e, q[1], pt).unwrap();
            assert!(v.elevation > zm.min(zs) - 1e-3 && v.elevation < zm.max(zs) + 1e-3, "{} at {}: {} outside {zm} {zs}", r.alignment, v.station, v.elevation);
        }
        for w in crp.pvis.windows(2) {
            let g = (w[1].elevation - w[0].elevation) / (w[1].station - w[0].station);
            assert!(g.abs() < 0.15, "{}: grade {g} at {}", r.alignment, w[0].station);
        }
        let c = p.corridor_stored(r.corridor.as_deref().unwrap()).unwrap();
        let secs = p.corridor_inputs(&c, &[]).unwrap().build(&ra, &c).unwrap();
        for s in &secs {
            if s.placed.get("EOP_L").unwrap().0.abs() < 0.05 {
                continue;
            }
            let i = s.placed.points.iter().position(|q| q.0 == "EOP_L").unwrap();
            let (pt, z) = s.world[i];
            let base = ra.point_at_station(s.station).unwrap();
            let zb = crz.elevation_at(ra.station_to_internal(s.station)).unwrap();
            let (zm, dm) = lane_plane(&main, &mp, &e, q[0], base).unwrap();
            let (zs, ds) = lane_plane(&side, &sp, &e, q[1], base).unwrap();
            let w = primary_share(dm, ds);
            if w > 1e-9 && w < 1.0 - 1e-9 {
                continue;
            }
            let k = usize::from(w < 0.5);
            checked[k] += 1;
            let lane = |at: Point| if k == 0 { lane_plane(&main, &mp, &e, q[0], at).unwrap().0 } else { lane_plane(&side, &sp, &e, q[1], at).unwrap().0 };
            // Seam at the road's edge: the road's edge elevation.
            let ze = lane(pt);
            assert!((z - ze).abs() < 1e-3, "{} sta {}: corner edge {z} vs road edge {ze}", r.alignment, s.station);
            // Across the corner: the road's lane carried on (no ridge).
            let zl = if k == 0 { zm } else { zs };
            assert!((zb - zl).abs() < 1e-3, "{} sta {}: edge of pavement {zb} vs lane carried on {zl}", r.alignment, s.station);
            let zmid = lane(Point::new((pt.n + base.n) / 2.0, (pt.e + base.e) / 2.0));
            // Halfway across: the lane surface too, but for the bend of the
            // tie's vertical curve under the straight corner lane (mm).
            assert!(((z + zb) / 2.0 - zmid).abs() < 5e-3, "{} sta {}: corner middle {} vs lane {zmid}", r.alignment, s.station, (z + zb) / 2.0);
        }
    }
    assert!(checked[0] >= 4 && checked[1] >= 4, "sections checked against each road: {checked:?}");
}

#[test]
fn primary_share_is_all_or_nothing_away_from_the_middle() {
    assert_eq!(primary_share(0.0, 5.0), 1.0);
    assert_eq!(primary_share(5.0, 0.0), 0.0);
    assert!((primary_share(2.0, 2.0) - 0.5).abs() < 1e-12);
    assert_eq!(primary_share(1.0, 3.0), 1.0);
    let (a, b) = (primary_share(1.9, 2.1), primary_share(2.1, 1.9));
    assert!(a > 0.5 && b < 0.5 && (a + b - 1.0).abs() < 1e-12);
}

/// Hunt 3 (Campbell, L100 × Abulet CL): a side road too short for any
/// return was refused with `The corner point is beyond the ends of
/// alignment B`, the curb return's name for its second argument. The
/// refusal names the road.
#[test]
fn a_refused_corner_names_the_road_not_alignment_b() {
    let a = Alignment::new(&al("Main", &[(0.0, -100.0), (0.0, 100.0)])).unwrap();
    let b = Alignment::new(&al("Side", &[(-8.0, 0.0), (9.0, 0.0)])).unwrap();
    let (pa, pb) = (flat_profile(200.0, 100.0, 100.0), flat_profile(17.0, 100.0, 100.0));
    let e = Edges::flat(3.5);
    let err = design(&Road { alignment: &a, profile: &pa, edges: e, name: "Main" }, &Road { alignment: &b, profile: &pb, edges: e, name: "Side Street" }, 10.0, None).unwrap_err().to_string();
    assert!(err.contains("No curb return fits"), "{err}");
    assert!(err.contains("'Side Street'") && !err.contains("alignment B") && !err.contains("alignment A"), "{err}");
}

/// Hunt 3 (same pair): the refusal showed the first corner's reason only.
/// It gives each corner its own, and one reason once when they all agree.
#[test]
fn a_refusal_gives_each_corner_its_reason() {
    let s = |q: [i8; 2], why: &str| (q, why.to_owned());
    let same = [s([-1, -1], "too short"), s([-1, 1], "too short"), s([1, -1], "too short"), s([1, 1], "too short")];
    assert_eq!(why_no_return(&same, "Main", "Side"), " (each of the 4 corners tried: too short)");
    assert_eq!(why_no_return(&same[..1], "Main", "Side"), " (too short)");
    let mixed = [s([-1, -1], "too short"), s([-1, 1], "off the end of 'Side'")];
    assert_eq!(why_no_return(&mixed, "Main", "Side"), ". By corner: left of 'Main', left of 'Side': too short; left of 'Main', right of 'Side': off the end of 'Side'");
    // A side road too short on both sides: every corner says the same,
    // and the refusal says so once.
    let a = Alignment::new(&al("Main", &[(0.0, -100.0), (0.0, 100.0)])).unwrap();
    let b = Alignment::new(&al("Side", &[(-8.0, 0.0), (9.0, 0.0)])).unwrap();
    let (pa, pb) = (flat_profile(200.0, 100.0, 100.0), flat_profile(17.0, 100.0, 100.0));
    let e = Edges::flat(3.5);
    let err = design(&Road { alignment: &a, profile: &pa, edges: e, name: "Main" }, &Road { alignment: &b, profile: &pb, edges: e, name: "Side" }, 10.0, None).unwrap_err().to_string();
    assert_eq!(err, "No curb return fits at the crossing (each of the 4 corners tried: The corner point is beyond the ends of 'Side')");
}
