// SPDX-License-Identifier: LGPL-2.1-or-later
//! TIN against scipy's Delaunay (what Road uses), plus independent checks.

use civil_engine::surface::{Tin, DEFAULT_MAX_ANGLE, DEFAULT_MAX_LENGTH};
use civil_engine::Point;
use serde_json::Value;

fn golden() -> (Vec<(Point, f64)>, Value) {
    let path = format!("{}/tests/golden/tin.json", env!("CARGO_MANIFEST_DIR"));
    let g: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let pts = g["points"].as_array().unwrap().iter().map(|v| (Point::new(v[0].as_f64().unwrap(), v[1].as_f64().unwrap()), v[2].as_f64().unwrap())).collect();
    (pts, g)
}

fn sorted_triangles(t: &Tin) -> Vec<Vec<u64>> {
    let mut v: Vec<Vec<u64>> = t.triangles.iter().map(|t| {
        let mut s: Vec<u64> = t.iter().map(|&i| i as u64).collect();
        s.sort();
        s
    }).collect();
    v.sort();
    v
}

fn want(v: &Value) -> Vec<Vec<u64>> {
    v.as_array().unwrap().iter().map(|t| t.as_array().unwrap().iter().map(|i| i.as_u64().unwrap()).collect()).collect()
}

#[test]
fn delaunay_matches_scipy() {
    let (pts, g) = golden();
    let (tin, rep) = Tin::build(&pts, &[], DEFAULT_MAX_LENGTH, DEFAULT_MAX_ANGLE).unwrap();
    assert_eq!(rep.duplicates, 0);
    assert_eq!(sorted_triangles(&tin), want(&g["triangles"]));
    // Counter-clockwise in plan (x = easting, y = northing).
    for t in &tin.triangles {
        let [a, b, c] = t.map(|i| tin.vertices[i as usize]);
        let cross = (b[1] - a[1]) * (c[0] - a[0]) - (c[1] - a[1]) * (b[0] - a[0]);
        assert!(cross > 0.0);
    }
}

#[test]
fn filters_match_roads_tests() {
    let (pts, g) = golden();
    let f = &g["filter"];
    let (tin, rep) = Tin::build(&pts, &[], f["max_length"].as_f64().unwrap(), f["max_angle"].as_f64().unwrap()).unwrap();
    assert_eq!(sorted_triangles(&tin), want(&f["triangles"]));
    assert_eq!(rep.filtered, want(&g["triangles"]).len() - tin.triangles.len());
}

#[test]
fn elevation_is_planar_and_none_outside() {
    // A tilted plane z = 100 + 0.02 N - 0.01 E, sampled on a grid.
    let z = |n: f64, e: f64| 100.0 + 0.02 * n - 0.01 * e;
    let mut pts = Vec::new();
    for i in 0..6 {
        for j in 0..6 {
            let (n, e) = (i as f64 * 10.0 + (j % 2) as f64 * 0.3, j as f64 * 10.0);
            pts.push((Point::new(n, e), z(n, e)));
        }
    }
    let (tin, _) = Tin::build(&pts, &[], 500.0, 180.0).unwrap();
    for (n, e) in [(12.3, 17.9), (0.5, 0.2), (44.0, 49.0), (25.0, 25.0)] {
        let got = tin.elevation_at(Point::new(n, e)).unwrap();
        assert!((got - z(n, e)).abs() < 1e-9, "{n},{e}: {got}");
    }
    assert!(tin.elevation_at(Point::new(-5.0, 5.0)).is_none());
    assert!(tin.elevation_at(Point::new(5.0, 80.0)).is_none());
    // Contours of a plane are straight lines across it, at the right height.
    for level in [100.2, 100.5, 100.7] {
        let lines = tin.contours_at(level);
        assert_eq!(lines.len(), 1, "level {level}");
        for p in &lines[0] {
            assert!((z(p.n, p.e) - level).abs() < 1e-6);
        }
    }
    // The boundary is one closed loop round the grid.
    let b = tin.boundary();
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].first(), b[0].last());
}

#[test]
fn contours_of_a_cone_are_closed_rings() {
    // A cone: z = 10 - distance from the centre, sampled on rings.
    let mut pts = vec![(Point::new(0.0, 0.0), 10.0)];
    for ring in 1..=8 {
        let r = ring as f64;
        for k in 0..(8 * ring) {
            let a = k as f64 / (8 * ring) as f64 * std::f64::consts::TAU;
            pts.push((Point::new(r * a.cos(), r * a.sin()), 10.0 - r));
        }
    }
    let (tin, _) = Tin::build(&pts, &[], 500.0, 180.0).unwrap();
    let rings = tin.contours_at(6.5);
    assert_eq!(rings.len(), 1);
    assert_eq!(rings[0].first(), rings[0].last());
    for p in &rings[0] {
        let r = p.n.hypot(p.e);
        assert!((r - 3.5).abs() < 0.1, "{r}");
    }
}

#[test]
fn duplicates_breaklines_and_errors() {
    let pts = vec![
        (Point::new(0.0, 0.0), 1.0),
        (Point::new(0.0, 10.0), 1.0),
        (Point::new(10.0, 0.0), 1.0),
        (Point::new(10.0, 10.0), 5.0),
        (Point::new(10.0, 10.0), 9.0),
    ];
    let (tin, rep) = Tin::build(&pts, &[], 500.0, 180.0).unwrap();
    assert_eq!((rep.duplicates, tin.vertices.len(), tin.triangles.len()), (1, 4, 2));
    // A breakline across the square forces its diagonal.
    for diag in [[0usize, 3], [1, 2]] {
        let (tin, _) = Tin::build(&pts, &[diag.to_vec()], 500.0, 180.0).unwrap();
        let (a, b) = (diag[0] as u32, diag[1] as u32);
        assert!(tin.triangles.iter().filter(|t| t.contains(&a) && t.contains(&b)).count() == 2, "{diag:?}");
    }
    assert!(Tin::build(&pts[..2], &[], 500.0, 180.0).is_err());
    let line: Vec<_> = (0..5).map(|i| (Point::new(i as f64, i as f64), 0.0)).collect();
    assert!(Tin::build(&line, &[], 500.0, 180.0).is_err());
}

#[test]
fn surface_from_point_groups_rebuilds() {
    use civil_engine::points::{parse_points, PointFormat, PointStore};
    use civil_engine::surface::{Definition, SurfaceData};
    let mut store = PointStore::default();
    let (a, _) = parse_points("1,0,0,10\n2,0,10,10\n3,10,0,10\n4,10,10,20\n5,5,5,\n", &PointFormat::parse("PNEZD").unwrap()).unwrap();
    store.add(a, Some("Topo"));
    let (b, _) = parse_points("6,20,0,30\n", &PointFormat::parse("PNEZD").unwrap()).unwrap();
    store.add(b, None);
    let def = |g: &str| Definition::Points { groups: vec![g.into()], breaklines: vec![], contours: vec![], objects: vec![], max_length: 500.0, max_angle: 180.0 };
    let (s, _, no_z) = SurfaceData::build("EG", def("Topo"), &store).unwrap();
    assert_eq!((s.tin.vertices.len(), no_z), (4, 1));
    let (all, _, _) = SurfaceData::build("EG", def("*"), &store).unwrap();
    assert_eq!(all.tin.vertices.len(), 5);
    // A breakline adds its vertices and edges.
    let bl = Definition::Points { groups: vec!["Topo".into()], breaklines: vec![civil_engine::surface::Breakline::Standard(vec![[0.0, 5.0, 12.0], [10.0, 5.0, 14.0]])], contours: vec![], objects: vec![], max_length: 500.0, max_angle: 180.0 };
    let (s, _, _) = SurfaceData::build("EG", bl, &store).unwrap();
    assert_eq!(s.tin.vertices.len(), 6);
    assert!((s.tin.elevation_at(Point::new(5.0, 5.0)).unwrap() - 13.0).abs() < 1e-9);
    let j = serde_json::to_string(&s).unwrap();
    assert!(j.contains(r#""type":"Points""#) && j.contains(r#""maxLength":500.0"#), "{j}");
    assert_eq!(serde_json::from_str::<SurfaceData>(&j).unwrap(), s);
    assert!(SurfaceData::build("EG", def("Nope"), &store).is_err());
}

/// Triangles as sets of vertex positions, so TINs with different vertex
/// numbering compare.
fn shape(t: &Tin) -> Vec<[[i64; 2]; 3]> {
    let key = |i: u32| { let v = t.vertices[i as usize]; [(v[0] * 1e6).round() as i64, (v[1] * 1e6).round() as i64] };
    let mut out: Vec<[[i64; 2]; 3]> = t.triangles.iter().map(|tr| { let mut k = tr.map(key); k.sort(); k }).collect();
    out.sort();
    out
}

#[test]
fn edits_add_and_delete_points_stay_delaunay() {
    use civil_engine::surface::SurfaceEdit;
    let (pts, _) = golden();
    let (mut tin, _) = Tin::build(&pts, &[], 500.0, 180.0).unwrap();
    // Add a few points: the result is the Delaunay triangulation of all.
    let extra = [(5123.4, 2210.7, 101.0), (5050.05, 2333.3, 99.0), (5250.5, 2100.25, 104.0)];
    let mut all = pts.clone();
    for &(n, e, z) in &extra {
        tin.apply(&SurfaceEdit::AddPoint { n, e, z }).unwrap();
        all.push((Point::new(n, e), z));
    }
    let (want, _) = Tin::build(&all, &[], 500.0, 180.0).unwrap();
    assert_eq!(shape(&tin), shape(&want));
    assert!((tin.elevation_at(Point::new(5123.4, 2210.7)).unwrap() - 101.0).abs() < 1e-9);
    // Delete interior points: the Delaunay triangulation of the rest.
    // Interior points: well inside the 400 × 300 m area.
    let inner: Vec<Point> = all.iter().map(|(p, _)| *p).filter(|p| p.n > 5050.0 && p.n < 5250.0 && p.e > 2050.0 && p.e < 2350.0).collect();
    let gone = [inner[0], inner[7], inner[20]];
    for p in gone {
        tin.apply(&SurfaceEdit::DeletePoint { n: p.n + 0.001, e: p.e - 0.001 }).unwrap();
    }
    let rest: Vec<_> = all.iter().filter(|(p, _)| !gone.contains(p)).cloned().collect();
    let (want, _) = Tin::build(&rest, &[], 500.0, 180.0).unwrap();
    assert_eq!(shape(&tin), shape(&want));
    assert_eq!(tin.vertices.len(), rest.len());
    assert!(tin.apply(&SurfaceEdit::AddPoint { n: 0.0, e: 0.0, z: 1.0 }).is_err());
}

#[test]
fn edits_swap_and_delete_line() {
    use civil_engine::surface::{Definition, SurfaceData, SurfaceEdit};
    use civil_engine::points::{parse_points, PointFormat, PointStore};
    // A square split along 1–4 (N 0..10, E 0..10); z makes the diagonal matter.
    let mut store = PointStore::default();
    let (a, _) = parse_points("1,0,0,0\n2,0,10,0\n3,10,0,0\n4,10,10,10\n5,20,0,0\n", &PointFormat::parse("PNEZD").unwrap()).unwrap();
    store.add(a, None);
    let def = Definition::Points { groups: vec!["*".into()], breaklines: vec![], contours: vec![], objects: vec![], max_length: 500.0, max_angle: 180.0 };
    let (mut s, _, _) = SurfaceData::build("EG", def.clone(), &store).unwrap();
    let diag = |s: &SurfaceData| {
        let has = |n1: f64, e1: f64, n2: f64, e2: f64| s.tin.triangles.iter().filter(|t| {
            let v: Vec<[f64; 3]> = t.iter().map(|&i| s.tin.vertices[i as usize]).collect();
            v.iter().any(|p| p[0] == n1 && p[1] == e1) && v.iter().any(|p| p[0] == n2 && p[1] == e2)
        }).count() == 2;
        if has(0.0, 0.0, 10.0, 10.0) { "14" } else if has(0.0, 10.0, 10.0, 0.0) { "23" } else { "none" }
    };
    let before = diag(&s);
    assert_ne!(before, "none");
    s.edit(SurfaceEdit::SwapEdge { n: 5.1, e: 5.0 }).unwrap();
    let after = diag(&s);
    assert_ne!(before, after);
    // Swapping a boundary edge fails and is not recorded.
    assert!(s.edit(SurfaceEdit::SwapEdge { n: 0.01, e: 5.0 }).is_err());
    assert_eq!(s.edits.len(), 1);
    // Rebuilding replays the edits.
    let (mut r, _, _) = SurfaceData::build("EG", def, &store).unwrap();
    assert!(r.replay(s.edits.clone()).is_empty());
    assert_eq!(r.tin, s.tin);
    // Delete Line removes the triangles on both sides of the edge.
    let n = s.tin.triangles.len();
    s.edit(SurfaceEdit::DeleteLine { n: 5.1, e: 5.0 }).unwrap();
    assert_eq!(s.tin.triangles.len(), n - 2);
    let j = serde_json::to_string(&s).unwrap();
    assert!(j.contains(r#""type":"SwapEdge""#), "{j}");
    assert_eq!(serde_json::from_str::<SurfaceData>(&j).unwrap(), s);
}

#[test]
fn analysis_ranges() {
    use civil_engine::surface::{triangle_values, Analysis, AnalysisKind};
    // A plane rising 10 % towards the east: downhill points west (270°).
    let (z, slope, az) = triangle_values([0.0, 0.0, 0.0], [0.0, 10.0, 1.0], [10.0, 0.0, 0.0]);
    assert!((z - 1.0 / 3.0).abs() < 1e-12 && (slope - 10.0).abs() < 1e-9 && (az.unwrap() - 270.0).abs() < 1e-9);
    // Rising to the north: downhill south (180°), 50 %.
    let (_, slope, az) = triangle_values([0.0, 0.0, 0.0], [0.0, 10.0, 0.0], [10.0, 0.0, 5.0]);
    assert!((slope - 50.0).abs() < 1e-9 && (az.unwrap() - 180.0).abs() < 1e-9);
    assert!(triangle_values([0.0, 0.0, 3.0], [0.0, 1.0, 3.0], [1.0, 0.0, 3.0]).2.is_none());

    let (pts, _) = golden();
    let (tin, _) = Tin::build(&pts, &[], 500.0, 180.0).unwrap();
    for kind in [AnalysisKind::Elevation, AnalysisKind::Slope, AnalysisKind::Direction] {
        let (idx, bounds) = tin.analysis(&Analysis::equal(kind, 5));
        assert_eq!((idx.len(), bounds.len()), (tin.triangles.len(), 5));
        // Bounds are contiguous; elevation and direction use every range
        // (slope does not: a few steep slivers on the hull stretch it).
        assert!(idx.contains(&Some(0)) && idx.contains(&Some(4)));
        if kind != AnalysisKind::Slope {
            for k in 0..5 {
                assert!(idx.contains(&Some(k)), "{kind:?} range {k}");
            }
        }
        for w in bounds.windows(2) {
            assert_eq!(w[0].1, w[1].0);
        }
    }
    let (_, b) = tin.analysis(&Analysis::equal(AnalysisKind::Direction, 4));
    assert_eq!(b, vec![(0.0, 90.0), (90.0, 180.0), (180.0, 270.0), (270.0, 360.0)]);
}

#[test]
fn analysis_breaks_drive_the_ranges() {
    use civil_engine::surface::{check_breaks, triangle_values, Analysis, AnalysisKind};
    let (pts, _) = golden();
    let (tin, _) = Tin::build(&pts, &[], 500.0, 180.0).unwrap();
    // Elevation breaks run from the lowest to the highest point.
    let (lo, hi) = tin.z_range();
    let (b1, b2) = (lo + 0.3 * (hi - lo), lo + 0.4 * (hi - lo));
    let mut a = Analysis::equal(AnalysisKind::Elevation, 5);
    a.breaks = Some(vec![b1, b2]);
    assert_eq!(a.range_count(), 3);
    let (idx, bounds) = tin.analysis(&a);
    assert_eq!(bounds, vec![(lo, b1), (b1, b2), (b2, hi)]);
    for (t, k) in tin.triangles.iter().zip(&idx) {
        let [p, q, r] = t.map(|i| tin.vertices[i as usize]);
        let z = triangle_values(p, q, r).0;
        let want = if z < b1 { 0 } else if z < b2 { 1 } else { 2 };
        assert_eq!(*k, Some(want), "z {z}");
    }
    // A break below the data: the first range is empty but kept in order.
    a.breaks = Some(vec![lo - 10.0]);
    let (idx, bounds) = tin.analysis(&a);
    assert_eq!(bounds, vec![(lo - 10.0, lo - 10.0), (lo - 10.0, hi)]);
    assert!(idx.iter().all(|k| *k == Some(1)));
    // Breaks survive a JSON round trip; no breaks stay out of the file.
    let j = serde_json::to_string(&a).unwrap();
    assert_eq!(serde_json::from_str::<Analysis>(&j).unwrap(), a);
    assert!(!serde_json::to_string(&Analysis::equal(AnalysisKind::Slope, 4)).unwrap().contains("breaks"));
    assert!(check_breaks(&[]).is_err() && check_breaks(&[2.0, 1.0]).is_err() && check_breaks(&[1.0, 1.0]).is_err());
    assert!(check_breaks(&[1.0]).is_ok() && check_breaks(&[1.0, 2.5]).is_ok());
}

#[test]
fn range_index_puts_a_bound_in_the_upper_range() {
    use civil_engine::surface::{range_index, triangle_values, Analysis, AnalysisKind};
    // Equal ranges 0–2–…–10 m: a bound takes the upper range; values below
    // or above the bounds take the lowest or highest range; none, none.
    let bounds = [(0.0, 2.0), (2.0, 4.0), (4.0, 6.0), (6.0, 8.0), (8.0, 10.0)];
    let got: Vec<_> = [0.0, 1.9, 2.0, 5.9, 6.0, 9.9, 10.0].iter().map(|&z| range_index(&bounds, z)).collect();
    assert_eq!(got, [Some(0), Some(0), Some(1), Some(2), Some(3), Some(4), Some(4)]);
    assert_eq!([-5.0, 15.0].map(|z| range_index(&bounds, z)), [Some(0), Some(4)]);
    assert_eq!(range_index(&[], 1.0), None);
    // User-defined ranges: the break itself is in the upper range.
    let bounds = [(0.0, 2.0), (2.0, 7.0), (7.0, 10.0)];
    assert_eq!([1.0, 2.0, 7.0, 9.0].map(|z| range_index(&bounds, z)), [Some(0), Some(1), Some(2), Some(2)]);
    // A triangle's mean goes in the range Tin::analysis puts it in, for
    // equal ranges and for breaks.
    let (pts, _) = golden();
    let (tin, _) = Tin::build(&pts, &[], 500.0, 180.0).unwrap();
    let (lo, hi) = tin.z_range();
    let mut br = Analysis::equal(AnalysisKind::Elevation, 5);
    br.breaks = Some(vec![lo + 0.3 * (hi - lo), lo + 0.4 * (hi - lo)]);
    for a in [Analysis::equal(AnalysisKind::Elevation, 5), br] {
        let (idx, bounds) = tin.analysis(&a);
        for (t, k) in tin.triangles.iter().zip(&idx) {
            let [p, q, r] = t.map(|i| tin.vertices[i as usize]);
            let z = triangle_values(p, q, r).0;
            assert_eq!(range_index(&bounds, z), *k, "z {z}");
        }
    }
}

#[test]
fn analysis_areas_add_up_to_the_surface() {
    use civil_engine::surface::{Analysis, AnalysisKind};
    let (pts, _) = golden();
    let (tin, _) = Tin::build(&pts, &[], 500.0, 180.0).unwrap();
    let total = tin.area();
    for kind in [AnalysisKind::Elevation, AnalysisKind::Slope, AnalysisKind::Direction] {
        let (_, eq) = tin.analysis(&Analysis::equal(kind, 5));
        let mid = (eq[1].1 + eq[2].1) / 2.0;
        for breaks in [None, Some(vec![eq[1].1, mid])] {
            let a = Analysis { kind, ranges: 5, breaks, cut_fill_colors: Default::default() };
            let r = tin.analysis_areas(&a);
            assert_eq!(r.ranges.len(), a.range_count());
            let sum: f64 = r.ranges.iter().map(|x| x.2).sum::<f64>() + r.unclassified;
            assert!((r.total - total).abs() < 1e-6 * total && (sum - total).abs() < 1e-6 * total, "{kind:?}: {sum} vs {total}");
            assert!(r.ranges.iter().all(|x| x.2 >= 0.0));
        }
    }
}

#[test]
fn analysis_areas_of_a_plane() {
    use civil_engine::surface::{Analysis, AnalysisKind};
    use civil_engine::Point;
    // 100 × 100 m rising 10 % to the east: z = e / 10, 0 to 10 m.
    let pts: Vec<_> = [(0.0, 0.0), (0.0, 100.0), (100.0, 0.0), (100.0, 100.0), (50.0, 50.0)].iter().map(|&(n, e)| (Point::new(n, e), e / 10.0)).collect();
    let (tin, _) = Tin::build(&pts, &[], 1e9, 180.0).unwrap();
    let mut a = Analysis::equal(AnalysisKind::Elevation, 5);
    a.breaks = Some(vec![2.0, 7.0]);
    // Strips e 0–20, 20–70, 70–100 m by 100 m.
    let r = tin.analysis_areas(&a);
    let areas: Vec<f64> = r.ranges.iter().map(|x| x.2).collect();
    for (got, want) in areas.iter().zip([2000.0, 5000.0, 3000.0]) {
        assert!((got - want).abs() < 1e-6, "{areas:?}");
    }
    assert!((r.total - 10_000.0).abs() < 1e-6 && r.unclassified == 0.0);
    // Two equal intervals between the triangle means (5/3 and 25/3 m) split
    // at z 5 m; the outer ranges reach to the surface's edge: 5 000 m² each.
    let r = tin.analysis_areas(&Analysis::equal(AnalysisKind::Elevation, 2));
    assert!((r.ranges[0].2 - 5000.0).abs() < 1e-6 && (r.ranges[1].2 - 5000.0).abs() < 1e-6, "{:?}", r.ranges);
    // Slope: one value (10 %) everywhere, all in its range.
    let mut s = Analysis::equal(AnalysisKind::Slope, 5);
    s.breaks = Some(vec![5.0, 20.0]);
    let r = tin.analysis_areas(&s);
    assert!(r.ranges[0].2 == 0.0 && (r.ranges[1].2 - 10_000.0).abs() < 1e-6 && r.ranges[2].2 == 0.0, "{:?}", r.ranges);
    // Direction: all downhill west (270°).
    let mut d = Analysis::equal(AnalysisKind::Direction, 4);
    d.breaks = Some(vec![90.0, 180.0, 260.0, 280.0]);
    let r = tin.analysis_areas(&d);
    assert!((r.ranges[3].2 - 10_000.0).abs() < 1e-6, "{:?}", r.ranges);
}

#[test]
fn analysis_areas_count_flat_triangles_at_a_break_once() {
    use civil_engine::surface::{Analysis, AnalysisKind};
    use civil_engine::Point;
    // A 200 × 200 m square rising 0–200 m to the east, with a flat 20 × 20 m
    // pad at z = 100 m inside it. The break at 100 m lies exactly on the
    // pad: its two triangles must count once, in the upper range.
    let pts: Vec<_> = [
        (0.0, 0.0, 0.0),
        (0.0, 200.0, 200.0),
        (200.0, 0.0, 0.0),
        (200.0, 200.0, 200.0),
        (90.0, 90.0, 100.0),
        (90.0, 110.0, 100.0),
        (110.0, 90.0, 100.0),
        (110.0, 110.0, 100.0),
    ]
    .iter()
    .map(|&(n, e, z)| (Point::new(n, e), z))
    .collect();
    let (tin, _) = Tin::build(&pts, &[], 1e9, 180.0).unwrap();
    let mut a = Analysis::equal(AnalysisKind::Elevation, 5);
    a.breaks = Some(vec![100.0]);
    let r = tin.analysis_areas(&a);
    assert_eq!(r.ranges.len(), 2);
    assert_eq!((r.ranges[0].0, r.ranges[0].1, r.ranges[1].0, r.ranges[1].1), (0.0, 100.0, 100.0, 200.0));
    // The pad is exactly two flat triangles, 400 m² together.
    let flat: Vec<f64> = tin
        .triangles
        .iter()
        .filter(|t| t.iter().all(|&i| tin.vertices[i as usize][2] == 100.0))
        .map(|t| {
            let p: Vec<[f64; 3]> = t.iter().map(|&i| tin.vertices[i as usize]).collect();
            ((p[1][1] - p[0][1]) * (p[2][0] - p[0][0]) - (p[1][0] - p[0][0]) * (p[2][1] - p[0][1])).abs() / 2.0
        })
        .collect();
    assert_eq!(flat.len(), 2, "{flat:?}");
    assert!((flat.iter().sum::<f64>() - 400.0).abs() < 1e-9);
    // Every triangle counts once. Below 100 m: the all-below triangles
    // [4,2,0] and [6,2,4] (9 000 + 900 m²) plus the halves of the two
    // 9 000 m² triangles that straddle the break, cut at their edge midpoints
    // (4 500 m² each) = 18 900 m². Above: the untouched triangles
    // [5,4,1], [5,1,3], [7,5,3], [7,3,6] (900 + 9 000 + 900 + 900 m²), the
    // other halves of the straddling triangles (9 000 m²) and the whole
    // 400 m² pad = 21 100 m². Counting the pad in the lower range instead
    // would give 19 300 and 20 700, which the old >= 400 / <= 39 600
    // bounds could not catch.
    let sum: f64 = r.ranges.iter().map(|x| x.2).sum::<f64>() + r.unclassified;
    assert!((r.total - 40_000.0).abs() < 1e-6 && (sum - r.total).abs() < 1e-6, "{:?}", r.ranges);
    for (got, want) in [(r.ranges[0].2, 18_900.0), (r.ranges[1].2, 21_100.0)] {
        assert!((got - want).abs() < 1e-6, "{got} vs {want}: {:?}", r.ranges);
    }
}

#[test]
fn analysis_areas_of_a_wholly_flat_surface() {
    use civil_engine::surface::{Analysis, AnalysisKind};
    use civil_engine::Point;
    // Every point at z = 100 m: all triangles are flat, and a break at 100 m
    // lies exactly on them.
    let pts: Vec<_> = [(0.0, 0.0), (0.0, 100.0), (100.0, 0.0), (100.0, 100.0), (50.0, 50.0)]
        .iter()
        .map(|&(n, e)| (Point::new(n, e), 100.0))
        .collect();
    let (tin, _) = Tin::build(&pts, &[], 1e9, 180.0).unwrap();
    // (a) A break at the only elevation: every flat triangle counts once, in
    // the upper range, and the lower range is exactly empty.
    let mut a = Analysis::equal(AnalysisKind::Elevation, 5);
    a.breaks = Some(vec![100.0]);
    let r = tin.analysis_areas(&a);
    assert_eq!(r.ranges.len(), 2);
    assert!((r.total - 10_000.0).abs() < 1e-9, "{:?}", r.ranges);
    assert_eq!(r.unclassified, 0.0);
    assert_eq!(r.ranges[0].2, 0.0, "{:?}", r.ranges);
    assert_eq!(r.ranges[1].2, r.total, "{:?}", r.ranges);
    // (b) Equal ranges (no break): flat triangles cannot be clipped anywhere,
    // so every square metre still lands in exactly one range: no panic and
    // the areas add up to the surface.
    let r = tin.analysis_areas(&Analysis::equal(AnalysisKind::Elevation, 2));
    assert_eq!(r.ranges.len(), 2);
    let sum: f64 = r.ranges.iter().map(|x| x.2).sum::<f64>() + r.unclassified;
    assert!((r.total - 10_000.0).abs() < 1e-9, "{:?}", r.ranges);
    assert!((sum - r.total).abs() < 1e-9, "{:?}", r.ranges);
    assert!(r.ranges.iter().all(|x| x.2 >= 0.0 && x.2.is_finite()), "{:?}", r.ranges);
}

/// Plan area of a polygon of (n, e, z) points.
fn plan_area(poly: &[[f64; 3]]) -> f64 {
    let n = poly.len();
    (0..n).map(|k| { let (a, b) = (poly[k], poly[(k + 1) % n]); a[1] * b[0] - b[1] * a[0] }).sum::<f64>().abs() / 2.0
}

#[test]
fn analysis_pieces_band_a_plane() {
    use civil_engine::surface::{Analysis, AnalysisKind};
    use civil_engine::Point;
    // 100 × 100 m rising 10 % to the east, split at 2 m and 7 m: strips
    // e 0–20, 20–70, 70–100 m, so 2000 / 5000 / 3000 m² of pieces.
    let pts: Vec<_> = [(0.0, 0.0), (0.0, 100.0), (100.0, 0.0), (100.0, 100.0), (50.0, 50.0)].iter().map(|&(n, e)| (Point::new(n, e), e / 10.0)).collect();
    let (tin, _) = Tin::build(&pts, &[], 1e9, 180.0).unwrap();
    let mut a = Analysis::equal(AnalysisKind::Elevation, 5);
    a.breaks = Some(vec![2.0, 7.0]);
    let pieces = tin.analysis_pieces(&a);
    assert_eq!(pieces.len(), 3);
    let areas: Vec<f64> = pieces.iter().map(|ps| ps.iter().map(|p| plan_area(p)).sum()).collect();
    for (got, want) in areas.iter().zip([2000.0, 5000.0, 3000.0]) {
        assert!((got - want).abs() < 1e-6, "{areas:?}");
    }
    // Every piece lies within its range's bounds (the outer ranges reach
    // the surface's lowest and highest points).
    let bounds = [(0.0, 2.0), (2.0, 7.0), (7.0, 10.0)];
    for (p, (lo, hi)) in pieces.iter().zip(bounds) {
        assert!(p.iter().flatten().all(|q| q[2] >= lo - 1e-9 && q[2] <= hi + 1e-9), "{p:?}");
    }
    // The pieces are the clipped polygons themselves, not whole triangles:
    // the middle strip has quads (4 vertices), not just triangles.
    assert!(pieces[1].iter().any(|p| p.len() > 3), "{:?}", pieces[1]);
}

#[test]
fn analysis_pieces_count_a_flat_pad_once() {
    use civil_engine::surface::{Analysis, AnalysisKind};
    use civil_engine::Point;
    // The plane-with-a-flat-pad fixture from the areas test: a 200 × 200 m
    // square rising 0–200 m east, flat 20 × 20 m pad at z = 100 m, break at
    // 100 m exactly on the pad.
    let pts: Vec<_> = [
        (0.0, 0.0, 0.0),
        (0.0, 200.0, 200.0),
        (200.0, 0.0, 0.0),
        (200.0, 200.0, 200.0),
        (90.0, 90.0, 100.0),
        (90.0, 110.0, 100.0),
        (110.0, 90.0, 100.0),
        (110.0, 110.0, 100.0),
    ]
    .iter()
    .map(|&(n, e, z)| (Point::new(n, e), z))
    .collect();
    let (tin, _) = Tin::build(&pts, &[], 1e9, 180.0).unwrap();
    let mut a = Analysis::equal(AnalysisKind::Elevation, 5);
    a.breaks = Some(vec![100.0]);
    let pieces = tin.analysis_pieces(&a);
    assert_eq!(pieces.len(), 2);
    let areas: Vec<f64> = pieces.iter().map(|ps| ps.iter().map(|p| plan_area(p)).sum()).collect();
    // Same numbers as analysis_areas: the pad (400 m²) counts once, in the
    // upper range.
    for (got, want) in areas.iter().zip([18_900.0, 21_100.0]) {
        assert!((got - want).abs() < 1e-6, "{areas:?}");
    }
    // The pad's two flat triangles are whole pieces in the upper range only;
    // clipping would have dropped them from both ranges.
    let flat = |p: &&Vec<[f64; 3]>| p.len() == 3 && p.iter().all(|q| q[2] == 100.0);
    assert_eq!((pieces[0].iter().filter(flat).count(), pieces[1].iter().filter(flat).count()), (0, 2), "{pieces:?}");
    // Slope keeps whole triangles: the flat pad (0 %) is range 0's only
    // pieces, the 100 % plane is all of range 2.
    let mut s = Analysis::equal(AnalysisKind::Slope, 5);
    s.breaks = Some(vec![5.0, 20.0]);
    let sp = tin.analysis_pieces(&s);
    assert_eq!(sp.len(), 3);
    assert!(sp.iter().flatten().all(|p| p.len() == 3));
    let sp_areas: Vec<f64> = sp.iter().map(|ps| ps.iter().map(|p| plan_area(p)).sum()).collect();
    assert!((sp_areas[0] - 400.0).abs() < 1e-9 && (sp_areas[2] - (tin.area() - 400.0)).abs() < 1e-6, "{sp_areas:?}");
    assert!(sp_areas[1] == 0.0);
}

#[test]
fn style_bands_default_off_for_old_files() {
    use civil_engine::surface::SurfaceStyle;
    // A style saved before BANDS existed has no "bands" key: banding is off.
    let s: SurfaceStyle = serde_json::from_str(
        r#"{"minorInterval":1.0,"majorInterval":5.0,"contours":true,"triangles":false,"boundary":true,"labels":true,"analysis":{"kind":"elevation","ranges":5}}"#,
    )
    .unwrap();
    assert!(!s.bands && s.analysis.is_some());
    let s: SurfaceStyle = serde_json::from_str(r#"{"bands":true}"#).unwrap();
    assert!(s.bands);
}

#[test]
fn style_contour_color_defaults_to_layer_for_old_files() {
    use civil_engine::surface::{ContourColor, SurfaceStyle};
    // A style saved before CONTOURCOLOR existed keeps its contours on their layers.
    let s: SurfaceStyle = serde_json::from_str(
        r#"{"minorInterval":1.0,"majorInterval":5.0,"contours":true,"triangles":false,"boundary":true,"labels":true,"analysis":{"kind":"elevation","ranges":5}}"#,
    )
    .unwrap();
    assert_eq!(s.contour_color, ContourColor::Layer);
    let s: SurfaceStyle = serde_json::from_str(r#"{"contourColor":"range"}"#).unwrap();
    assert_eq!(s.contour_color, ContourColor::Range);
}

#[test]
fn style_slope_arrows_default_off_for_old_files() {
    use civil_engine::surface::SurfaceStyle;
    // A style saved before SLOPEARROWS existed: off, 5 m long.
    let s: SurfaceStyle = serde_json::from_str(
        r#"{"minorInterval":1.0,"majorInterval":5.0,"contours":true,"triangles":false,"boundary":true,"labels":true,"userContours":[101.5]}"#,
    )
    .unwrap();
    assert!(!s.slope_arrows);
    assert_eq!(s.arrow_length, 5.0);
    let s: SurfaceStyle = serde_json::from_str(r#"{"slopeArrows":true,"arrowLength":2.5}"#).unwrap();
    assert!(s.slope_arrows && s.arrow_length == 2.5);
    assert_eq!(serde_json::from_str::<SurfaceStyle>(&serde_json::to_string(&s).unwrap()).unwrap(), s);
}

#[test]
fn style_watersheds_default_off_for_old_files() {
    use civil_engine::surface::SurfaceStyle;
    // A style saved before WATERSHEDS existed: off.
    let s: SurfaceStyle = serde_json::from_str(r#"{"minorInterval":1.0,"majorInterval":5.0,"slopeArrows":true,"arrowLength":2.5}"#).unwrap();
    assert!(!s.watersheds);
    let s: SurfaceStyle = serde_json::from_str(r#"{"watersheds":true}"#).unwrap();
    assert!(s.watersheds);
    assert_eq!(serde_json::from_str::<SurfaceStyle>(&serde_json::to_string(&s).unwrap()).unwrap(), s);
}

#[test]
fn style_user_contours_default_to_none_for_old_files() {
    use civil_engine::surface::SurfaceStyle;
    // A style saved before USERCONTOURS existed has none, and an empty list isn't written.
    let s: SurfaceStyle = serde_json::from_str(
        r#"{"minorInterval":1.0,"majorInterval":5.0,"contours":true,"triangles":false,"boundary":true,"labels":true,"contourColor":"range"}"#,
    )
    .unwrap();
    assert!(s.user_contours.is_empty());
    assert!(!serde_json::to_string(&s).unwrap().contains("userContours"));
    let s: SurfaceStyle = serde_json::from_str(r#"{"userContours":[101.5,103.0]}"#).unwrap();
    assert_eq!(s.user_contours, vec![101.5, 103.0]);
    assert_eq!(serde_json::from_str::<SurfaceStyle>(&serde_json::to_string(&s).unwrap()).unwrap(), s);
}

#[test]
fn grid_volume_between_planes() {
    use civil_engine::surface::{grid_volume, Tin};
    use civil_engine::Point;
    let square = |z: &dyn Fn(f64, f64) -> f64| {
        let pts: Vec<_> = [(0.0, 0.0), (0.0, 100.0), (100.0, 0.0), (100.0, 100.0), (50.0, 50.0)].iter().map(|&(n, e)| (Point::new(n, e), z(n, e))).collect();
        Tin::build(&pts, &[], 1e9, 180.0).unwrap().0
    };
    let base = square(&|_, _| 10.0);
    // 2 m above on the whole square: 20 000 m³ of fill.
    let (cut, fill, area) = grid_volume(&base, &square(&|_, _| 12.0), 1.0).unwrap();
    assert!((fill - 20_000.0).abs() < 1e-6 && cut == 0.0 && (area - 10_000.0).abs() < 1e-6);
    // Tilted through the base along e = 50: equal cut and fill of ½·50·1·100 = 2 500 m³.
    let (cut, fill, _) = grid_volume(&base, &square(&|_, e| 10.0 + (e - 50.0) / 50.0), 1.0).unwrap();
    assert!((cut - 2_500.0).abs() < 1e-6 && (fill - 2_500.0).abs() < 1e-6, "{cut} {fill}");
    assert!(grid_volume(&base, &base, 0.0).is_err());
}

#[test]
fn tin_volume_is_exact() {
    use civil_engine::surface::{grid_volume, tin_volume, Tin};
    use civil_engine::Point;
    let tin = |pts: &[(f64, f64)], z: &dyn Fn(f64, f64) -> f64| {
        let pts: Vec<_> = pts.iter().map(|&(n, e)| (Point::new(n, e), z(n, e))).collect();
        Tin::build(&pts, &[], 1e9, 180.0).unwrap().0
    };
    let corners = [(0.0, 0.0), (0.0, 100.0), (100.0, 0.0), (100.0, 100.0)];
    // A flat base triangulated differently from the comparison.
    let base = tin(&[&corners[..], &[(30.0, 20.0), (70.0, 60.0), (20.0, 80.0)]].concat(), &|_, _| 10.0);
    // A pyramid 6 m high on the square: 10 000 · 6 / 3 = 20 000 m³ exactly.
    let pyramid = tin(&[&corners[..], &[(50.0, 50.0)]].concat(), &|n, e| if (n, e) == (50.0, 50.0) { 16.0 } else { 10.0 });
    let (cut, fill, area) = tin_volume(&base, &pyramid);
    assert!((fill - 20_000.0).abs() < 1e-6 && cut.abs() < 1e-9 && (area - 10_000.0).abs() < 1e-6, "{cut} {fill} {area}");
    // Swapped, it is cut.
    let (cut, fill, _) = tin_volume(&pyramid, &base);
    assert!((cut - 20_000.0).abs() < 1e-6 && fill.abs() < 1e-9);
    // The grid volume is only close to it.
    let (_, gfill, _) = grid_volume(&base, &pyramid, 7.0).unwrap();
    assert!((gfill - 20_000.0).abs() > 1e-3);
    // A tilted plane crossing the base along e = 50, over half the square
    // in part (n from 50 to 150; overlap n 50–100): 50 · ½·50·1 = 1 250 m³ of each.
    let half = tin(&[(50.0, 0.0), (50.0, 100.0), (150.0, 0.0), (150.0, 100.0), (80.0, 30.0), (120.0, 70.0)], &|_, e| 10.0 + (e - 50.0) / 50.0);
    let (cut, fill, area) = tin_volume(&base, &half);
    assert!((cut - 1_250.0).abs() < 1e-6 && (fill - 1_250.0).abs() < 1e-6 && (area - 5_000.0).abs() < 1e-6, "{cut} {fill} {area}");
    // No overlap.
    let far = tin(&[(500.0, 500.0), (500.0, 600.0), (600.0, 500.0)], &|_, _| 0.0);
    assert_eq!(tin_volume(&base, &far), (0.0, 0.0, 0.0));
}

// --- Surface boundaries (Civil 3D Add Boundaries) ---

use civil_engine::surface::{Boundary, BoundaryKind, Definition, SurfaceData};

fn plane_z(n: f64, e: f64) -> f64 {
    5.0 + 0.2 * n + 0.1 * e
}

/// 0..100 square, points every 10 m, on a tilted plane.
fn grid_tin() -> Tin {
    let pts: Vec<(Point, f64)> =
        (0..=10).flat_map(|i| (0..=10).map(move |j| (Point::new(i as f64 * 10.0, j as f64 * 10.0), plane_z(i as f64 * 10.0, j as f64 * 10.0)))).collect();
    Tin::build(&pts, &[], 500.0, 180.0).unwrap().0
}

fn bnd(kind: BoundaryKind, nd: bool, pts: &[(f64, f64)]) -> Boundary {
    let pts: Vec<Point> = pts.iter().map(|&(n, e)| Point::new(n, e)).collect();
    Boundary::new(&format!("{kind}"), kind, nd, &pts).unwrap()
}

fn square(n0: f64, e0: f64, n1: f64, e1: f64) -> Vec<(f64, f64)> {
    vec![(n0, e0), (n0, e1), (n1, e1), (n1, e0), (n0, e0)]
}

/// Every vertex is on the plane, and every triangle is counter-clockwise.
fn assert_on_plane(t: &Tin) {
    for v in &t.vertices {
        assert!((v[2] - plane_z(v[0], v[1])).abs() < 1e-9, "{v:?}");
    }
    for tr in &t.triangles {
        let [a, b, c] = tr.map(|i| t.vertices[i as usize]);
        let cross = (b[1] - a[1]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[1] - a[1]);
        assert!(cross > 0.0, "clockwise {tr:?}");
    }
}

#[test]
fn outer_boundary_destructive_and_not() {
    let tri = [(5.0, 5.0), (5.0, 95.0), (93.0, 50.0)];
    let want = 90.0 * 88.0 / 2.0;
    // The closing vertex is dropped.
    let b = bnd(BoundaryKind::Outer, false, &[tri[0], tri[1], tri[2], tri[0]]);
    assert_eq!(b.points.len(), 3);
    assert!((b.area() - want).abs() < 1e-9);
    // Destructive: whole triangles by centroid, so close to the polygon within the grid size.
    let mut t = grid_tin();
    t.apply_boundaries(std::slice::from_ref(&b)).unwrap();
    assert!((t.area() - want).abs() < 0.15 * want, "{}", t.area());
    assert!(t.vertices.iter().all(|v| v[2] == plane_z(v[0], v[1])), "no new vertices");
    // Non-destructive: cut along it, exact area, new vertices on the boundary at the surface's z.
    let mut t = grid_tin();
    let before = t.vertices.len();
    t.apply_boundaries(&[Boundary { non_destructive: true, ..b.clone() }]).unwrap();
    assert!((t.area() - want).abs() < 1e-6, "{}", t.area());
    assert_on_plane(&t);
    assert!(t.vertices.len() < before, "the grid outside is dropped");
    for p in [Point::new(5.0, 5.0), Point::new(93.0, 50.0), Point::new(5.0, 50.0)] {
        assert!(t.vertices.iter().any(|v| Point::new(v[0], v[1]).distance(p) < 1e-9), "{p:?} is a vertex");
    }
    // Elevations inside are unchanged.
    assert!((t.elevation_at(Point::new(30.0, 50.0)).unwrap() - plane_z(30.0, 50.0)).abs() < 1e-9);
    assert!(t.elevation_at(Point::new(2.0, 50.0)).is_none());
}

#[test]
fn outer_boundary_partly_off_the_surface() {
    // Overlaps the surface over n 0..50, e 30..100: crossings with the outer edges become vertices.
    let mut t = grid_tin();
    t.apply_boundaries(&[bnd(BoundaryKind::Outer, true, &square(-10.0, 33.0, 50.0, 130.0))]).unwrap();
    assert!((t.area() - 50.0 * 67.0).abs() < 1e-6, "{}", t.area());
    assert_on_plane(&t);
    assert!(t.vertices.iter().any(|v| v[0] == 0.0 && (v[1] - 33.0).abs() < 1e-9));
}

#[test]
fn hide_and_show_boundaries() {
    let full = 100.0 * 100.0;
    // A hole, off the grid lines: exact with non-destructive.
    let hide = bnd(BoundaryKind::Hide, true, &square(41.0, 41.0, 63.0, 63.0));
    let mut t = grid_tin();
    t.apply_boundaries(std::slice::from_ref(&hide)).unwrap();
    assert!((t.area() - (full - 22.0 * 22.0)).abs() < 1e-6, "{}", t.area());
    assert!(t.elevation_at(Point::new(50.0, 50.0)).is_none());
    assert!(t.elevation_at(Point::new(40.0, 50.0)).is_some());
    assert_on_plane(&t);
    // A show inside the hide puts part back (it comes later in the list).
    let show = bnd(BoundaryKind::Show, true, &square(45.0, 45.0, 55.0, 55.0));
    let mut t = grid_tin();
    t.apply_boundaries(&[hide.clone(), show.clone()]).unwrap();
    assert!((t.area() - (full - 484.0 + 100.0)).abs() < 1e-6, "{}", t.area());
    assert!(t.elevation_at(Point::new(50.0, 50.0)).is_some());
    assert!(t.elevation_at(Point::new(43.0, 50.0)).is_none());
    // Show before the hide: the hide, last, wins.
    let mut t = grid_tin();
    t.apply_boundaries(&[show, hide.clone()]).unwrap();
    assert!((t.area() - (full - 484.0)).abs() < 1e-6, "{}", t.area());
    // Destructive hide: whole triangles.
    let mut t = grid_tin();
    t.apply_boundaries(&[Boundary { non_destructive: false, ..hide }]).unwrap();
    assert!(t.area() < full && (t.area() - (full - 484.0)).abs() < 300.0, "{}", t.area());
    // No new vertices; only a grid point whose triangles are all hidden goes.
    assert!(t.vertices.len() < 121 && t.vertices.iter().all(|v| v[2] == plane_z(v[0], v[1])));
}

#[test]
fn several_outer_boundaries_use_the_last() {
    let mut first = bnd(BoundaryKind::Outer, true, &square(0.0, 0.0, 50.0, 50.0));
    first.name = "first".into();
    let mut last = bnd(BoundaryKind::Outer, true, &square(50.0, 50.0, 100.0, 100.0));
    last.name = "last".into();
    let mut t = grid_tin();
    let w = t.apply_boundaries(&[first, last]).unwrap();
    assert_eq!(w.len(), 1);
    assert!(w[0].contains("only the last") && w[0].contains("'last'"), "{w:?}");
    assert!((t.area() - 2500.0).abs() < 1e-6);
    assert!(t.elevation_at(Point::new(75.0, 75.0)).is_some() && t.elevation_at(Point::new(25.0, 25.0)).is_none());
    // Nothing left is an error.
    let mut t = grid_tin();
    assert!(t.apply_boundaries(&[bnd(BoundaryKind::Outer, false, &square(200.0, 200.0, 300.0, 300.0))]).is_err());
    assert!(Boundary::new("x", BoundaryKind::Hide, false, &[Point::new(0.0, 0.0), Point::new(1.0, 1.0), Point::new(0.0, 0.0)]).is_err());
}

#[test]
fn boundaries_rebuild_on_an_imported_tin_and_old_json_loads() {
    let mut s = SurfaceData {
        name: "EG".into(),
        desc: None,
        definition: Definition::Tin,
        style: Default::default(),
        edits: Vec::new(),
        boundaries: Vec::new(),
        base: None,
        tin: grid_tin(),
    };
    // A JSON surface from before boundaries (no such keys) loads, and saves without them.
    let json = serde_json::to_string(&s).unwrap();
    assert!(!json.contains("boundaries") && !json.contains("base"));
    let back: SurfaceData = serde_json::from_str(&json).unwrap();
    assert_eq!(back, s);
    // Boundaries keep the unclipped TIN, so removing them gives it back.
    let base = s.base_tin().unwrap();
    s.tin = base.clone();
    s.finish(vec![bnd(BoundaryKind::Hide, true, &square(41.0, 41.0, 63.0, 63.0))], Vec::new()).unwrap();
    assert_eq!(s.base.as_ref(), Some(&base));
    assert!((s.tin.area() - 9516.0).abs() < 1e-6);
    let back: SurfaceData = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    assert_eq!(back, s);
    s.tin = s.base_tin().unwrap();
    s.finish(Vec::new(), Vec::new()).unwrap();
    assert_eq!(s.tin, base);
    assert!(s.base.is_none());
}

#[test]
fn volume_respects_a_hole() {
    // Flat datum at 0 under the tilted plane: fill = ∫z dA, less the hole's (exact: planar z).
    let datum = {
        let pts: Vec<(Point, f64)> = [(-10.0, -10.0), (-10.0, 110.0), (110.0, 110.0), (110.0, -10.0)].iter().map(|&(n, e)| (Point::new(n, e), 0.0)).collect();
        Tin::build(&pts, &[], 500.0, 180.0).unwrap().0
    };
    let (_, full, _) = civil_engine::surface::tin_volume(&datum, &grid_tin());
    let mut holed = grid_tin();
    holed.apply_boundaries(&[bnd(BoundaryKind::Hide, true, &square(41.0, 41.0, 63.0, 63.0))]).unwrap();
    let (_, fill, area) = civil_engine::surface::tin_volume(&datum, &holed);
    let hole = 484.0 * plane_z(52.0, 52.0);
    assert!((full - fill - hole).abs() < 1e-6, "{full} {fill} {hole}");
    assert!((area - 9516.0).abs() < 1e-6);
}

mod contours {
    use civil_engine::points::PointStore;
    use civil_engine::surface::{flatten_arc, supplement, weed, ContourData, Definition, SurfaceData};
    use civil_engine::Point;

    #[test]
    fn weeding() {
        // A dense straight contour within the distance collapses to its ends.
        let line: Vec<[f64; 3]> = (0..=12).map(|i| [0.0, i as f64, 10.0]).collect();
        assert_eq!(weed(&line, 15.0, 4.0), [[0.0, 0.0, 10.0], [0.0, 12.0, 10.0]]);
        // Longer: the distance is to the last kept vertex, so one stays every 15 m.
        let line: Vec<[f64; 3]> = (0..=50).map(|i| [0.0, i as f64, 10.0]).collect();
        let kept: Vec<f64> = weed(&line, 15.0, 4.0).iter().map(|p| p[1]).collect();
        assert_eq!(kept, [0.0, 15.0, 30.0, 45.0, 50.0]);
        // Unless the gaps are past the distance: every 20 m stays.
        let sparse: Vec<[f64; 3]> = (0..=3).map(|i| [0.0, 20.0 * i as f64, 10.0]).collect();
        assert_eq!(weed(&sparse, 15.0, 4.0).len(), 4);
        // A curved one keeps its bends: a 90° corner at (0, 10) stays, the
        // straight run's middle vertices go.
        let bend = [[0.0, 0.0, 5.0], [0.0, 5.0, 5.0], [0.0, 10.0, 5.0], [5.0, 10.0, 5.0], [10.0, 10.0, 5.0]];
        assert_eq!(weed(&bend, 15.0, 4.0), [[0.0, 0.0, 5.0], [0.0, 10.0, 5.0], [10.0, 10.0, 5.0]]);
        // A gentle 3° turn every 2 m is weeded until 15 m have gone by.
        let mut arc = vec![[0.0, 0.0, 1.0]];
        let mut dir = 0.0f64;
        for _ in 0..20 {
            let l = *arc.last().unwrap();
            dir += 3f64.to_radians();
            arc.push([l[0] + 2.0 * dir.sin(), l[1] + 2.0 * dir.cos(), 1.0]);
        }
        let w = weed(&arc, 15.0, 4.0);
        assert!(w.len() > 2 && w.len() < 8, "{}", w.len());
        assert_eq!((w[0], *w.last().unwrap()), (arc[0], *arc.last().unwrap()));
        assert_eq!(weed(&arc, 15.0, 2.0).len(), arc.len(), "3° turns are over a 2° angle");
    }

    #[test]
    fn supplementing_and_arcs() {
        let s = supplement(&[[0.0, 0.0, 10.0], [0.0, 250.0, 10.0]], 100.0);
        assert_eq!(s, [[0.0, 0.0, 10.0], [0.0, 250.0 / 3.0, 10.0], [0.0, 500.0 / 3.0, 10.0], [0.0, 250.0, 10.0]]);
        assert_eq!(supplement(&[[0.0, 0.0, 1.0], [0.0, 50.0, 1.0]], 100.0).len(), 2);
        // A half circle (bulge 1) of radius 10 from (n 0, e −10) to (n 0, e 10), counter-clockwise in (e, n):
        // through n −10. Chords no more than 1 m off: φ ≤ 2 acos(0.9) = 51.7°, so 4 pieces.
        let pts = flatten_arc([0.0, -10.0], [0.0, 10.0], 1.0, 1.0, 7.0);
        assert_eq!(pts.len(), 4);
        for p in &pts {
            assert!((p[0].hypot(p[1]) - 10.0).abs() < 1e-9 && p[2] == 7.0);
            assert!(p[0] <= 1e-9, "below the chord: {p:?}");
        }
        assert!((pts[1][0] + 10.0).abs() < 1e-9 && pts[1][1].abs() < 1e-9, "the middle point at n −10: {pts:?}");
        assert_eq!(pts[3], [0.0, 10.0, 7.0]);
        assert_eq!(flatten_arc([0.0, 0.0], [0.0, 5.0], 0.0, 1.0, 2.0), [[0.0, 5.0, 2.0]]);
    }

    fn square(half: f64, z: f64) -> ContourData {
        let c = [[-half, -half], [-half, half], [half, half], [half, -half], [-half, -half]];
        ContourData { points: c.iter().map(|p| [p[0], p[1], z]).collect(), weed: None, supplement: Some((5.0, 1.0)) }
    }

    #[test]
    fn surface_from_three_contours() {
        // Concentric squares at z 10 (half 30), 11 (half 20) and 12 (half 10).
        let def = Definition::Points { groups: vec![], breaklines: vec![], contours: vec![square(30.0, 10.0), square(20.0, 11.0), square(10.0, 12.0)], objects: vec![], max_length: 500.0, max_angle: 180.0 };
        let (s, rep, _) = SurfaceData::build("C", def, &PointStore::default()).unwrap();
        // Linear between contours, exact on them.
        for (n, e, z) in [(0.0, 15.0, 11.5), (25.0, 3.0, 10.5), (-12.5, -1.0, 11.75), (0.0, 20.0, 11.0), (30.0, 0.0, 10.0)] {
            let got = s.tin.elevation_at(Point::new(n, e)).unwrap();
            assert!((got - z).abs() < 1e-9, "at ({n}, {e}): {got}, want {z}");
        }
        // Every supplemented contour segment is a triangle edge.
        let at = |p: [f64; 3]| s.tin.vertices.iter().position(|v| v[0] == p[0] && v[1] == p[1]).unwrap() as u32;
        for c in [square(30.0, 10.0), square(20.0, 11.0), square(10.0, 12.0)] {
            for w in c.vertices().windows(2) {
                let (a, b) = (at(w[0]), at(w[1]));
                assert!(s.tin.triangles.iter().any(|t| t.contains(&a) && t.contains(&b)), "{:?}–{:?} is not an edge", w[0], w[1]);
            }
        }
        // Flat triangles are left only inside the top contour (all its corners on it, nothing to swap with).
        assert!(rep.flat > 0, "the inner square's inside is flat");
        let flat: Vec<[f64; 3]> = s
            .tin
            .triangles
            .iter()
            .map(|t| t.map(|i| s.tin.vertices[i as usize]))
            .filter(|v| v.iter().all(|p| p[2] == v[0][2]))
            .map(|v| [(v[0][0] + v[1][0] + v[2][0]) / 3.0, (v[0][1] + v[1][1] + v[2][1]) / 3.0, v[0][2]])
            .collect();
        assert_eq!(flat.len(), rep.flat);
        assert!(flat.iter().all(|c| c[2] == 12.0 && c[0].abs() < 10.0 && c[1].abs() < 10.0), "{flat:?}");
        eprintln!("flat swapped {}, left {}", rep.flat_swapped, rep.flat);
    }

    #[test]
    fn old_json_has_no_contours() {
        let d: Definition = serde_json::from_str(r#"{"type":"Points","groups":["*"],"maxLength":500,"maxAngle":180}"#).unwrap();
        let Definition::Points { contours, .. } = &d else { panic!() };
        assert!(contours.is_empty());
        assert!(!serde_json::to_string(&d).unwrap().contains("contours"));
    }
}

mod breakline_types {
    use civil_engine::points::{parse_points, PointFormat, PointStore};
    use civil_engine::surface::{wall_lines, Breakline, BreaklineKind, Definition, Side, SurfaceData, TypedBreakline, WALL_OFFSET};
    use civil_engine::Point;

    /// Points every 10 m over N, E 0..40 with z = f(n, e).
    fn grid(f: impl Fn(f64, f64) -> f64) -> PointStore {
        let mut csv = String::new();
        let mut k = 1;
        for n in (0..=40).step_by(10) {
            for e in (0..=40).step_by(10) {
                csv += &format!("{k},{n},{e},{}\n", f(n as f64, e as f64));
                k += 1;
            }
        }
        let mut store = PointStore::default();
        store.add(parse_points(&csv, &PointFormat::parse("PNEZ").unwrap()).unwrap().0, None);
        store
    }

    fn def(breaklines: Vec<Breakline>) -> Definition {
        Definition::Points { groups: vec!["*".into()], breaklines, contours: vec![], objects: vec![], max_length: 500.0, max_angle: 180.0 }
    }

    fn typed(kind: BreaklineKind, points: &[[f64; 3]]) -> Breakline {
        Breakline::Typed(TypedBreakline { kind, points: points.to_vec() })
    }

    #[test]
    fn proximity_takes_the_nearest_points_z() {
        // z = n + 2e: a line from (12, 3) to (28, 3) (nearest points (10, 0) z 10 and (30, 0) z 30).
        let store = grid(|n, e| n + 2.0 * e);
        let (s, _, _) = SurfaceData::build("P", def(vec![typed(BreaklineKind::Proximity, &[[12.0, 3.0, 0.0], [28.0, 3.0, 0.0]])]), &store).unwrap();
        let z = |n: f64, e: f64| s.tin.vertices.iter().find(|v| v[0] == n && v[1] == e).map(|v| v[2]);
        assert_eq!((z(12.0, 3.0), z(28.0, 3.0)), (Some(10.0), Some(30.0)), "not interpolated (18 and 34)");
    }

    #[test]
    fn wall() {
        let store = grid(|_, _| 10.0);
        // Top at z 12 along E 25 (between the grid's columns) heading north, height 2, ground on the right (east).
        let top = [[5.0, 25.0, 12.0], [35.0, 25.0, 12.0]];
        let (t, foot) = wall_lines(&top, 2.0, Side::Right).unwrap();
        assert_eq!(t, top);
        for (a, b) in top.iter().zip(&foot) {
            assert!(((b[0] - a[0]).hypot(b[1] - a[1]) - WALL_OFFSET).abs() < 1e-12 && b[1] > a[1] && b[2] == 10.0, "{b:?}");
        }
        let (s, _, _) = SurfaceData::build("W", def(vec![typed(BreaklineKind::Wall { height: 2.0, side: Side::Right }, &top)]), &store).unwrap();
        let z = |e: f64| s.tin.elevation_at(Point::new(20.0, e)).unwrap();
        assert!((z(25.01) - 10.0).abs() < 1e-9, "right of the wall: {}", z(25.01));
        assert!((z(24.99) - 12.0).abs() < 0.01, "left of the wall: {}", z(24.99));
        assert!(wall_lines(&top, 0.0, Side::Left).is_err() && wall_lines(&top, -1.0, Side::Left).is_err());
        // Left: the foot is west.
        assert!(wall_lines(&top, 2.0, Side::Left).unwrap().1[0][1] < 25.0);
    }

    #[test]
    fn non_destructive_keeps_the_shape() {
        let f = |n: f64, e: f64| 5.0 + 0.3 * n - 0.1 * e + 0.01 * n * e;
        let store = grid(f);
        let (plain, _, _) = SurfaceData::build("A", def(vec![]), &store).unwrap();
        let line = [[3.0, 4.0, 0.0], [17.0, 33.0, 0.0], [36.0, 27.0, 0.0]];
        let (cut, _, _) = SurfaceData::build("B", def(vec![typed(BreaklineKind::NonDestructive, &line)]), &store).unwrap();
        for (n, e) in [(1.0, 1.0), (7.3, 12.9), (15.0, 25.0), (22.2, 31.7), (33.0, 5.0), (39.0, 39.0), (10.0, 30.0)] {
            let (a, b) = (plain.tin.elevation_at(Point::new(n, e)).unwrap(), cut.tin.elevation_at(Point::new(n, e)).unwrap());
            assert!((a - b).abs() < 1e-9, "at ({n}, {e}): {a} vs {b}");
        }
        // Edges along the line: its vertices are TIN vertices, and points along each segment lie on triangle edges.
        let has = |n: f64, e: f64| cut.tin.vertices.iter().any(|v| (v[0] - n).abs() < 1e-9 && (v[1] - e).abs() < 1e-9);
        assert!(line.iter().all(|v| has(v[0], v[1])));
        assert!(cut.tin.vertices.len() > plain.tin.vertices.len() + 3, "crossings became vertices");
        let on_edge = |p: Point| {
            cut.tin.triangles.iter().any(|t| {
                let v = t.map(|i| cut.tin.vertices[i as usize]);
                (0..3).any(|k| {
                    let (a, b) = (Point::new(v[k][0], v[k][1]), Point::new(v[(k + 1) % 3][0], v[(k + 1) % 3][1]));
                    (a.distance(p) + p.distance(b) - a.distance(b)).abs() < 1e-7
                })
            })
        };
        for w in line.windows(2) {
            for t in [0.13, 0.5, 0.87] {
                let p = Point::new(w[0][0] + t * (w[1][0] - w[0][0]), w[0][1] + t * (w[1][1] - w[0][1]));
                assert!(on_edge(p), "{p:?} is not on an edge");
            }
        }
        // No data points added: the store is untouched, and it isn't a data line.
        assert_eq!(store.points.len(), 25);
    }

    #[test]
    fn old_json_round_trips() {
        let old = r#"{"type":"Points","groups":["*"],"breaklines":[[[0.0,5.0,12.0],[10.0,5.0,14.0]]],"maxLength":500.0,"maxAngle":180.0}"#;
        let d: Definition = serde_json::from_str(old).unwrap();
        let Definition::Points { breaklines, .. } = &d else { panic!() };
        assert_eq!(breaklines, &[Breakline::Standard(vec![[0.0, 5.0, 12.0], [10.0, 5.0, 14.0]])]);
        assert_eq!(serde_json::to_string(&d).unwrap(), old);
        // Typed ones are objects, and come back.
        let w = typed(BreaklineKind::Wall { height: 2.0, side: Side::Left }, &[[0.0, 0.0, 1.0], [1.0, 0.0, 1.0]]);
        let j = serde_json::to_string(&w).unwrap();
        assert_eq!(j, r#"{"type":"Wall","height":2.0,"side":"left","points":[[0.0,0.0,1.0],[1.0,0.0,1.0]]}"#);
        assert_eq!(serde_json::from_str::<Breakline>(&j).unwrap(), w);
    }
}

mod statistics {
    use civil_engine::surface::Tin;

    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    #[test]
    fn plane_of_ten_percent() {
        // z = 0.1 · easting over a 100 × 50 grid (vertices are [n, e, z]).
        let mut vertices = Vec::new();
        for i in 0..=5 {
            for j in 0..=10 {
                let (n, e) = (i as f64 * 10.0, j as f64 * 10.0);
                vertices.push([n, e, 0.1 * e]);
            }
        }
        let mut triangles = Vec::new();
        for i in 0..5u32 {
            for j in 0..10u32 {
                let k = i * 11 + j;
                triangles.push([k, k + 1, k + 12]);
                triangles.push([k, k + 12, k + 11]);
            }
        }
        let s = Tin { vertices, triangles }.statistics().unwrap();
        assert_eq!((s.vertices, s.triangles), (66, 100));
        near(s.area_2d, 5000.0);
        near(s.area_3d, 5000.0 * 1.01f64.sqrt());
        near(s.min_slope, 10.0);
        near(s.max_slope, 10.0);
        near(s.mean_slope, 10.0);
        near(s.min_z, 0.0);
        near(s.max_z, 10.0);
        near(s.mean_z, 5.0);
        near(s.mean_vertex_z, 5.0);
        assert_eq!(s.extents, [0.0, 0.0, 50.0, 100.0]);
    }

    #[test]
    fn pyramid() {
        // Square base 20 × 20 at z 0, apex 10 high: four faces of slope 100%.
        let vertices = vec![[0.0, 0.0, 0.0], [0.0, 20.0, 0.0], [20.0, 20.0, 0.0], [20.0, 0.0, 0.0], [10.0, 10.0, 10.0]];
        let triangles = vec![[0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4]];
        let s = Tin { vertices, triangles }.statistics().unwrap();
        near(s.area_2d, 400.0);
        // Each face: base 20, slant height √(10² + 10²).
        near(s.area_3d, 4.0 * 0.5 * 20.0 * 200f64.sqrt());
        near(s.min_slope, 100.0);
        near(s.max_slope, 100.0);
        near(s.mean_slope, 100.0);
        // Area-weighted mean is the volume over the area: (400 · 10 / 3) / 400.
        near(s.mean_z, 10.0 / 3.0);
        near(s.mean_vertex_z, 2.0);
        near(s.max_z, 10.0);
        assert!(Tin { vertices: vec![], triangles: vec![] }.statistics().is_none());
    }
}

mod bounded_volumes {
    use civil_engine::surface::{bounded, grid_volume_within, tin_volume, Tin};
    use civil_engine::Point;

    /// A 100 × 100 square [n, e] at z = 0.1·e + dz, triangulated `n` × `n`.
    fn plane(dz: f64, n: u32) -> Tin {
        let step = 100.0 / n as f64;
        let mut vertices = Vec::new();
        for i in 0..=n {
            for j in 0..=n {
                let (pn, pe) = (i as f64 * step, j as f64 * step);
                vertices.push([pn, pe, 0.1 * pe + dz]);
            }
        }
        let mut triangles = Vec::new();
        for i in 0..n {
            for j in 0..n {
                let k = i * (n + 1) + j;
                triangles.push([k, k + 1, k + n + 2]);
                triangles.push([k, k + n + 2, k + n + 1]);
            }
        }
        Tin { vertices, triangles }
    }

    fn near(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() <= tol, "{a} != {b}");
    }

    #[test]
    fn triangle_boundary_between_parallel_planes() {
        // Different triangulations, so the pieces really are cut.
        let (base, top) = (plane(0.0, 3), plane(1.0, 7));
        let tri = [Point::new(10.0, 10.0), Point::new(20.0, 80.0), Point::new(70.0, 30.0)];
        let area = 0.5 * ((tri[1].n - tri[0].n) * (tri[2].e - tri[0].e) - (tri[2].n - tri[0].n) * (tri[1].e - tri[0].e)).abs();
        let (cut, fill, a) = tin_volume(&bounded(&base, &tri), &top);
        near(a, area, 1e-6);
        near(fill, area, 1e-6);
        near(cut, 0.0, 1e-9);
        // The other way round is cut, and the same.
        let (cut, fill, _) = tin_volume(&bounded(&top, &tri), &base);
        near(cut, area, 1e-6);
        near(fill, 0.0, 1e-9);
        // No boundary: the whole square.
        near(tin_volume(&base, &top).1, 10_000.0, 1e-6);
    }

    #[test]
    fn boundary_partly_outside() {
        let (base, top) = (plane(0.0, 4), plane(1.0, 5));
        let sq = [Point::new(50.0, 50.0), Point::new(50.0, 150.0), Point::new(150.0, 150.0), Point::new(150.0, 50.0)];
        let (_, fill, a) = tin_volume(&bounded(&base, &sq), &top);
        near(a, 2500.0, 1e-6);
        near(fill, 2500.0, 1e-6);
        // Grid: only cells whose centre is inside (5 m cells: exactly the overlap).
        let (_, fill, a) = grid_volume_within(&base, &top, 5.0, Some(&sq)).unwrap();
        near(a, 2500.0, 1e-6);
        near(fill, 2500.0, 1e-6);
        assert_eq!(grid_volume_within(&base, &top, 5.0, None).unwrap().2, 10_000.0);
    }
}

mod labels {
    use civil_engine::surface::{SurfaceLabel, Tin};
    use civil_engine::Point;
    use std::f64::consts::FRAC_PI_2;

    /// 100 × 100 square [n, e], z = 50 + k·e, two triangles.
    fn tilted(k: f64) -> Tin {
        let v = |n: f64, e: f64| [n, e, 50.0 + k * e];
        Tin { vertices: vec![v(0.0, 0.0), v(0.0, 100.0), v(100.0, 100.0), v(100.0, 0.0)], triangles: vec![[0, 1, 2], [0, 2, 3]] }
    }

    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    #[test]
    fn spot_slope_and_grade() {
        // 10% down to the east: the arrow points east (azimuth 90°).
        let t = tilted(-0.1);
        near(t.elevation_at(Point::new(30.0, 40.0)).unwrap(), 46.0);
        let (slope, az) = t.slope_at(Point::new(30.0, 40.0)).unwrap();
        near(slope, 10.0);
        near(az.unwrap(), FRAC_PI_2);
        // 10% up to the east: downhill is west (270°).
        let (_, az) = tilted(0.1).slope_at(Point::new(70.0, 20.0)).unwrap();
        near(az.unwrap(), 3.0 * FRAC_PI_2);
        // Flat: no direction.
        assert_eq!(tilted(0.0).slope_at(Point::new(50.0, 50.0)), Some((0.0, None)));
        // Two-point grade: east is down, so going east is −10%, going west +10%,
        // and going north (along the contours) 0.
        near(t.grade_between(Point::new(10.0, 10.0), Point::new(10.0, 60.0)).unwrap(), -10.0);
        near(t.grade_between(Point::new(10.0, 60.0), Point::new(10.0, 10.0)).unwrap(), 10.0);
        near(t.grade_between(Point::new(10.0, 10.0), Point::new(90.0, 10.0)).unwrap(), 0.0);
        // Diagonal: 30 m east in 50 m: −6%.
        near(t.grade_between(Point::new(0.0, 0.0), Point::new(40.0, 30.0)).unwrap(), -6.0);
        // Off the surface.
        assert!(t.elevation_at(Point::new(-1.0, 5.0)).is_none() && t.slope_at(Point::new(150.0, 5.0)).is_none());
        assert!(t.grade_between(Point::new(10.0, 10.0), Point::new(10.0, 160.0)).is_none());
        assert!(t.grade_between(Point::new(10.0, 10.0), Point::new(10.0, 10.0)).is_none());
    }

    #[test]
    fn labels_in_json() {
        let l = vec![SurfaceLabel::Spot { at: [1.0, 2.0] }, SurfaceLabel::Slope { at: [3.0, 4.0] }, SurfaceLabel::Slope2 { from: [5.0, 6.0], to: [7.0, 8.0] }];
        let j = serde_json::to_string(&l).unwrap();
        assert_eq!(j, r#"[{"type":"Spot","at":[1.0,2.0]},{"type":"Slope","at":[3.0,4.0]},{"type":"Slope2","from":[5.0,6.0],"to":[7.0,8.0]}]"#);
        assert_eq!(serde_json::from_str::<Vec<SurfaceLabel>>(&j).unwrap(), l);
    }
}

#[test]
fn the_boundary_is_the_same_pieces_in_the_same_order_every_call() {
    // Two triangles meeting at one vertex (0) and a third pair meeting at
    // vertex 5: a border that pinches. A HashMap walk split it differently
    // from one call to the next (Hunt 41).
    let tin = Tin {
        vertices: vec![
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [0.0, 10.0, 0.0],
            [-10.0, 0.0, 0.0],
            [0.0, -10.0, 0.0],
            [20.0, 20.0, 0.0],
            [30.0, 20.0, 0.0],
            [20.0, 30.0, 0.0],
            [10.0, 20.0, 0.0],
            [20.0, 10.0, 0.0],
        ],
        triangles: vec![[0, 1, 2], [0, 3, 4], [5, 6, 7], [5, 8, 9], [1, 5, 2]],
    };
    let first = tin.boundary();
    for _ in 0..200 {
        assert_eq!(tin.boundary(), first);
    }
}

#[test]
fn border_loops_and_paste_are_the_same_every_call_on_a_pinched_tin() {
    // Border pinches at vertices 0 and 5, where a loop walk has two ways
    // out. A HashSet walk picked one per run (Hunt 45).
    let pinched = Tin {
        vertices: vec![
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [0.0, 10.0, 0.0],
            [-10.0, 0.0, 0.0],
            [0.0, -10.0, 0.0],
            [20.0, 20.0, 0.0],
            [30.0, 20.0, 0.0],
            [20.0, 30.0, 0.0],
            [10.0, 20.0, 0.0],
            [20.0, 10.0, 0.0],
        ],
        triangles: vec![[0, 1, 2], [0, 3, 4], [5, 6, 7], [5, 8, 9], [1, 5, 2]],
    };
    let base = Tin {
        vertices: vec![[-40.0, -40.0, 5.0], [60.0, -40.0, 5.0], [60.0, 60.0, 5.0], [-40.0, 60.0, 5.0]],
        triangles: vec![[0, 1, 2], [0, 2, 3]],
    };
    let first = pinched.border_loops();
    let mut pasted = base.clone();
    let pasted_ok = pasted.paste(&pinched).is_ok();
    for _ in 0..200 {
        assert_eq!(pinched.border_loops(), first);
        let mut again = base.clone();
        assert_eq!(again.paste(&pinched).is_ok(), pasted_ok);
        assert_eq!(again.triangles, pasted.triangles);
        assert_eq!(again.vertices, pasted.vertices);
    }
}
