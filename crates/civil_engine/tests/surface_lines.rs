// SPDX-License-Identifier: LGPL-2.1-or-later
//! Add Line and Delete Line in a polygon (Civil 3D's surface Edits). Road
//! has neither, so these are independent checks.

use civil_engine::points::{parse_points, PointFormat, PointStore};
use civil_engine::surface::{Breakline, Definition, SurfaceData, SurfaceEdit, Tin};
use civil_engine::Point;

/// A 10 × 10 grid of points 10 m apart, jittered so the Delaunay
/// triangulation is unique, on a gentle slope.
fn grid_pts() -> Vec<(f64, f64, f64)> {
    let mut v = Vec::new();
    for i in 0..10 {
        for j in 0..10 {
            let dn = ((i * 7 + j * 13) % 11) as f64 * 0.3 - 1.5;
            let de = ((i * 5 + j * 3) % 7) as f64 * 0.4 - 1.2;
            v.push((10.0 * i as f64 + dn, 10.0 * j as f64 + de, 100.0 + 0.1 * i as f64 + 0.05 * j as f64 + 0.01 * ((i + j) % 3) as f64));
        }
    }
    v
}

fn grid() -> Tin {
    let pts: Vec<(Point, f64)> = grid_pts().into_iter().map(|(n, e, z)| (Point::new(n, e), z)).collect();
    Tin::build(&pts, &[], 500.0, 180.0).unwrap().0
}

fn vertex(t: &Tin, n: f64, e: f64) -> Point {
    let (i, _) = t.nearest_vertex(Point::new(n, e)).unwrap();
    Point::new(t.vertices[i][0], t.vertices[i][1])
}

fn has_edge(t: &Tin, a: Point, b: Point) -> bool {
    let at = |p: Point| t.vertices.iter().position(|v| (v[0] - p.n).abs() < 1e-9 && (v[1] - p.e).abs() < 1e-9).map(|i| i as u32);
    let (Some(a), Some(b)) = (at(a), at(b)) else { return false };
    t.triangles.iter().any(|t| t.contains(&a) && t.contains(&b))
}

/// Every triangle counter-clockwise (x = easting, y = northing) with area.
fn all_ccw(t: &Tin) -> bool {
    t.triangles.iter().all(|tr| {
        let [a, b, c] = tr.map(|i| t.vertices[i as usize]);
        (b[1] - a[1]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[1] - a[1]) > 1e-9
    })
}

fn store(pts: &[(f64, f64, f64)]) -> PointStore {
    let text: String = pts.iter().enumerate().map(|(k, (n, e, z))| format!("{},{n},{e},{z}\n", k + 1)).collect();
    let mut s = PointStore::default();
    s.add(parse_points(&text, &PointFormat::parse("PNEZ").unwrap()).unwrap().0, None);
    s
}

fn add(a: Point, b: Point) -> SurfaceEdit {
    SurfaceEdit::AddLine { a: [a.n, a.e], b: [b.n, b.e] }
}

#[test]
fn added_line_is_an_edge() {
    let t0 = grid();
    let (a, b) = (vertex(&t0, 10.0, 10.0), vertex(&t0, 60.0, 40.0));
    assert!(!has_edge(&t0, a, b));
    let mut t = t0.clone();
    // Each end snaps to the nearest point within 1 m.
    assert!(t.add_line(Point::new(a.n + 0.5, a.e - 0.4), Point::new(b.n - 0.3, b.e + 0.6), &[]).unwrap());
    assert!(has_edge(&t, a, b));
    assert!(all_ccw(&t));
    assert_eq!(t.vertices, t0.vertices);
    assert_eq!(t.triangles.len(), t0.triangles.len());
    assert!((t.area() - t0.area()).abs() < 1e-6);
    // Away from the line the surface is as before.
    for p in [Point::new(80.0, 80.0), Point::new(5.0, 80.0), Point::new(80.0, 5.0)] {
        assert!((t.elevation_at(p).unwrap() - t0.elevation_at(p).unwrap()).abs() < 1e-12, "{p:?}");
    }
    // Already an edge: nothing changes.
    let t1 = t.clone();
    assert!(!t.add_line(a, b, &[]).unwrap());
    assert_eq!(t, t1);
}

#[test]
fn bad_lines_are_refused() {
    let t0 = grid();
    let refuse = |a: Point, b: Point, why: &str| {
        let mut t = t0.clone();
        let e = t.add_line(a, b, &[]).unwrap_err().to_string();
        assert!(e.contains(why), "{e}");
        assert_eq!(t, t0);
    };
    let a = vertex(&t0, 10.0, 10.0);
    refuse(Point::new(a.n + 1.5, a.e), vertex(&t0, 60.0, 40.0), "no surface point within 1 m");
    refuse(a, Point::new(a.n + 0.2, a.e + 0.2), "same surface point");
    // Through a point: one added exactly half way along.
    let b = vertex(&t0, 60.0, 40.0);
    let mut t = t0.clone();
    t.apply(&SurfaceEdit::AddPoint { n: (a.n + b.n) / 2.0, e: (a.e + b.e) / 2.0, z: 101.0 }).unwrap();
    let e = t.clone().add_line(a, b, &[]).unwrap_err().to_string();
    assert!(e.contains("passes through the surface point"), "{e}");

    // A notch cut out of the corner: the line across it leaves the surface.
    let mut l = t0.clone();
    l.clip(&[Point::new(-5.0, -5.0), Point::new(-5.0, 95.0), Point::new(45.0, 95.0), Point::new(45.0, 45.0), Point::new(95.0, 45.0), Point::new(95.0, -5.0)]);
    let (p, q) = (vertex(&l, 30.0, 80.0), vertex(&l, 80.0, 30.0));
    let e = l.clone().add_line(p, q, &[]).unwrap_err().to_string();
    assert!(e.contains("leaves the surface"), "{e}");
    // Along the surface's own edge is fine only where it is already an edge.
    assert!(l.clone().add_line(vertex(&l, 0.0, 0.0), vertex(&l, 20.0, 30.0), &[]).is_ok());
}

#[test]
fn line_across_a_breakline_is_refused() {
    let line = vec![[25.0, 0.0, 102.0], [25.0, 90.0, 102.5]];
    let def = Definition::Points { groups: vec!["*".into()], breaklines: vec![Breakline::Standard(line)], contours: vec![], objects: vec![], max_length: 500.0, max_angle: 180.0 };
    let st = store(&grid_pts());
    let (s0, _, _) = SurfaceData::build("EG", def, &st).unwrap();
    let (a, b) = (vertex(&s0.tin, 10.0, 20.0), vertex(&s0.tin, 40.0, 50.0));
    let mut s = s0.clone();
    let e = s.edit(add(a, b)).unwrap_err().to_string();
    assert!(e.contains("crosses a breakline"), "{e}");
    assert_eq!(s.tin, s0.tin);
    assert!(s.edits.is_empty());
    // The bare TIN doesn't know the breakline, so it would cross it.
    assert!(s0.tin.clone().add_line(a, b, &[]).is_ok());
    // On one side of it the line is fine.
    let (c, d) = (vertex(&s0.tin, 40.0, 10.0), vertex(&s0.tin, 70.0, 60.0));
    s.edit(add(c, d)).unwrap();
    assert!(has_edge(&s.tin, c, d));
}

#[test]
fn lines_in_polygon_are_deleted() {
    let t0 = grid();
    // A small square round one point: its triangles go, the point too.
    let v = vertex(&t0, 40.0, 40.0);
    let (vi, _) = t0.nearest_vertex(v).unwrap();
    let round = t0.triangles.iter().filter(|t| t.contains(&(vi as u32))).count();
    let sq = |c: Point, h: f64| vec![Point::new(c.n - h, c.e - h), Point::new(c.n - h, c.e + h), Point::new(c.n + h, c.e + h), Point::new(c.n + h, c.e - h)];
    let mut t = t0.clone();
    assert_eq!(t.delete_lines_in_polygon(&sq(v, 0.5)).unwrap(), round);
    assert_eq!(t.triangles.len(), t0.triangles.len() - round);
    assert_eq!(t.vertices.len(), t0.vertices.len() - 1);
    assert!(t.elevation_at(v).is_none());
    // A small square across the middle of one edge: the two triangles on it.
    let tr = t0.triangles.iter().find(|tr| tr.iter().all(|&i| { let p = t0.vertices[i as usize]; p[0] > 20.0 && p[0] < 70.0 && p[1] > 20.0 && p[1] < 70.0 })).unwrap();
    let (p, q) = (t0.vertices[tr[0] as usize], t0.vertices[tr[1] as usize]);
    let mid = Point::new((p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0);
    let mut t = t0.clone();
    assert_eq!(t.delete_lines_in_polygon(&sq(mid, 0.2)).unwrap(), 2);
    assert_eq!(t.vertices.len(), t0.vertices.len());
    // Inside one triangle, touching no line: refused.
    let cen = tr.iter().fold(Point::new(0.0, 0.0), |s, &i| Point::new(s.n + t0.vertices[i as usize][0] / 3.0, s.e + t0.vertices[i as usize][1] / 3.0));
    let mut t = t0.clone();
    assert!(t.delete_lines_in_polygon(&sq(cen, 0.05)).unwrap_err().to_string().contains("no surface line"));
    assert_eq!(t, t0);
    // Everything: refused.
    assert!(t.delete_lines_in_polygon(&sq(Point::new(45.0, 45.0), 100.0)).unwrap_err().to_string().contains("last triangle"));
    assert!(t.delete_lines_in_polygon(&[Point::new(0.0, 0.0), Point::new(1.0, 1.0)]).is_err());
    assert_eq!(t, t0);
}

#[test]
fn edits_replay_and_serde() {
    let def = Definition::Points { groups: vec!["*".into()], breaklines: vec![], contours: vec![], objects: vec![], max_length: 500.0, max_angle: 180.0 };
    let st = store(&grid_pts());
    let (s0, _, _) = SurfaceData::build("EG", def.clone(), &st).unwrap();
    let (a, b) = (vertex(&s0.tin, 10.0, 70.0), vertex(&s0.tin, 70.0, 20.0));
    let poly = vec![Point::new(75.0, 75.0), Point::new(75.0, 88.0), Point::new(88.0, 80.0)];
    let mut s = s0.clone();
    s.edit(add(a, b)).unwrap();
    s.edit(SurfaceEdit::DeleteLinesInPolygon { poly: poly.clone() }).unwrap();
    assert!(has_edge(&s.tin, a, b));
    assert!(s.tin.triangles.len() < s0.tin.triangles.len());
    let (mut r, _, _) = SurfaceData::build("EG", def, &st).unwrap();
    assert!(r.replay(s.edits.clone()).is_empty());
    assert_eq!(r.tin, s.tin);

    let e = SurfaceEdit::AddLine { a: [1.0, 2.5], b: [3.0, 4.0] };
    let j = serde_json::to_string(&e).unwrap();
    assert_eq!(j, r#"{"type":"AddLine","a":[1.0,2.5],"b":[3.0,4.0]}"#);
    assert_eq!(serde_json::from_str::<SurfaceEdit>(&j).unwrap(), e);
    assert_eq!(e.to_string(), "add line N 1.000 E 2.500 to N 3.000 E 4.000");
    let d = SurfaceEdit::DeleteLinesInPolygon { poly };
    let j = serde_json::to_string(&d).unwrap();
    assert!(j.starts_with(r#"{"type":"DeleteLinesInPolygon","poly":["#), "{j}");
    assert_eq!(serde_json::from_str::<SurfaceEdit>(&j).unwrap(), d);
    assert_eq!(d.to_string(), "delete lines inside or crossing a 3-vertex polygon");
}
