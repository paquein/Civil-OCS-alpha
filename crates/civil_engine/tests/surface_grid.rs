// SPDX-License-Identifier: GPL-3.0-or-later
//! Grid surfaces from DEM files (Civil 3D's grid surface; Road has none):
//! independent checks, values worked by hand.

use civil_engine::points::PointStore;
use civil_engine::surface::{Definition, GridData, SurfaceData};
use civil_engine::Point;

/// 3 × 3 nodes, 10 m cells, lower-left corner (0, 0): nodes at 5, 15, 25.
/// Rows north to south: 1 2 3 / 4 5 6 / 7 8 9.
const G3: &str = "ncols 3\nnrows 3\nxllcorner 0\nyllcorner 0\ncellsize 10\nNODATA_value -9999\n1 2 3\n4 5 6\n7 8 9\n";

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} != {b}");
}

#[test]
fn every_cell_is_two_triangles() {
    let g = GridData::from_ascii(G3, 1).unwrap();
    assert_eq!((g.ncols, g.nrows, g.x0, g.y0, g.dx, g.dy, g.step), (3, 3, 5.0, 5.0, 10.0, 10.0, 1));
    let tin = g.to_tin().unwrap();
    assert_eq!((tin.vertices.len(), tin.triangles.len()), (9, 8));
    // First cell (north-west), split south-west to north-east, counter-clockwise:
    // [SW (15, 5, 4), SE (15, 15, 5), NE (25, 15, 2)] and [SW, NE, NW (25, 5, 1)].
    let t = |k: usize| tin.triangles[k].map(|i| tin.vertices[i as usize]);
    assert_eq!(t(0), [[15.0, 5.0, 4.0], [15.0, 15.0, 5.0], [25.0, 15.0, 2.0]]);
    assert_eq!(t(1), [[15.0, 5.0, 4.0], [25.0, 15.0, 2.0], [25.0, 5.0, 1.0]]);
    let st = tin.statistics().unwrap();
    close(st.area_2d, 400.0);
    // On the diagonal of the south-west cell, halfway: (7 + 5) / 2.
    close(tin.elevation_at(Point::new(10.0, 10.0)).unwrap(), 6.0);
    // South-east half of that cell, 0.7 east and 0.3 north of its SW node:
    // 7 + 0.7 (8 − 7) + 0.3 (5 − 8) = 6.8.
    close(tin.elevation_at(Point::new(8.0, 12.0)).unwrap(), 6.8);
    close(g.elevation_at(Point::new(8.0, 12.0)).unwrap(), 6.8);
    // North-west half, 0.3 east and 0.7 north: 7 + 0.7 (4 − 7) + 0.3 (5 − 4) = 5.2.
    close(g.elevation_at(Point::new(12.0, 8.0)).unwrap(), 5.2);
    assert_eq!(g.elevation_at(Point::new(4.9, 10.0)), None);
    assert_eq!(g.elevation_at(Point::new(10.0, 25.1)), None);
}

#[test]
fn grid_elevation_matches_the_tin_everywhere() {
    let text = "ncols 4\nnrows 3\nxllcenter 100\nyllcenter 200\ndx 2\ndy 3\nNODATA_value -9999\n1.5 2 -9999 4\n3 7.25 6 1\n-2 0 9 5\n";
    let g = GridData::from_ascii(text, 1).unwrap();
    let tin = g.to_tin().unwrap();
    // A lattice through nodes, cell edges, diagonals and outside, finer than the cells.
    for i in -2..=26 {
        for j in -2..=30 {
            let p = Point::new(200.0 + j as f64 * 0.25, 100.0 + i as f64 * 0.25);
            assert_eq!(g.elevation_at(p), tin.elevation_at(p), "at {p:?}");
        }
    }
}

#[test]
fn nodata_leaves_holes() {
    // NW node missing: the first cell keeps only its south-east triangle.
    let g = GridData::from_ascii(&G3.replace("\n1 2 3", "\n-9999 2 3"), 1).unwrap();
    let tin = g.to_tin().unwrap();
    assert_eq!((tin.vertices.len(), tin.triangles.len()), (8, 7));
    close(tin.statistics().unwrap().area_2d, 350.0);
    // In the missing triangle (0.3 east, 0.7 north in that cell): a hole.
    assert_eq!(g.elevation_at(Point::new(22.0, 8.0)), None);
    assert_eq!(tin.elevation_at(Point::new(22.0, 8.0)), None);
    close(g.elevation_at(Point::new(18.0, 12.0)).unwrap(), tin.elevation_at(Point::new(18.0, 12.0)).unwrap());

    // A node with data but no full triangle around it isn't a vertex.
    let lone = "ncols 3\nnrows 3\nxllcorner 0\nyllcorner 0\ncellsize 10\nNODATA_value -9999\n1 2 -9999\n4 5 -9999\n-9999 -9999 9\n";
    let tin = GridData::from_ascii(lone, 1).unwrap().to_tin().unwrap();
    assert_eq!((tin.vertices.len(), tin.triangles.len()), (4, 2));
    assert!(tin.vertices.iter().all(|v| v[2] != 9.0));

    // A diagonal (SW) node missing takes both triangles of the only cell.
    let none = "ncols 2\nnrows 2\nxllcorner 0\nyllcorner 0\ncellsize 1\nNODATA_value -9999\n1 2\n-9999 4\n";
    let e = GridData::from_ascii(none, 1).unwrap().to_tin().unwrap_err();
    assert!(e.to_string().contains("no grid cell"), "{e}");
}

#[test]
fn step_keeps_every_nth_node_from_the_north_west() {
    // 4 × 4 values r*4 + c; STEP=2 keeps rows 0 and 2, columns 0 and 2.
    let vals: Vec<String> = (0..16).map(|v| v.to_string()).collect();
    let text = format!("ncols 4\nnrows 4\nxllcorner 0\nyllcorner 0\ncellsize 10\n{}\n", vals.join(" "));
    let g = GridData::from_ascii(&text, 2).unwrap();
    // The southmost kept row is file row 2, 10 m above the south row (y 5).
    assert_eq!((g.ncols, g.nrows, g.x0, g.y0, g.dx, g.dy, g.step), (2, 2, 5.0, 15.0, 20.0, 20.0, 2));
    assert_eq!(g.z, vec![Some(0.0), Some(2.0), Some(8.0), Some(10.0)]);
    // Elevations stay where the file puts them: file row 0 col 2 is (35, 25).
    let tin = g.to_tin().unwrap();
    assert!(tin.vertices.contains(&[35.0, 25.0, 2.0]));
    assert!(tin.vertices.contains(&[15.0, 5.0, 8.0]));
    // No 200k cap here; a bad file is still refused.
    assert!(GridData::from_ascii("ncols 2\nnrows 2\nxllcorner 0\nyllcorner 0\ncellsize 1\n1 2 3\n", 1).is_err());
    assert!(GridData::from_ascii(G3, 0).is_err());
}

#[test]
fn stored_in_the_surface_and_rebuilt_the_same() {
    let g = GridData::from_ascii(&G3.replace(" 6\n", " -9999\n"), 1).unwrap();
    let def = Definition::Grid { grid: g.clone() };
    let (s, rep, no_z) = SurfaceData::build("DEM", def.clone(), &PointStore::default()).unwrap();
    assert_eq!((rep.duplicates, rep.filtered, no_z), (0, 0, 0));
    assert_eq!(s.tin, g.to_tin().unwrap());
    // Through JSON and back: the gap is kept as null.
    let json = serde_json::to_string(&s).unwrap();
    assert!(json.contains("\"type\":\"Grid\"") && json.contains("null"), "{json}");
    let back: SurfaceData = serde_json::from_str(&json).unwrap();
    assert_eq!(back, s);
    let (r, _, _, warnings) = back.rebuilt(&PointStore::default()).unwrap();
    assert!(warnings.is_empty());
    assert_eq!(r.tin, s.tin);
    assert!(s.point_groups().is_err());

    // Old surface files (no Grid anywhere) still load.
    let old = r#"{"name":"EG","definition":{"type":"Points","groups":["*"],"maxLength":500.0,"maxAngle":180.0},"tin":{"vertices":[[0,0,1],[0,1,1],[1,0,1]],"triangles":[[0,1,2]]}}"#;
    let s: SurfaceData = serde_json::from_str(old).unwrap();
    assert!(matches!(s.definition, Definition::Points { .. }));
    let tin: SurfaceData = serde_json::from_str(&old.replace(r#"{"type":"Points","groups":["*"],"maxLength":500.0,"maxAngle":180.0}"#, r#"{"type":"Tin"}"#)).unwrap();
    assert_eq!(tin.definition, Definition::Tin);
}

/// Timing for a 2000 × 2000 DEM: `cargo test --release --test surface_grid -- --ignored --nocapture`.
#[test]
#[ignore]
fn timing_2000_by_2000() {
    let n = 2000;
    let mut text = format!("ncols {n}\nnrows {n}\nxllcorner 0\nyllcorner 0\ncellsize 1\nNODATA_value -9999\n");
    for r in 0..n {
        let row: Vec<String> = (0..n).map(|c| format!("{:.3}", 100.0 + (r as f64 * 0.01).sin() * 5.0 + c as f64 * 0.002)).collect();
        text.push_str(&row.join(" "));
        text.push('\n');
    }
    let t = std::time::Instant::now();
    let g = GridData::from_ascii(&text, 1).unwrap();
    let parse = t.elapsed();
    let tin = g.to_tin().unwrap();
    let build = t.elapsed() - parse;
    let p = Point::new(1000.3, 1000.7);
    let t2 = std::time::Instant::now();
    let zg = g.elevation_at(p);
    let grid_z = t2.elapsed();
    let zt = tin.elevation_at(p);
    let tin_z = t2.elapsed() - grid_z;
    assert_eq!(zg, zt);
    let t3 = std::time::Instant::now();
    let json = serde_json::to_string(&Definition::Grid { grid: g }).unwrap();
    let ser = t3.elapsed();
    println!(
        "2000x2000: {} MB text, parse {parse:?}, to_tin {build:?} ({} verts, {} tris), elevation_at grid {grid_z:?} / tin {tin_z:?}, grid JSON {} MB in {ser:?}",
        text.len() / 1_000_000,
        tin.vertices.len(),
        tin.triangles.len(),
        json.len() / 1_000_000
    );
}

#[test]
fn grid_file_leaves_out_the_tin_until_edited_or_bounded() {
    use civil_engine::surface::{Boundary, BoundaryKind, SurfaceEdit};
    let g = GridData::from_ascii(G3, 1).unwrap();
    let (s, _, _) = SurfaceData::build("DEM", Definition::Grid { grid: g }, &PointStore::default()).unwrap();
    // No edits or boundaries: no "tin" in the file; read back, it is built again.
    let json = serde_json::to_string(&s).unwrap();
    assert!(!json.contains("\"tin\""), "{json}");
    let back: SurfaceData = serde_json::from_str(&json).unwrap();
    assert_eq!(back, s);

    // An edit: the TIN is kept (it isn't the grid's any more), and rebuilt
    // from the grid with the edit replayed.
    let mut e = s.clone();
    e.edit(SurfaceEdit::DeletePoint { n: 15.0, e: 15.0 }).unwrap();
    assert!(e.tin.vertices.len() < s.tin.vertices.len());
    let json = serde_json::to_string(&e).unwrap();
    assert!(json.contains("\"tin\""));
    let back: SurfaceData = serde_json::from_str(&json).unwrap();
    assert_eq!(back, e);
    let (r, _, _, w) = back.rebuilt(&PointStore::default()).unwrap();
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(r.tin, e.tin);

    // A boundary (outer, around the north-west cell only): kept as well.
    let sq = [Point::new(14.0, 4.0), Point::new(14.0, 16.0), Point::new(26.0, 16.0), Point::new(26.0, 4.0)];
    let b = Boundary::new("B", BoundaryKind::Outer, false, &sq).unwrap();
    let (mut c, _, _) = SurfaceData::build("DEM", s.definition.clone(), &PointStore::default()).unwrap();
    c.finish(vec![b], Vec::new()).unwrap();
    assert_eq!(c.tin.triangles.len(), 2);
    assert!(c.base.is_none());
    let json = serde_json::to_string(&c).unwrap();
    assert!(json.contains("\"tin\""));
    assert_eq!(serde_json::from_str::<SurfaceData>(&json).unwrap(), c);
    assert_eq!(c.rebuilt(&PointStore::default()).unwrap().0.tin, c.tin);

    // Any other surface without a TIN is still a bad file.
    let no_tin = r#"{"name":"EG","definition":{"type":"Tin"}}"#;
    assert!(serde_json::from_str::<SurfaceData>(no_tin).unwrap_err().to_string().contains("tin"));
}

// --- Grid volume surfaces (Civil 3D's; RD_SURFVOLGRID) ---

use civil_engine::surface::{grid_volume, tin_volume, Tin};

/// A TIN over the square 0–100 (n and e), with inner points so it isn't
/// just two triangles, z from `z`.
fn square(z: &dyn Fn(f64, f64) -> f64) -> Tin {
    let pts = [(0.0, 0.0), (0.0, 100.0), (100.0, 0.0), (100.0, 100.0), (30.0, 20.0), (70.0, 60.0), (20.0, 80.0), (55.0, 35.0)];
    let pts: Vec<_> = pts.iter().map(|&(n, e)| (Point::new(n, e), z(n, e))).collect();
    Tin::build(&pts, &[], 1e9, 180.0).unwrap().0
}

#[test]
fn volume_grid_flat_offset_is_exact() {
    let (base, comp) = (square(&|_, _| 10.0), square(&|_, _| 12.0));
    let g = GridData::volume(&base, &comp, 5.0, 5.0).unwrap();
    // Nodes at the centres of 5 m cells: 2.5 … 97.5, north row first.
    assert_eq!((g.ncols, g.nrows, g.x0, g.y0, g.data_count()), (20, 20, 2.5, 2.5, 400));
    assert!(g.z.iter().all(|z| (z.unwrap() - 2.0).abs() < 1e-9));
    let (cut, fill, area) = g.cut_fill();
    let (tcut, tfill, tarea) = tin_volume(&base, &comp);
    close(fill, 20_000.0);
    close(tfill, 20_000.0);
    assert_eq!((cut, tcut), (0.0, 0.0));
    close(area, 10_000.0);
    close(tarea, 10_000.0);
    // Swapped, it is all cut.
    let (cut, fill, _) = GridData::volume(&comp, &base, 5.0, 5.0).unwrap().cut_fill();
    close(cut, 20_000.0);
    assert_eq!(fill, 0.0);
}

#[test]
fn volume_grid_tilted_plane_against_tin_volume() {
    // Crosses the flat base along e = 50: 100 · ½ · 50 · 1 = 2 500 m³ of
    // cut and of fill. With 5 m cells the crossing is on cell edges and the
    // depth is linear in each cell, so the grid is exact.
    let base = square(&|_, _| 10.0);
    let tilt = square(&|_, e| 10.0 + (e - 50.0) / 50.0);
    let (tcut, tfill, _) = tin_volume(&base, &tilt);
    close(tcut, 2_500.0);
    close(tfill, 2_500.0);
    let (cut, fill, area) = GridData::volume(&base, &tilt, 5.0, 5.0).unwrap().cut_fill();
    assert!((cut - 2_500.0).abs() < 1e-6 && (fill - 2_500.0).abs() < 1e-6, "{cut} {fill}");
    close(area, 10_000.0);
    // Skewed, so the zero line crosses cells: only close. On 4 × 5 m cells
    // the grid covers the square; the error is the cells the zero line
    // crosses, counted all cut or all fill.
    let skew = square(&|n, e| 10.0 + (e - 47.0) / 50.0 + (n - 50.0) / 100.0);
    let (tcut, tfill, _) = tin_volume(&base, &skew);
    let err = |dx: f64, dy: f64| {
        let (cut, fill, _) = GridData::volume(&base, &skew, dx, dy).unwrap().cut_fill();
        let (ec, ef) = ((cut - tcut) / tcut, (fill - tfill) / tfill);
        eprintln!("skewed plane, {dx} × {dy} m grid: cut {cut:.3} vs TIN {tcut:.3} ({:+.3} %), fill {fill:.3} vs {tfill:.3} ({:+.3} %)", ec * 100.0, ef * 100.0);
        (ec, ef)
    };
    let (ec, ef) = err(4.0, 5.0);
    assert!(ec.abs() < 0.005 && ef.abs() < 0.005);
    // On 3 × 4 m cells the last 1 m strip in the east is left out (a node
    // is a cell centre inside both surfaces, as in grid_volume): fill short
    // by about 100 m × 1 m × 1.06 m.
    let (_, ef) = err(3.0, 4.0);
    assert!(ef < -0.03 && ef > -0.04);
}

#[test]
fn volume_grid_matches_grid_volume() {
    let base = square(&|_, _| 10.0);
    let bump = square(&|n, e| if (n, e) == (55.0, 35.0) { 16.0 } else if (n, e) == (20.0, 80.0) { 7.0 } else { 10.0 });
    let (gc, gf, ga) = grid_volume(&base, &bump, 7.0).unwrap();
    let (cut, fill, area) = GridData::volume(&base, &bump, 7.0, 7.0).unwrap().cut_fill();
    assert!((cut - gc).abs() < 1e-6 && (fill - gf).abs() < 1e-6 && (area - ga).abs() < 1e-6, "{cut} {gc} {fill} {gf} {area} {ga}");
}

#[test]
fn volume_grid_gaps_where_either_surface_is_missing() {
    let base = square(&|_, _| 0.0);
    // A comparison over the west half only, and a base hole in the middle.
    let west: Vec<_> = [(0.0, 0.0), (0.0, 50.0), (100.0, 0.0), (100.0, 50.0)].iter().map(|&(n, e)| (Point::new(n, e), 1.0)).collect();
    let west = Tin::build(&west, &[], 1e9, 180.0).unwrap().0;
    let g = GridData::volume(&base, &west, 10.0, 10.0).unwrap();
    // The overlap of the two extents is the west half: 5 × 10 nodes, all with data.
    assert_eq!((g.ncols, g.nrows, g.data_count()), (5, 10, 50));
    // A big comparison with a hole: no node in it.
    let big: Vec<_> = [(-50.0, -50.0), (-50.0, 150.0), (150.0, -50.0), (150.0, 150.0)].iter().map(|&(n, e)| (Point::new(n, e), 1.0)).collect();
    let mut big = Tin::build(&big, &[], 1e9, 180.0).unwrap().0;
    let g0 = GridData::volume(&base, &big, 10.0, 10.0).unwrap();
    assert_eq!(g0.data_count(), 100);
    let tri = big.triangles.len();
    big.triangles.remove(0);
    assert_eq!(big.triangles.len(), tri - 1);
    let g1 = GridData::volume(&base, &big, 10.0, 10.0).unwrap();
    assert!(g1.data_count() < 100 && g1.data_count() > 0, "{}", g1.data_count());
    // A gap node leaves its triangles out of the volume surface's TIN.
    assert!(g1.to_tin().unwrap().triangles.len() < g0.to_tin().unwrap().triangles.len());
}

#[test]
fn volume_definition_refusals() {
    let (a, b) = (square(&|_, _| 0.0), square(&|_, _| 1.0));
    let e = |r: civil_engine::Result<Definition>| r.unwrap_err().to_string();
    assert!(e(Definition::grid_volume("V", "EG", "eg", &a, &b, 5.0, 5.0)).contains("both 'EG'"));
    assert!(e(Definition::grid_volume("V", "v", "FG", &a, &b, 5.0, 5.0)).contains("its own source"));
    assert!(e(Definition::grid_volume("V", "EG", "V", &a, &b, 5.0, 5.0)).contains("its own source"));
    assert!(e(Definition::grid_volume("V", "EG", "FG", &a, &b, 0.0, 5.0)).contains("positive"));
    assert!(e(Definition::grid_volume("V", "EG", "FG", &a, &b, 1e-3, 1e-3)).contains("larger spacing"));
    let far: Vec<_> = [(500.0, 500.0), (500.0, 600.0), (600.0, 500.0)].iter().map(|&(n, e)| (Point::new(n, e), 0.0)).collect();
    let far = Tin::build(&far, &[], 1e9, 180.0).unwrap().0;
    assert!(e(Definition::grid_volume("V", "EG", "FG", &a, &far, 5.0, 5.0)).contains("don't overlap"));
    // An overlap narrower than half a cell leaves no node at all: say the
    // spacing is too large, not that the data is missing.
    let sliver: Vec<_> = [(0.0, 96.0), (0.0, 200.0), (100.0, 96.0)].iter().map(|&(n, e)| (Point::new(n, e), 0.0)).collect();
    let sliver = Tin::build(&sliver, &[], 1e9, 180.0).unwrap().0;
    assert!(e(Definition::grid_volume("V", "EG", "FG", &a, &sliver, 10.0, 10.0)).contains("less than one grid cell"));
}

#[test]
fn volume_surface_file_leaves_out_the_tin() {
    let (a, b) = (square(&|_, _| 10.0), square(&|_, e| 10.0 + e / 100.0));
    let def = Definition::grid_volume("V", "EG", "FG", &a, &b, 10.0, 5.0).unwrap();
    let (s, _, _) = SurfaceData::build("V", def, &PointStore::default()).unwrap();
    assert_eq!(s.tin.triangles.len(), 2 * 9 * 19);
    let json = serde_json::to_string(&s).unwrap();
    assert!(!json.contains("\"tin\""));
    assert!(json.contains("\"type\":\"GridVolume\"") && json.contains("\"base\":\"EG\""));
    // serde_json's default float parsing may be 1 ulp off; the TIN comes
    // from the grid as read, so it matches it.
    let back: SurfaceData = serde_json::from_str(&json).unwrap();
    let (Definition::GridVolume { grid: g0, .. }, Definition::GridVolume { grid: g1, .. }) = (&s.definition, &back.definition) else { panic!() };
    assert!(g0.z.iter().zip(&g1.z).all(|(a, b)| (a.unwrap() - b.unwrap()).abs() < 1e-12));
    assert_eq!(back.tin, g1.to_tin().unwrap());
    assert_eq!(back.tin.triangles.len(), s.tin.triangles.len());
    assert!(s.point_groups().unwrap_err().to_string().contains("grid volume 'EG' → 'FG'"));
}

/// `cargo test --release -p civil_engine --test surface_grid -- --ignored --nocapture timing_volume`
#[test]
#[ignore]
fn timing_volume_1m_nodes() {
    use std::time::Instant;
    // Base: a 1001 × 1001 DEM (2M triangles); comparison: a few-point TIN.
    let n = 1001;
    let mut text = format!("ncols {n}\nnrows {n}\nxllcorner -0.5\nyllcorner -0.5\ncellsize 1\nNODATA_value -9999\n");
    for r in 0..n {
        for c in 0..n {
            text.push_str(&format!("{:.2} ", 100.0 + ((r * 7 + c * 13) % 50) as f64 / 10.0));
        }
        text.push('\n');
    }
    let base = GridData::from_ascii(&text, 1).unwrap().to_tin().unwrap();
    let pts: Vec<_> = [(0.0, 0.0), (0.0, 1000.0), (1000.0, 0.0), (1000.0, 1000.0), (500.0, 500.0)].iter().map(|&(n, e)| (Point::new(n, e), if (n, e) == (500.0, 500.0) { 110.0 } else { 100.0 })).collect();
    let comp = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    let t = Instant::now();
    let def = Definition::grid_volume("V", "EG", "FG", &base, &comp, 1.0, 1.0).unwrap();
    let sample = t.elapsed();
    let t = Instant::now();
    let (s, _, _) = SurfaceData::build("V", def, &PointStore::default()).unwrap();
    let tin = t.elapsed();
    let Definition::GridVolume { grid, .. } = &s.definition else { panic!() };
    let t = Instant::now();
    let cf = grid.cut_fill();
    let cut_fill = t.elapsed();
    let t = Instant::now();
    let json = serde_json::to_string(&s).unwrap();
    let ser = t.elapsed();
    let t = Instant::now();
    let _: SurfaceData = serde_json::from_str(&json).unwrap();
    let load = t.elapsed();
    eprintln!(
        "{} × {} nodes ({} with data): sample {sample:?}, to_tin {tin:?} ({} tris), cut/fill {cut_fill:?} {cf:?}, JSON {:.1} MB in {ser:?}, load {load:?}",
        grid.ncols,
        grid.nrows,
        grid.data_count(),
        s.tin.triangles.len(),
        json.len() as f64 / 1e6
    );
}
