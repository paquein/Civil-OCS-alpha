// SPDX-License-Identifier: GPL-3.0-or-later
//! Paste Surface (Civil 3D's Edits › Paste Surface). Road has no such
//! command, so these are independent checks.

use civil_engine::points::{parse_points, PointFormat, PointStore};
use civil_engine::surface::{paste_loop, Definition, SurfaceData, SurfaceEdit, Tin};
use civil_engine::Point;
use std::collections::{HashMap, HashSet};

/// A regular grid, N n0..n1 and E e0..e1, `step` apart, z = f(n, e).
fn grid(n0: f64, n1: f64, e0: f64, e1: f64, step: f64, f: impl Fn(f64, f64) -> f64) -> Vec<(Point, f64)> {
    let mut v = Vec::new();
    let (cn, ce) = (((n1 - n0) / step).round() as usize, ((e1 - e0) / step).round() as usize);
    for i in 0..=cn {
        for j in 0..=ce {
            let (n, e) = (n0 + i as f64 * step, e0 + j as f64 * step);
            v.push((Point::new(n, e), f(n, e)));
        }
    }
    v
}

fn base_z(n: f64, e: f64) -> f64 {
    100.0 + n / 10.0 + e / 5.0
}

fn tin(pts: &[(Point, f64)]) -> Tin {
    Tin::build(pts, &[], 500.0, 180.0).unwrap().0
}

/// The base: N, E 0..40 every 10 m.
fn base() -> Tin {
    tin(&grid(0.0, 40.0, 0.0, 40.0, 10.0, base_z))
}

fn seg_dist(p: Point, a: Point, b: Point) -> f64 {
    let (dn, de) = (b.n - a.n, b.e - a.e);
    let l2 = dn * dn + de * de;
    let s = (((p.n - a.n) * dn + (p.e - a.e) * de) / l2).clamp(0.0, 1.0);
    (p.n - a.n - s * dn).hypot(p.e - a.e - s * de)
}

/// A valid, conforming TIN: counter-clockwise triangles, each directed edge
/// once, and no vertex in the middle of an edge (no T-junction, so the seam
/// is stitched).
fn assert_conforming(t: &Tin) {
    let pt = |i: u32| Point::new(t.vertices[i as usize][0], t.vertices[i as usize][1]);
    let mut edges: HashMap<(u32, u32), usize> = HashMap::new();
    for tr in &t.triangles {
        let [a, b, c] = tr.map(pt);
        let o = (b.e - a.e) * (c.n - a.n) - (b.n - a.n) * (c.e - a.e);
        assert!(o > 1e-9, "triangle {tr:?} is not counter-clockwise ({o})");
        for k in 0..3 {
            *edges.entry((tr[k], tr[(k + 1) % 3])).or_default() += 1;
        }
    }
    assert!(edges.values().all(|&n| n == 1), "an edge is used twice the same way");
    let used: HashSet<u32> = t.triangles.iter().flatten().copied().collect();
    assert_eq!(used.len(), t.vertices.len(), "unused vertices");
    for &(a, b) in edges.keys().filter(|(a, b)| !edges.contains_key(&(*b, *a))) {
        for &v in &used {
            if v != a && v != b {
                assert!(seg_dist(pt(v), pt(a), pt(b)) > 1e-6, "vertex {v} sits on border edge {a}–{b}: a T-junction");
            }
        }
    }
}

fn z_at(t: &Tin, n: f64, e: f64) -> f64 {
    t.elevation_at(Point::new(n, e)).unwrap_or_else(|| panic!("no surface at N {n} E {e}"))
}

#[test]
fn paste_inside_replaces_the_middle() {
    let mut t = base();
    // A sloped patch N, E 12..28 every 4 m (its grid doesn't line up with the base's).
    let patch = tin(&grid(12.0, 28.0, 12.0, 28.0, 4.0, |n, _| 50.0 + n));
    t.paste(&patch).unwrap();
    assert_conforming(&t);
    assert!((t.area() - 1600.0).abs() < 1e-6, "area {}", t.area());
    assert_eq!(t.border_loops().len(), 1, "no hole, no island");
    // Inside: the patch; outside: the base, unchanged.
    for (n, e) in [(20.0, 20.0), (13.1, 27.3), (26.0, 14.5)] {
        assert!((z_at(&t, n, e) - (50.0 + n)).abs() < 1e-9);
    }
    for (n, e) in [(5.0, 5.0), (35.0, 2.0), (2.0, 38.0), (39.0, 39.0)] {
        assert!((z_at(&t, n, e) - base_z(n, e)).abs() < 1e-9);
    }
    // Every patch vertex is in the result.
    for v in &patch.vertices {
        assert!(t.vertices.iter().any(|w| w == v), "patch vertex {v:?} missing");
    }
}

#[test]
fn seam_takes_the_pasted_elevation() {
    let mut t = base();
    let patch = tin(&grid(12.0, 28.0, 12.0, 28.0, 4.0, |n, e| 50.0 + n + e / 2.0));
    t.paste(&patch).unwrap();
    let on_seam = |v: &[f64; 3]| {
        let (n, e) = (v[0], v[1]);
        let inside = (12.0 - 1e-6..=28.0 + 1e-6).contains(&n) && (12.0 - 1e-6..=28.0 + 1e-6).contains(&e);
        inside && ((n - 12.0).abs() < 1e-6 || (n - 28.0).abs() < 1e-6 || (e - 12.0).abs() < 1e-6 || (e - 28.0).abs() < 1e-6)
    };
    let seam: Vec<_> = t.vertices.iter().filter(|v| on_seam(v)).collect();
    // The patch's 16 border vertices plus where the base's edges cross the border.
    assert!(seam.len() > 16, "{} seam vertices", seam.len());
    for v in seam {
        assert!((v[2] - (50.0 + v[0] + v[1] / 2.0)).abs() < 1e-9, "seam vertex {v:?}");
    }
    // Just outside the seam the base's triangles lean to the seam's elevation.
    assert!(z_at(&t, 11.9, 20.0) < base_z(11.9, 20.0));
}

#[test]
fn paste_partly_outside_extends_the_surface() {
    let mut t = base();
    // N 30..55 × E 10..30, half of it north of the base.
    let patch = tin(&grid(30.0, 55.0, 10.0, 30.0, 5.0, |n, _| 80.0 - n / 10.0));
    t.paste(&patch).unwrap();
    assert_conforming(&t);
    assert!((t.area() - (1600.0 + 500.0 - 200.0)).abs() < 1e-6, "area {}", t.area());
    assert_eq!(t.border_loops().len(), 1);
    assert!((z_at(&t, 50.0, 20.0) - 75.0).abs() < 1e-9);
    assert!((z_at(&t, 35.0, 20.0) - 76.5).abs() < 1e-9);
    assert!((z_at(&t, 5.0, 5.0) - base_z(5.0, 5.0)).abs() < 1e-9);
    // (Base triangles with a corner on the seam lean to it, so away from it.)
    assert!((z_at(&t, 15.0, 35.0) - base_z(15.0, 35.0)).abs() < 1e-9);
}

#[test]
fn paste_over_everything_and_beside() {
    // Bigger than the base: the result is the patch.
    let mut t = base();
    let big = tin(&grid(-10.0, 50.0, -10.0, 50.0, 20.0, |_, _| 7.0));
    t.paste(&big).unwrap();
    assert_conforming(&t);
    assert!((t.area() - 3600.0).abs() < 1e-6);
    assert!(t.vertices.iter().all(|v| v[2] == 7.0));
    // Apart from the base: both pieces, side by side.
    let mut t = base();
    let apart = tin(&grid(100.0, 110.0, 0.0, 10.0, 10.0, |_, _| 1.0));
    t.paste(&apart).unwrap();
    assert_conforming(&t);
    assert!((t.area() - 1700.0).abs() < 1e-6);
    assert_eq!(t.border_loops().len(), 2);
    // An empty TIN is refused.
    let mut t = base();
    let empty = Tin { vertices: vec![], triangles: vec![] };
    assert!(t.paste(&empty).is_err());
    assert_eq!(t, base());
}

fn store() -> PointStore {
    let mut text = String::new();
    for (k, (p, z)) in grid(0.0, 40.0, 0.0, 40.0, 10.0, base_z).iter().enumerate() {
        text += &format!("{},{},{},{}\n", k + 1, p.n, p.e, z);
    }
    let mut s = PointStore::default();
    s.add(parse_points(&text, &PointFormat::parse("PNEZ").unwrap()).unwrap().0, None);
    s
}

fn def() -> Definition {
    Definition::Points { groups: vec!["*".into()], breaklines: vec![], contours: vec![], objects: vec![], max_length: 500.0, max_angle: 180.0 }
}

#[test]
fn paste_is_an_edit_in_order_with_the_others() {
    let patch = tin(&grid(12.0, 28.0, 12.0, 28.0, 4.0, |n, _| 50.0 + n));
    let lookup = |name: &str| (name == "PATCH").then(|| patch.clone());
    let (mut s, _, _) = SurfaceData::build("EG", def(), &store()).unwrap();
    s.edit(SurfaceEdit::Raise { dz: 1.0 }).unwrap();
    s.edit_with(SurfaceEdit::Paste { surface: "PATCH".into() }, &lookup).unwrap();
    s.edit(SurfaceEdit::SetElev { n: 20.0, e: 20.0, z: 0.0 }).unwrap();
    assert_eq!(s.pasted(), ["PATCH"]);
    // Raised before the paste: outside raised, inside the patch's own z.
    assert!((z_at(&s.tin, 5.0, 5.0) - base_z(5.0, 5.0) - 1.0).abs() < 1e-9);
    assert!((z_at(&s.tin, 14.0, 26.0) - 64.0).abs() < 1e-9);
    assert!(z_at(&s.tin, 20.0, 20.0).abs() < 1e-9);
    // A rebuild replays the paste with the lookup, to the same TIN.
    let (r, _, _, w) = s.rebuilt_with(&store(), &lookup).unwrap();
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(r.tin, s.tin);
    // Raising after the paste raises the patch too.
    let (mut o, _, _) = SurfaceData::build("EG", def(), &store()).unwrap();
    let mut e = s.edits.clone();
    e.swap(0, 1);
    assert!(o.replay_with(e, &lookup).is_empty());
    assert!((z_at(&o.tin, 14.0, 26.0) - 65.0).abs() < 1e-9);
    // Without the pasted surface the paste fails, and a replay drops it.
    let (mut n, _, _) = SurfaceData::build("EG", def(), &store()).unwrap();
    let err = n.edit(SurfaceEdit::Paste { surface: "PATCH".into() }).unwrap_err();
    assert!(err.to_string().contains("not in the project"), "{err}");
    let w = n.replay(s.edits.clone());
    assert_eq!(w.len(), 1);
    assert!(w[0].starts_with("paste surface 'PATCH'"), "{w:?}");
    assert_eq!(n.edits.len(), 2);
    // JSON.
    let p = SurfaceEdit::Paste { surface: "Fill A".into() };
    let j = serde_json::to_string(&p).unwrap();
    assert_eq!(j, r#"{"type":"Paste","surface":"Fill A"}"#);
    assert_eq!(serde_json::from_str::<SurfaceEdit>(&j).unwrap(), p);
    assert_eq!(p.to_string(), "paste surface 'Fill A'");
    let j = serde_json::to_string(&s).unwrap();
    assert_eq!(serde_json::from_str::<SurfaceData>(&j).unwrap(), s);
}

#[test]
fn paste_loops_are_found() {
    let (b, _, _) = SurfaceData::build("B", def(), &store()).unwrap();
    let mut a = b.clone();
    a.name = "A".into();
    a.edits.push(SurfaceEdit::Paste { surface: "B".into() });
    let mut c = b.clone();
    c.name = "C".into();
    c.edits.push(SurfaceEdit::Paste { surface: "a".into() });
    let all = [a, b, c];
    assert!(paste_loop("A", "A", &all), "self");
    assert!(paste_loop("B", "A", &all), "B ← A ← B");
    assert!(paste_loop("b", "C", &all), "B ← C ← A ← B, any case");
    assert!(!paste_loop("A", "B", &all), "A pasting B again is fine");
    assert!(!paste_loop("C", "B", &all));
    assert!(!paste_loop("B", "Nope", &all));
}
