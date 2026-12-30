// SPDX-License-Identifier: LGPL-2.1-or-later
//! Minimize Flat Areas (Civil 3D's Edits > Minimize Flat Areas). Road has
//! no such command, so these are independent checks.

use civil_engine::points::{parse_points, PointFormat, PointStore};
use civil_engine::surface::{ContourData, Definition, FlatOptions, SurfaceData, SurfaceEdit, Tin};
use civil_engine::Point;

const ALL: FlatOptions = FlatOptions { fill_gaps: None, swap_edges: true, flat_tris: true, flat_edges: true };

/// A closed ring of `k` vertices, radius `r` with `lobes` 20 % bulges,
/// round (n0, e0), at z, the radius wobbling a little so the triangulation
/// is unique.
fn ring(k: usize, r: f64, lobes: f64, n0: f64, e0: f64, z: f64) -> Vec<[f64; 3]> {
    let mut v: Vec<[f64; 3]> = (0..k)
        .map(|i| {
            let a = i as f64 / k as f64 * std::f64::consts::TAU;
            let rr = r * (1.0 + 0.2 * (lobes * a).sin() + 0.01 * ((i * 7 % 5) as f64 - 2.0) / 2.0);
            [n0 + rr * a.cos(), e0 + rr * a.sin(), z]
        })
        .collect();
    v.push(v[0]);
    v
}

fn plan(l: &[[f64; 3]]) -> Vec<Point> {
    l.iter().map(|v| Point::new(v[0], v[1])).collect()
}

type Lines = Vec<Vec<Point>>;
type Contours = Vec<Vec<[f64; 3]>>;

/// A square at z 9 round two rings (z 10 lobed, 11 inside) as
/// constrained lines, with no build-time swapping: the lobes' bends and
/// the top make flat triangles.
fn rings() -> (Tin, Lines, Contours) {
    let sq = [[-50.0, -50.0, 9.0], [-50.0, 50.0, 9.0], [50.0, 50.0, 9.0], [50.0, -50.0, 9.0], [-50.0, -50.0, 9.0]].to_vec();
    let (outer, inner) = (ring(40, 30.0, 5.0, 0.0, 0.0, 10.0), ring(12, 10.0, 0.0, 2.0, -1.0, 11.0));
    let mut pts: Vec<(Point, f64)> = Vec::new();
    let mut lines: Vec<Vec<usize>> = Vec::new();
    for c in [&sq, &outer, &inner] {
        let s = pts.len();
        pts.extend(c[..c.len() - 1].iter().map(|v| (Point::new(v[0], v[1]), v[2])));
        let mut l: Vec<usize> = (s..pts.len()).collect();
        l.push(s);
        lines.push(l);
    }
    let (t, _) = Tin::build(&pts, &lines, 500.0, 180.0).unwrap();
    (t, vec![plan(&sq), plan(&outer), plan(&inner)], vec![sq, outer, inner])
}

fn has_edge(t: &Tin, a: Point, b: Point) -> bool {
    let at = |p: Point| t.vertices.iter().position(|v| (v[0] - p.n).abs() < 1e-9 && (v[1] - p.e).abs() < 1e-9).map(|i| i as u32);
    let (Some(a), Some(b)) = (at(a), at(b)) else { return false };
    t.triangles.iter().any(|t| t.contains(&a) && t.contains(&b))
}

fn flat_tris(t: &Tin) -> Vec<[[f64; 3]; 3]> {
    t.triangles.iter().map(|tr| tr.map(|i| t.vertices[i as usize])).filter(|v| v.iter().all(|p| (p[2] - v[0][2]).abs() <= 1e-6)).collect()
}

#[test]
fn two_rings_lose_their_band_flats() {
    let (t0, lines, contours) = rings();
    let before = t0.flat_count();
    let band = flat_tris(&t0).iter().filter(|v| v[0][2] == 10.0).count();
    assert!(band > 0 && before > band, "flats on the outer ring and inside the inner one: {band} of {before}");
    for opts in [
        ALL,
        FlatOptions { swap_edges: false, ..ALL },
        FlatOptions { flat_tris: false, flat_edges: false, ..ALL },
        FlatOptions { swap_edges: false, flat_edges: false, ..ALL },
    ] {
        let mut t = t0.clone();
        let rep = t.minimize_flat(opts, &lines, &contours).unwrap();
        eprintln!("{opts:?}: {rep:?}");
        assert_eq!((rep.before, rep.after), (before, t.flat_count()), "{opts:?}");
        assert!(rep.after < rep.before, "{opts:?}: {rep:?}");
        assert_eq!(rep.swapped > 0, opts.swap_edges, "{opts:?}: {rep:?}");
        // Old vertices kept as they were; new ones within the contours' range.
        assert_eq!(t.vertices[..t0.vertices.len()], t0.vertices[..]);
        assert_eq!(t.vertices.len() - t0.vertices.len(), rep.added);
        for v in &t.vertices[t0.vertices.len()..] {
            assert!(v[2] > 9.0 && v[2] < 11.0 && v[2] != 10.0, "{opts:?}: {v:?}");
        }
        // The contours are still edges.
        for l in &lines {
            for w in l.windows(2) {
                assert!(has_edge(&t, w[0], w[1]), "{opts:?}: {w:?}");
            }
        }
        // With points added, only the top's inside (one contour round it, no
        // data above) stays flat; swapping alone can't do non-convex bends.
        if opts.flat_tris {
            for v in flat_tris(&t) {
                assert_eq!(v[0][2], 11.0, "{opts:?}: {v:?}");
            }
        }
        assert!((t.area() - t0.area()).abs() < 1e-6, "{opts:?}");
    }
}

#[test]
fn plateau_top_on_points_is_left_alone() {
    // The same points with no contour data: the top inside the 11 m ring
    // has lower data all round it, so no point is added there.
    let (t0, _, _) = rings();
    let top = |t: &Tin| flat_tris(t).iter().filter(|v| v[0][2] == 11.0).count();
    let mut t = t0.clone();
    let rep = t.minimize_flat(FlatOptions { swap_edges: false, ..ALL }, &[], &[]).unwrap();
    assert!(rep.added > 0 && rep.after < rep.before, "{rep:?}");
    assert!(top(&t0) > 0 && top(&t) == top(&t0));
    for v in &t.vertices[t0.vertices.len()..] {
        assert!((v[0] - 2.0).hypot(v[1] + 1.0) > 9.8, "{v:?} is inside the top ring");
        assert!(v[2] > 9.0 && v[2] < 11.0);
    }
}

#[test]
fn flat_edge_between_two_slopes_gets_a_point() {
    // A ridge saddle: u–v at 10 with both far corners at 12 (the shorter
    // diagonal, so Delaunay picks it).
    let pts = |zb: f64| vec![(Point::new(0.0, -5.0), 10.0), (Point::new(0.0, 5.0), 10.0), (Point::new(6.0, 0.0), 12.0), (Point::new(-7.0, 0.0), zb)];
    let opts = FlatOptions { fill_gaps: None, swap_edges: false, flat_tris: false, flat_edges: true };
    let mut t = Tin::build(&pts(12.0), &[], 500.0, 180.0).unwrap().0;
    let rep = t.minimize_flat(opts, &[], &[]).unwrap();
    assert_eq!(rep.added, 1);
    let m = t.vertices[4];
    assert_eq!((m[0], m[1]), (0.0, 0.0));
    assert!((m[2] - (10.0 + 2.0 * 5.0 / 11.0)).abs() < 1e-12, "{m:?}");
    assert_eq!(t.triangles.len(), 4);
    // On a slope (one side up, one down) the edge follows the contour: left alone.
    let mut t = Tin::build(&pts(8.0), &[], 500.0, 180.0).unwrap().0;
    assert_eq!(t.minimize_flat(opts, &[], &[]).unwrap().added, 0);
    // A flat edge on a breakline is never split.
    let mut t = Tin::build(&pts(12.0), &[], 500.0, 180.0).unwrap().0;
    let line = vec![Point::new(0.0, -5.0), Point::new(0.0, 5.0)];
    assert_eq!(t.minimize_flat(opts, &[line], &[]).unwrap().added, 0);
}

fn store(pts: &[(f64, f64, f64)]) -> PointStore {
    let text: String = pts.iter().enumerate().map(|(k, (n, e, z))| format!("{},{n},{e},{z}\n", k + 1)).collect();
    let mut s = PointStore::default();
    s.add(parse_points(&text, &PointFormat::parse("PNEZ").unwrap()).unwrap().0, None);
    s
}

fn contour(pts: &[[f64; 2]], z: f64) -> ContourData {
    ContourData { points: pts.iter().map(|p| [p[0], p[1], z]).collect(), weed: None, supplement: None }
}

#[test]
fn contour_gaps_are_joined_up_to_gap() {
    // Two pieces of the 10 m contour along n = 0, 3 m apart; two points
    // across the gap keep the gap out of the Delaunay triangulation.
    let def = Definition::Points {
        groups: vec!["*".into()],
        breaklines: vec![],
        contours: vec![
            contour(&[[0.0, 0.0], [0.0, 20.0]], 10.0),
            contour(&[[0.0, 23.0], [0.0, 43.0]], 10.0),
            contour(&[[10.0, 0.0], [10.0, 43.0]], 11.0),
            contour(&[[-10.0, 0.0], [-10.0, 43.0]], 9.0),
        ],
        objects: vec![], max_length: 500.0,
        max_angle: 180.0,
    };
    let st = store(&[(0.3, 21.5, 10.2), (-0.3, 21.5, 9.8)]);
    let (a, b) = (Point::new(0.0, 20.0), Point::new(0.0, 23.0));
    let (s0, _, _) = SurfaceData::build("EG", def.clone(), &st).unwrap();
    assert!(!has_edge(&s0.tin, a, b));
    let gaps = |g: f64| SurfaceEdit::MinimizeFlat { fill_gaps: Some(g), swap_edges: false, flat_tris: false, flat_edges: false };
    let mut s = s0.clone();
    assert_eq!(s.minimize_flat(&gaps(2.0)).unwrap().joined, 0);
    assert!(!has_edge(&s.tin, a, b));
    let mut s = s0.clone();
    assert_eq!(s.minimize_flat(&gaps(5.0)).unwrap().joined, 1);
    assert!(has_edge(&s.tin, a, b));
    assert_eq!(s.tin.vertices.len(), s0.tin.vertices.len());
    assert!((s.tin.area() - s0.tin.area()).abs() < 1e-6);
    // The far ends (43 m apart) and the other levels are never joined.
    assert!(!has_edge(&s.tin, Point::new(0.0, 0.0), Point::new(0.0, 43.0)));
    // All passes together, recorded and replayed.
    let e = SurfaceEdit::MinimizeFlat { fill_gaps: Some(5.0), swap_edges: true, flat_tris: true, flat_edges: true };
    let mut s = s0.clone();
    s.edit(e.clone()).unwrap();
    assert!(has_edge(&s.tin, a, b));
    let (mut r, _, _) = SurfaceData::build("EG", def, &st).unwrap();
    assert!(r.replay(s.edits.clone()).is_empty());
    assert_eq!(r.tin, s.tin);
}

#[test]
fn contour_surface_edit_replays_and_keeps_contours() {
    let (outer, inner) = (ring(40, 30.0, 5.0, 0.0, 0.0, 10.0), ring(12, 10.0, 0.0, 2.0, -1.0, 11.0));
    let cd = |v: &[[f64; 3]]| ContourData { points: v.to_vec(), weed: None, supplement: None };
    let def = Definition::Points { groups: vec![], breaklines: vec![], contours: vec![cd(&outer), cd(&inner)], objects: vec![], max_length: 500.0, max_angle: 180.0 };
    let (s0, _, _) = SurfaceData::build("C", def.clone(), &PointStore::default()).unwrap();
    let mut s = s0.clone();
    let e = SurfaceEdit::MinimizeFlat { fill_gaps: None, swap_edges: true, flat_tris: true, flat_edges: true };
    let rep = s.clone().minimize_flat(&e).unwrap();
    s.edit(e).unwrap();
    assert_eq!(s.tin.flat_count(), rep.after);
    assert!(rep.after <= rep.before);
    for c in [&outer, &inner] {
        for w in plan(c).windows(2) {
            assert!(has_edge(&s.tin, w[0], w[1]), "{w:?}");
        }
    }
    let (lo, hi) = s.tin.z_range();
    assert!(lo >= 10.0 && hi <= 11.0);
    eprintln!("contour surface: {rep:?}");
    let (mut r, _, _) = SurfaceData::build("C", def, &PointStore::default()).unwrap();
    assert!(r.replay(s.edits.clone()).is_empty());
    assert_eq!(r.tin, s.tin);
}

#[test]
fn bad_input_is_refused() {
    let (t0, lines, contours) = rings();
    for g in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let mut t = t0.clone();
        assert!(t.minimize_flat(FlatOptions { fill_gaps: Some(g), ..ALL }, &lines, &contours).is_err(), "{g}");
        assert_eq!(t, t0);
    }
}

#[test]
fn serde_and_text() {
    let e = SurfaceEdit::MinimizeFlat { fill_gaps: Some(5.0), swap_edges: true, flat_tris: false, flat_edges: true };
    let j = serde_json::to_string(&e).unwrap();
    assert_eq!(j, r#"{"type":"MinimizeFlat","fillGaps":5.0,"swapEdges":true,"flatTris":false,"flatEdges":true}"#);
    assert_eq!(serde_json::from_str::<SurfaceEdit>(&j).unwrap(), e);
    let e2: SurfaceEdit = serde_json::from_str(r#"{"type":"MinimizeFlat","swapEdges":false,"flatTris":true,"flatEdges":false}"#).unwrap();
    assert_eq!(e2, SurfaceEdit::MinimizeFlat { fill_gaps: None, swap_edges: false, flat_tris: true, flat_edges: false });
    assert!(!serde_json::to_string(&e2).unwrap().contains("fillGaps"));
    assert_eq!(e.to_string(), "minimize flat areas (fill contour gaps up to 5 m, swap edges, add points to flat edges)");
}
