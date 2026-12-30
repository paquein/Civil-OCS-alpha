// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunt 52 (#2590): real-world coordinates.
//!
//! Test data sits near the origin; a real site sits at E 500000, N 5000000,
//! Z 1500. Every case builds the same data twice, once as is and once
//! shifted by (SHIFT_N, SHIFT_E, SHIFT_Z), runs the same function on both
//! and compares: positions within 1 mm, volumes within 0.01 %. A difference
//! is precision lost in the engine (a big number minus a big number), or a
//! constant that assumes small coordinates.

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::{Alignment, AlignmentData, Side};
use civil_engine::corridor::{self, Assembly, CorridorData, Targets};
use civil_engine::grading::{self, Criteria};
use civil_engine::profile::{ProfileData, Pvi, Source};
use civil_engine::section::{area_between, average_end_area, sections, SampleLine, SampleLines};
use civil_engine::surface::{grid_volume, tin_volume, Tin, TinIndex};
use civil_engine::Point;

const SHIFT_N: f64 = 5_000_000.0;
const SHIFT_E: f64 = 500_000.0;
const SHIFT_Z: f64 = 1_500.0;
/// One millimetre.
const MM: f64 = 1e-3;

fn sh(p: Point) -> Point {
    Point::new(p.n + SHIFT_N, p.e + SHIFT_E)
}

/// Whether `a` (shifted data's result, shifted back) equals `b` within a mm.
fn same_pt(shifted: Point, plain: Point) -> bool {
    (shifted.n - SHIFT_N - plain.n).abs() < MM && (shifted.e - SHIFT_E - plain.e).abs() < MM
}

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

/// Within 0.01 % (or 1e-9 absolute, for values near zero).
fn close_rel(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-4 * a.abs().max(b.abs()) + 1e-9
}

/// A fixed pseudo-random sequence in 0..1 (no `rand` dependency).
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Ground: jittered points over 500 × 500 m, rolling, 20 m high.
fn ground_points() -> Vec<(Point, f64)> {
    let mut r = Lcg(7);
    let mut v = Vec::new();
    for i in 0..=50 {
        for j in 0..=50 {
            let n = i as f64 * 10.0 - 50.0 + (r.next() - 0.5) * 6.0;
            let e = j as f64 * 10.0 - 50.0 + (r.next() - 0.5) * 6.0;
            let z = 100.0 + 8.0 * (n / 60.0).sin() + 6.0 * (e / 45.0).cos() + 0.02 * n;
            v.push((Point::new(n, e), z));
        }
    }
    v
}

fn shifted(v: &[(Point, f64)]) -> Vec<(Point, f64)> {
    v.iter().map(|&(p, z)| (sh(p), z + SHIFT_Z)).collect()
}

fn tin(v: &[(Point, f64)]) -> Tin {
    Tin::build(v, &[], 1e9, 180.0).unwrap().0
}

/// The triangles as sorted vertex triples, leaving out slivers (plan area
/// under 1e-4 m²): three points on one line (the ends of projections down a
/// straight slope) are a triangle or not by the last bit of their
/// coordinates, and no triangulation can be steadier than its input.
fn triangle_set(t: &Tin) -> Vec<[u32; 3]> {
    let mut v: Vec<[u32; 3]> = t
        .triangles
        .iter()
        .filter(|tr| {
            let [a, b, c] = tr.map(|i| t.vertices[i as usize]);
            ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs() / 2.0 > 1e-4
        })
        .map(|&[a, b, c]| {
            let mut s = [a, b, c];
            s.sort();
            s
        })
        .collect();
    v.sort();
    v
}

/// An alignment with three spiral-curve-spiral curves and a reverse bend.
/// `base` is the station at the start; `d` moves it in plan.
fn alignment(d: (f64, f64), base: f64) -> Alignment {
    let p = |n: f64, e: f64, r: Option<f64>, s: f64| {
        let mut pi = Pi::new(Point::new(n + d.0, e + d.1), r);
        pi.spiral_in = s;
        pi.spiral_out = s;
        pi
    };
    let pis = [p(0.0, 0.0, None, 0.0), p(150.0, 40.0, Some(120.0), 40.0), p(260.0, 220.0, Some(180.0), 50.0), p(250.0, 400.0, Some(100.0), 30.0), p(150.0, 470.0, None, 0.0)];
    Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(base), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
}

fn plain_alignment() -> Alignment {
    alignment((0.0, 0.0), 1000.0)
}

fn shifted_alignment() -> Alignment {
    alignment((SHIFT_N, SHIFT_E), 1000.0)
}

#[test]
fn tin_is_the_same_triangles() {
    let v = ground_points();
    let (a, b) = (tin(&v), tin(&shifted(&v)));
    assert_eq!(a.vertices.len(), b.vertices.len());
    assert_eq!(triangle_set(&a), triangle_set(&b), "different triangles");
    for (p, q) in a.vertices.iter().zip(&b.vertices) {
        assert!(close(q[0] - SHIFT_N, p[0], MM) && close(q[1] - SHIFT_E, p[1], MM) && close(q[2] - SHIFT_Z, p[2], MM));
    }
}

#[test]
fn tin_queries_match() {
    let v = ground_points();
    let (a, b) = (tin(&v), tin(&shifted(&v)));
    let (ia, ib) = (TinIndex::new(&a), TinIndex::new(&b));
    let mut r = Lcg(11);
    for _ in 0..500 {
        let p = Point::new(r.next() * 480.0 - 40.0, r.next() * 480.0 - 40.0);
        let (ea, eb) = (a.elevation_at(p), b.elevation_at(sh(p)));
        assert_eq!(ea.is_some(), eb.is_some(), "inside differs at {p:?}");
        if let (Some(x), Some(y)) = (ea, eb) {
            assert!(close(x, y - SHIFT_Z, MM), "elevation {x} {y} at {p:?}");
        }
        let (xa, xb) = (ia.elevation_at(p), ib.elevation_at(sh(p)));
        assert_eq!(xa.is_some(), xb.is_some());
        if let (Some(x), Some(y)) = (xa, xb) {
            assert!(close(x, y - SHIFT_Z, MM));
        }
        if let (Some((sa, da)), Some((sb, db))) = (a.slope_at(p), b.slope_at(sh(p))) {
            assert!(close(sa, sb, 1e-6), "slope {sa} {sb}");
            assert_eq!(da.is_some(), db.is_some());
        }
    }
    let (sa, sb) = (a.statistics().unwrap(), b.statistics().unwrap());
    assert!(close_rel(sa.area_2d, sb.area_2d) && close_rel(sa.area_3d, sb.area_3d), "{sa:?} {sb:?}");
    assert!(close(sa.mean_z, sb.mean_z - SHIFT_Z, MM) && close(sa.mean_slope, sb.mean_slope, 1e-6));
}

#[test]
fn contours_match() {
    let v = ground_points();
    let (a, b) = (tin(&v), tin(&shifted(&v)));
    for z in [95.0, 100.0, 104.5, 110.0, 115.25] {
        let (ca, cb) = (a.contours_at(z), b.contours_at(z + SHIFT_Z));
        assert_eq!(ca.len(), cb.len(), "contour count at {z}");
        let (na, nb): (usize, usize) = (ca.iter().map(Vec::len).sum(), cb.iter().map(Vec::len).sum());
        assert_eq!(na, nb, "vertex count at {z}");
        for (la, lb) in ca.iter().zip(&cb) {
            for (p, q) in la.iter().zip(lb) {
                assert!(same_pt(*q, *p), "contour {z}: {p:?} {q:?}");
            }
        }
    }
    assert_eq!(a.boundary().len(), b.boundary().len());
}

#[test]
fn volumes_match() {
    let v = ground_points();
    let design: Vec<(Point, f64)> = v.iter().map(|&(p, z)| (p, z + 3.0 * ((p.n / 50.0).sin()))).collect();
    let (a0, a1) = (tin(&v), tin(&design));
    let (b0, b1) = (tin(&shifted(&v)), tin(&shifted(&design)));
    let (ta, tb) = (tin_volume(&a0, &a1), tin_volume(&b0, &b1));
    assert!(close_rel(ta.0, tb.0) && close_rel(ta.1, tb.1) && close_rel(ta.2, tb.2), "tin {ta:?} {tb:?}");
    // A grid volume samples cell centres; cells hang off the surfaces' own
    // extents, so a shift by a multiple of the spacing gives the same cells.
    let (ga, gb) = (grid_volume(&a0, &a1, 5.0).unwrap(), grid_volume(&b0, &b1, 5.0).unwrap());
    assert!(close_rel(ga.0, gb.0) && close_rel(ga.1, gb.1) && close_rel(ga.2, gb.2), "grid {ga:?} {gb:?}");
}

#[test]
fn alignment_geometry_matches() {
    let (a, b) = (plain_alignment(), shifted_alignment());
    assert!(close(a.length, b.length, MM), "{} {}", a.length, b.length);
    let (s0, s1) = (a.sta_start, a.built_sta_end());
    let n = 400;
    for k in 0..=n {
        let s = s0 + (s1 - s0) * k as f64 / n as f64;
        let (p, q) = (a.point_at_station(s).unwrap(), b.point_at_station(s).unwrap());
        assert!(same_pt(q, p), "point at {s}: {p:?} {q:?}");
        let ((da, aa), (db, ab)) = (a.direction_at_station(s).unwrap(), b.direction_at_station(s).unwrap());
        assert!(same_pt(db, da), "dir point {da:?} {db:?}");
        assert!(close(aa, ab, 1e-9), "angle {aa} {ab}");
        for side in [Side::Left, Side::Right] {
            let ((pa, pb), (qa, qb)) = (a.orthogonal_at_station(s, side).unwrap(), b.orthogonal_at_station(s, side).unwrap());
            assert!(same_pt(qa, pa) && (pb.n - qb.n).abs() < 1e-9 && (pb.e - qb.e).abs() < 1e-9, "orthogonal at {s}");
        }
    }
    // Station and offset of points off the line, on every element.
    let mut r = Lcg(3);
    for _ in 0..300 {
        let p = Point::new(r.next() * 330.0, r.next() * 470.0);
        let (ra, rb) = (a.station_offset(p), b.station_offset(sh(p)));
        assert_eq!(ra.is_some(), rb.is_some(), "station/offset presence at {p:?}");
        if let (Some((s, o)), Some((t, q))) = (ra, rb) {
            assert!(close(s, t, MM) && close(o, q, MM), "station/offset {s} {o} vs {t} {q} at {p:?}");
        }
        let (ra, rb) = (a.station_offset_or_vertex(p), b.station_offset_or_vertex(sh(p)));
        if let (Some((s, o)), Some((t, q))) = (ra, rb) {
            assert!(close(s, t, MM) && close(o, q, MM), "or_vertex {s} {o} vs {t} {q}");
        }
    }
    assert_eq!(a.elements.len(), b.elements.len());
    for (x, y) in a.elements.iter().zip(&b.elements) {
        let (sa, sb) = (x.stroke(0.01), y.stroke(0.01));
        assert_eq!(sa.len(), sb.len(), "stroke count of {}", x.type_name());
        for (p, q) in sa.iter().zip(&sb) {
            assert!(same_pt(*q, *p), "stroke {p:?} {q:?}");
        }
    }
    let (ca, cb) = (a.chords(5.0, 2.0).unwrap(), b.chords(5.0, 2.0).unwrap());
    assert_eq!(ca.len(), cb.len());
    for ((s, p), (t, q)) in ca.iter().zip(&cb) {
        assert!(close(*s, *t, MM) && same_pt(*q, *p), "chord {s} {p:?} {t} {q:?}");
    }
}

fn lines_of(a: &Alignment) -> Vec<SampleLine> {
    let mut g = SampleLines::new("S", "A");
    (g.inc_tangent, g.inc_curve, g.inc_spiral) = (10.0, 10.0, 10.0);
    (g.left, g.right) = (25.0, 25.0);
    g.lines(a).unwrap()
}

#[test]
fn sections_and_volumes_match() {
    let v = ground_points();
    let design: Vec<(Point, f64)> = v.iter().map(|&(p, z)| (p, z - 1.5 + 2.0 * (p.e / 70.0).cos())).collect();
    let (g0, d0) = (tin(&v), tin(&design));
    let (g1, d1) = (tin(&shifted(&v)), tin(&shifted(&design)));
    let (a, b) = (plain_alignment(), shifted_alignment());
    let (la, lb) = (lines_of(&a), lines_of(&b));
    assert_eq!(la.len(), lb.len(), "sample line count");
    let mut rows_a = Vec::new();
    let mut rows_b = Vec::new();
    for (x, y) in la.iter().zip(&lb) {
        assert!(close(x.station, y.station, MM));
        assert!(same_pt(y.left, x.left) && same_pt(y.right, x.right) && same_pt(y.center, x.center), "line {}", x.station);
        let (sa, sb) = (sections(std::slice::from_ref(x), &[("G", &g0), ("D", &d0)]).remove(0), sections(std::slice::from_ref(y), &[("G", &g1), ("D", &d1)]).remove(0));
        for ((na, ra), (nb, rb)) in sa.iter().zip(&sb) {
            assert_eq!(na, nb);
            assert_eq!(ra.len(), rb.len(), "run count at {} {na}", x.station);
            for (r1, r2) in ra.iter().zip(rb) {
                assert_eq!(r1.len(), r2.len(), "section vertices at {}", x.station);
                for (p, q) in r1.iter().zip(r2) {
                    assert!(close(p.0, q.0, MM) && close(p.1, q.1 - SHIFT_Z, MM), "section {} {na}: {p:?} {q:?}", x.station);
                }
            }
        }
        let (ar, br) = (area_between(&sa[0].1, &sa[1].1), area_between(&sb[0].1, &sb[1].1));
        let (cr, dr) = (area_between(&sa[1].1, &sa[0].1), area_between(&sb[1].1, &sb[0].1));
        assert!(close_rel(ar, br) && close_rel(cr, dr), "area {ar} {br} {cr} {dr} at {}", x.station);
        rows_a.push((x.station, ar, cr));
        rows_b.push((y.station, br, dr));
    }
    let (va, vb) = (average_end_area(&rows_a), average_end_area(&rows_b));
    let (ea, eb) = (va.last().unwrap(), vb.last().unwrap());
    assert!(close_rel(ea.cum_cut, eb.cum_cut) && close_rel(ea.cum_fill, eb.cum_fill), "{ea:?} {eb:?}");
}

fn corridor_of(a: &Alignment, g: &Tin, zoff: f64) -> Vec<corridor::CorridorSection> {
    let (s0, s1) = (a.sta_start, a.built_sta_end());
    let pvis = vec![Pvi::new(s0, 101.0 + zoff), Pvi::new(s0 + (s1 - s0) * 0.4, 108.0 + zoff), Pvi::new(s0 + (s1 - s0) * 0.7, 104.0 + zoff), Pvi::new(s1, 107.0 + zoff)];
    let prof = ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis, gaps: vec![], offset_of: None, superimposed_of: None };
    let asm = Assembly::basic("Road", 3.5, -2.0, 1.0, -4.0, 50.0, 33.0);
    let d = CorridorData { name: "C".into(), alignment: "A".into(), profile: "FG".into(), assembly: "Road".into(), surface: Some("EG".into()), start: None, end: None, frequency: 20.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
    let gr = |l: &SampleLine| sections(std::slice::from_ref(l), &[("EG", g)]).remove(0).remove(0).1;
    corridor::build(a, &prof.profile().unwrap(), &[asm], &d, Some(&gr), &Targets::default()).unwrap()
}

#[test]
fn corridor_matches() {
    let v = ground_points();
    let (g0, g1) = (tin(&v), tin(&shifted(&v)));
    let (a, b) = (plain_alignment(), shifted_alignment());
    let (ca, cb) = (corridor_of(&a, &g0, 0.0), corridor_of(&b, &g1, SHIFT_Z));
    assert_eq!(ca.len(), cb.len());
    for (x, y) in ca.iter().zip(&cb) {
        assert!(close(x.station, y.station, MM) && close(x.grade, y.grade - SHIFT_Z, MM), "{} {}", x.grade, y.grade);
        assert_eq!(x.placed.points.len(), y.placed.points.len());
        for (p, q) in x.placed.points.iter().zip(&y.placed.points) {
            assert!(p.0 == q.0 && close(p.1, q.1, MM) && close(p.2, q.2, MM), "placed {p:?} {q:?} at {}", x.station);
        }
        for (p, q) in x.world.iter().zip(&y.world) {
            assert!(same_pt(q.0, p.0) && close(p.1, q.1 - SHIFT_Z, MM), "world {p:?} {q:?} at {}", x.station);
        }
    }
    let (sa, sb) = (corridor::surface(&ca).unwrap(), corridor::surface(&cb).unwrap());
    let mut r = Lcg(5);
    for _ in 0..200 {
        let p = Point::new(r.next() * 330.0, r.next() * 470.0);
        let (x, y) = (sa.elevation_at(p), sb.elevation_at(sh(p)));
        assert_eq!(x.is_some(), y.is_some(), "corridor surface inside differs at {p:?}");
        if let (Some(x), Some(y)) = (x, y) {
            assert!(close(x, y - SHIFT_Z, MM), "corridor surface {x} {y}");
        }
    }
    // Volume between the corridor top and the ground.
    let (va, vb) = (tin_volume(&g0, &sa), tin_volume(&g1, &sb));
    assert!(close_rel(va.0, vb.0) && close_rel(va.1, vb.1), "corridor volume {va:?} {vb:?}");
}

fn footprint(d: (f64, f64, f64)) -> Vec<[f64; 3]> {
    [[100.0, 100.0], [100.0, 160.0], [150.0, 175.0], [160.0, 100.0]].iter().map(|p| [p[0] + d.0, p[1] + d.1, 104.0 + d.2]).collect()
}

#[test]
fn grading_matches() {
    let v = ground_points();
    let (g0, g1) = (tin(&v), tin(&shifted(&v)));
    let c = Criteria::default();
    let (a, b) = (grading::build(&footprint((0.0, 0.0, 0.0)), &c, &g0).unwrap(), grading::build(&footprint((SHIFT_N, SHIFT_E, SHIFT_Z)), &c, &g1).unwrap());
    assert_eq!(a.projections.len(), b.projections.len(), "projection count");
    assert_eq!(a.daylight.len(), b.daylight.len(), "daylight count");
    for (p, q) in a.daylight.iter().zip(&b.daylight) {
        assert!(close(p[0], q[0] - SHIFT_N, MM) && close(p[1], q[1] - SHIFT_E, MM) && close(p[2], q[2] - SHIFT_Z, MM), "daylight {p:?} {q:?}");
    }
    for (p, q) in a.projections.iter().zip(&b.projections) {
        assert_eq!(p.outcome, q.outcome);
        assert!(close(p.length, q.length, MM), "length {} {}", p.length, q.length);
    }
    assert_eq!(a.tin.vertices.len(), b.tin.vertices.len(), "grading TIN vertex count");
    assert_eq!(triangle_set(&a.tin), triangle_set(&b.tin), "grading TIN triangles");
    assert!(close_rel(a.tin.area(), b.tin.area()), "grading area");
    let (va, vb) = (grading::volumes(&a, &g0), grading::volumes(&b, &g1));
    assert!(close_rel(va.0, vb.0) && close_rel(va.1, vb.1) && close_rel(va.2, vb.2), "grading volume {va:?} {vb:?}");
}

// --- Surface edits, analysis and water ---

use civil_engine::surface::{Analysis, AnalysisKind, SurfaceEdit};

fn vertices_match(a: &Tin, b: &Tin, what: &str) {
    assert_eq!(a.vertices.len(), b.vertices.len(), "{what}: vertex count");
    for (p, q) in a.vertices.iter().zip(&b.vertices) {
        assert!(close(q[0] - SHIFT_N, p[0], MM) && close(q[1] - SHIFT_E, p[1], MM) && close(q[2] - SHIFT_Z, p[2], MM), "{what}: vertex {p:?} {q:?}");
    }
    assert_eq!(triangle_set(a), triangle_set(b), "{what}: triangles");
}

#[test]
fn surface_edits_match() {
    let v = ground_points();
    let polygon = [Point::new(60.0, 60.0), Point::new(60.0, 140.0), Point::new(140.0, 140.0), Point::new(140.0, 60.0)];
    let setpt = {
        let t = tin(&v);
        let w = t.vertices[1300];
        (w[0], w[1])
    };
    let edits = |d: (f64, f64)| -> Vec<(&'static str, SurfaceEdit)> {
        vec![
            ("add", SurfaceEdit::AddPoint { n: 101.3 + d.0, e: 87.9 + d.1, z: 104.0 + if d.0 == 0.0 { 0.0 } else { SHIFT_Z } }),
            ("add2", SurfaceEdit::AddPoint { n: 201.3 + d.0, e: 187.9 + d.1, z: 99.0 + if d.0 == 0.0 { 0.0 } else { SHIFT_Z } }),
            ("swap", SurfaceEdit::SwapEdge { n: 130.2 + d.0, e: 130.2 + d.1 }),
            ("delete", SurfaceEdit::DeletePoint { n: 150.0 + d.0, e: 150.0 + d.1 }),
            ("setz", SurfaceEdit::SetElev { n: setpt.0 + d.0, e: setpt.1 + d.1, z: 120.0 + if d.0 == 0.0 { 0.0 } else { SHIFT_Z } }),
            ("line", SurfaceEdit::DeleteLine { n: 250.0 + d.0, e: 250.0 + d.1 }),
            ("polygon", SurfaceEdit::DeleteInPolygon { poly: polygon.iter().map(|p| Point::new(p.n + d.0, p.e + d.1)).collect() }),
            ("raise", SurfaceEdit::Raise { dz: 2.5 }),
            ("smooth", SurfaceEdit::Smooth { iterations: 3, lambda: 0.5 }),
            ("simplify", SurfaceEdit::Simplify { max_dz: 0.4, keep: None, region: None }),
        ]
    };
    let (mut a, mut b) = (tin(&v), tin(&shifted(&v)));
    let _ = &mut a;
    for ((name, ea), (_, eb)) in edits((0.0, 0.0)).iter().zip(edits((SHIFT_N, SHIFT_E)).iter()) {
        a.apply(ea).unwrap_or_else(|e| panic!("{name} plain: {e:?}"));
        b.apply(eb).unwrap_or_else(|e| panic!("{name} shifted: {e:?}"));
        vertices_match(&a, &b, name);
    }
}

#[test]
fn clip_and_cut_match() {
    let v = ground_points();
    let ring = |d: (f64, f64)| -> Vec<Point> { [(40.0, 40.0), (40.0, 300.0), (120.0, 330.0), (260.0, 290.0), (280.0, 50.0)].iter().map(|p| Point::new(p.0 + d.0, p.1 + d.1)).collect() };
    let (mut a, mut b) = (tin(&v), tin(&shifted(&v)));
    a.clip(&ring((0.0, 0.0)));
    b.clip(&ring((SHIFT_N, SHIFT_E)));
    vertices_match(&a, &b, "clip");
    let (mut a, mut b) = (tin(&v), tin(&shifted(&v)));
    a.cut_along(&ring((0.0, 0.0)));
    b.cut_along(&ring((SHIFT_N, SHIFT_E)));
    vertices_match(&a, &b, "cut_along");
    assert!(close_rel(a.area(), b.area()));
}

#[test]
fn analysis_and_water_match() {
    let v = ground_points();
    let (a, b) = (tin(&v), tin(&shifted(&v)));
    for kind in [AnalysisKind::Slope, AnalysisKind::Direction] {
        let an = Analysis::equal(kind, 6);
        let (ia, _) = a.analysis(&an);
        let (ib, _) = b.analysis(&an);
        assert_eq!(ia, ib, "{kind:?} range of each triangle");
        let (aa, ab) = (a.analysis_areas(&an), b.analysis_areas(&an));
        // Bounds are slopes or azimuths; areas are m². Neither moves with the shift.
        assert_eq!(aa.ranges.len(), ab.ranges.len());
        for (x, y) in aa.ranges.iter().zip(&ab.ranges) {
            assert!(close(x.0, y.0, 1e-6 * x.0.abs().max(1.0)) && close(x.1, y.1, 1e-6 * x.1.abs().max(1.0)), "{kind:?} bounds {x:?} {y:?}");
            assert!(close(x.2, y.2, 1e-7 * x.2.abs().max(1.0)), "{kind:?} range area {x:?} {y:?}");
        }
        assert!(close(aa.total, ab.total, 1e-7 * aa.total) && close(aa.unclassified, ab.unclassified, 1e-6), "{kind:?} totals {aa:?} {ab:?}");
    }
    // Elevation ranges: the breaks move with the elevation.
    let (z0, z1) = a.z_range();
    let breaks: Vec<f64> = (1..6).map(|k| z0 + (z1 - z0) * k as f64 / 6.0).collect();
    let (ra, _) = a.analysis(&Analysis { kind: AnalysisKind::Elevation, ranges: 6, breaks: Some(breaks.clone()), cut_fill_colors: Default::default() });
    let (rb, _) = b.analysis(&Analysis { kind: AnalysisKind::Elevation, ranges: 6, breaks: Some(breaks.iter().map(|z| z + SHIFT_Z).collect()), cut_fill_colors: Default::default() });
    assert_eq!(ra, rb, "elevation ranges");
    let mut r = Lcg(21);
    for _ in 0..40 {
        let p = Point::new(r.next() * 400.0, r.next() * 400.0);
        let (da, db) = (civil_engine::surface::water_drop(&a, p), civil_engine::surface::water_drop(&b, sh(p)));
        assert_eq!(da.is_ok(), db.is_ok());
        if let (Ok(x), Ok(y)) = (da, db) {
            assert_eq!(x.path.len(), y.path.len(), "water path from {p:?}");
            assert_eq!(x.stop, y.stop);
            for (s, t) in x.path.iter().zip(&y.path) {
                assert!(close(s[0], t[0] - SHIFT_N, MM) && close(s[1], t[1] - SHIFT_E, MM) && close(s[2], t[2] - SHIFT_Z, MM), "path {s:?} {t:?}");
            }
        }
        let (ca, cb) = (civil_engine::surface::catchment(&a, p), civil_engine::surface::catchment(&b, sh(p)));
        if let (Ok(x), Ok(y)) = (ca, cb) {
            assert_eq!(x.triangles, y.triangles, "catchment from {p:?}");
            assert!(close_rel(x.area, y.area));
        }
    }
    let (wa, wb) = (a.watersheds(), b.watersheds());
    assert_eq!(wa.basins.len(), wb.basins.len(), "basin count");
    assert_eq!(wa.triangle_basin, wb.triangle_basin, "triangle basins");
    let (da, db) = (wa.divides(&a), wb.divides(&b));
    assert_eq!(da.len(), db.len(), "divide count");
}

// --- Areas, points, sight distance, superelevation ---

use civil_engine::points::{interpolate, intersect, CogoPoint, IntLeg, Spacing};
use civil_engine::sight::{sight_distances, SightOptions};
use civil_engine::surface::{Boundary, BoundaryKind};

#[test]
fn areas_of_small_shapes_far_from_the_origin() {
    // A 20.14 m × 15.4 m rectangle: 310.156 m². Plain shoelace products at
    // N 5000000 × E 500000 are 2.5e12, whose last digit is 0.0005.
    let ring = |d: (f64, f64)| [(0.13, 0.27), (0.13, 20.41), (15.53, 20.41), (15.53, 0.27)].map(|p| Point::new(p.0 + d.0, p.1 + d.1));
    for d in [(0.0, 0.0), (SHIFT_N, SHIFT_E), (SHIFT_N * 3.0, SHIFT_E * 3.0)] {
        let b = Boundary::new("B", BoundaryKind::Outer, false, &ring(d)).unwrap();
        assert!((b.area() - 15.4 * 20.14).abs() < 1e-6, "boundary area {} at {d:?}", b.area());
        let g = grading::build(&ring(d).iter().map(|p| [p.n, p.e, 100.0]).collect::<Vec<_>>(), &Criteria::default(), &tin(&shifted_ring_ground(d)));
        // The footprint is checked for an area before anything else; a fine
        // ring is never refused as having none.
        if let Err(e) = &g {
            assert!(!format!("{e:?}").contains("no area"), "{e:?}");
        }
    }
    // A footprint with no area at all (three collinear points) is refused
    // however far from the origin it is.
    for d in [(0.0, 0.0), (SHIFT_N, SHIFT_E)] {
        let line: Vec<[f64; 3]> = [(0.0, 0.0), (10.7, 3.3), (21.4, 6.6)].iter().map(|p| [p.0 + d.0, p.1 + d.1, 100.0]).collect();
        let r = grading::build(&line, &Criteria::default(), &tin(&shifted_ring_ground(d)));
        assert!(format!("{:?}", r.err()).contains("no area"), "a straight line has no area at {d:?}");
    }
}

fn shifted_ring_ground(d: (f64, f64)) -> Vec<(Point, f64)> {
    let z = if d.0 == 0.0 { 0.0 } else { SHIFT_Z };
    [(-100.0, -100.0), (-100.0, 100.0), (100.0, 100.0), (100.0, -100.0)].iter().map(|p| (Point::new(p.0 + d.0, p.1 + d.1), 100.0 + z)).collect()
}

fn cogo(number: u32, n: f64, e: f64, z: f64) -> CogoPoint {
    CogoPoint { number, name: None, northing: n, easting: e, elevation: Some(z), desc: String::new(), layer: None }
}

#[test]
fn point_tools_match() {
    let (a0, b0) = (cogo(1, 10.0, 20.0, 100.0), cogo(2, 210.0, 320.0, 160.0));
    let (a1, b1) = (cogo(1, 10.0 + SHIFT_N, 20.0 + SHIFT_E, 100.0 + SHIFT_Z), cogo(2, 210.0 + SHIFT_N, 320.0 + SHIFT_E, 160.0 + SHIFT_Z));
    for (sp, off) in [(Spacing::Count(7), 3.0), (Spacing::Every(13.7), -4.0)] {
        let (p, q) = (interpolate(&a0, &b0, sp, off).unwrap(), interpolate(&a1, &b1, sp, off).unwrap());
        assert_eq!(p.len(), q.len());
        for (x, y) in p.iter().zip(&q) {
            assert!(same_pt(y.0, x.0), "interpolated {x:?} {y:?}");
            assert!(close(x.1.unwrap(), y.1.unwrap() - SHIFT_Z, MM));
        }
    }
    // Intersections: line × line, line × circle, circle × circle.
    let legs = |d: (f64, f64)| {
        let o = |n: f64, e: f64| Point::new(n + d.0, e + d.1);
        [
            (IntLeg::Dir { base: o(0.0, 0.0), azimuth: 0.7, offset: 2.0 }, IntLeg::Dir { base: o(100.0, 0.0), azimuth: 2.4, offset: -1.0 }),
            (IntLeg::Dir { base: o(0.0, 0.0), azimuth: 0.7, offset: 0.0 }, IntLeg::Dist { base: o(80.0, 90.0), radius: 40.0, offset: 0.0 }),
            (IntLeg::Dist { base: o(0.0, 0.0), radius: 70.0, offset: 0.0 }, IntLeg::Dist { base: o(60.0, 80.0), radius: 50.0, offset: 5.0 }),
        ]
    };
    for (x, y) in legs((0.0, 0.0)).iter().zip(legs((SHIFT_N, SHIFT_E)).iter()) {
        let (p, q) = (intersect(&x.0, &x.1).unwrap(), intersect(&y.0, &y.1).unwrap());
        assert_eq!(p.len(), q.len(), "intersection count");
        for (s, t) in p.iter().zip(&q) {
            assert!(same_pt(*t, *s), "intersection {s:?} {t:?}");
        }
    }
}

#[test]
fn sight_distance_matches() {
    let v = ground_points();
    let (g0, g1) = (tin(&v), tin(&shifted(&v)));
    let (a, b) = (plain_alignment(), shifted_alignment());
    let prof = |zoff: f64| {
        let (s0, s1) = (a.sta_start, a.built_sta_end());
        let mut pv = vec![Pvi::new(s0, 101.0 + zoff), Pvi::new(s0 + (s1 - s0) * 0.5, 112.0 + zoff), Pvi::new(s1, 100.0 + zoff)];
        pv[1].curve = Some(civil_engine::profile::VCurve::Parabola { length: Some(120.0), k: None });
        civil_engine::profile::Profile::new(&pv).unwrap()
    };
    let o = SightOptions { step: 10.0, ..Default::default() };
    let (ra, rb) = (sight_distances(&a, &prof(0.0), Some(&g0), &o).unwrap(), sight_distances(&b, &prof(SHIFT_Z), Some(&g1), &o).unwrap());
    assert_eq!(ra.len(), rb.len());
    for (x, y) in ra.iter().zip(&rb) {
        assert!(close(x.station, y.station, MM));
        match (x.distance, y.distance) {
            (Some(p), Some(q)) => assert!(close(p, q, 1.0 + 1e-6), "sight at {}: {p} {q}", x.station),
            (p, q) => assert_eq!(p, q, "sight at {}", x.station),
        }
    }
}

#[test]
fn superelevation_matches() {
    use civil_engine::superelevation::{calculate, SuperelevationSettings};
    let s = SuperelevationSettings::default();
    let (ca, _) = calculate(&plain_alignment(), &s);
    let (cb, _) = calculate(&shifted_alignment(), &s);
    assert_eq!(ca.len(), cb.len());
    for (x, y) in ca.iter().zip(&cb) {
        assert!(close(x.start, y.start, MM) && close(x.end, y.end, MM) && close(x.radius, y.radius, MM) && close(x.e_design, y.e_design, 1e-9), "{x:?} {y:?}");
    }
}

/// The command-level site's ground (31 × 31 points, 15 m apart).
fn site_ground(d: (f64, f64, f64)) -> Vec<(Point, f64)> {
    let mut r = Lcg(7);
    let mut pts = Vec::new();
    for i in 0..=30 {
        for j in 0..=30 {
            let n = i as f64 * 15.0 - 50.0 + (r.next() - 0.5) * 6.0;
            let e = j as f64 * 15.0 - 50.0 + (r.next() - 0.5) * 6.0;
            let z = 100.0 + 8.0 * (n / 60.0).sin() + 6.0 * (e / 45.0).cos() + 0.02 * n;
            pts.push((Point::new(n + d.0, e + d.1), z + d.2));
        }
    }
    pts
}

#[test]
fn grading_on_the_site_ground_matches() {
    let (g0, g1) = (tin(&site_ground((0.0, 0.0, 0.0))), tin(&site_ground((SHIFT_N, SHIFT_E, SHIFT_Z))));
    let fp = |d: (f64, f64, f64)| -> Vec<[f64; 3]> { [[100.0, 100.0, 104.0], [100.0, 160.0, 104.0], [150.0, 175.0, 105.0], [160.0, 100.0, 104.0]].iter().map(|p| [p[0] + d.0, p[1] + d.1, p[2] + d.2]).collect() };
    let c = Criteria { cut: 2.0, fill: 2.0, step: 5.0, max_dist: 100.0, ..Criteria::default() };
    let (a, b) = (grading::build(&fp((0.0, 0.0, 0.0)), &c, &g0).unwrap(), grading::build(&fp((SHIFT_N, SHIFT_E, SHIFT_Z)), &c, &g1).unwrap());
    assert_eq!(a.projections.len(), b.projections.len());
    for (k, (p, q)) in a.projections.iter().zip(&b.projections).enumerate() {
        assert_eq!(p.outcome, q.outcome, "projection {k} outcome");
        assert!((p.length - q.length).abs() < MM, "projection {k} length {} {}", p.length, q.length);
    }
    assert_eq!(a.daylight.len(), b.daylight.len(), "daylight count");
    assert_eq!(a.tin.vertices.len(), b.tin.vertices.len(), "grading TIN vertex count");
    let (ta, tb) = (triangle_set(&a.tin), triangle_set(&b.tin));
    assert_eq!(ta, tb, "grading TIN triangles");
    assert!(close_rel(a.tin.area(), b.tin.area()), "grading area {} {}", a.tin.area(), b.tin.area());
}

#[test]
fn sight_distance_on_the_site_matches_exactly() {
    use civil_engine::profile::Profile;
    let (g0, g1) = (tin(&site_ground((0.0, 0.0, 0.0))), tin(&site_ground((SHIFT_N, SHIFT_E, SHIFT_Z))));
    let (a, b) = (plain_alignment(), shifted_alignment());
    let prof = |z: f64| Profile::new(&[Pvi::new(1000.0, 101.0 + z), Pvi::new(1300.0, 108.0 + z), Pvi::new(1700.0, 104.0 + z)]).unwrap();
    let o = SightOptions { step: 20.0, ..Default::default() };
    let (ra, rb) = (sight_distances(&a, &prof(0.0), Some(&g0), &o).unwrap(), sight_distances(&b, &prof(SHIFT_Z), Some(&g1), &o).unwrap());
    let diffs: Vec<String> = ra.iter().zip(&rb).filter(|(x, y)| x.distance != y.distance).map(|(x, y)| format!("{}: {:?} vs {:?}", x.station, x.distance, y.distance)).collect();
    assert!(diffs.is_empty(), "{}", diffs.join("\n"));
}

// --- Alignment tools: PI tables, offsets, edits, fits ---

use civil_engine::alignment::build;
use civil_engine::alignment::data::Rotation;
use civil_engine::alignment::{best_fit, layout_entities};

fn alignment_data(d: (f64, f64)) -> AlignmentData {
    let p = |n: f64, e: f64, r: Option<f64>, s: f64| {
        let mut pi = Pi::new(Point::new(n + d.0, e + d.1), r);
        pi.spiral_in = s;
        pi.spiral_out = s;
        pi
    };
    let pis = [p(0.0, 0.0, None, 0.0), p(150.0, 40.0, Some(120.0), 40.0), p(260.0, 220.0, Some(180.0), 50.0), p(250.0, 400.0, Some(100.0), 30.0), p(150.0, 470.0, None, 0.0)];
    AlignmentData { name: Some("A".into()), sta_start: Some(1000.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }
}

/// The two alignments are the same shape, the second moved: same length and
/// points along them within a millimetre.
fn same_shape(near: &Alignment, far: &Alignment, what: &str) {
    assert!(close(near.length, far.length, MM), "{what}: length {} {}", near.length, far.length);
    assert_eq!(near.elements.len(), far.elements.len(), "{what}: element count");
    let (s0, s1) = (near.sta_start, near.built_sta_end().min(far.built_sta_end()) - 1e-6);
    for k in 0..=200 {
        let s = s0 + (s1 - s0) * k as f64 / 200.0;
        let (p, q) = (near.point_at_station(s).unwrap(), far.point_at_station(s).unwrap());
        assert!(same_pt(q, p), "{what}: point at {s}: {p:?} {q:?}");
    }
}

#[test]
fn alignment_edits_match() {
    let (n, f) = (alignment_data((0.0, 0.0)), alignment_data((SHIFT_N, SHIFT_E)));
    let (an, af) = (Alignment::new(&n).unwrap(), Alignment::new(&f).unwrap());
    // PI tables.
    let (tn, tf) = (build::to_pi_table(&an).unwrap(), build::to_pi_table(&af).unwrap());
    assert_eq!(tn.len(), tf.len());
    for (x, y) in tn.iter().zip(&tf) {
        assert!(same_pt(y.point, x.point) && close(x.radius.unwrap_or(0.0), y.radius.unwrap_or(0.0), MM), "{x:?} {y:?}");
        assert!(close(x.spiral_in, y.spiral_in, MM) && close(x.spiral_out, y.spiral_out, MM), "{x:?} {y:?}");
    }
    // Written as the CSV rows and read back: the same table, to the
    // precision it is written with.
    let rows = civil_engine::pi_table::rows(&build::to_pi_table_with_stations(&af).unwrap().into_iter().map(|(p, s)| (p, Some(s))).collect::<Vec<_>>());
    let back = civil_engine::pi_table::from_rows(&rows).unwrap();
    assert!(civil_engine::pi_table::same(&back, &build::to_pi_table(&af).unwrap()), "PI table through its rows");
    assert_eq!(civil_engine::pi_table::unchanged(&af, &back), Some(true), "unchanged table at real-world coordinates");
    // Offsets, reversing, splitting, joining.
    for off in [7.5, -12.25] {
        let (on, of) = (build::offset(&an, off).unwrap(), build::offset(&af, off).unwrap());
        let (dn, df) = (AlignmentData { coord_geom: on, ..n.clone() }, AlignmentData { coord_geom: of, ..f.clone() });
        same_shape(&Alignment::new(&dn).unwrap(), &Alignment::new(&df).unwrap(), &format!("offset {off}"));
    }
    let (rn, rf) = (build::reverse(&n).unwrap(), build::reverse(&f).unwrap());
    same_shape(&Alignment::new(&rn).unwrap(), &Alignment::new(&rf).unwrap(), "reverse");
    let ((s1n, s2n), (s1f, s2f)) = (build::split_alignment(&n, 1470.0).unwrap(), build::split_alignment(&f, 1470.0).unwrap());
    same_shape(&Alignment::new(&s1n).unwrap(), &Alignment::new(&s1f).unwrap(), "split first");
    same_shape(&Alignment::new(&s2n).unwrap(), &Alignment::new(&s2f).unwrap(), "split second");
    let ((jn, _), (jf, _)) = (build::join_alignments(&s1n, &s2n).unwrap(), build::join_alignments(&s1f, &s2f).unwrap());
    same_shape(&Alignment::new(&jn).unwrap(), &Alignment::new(&jf).unwrap(), "join");
    // Connected alignment.
    let c = |d: (f64, f64)| build::connect(Point::new(d.0, d.1), 0.3, Point::new(200.0 + d.0, 150.0 + d.1), 1.2, 60.0).unwrap();
    let (cn, cf) = (AlignmentData { coord_geom: c((0.0, 0.0)), ..Default::default() }, AlignmentData { coord_geom: c((SHIFT_N, SHIFT_E)), ..Default::default() });
    same_shape(&Alignment::new(&cn).unwrap(), &Alignment::new(&cf).unwrap(), "connect");
}

#[test]
fn fits_match() {
    // Points along a road: a straight run, a right-hand arc of R 150 turning
    // 60°, and another straight run, each with a millimetre or two of noise.
    let pts = |d: (f64, f64)| -> Vec<Point> {
        let mut v = Vec::new();
        let theta = 0.25f64;
        let (dn, de) = (theta.cos(), theta.sin());
        let noise = |k: usize| (r_noise(k) - 0.5) * 0.004;
        for i in 0..8 {
            v.push(Point::new(i as f64 * 20.0 * dn + noise(i) + d.0, i as f64 * 20.0 * de + noise(i + 20) + d.1));
        }
        let (p0n, p0e) = (160.0 * dn, 160.0 * de);
        let r = 150.0;
        let (cn, ce) = (p0n + r * (theta + std::f64::consts::FRAC_PI_2).cos(), p0e + r * (theta + std::f64::consts::FRAC_PI_2).sin());
        let total = 60.0f64.to_radians();
        let at = |t: f64| (cn + r * (theta - std::f64::consts::FRAC_PI_2 + t).cos(), ce + r * (theta - std::f64::consts::FRAC_PI_2 + t).sin());
        for i in 1..=6 {
            let (n, e) = at(total * i as f64 / 6.0);
            v.push(Point::new(n + noise(i + 40) + d.0, e + noise(i + 50) + d.1));
        }
        let (en, ee) = at(total);
        let (hn, he) = ((theta + total).cos(), (theta + total).sin());
        for i in 1..=6 {
            v.push(Point::new(en + i as f64 * 20.0 * hn + noise(i + 60) + d.0, ee + i as f64 * 20.0 * he + noise(i + 70) + d.1));
        }
        v
    };
    let (a, b) = (pts((0.0, 0.0)), pts((SHIFT_N, SHIFT_E)));
    let (fa, fb) = (best_fit::fit(&a, 0.5).unwrap(), best_fit::fit(&b, 0.5).unwrap());
    assert_eq!(fa.len(), fb.len(), "line fit: number of lines");
    for (x, y) in fa.iter().zip(&fb) {
        assert_eq!(x.points, y.points);
        assert!(same_pt(y.start, x.start) && same_pt(y.end, x.end), "fit line ends {x:?} {y:?}");
    }
    let (pa, pb) = (best_fit::pis(&fa, Some(150.0)).unwrap(), best_fit::pis(&fb, Some(150.0)).unwrap());
    assert_eq!(pa.len(), pb.len());
    for (x, y) in pa.iter().zip(&pb) {
        assert!(same_pt(y.point, x.point) && close(x.radius.unwrap_or(0.0), y.radius.unwrap_or(0.0), MM), "{x:?} {y:?}");
    }
    let (xa, xb) = (best_fit::fit_arc(&a, 8, 13), best_fit::fit_arc(&b, 8, 13));
    assert!(xa.is_ok(), "{xa:?}");
    assert_eq!(xa.is_ok(), xb.is_ok(), "arc fit {xa:?} {xb:?}");
    if let (Ok(x), Ok(y)) = (xa, xb) {
        assert!(close(x.radius, y.radius, MM) && same_pt(y.center, x.center), "{x:?} {y:?}");
        let (ia, ib) = (best_fit::arc_pis(&x).unwrap(), best_fit::arc_pis(&y).unwrap());
        for (p, q) in ia.iter().zip(&ib) {
            assert!(same_pt(q.point, p.point) && close(p.radius.unwrap_or(0.0), q.radius.unwrap_or(0.0), MM));
        }
    }
    // The layout tools' fits.
    let (la, lb) = (layout_entities::best_fit_line(&a[..8]).unwrap(), layout_entities::best_fit_line(&b[..8]).unwrap());
    assert!(close(la.rms, lb.rms, 1e-6) && close(la.max_residual, lb.max_residual, 1e-6), "line fit residuals {} {}", la.rms, lb.rms);
    let (ca, cb) = (layout_entities::best_fit_arc(&a[8..14], Rotation::Cw), layout_entities::best_fit_arc(&b[8..14], Rotation::Cw));
    assert_eq!(ca.is_ok(), cb.is_ok());
    if let (Ok(x), Ok(y)) = (ca, cb) {
        assert!(close(x.rms, y.rms, 1e-6) && close(x.max_residual, y.max_residual, 1e-6), "arc fit residuals {} {}", x.rms, y.rms);
    }
}

fn r_noise(k: usize) -> f64 {
    let mut l = Lcg(1000 + k as u64);
    l.next();
    l.next()
}
