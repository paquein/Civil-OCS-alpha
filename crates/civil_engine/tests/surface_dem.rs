// SPDX-License-Identifier: GPL-3.0-or-later
//! DEM files (ESRI ASCII grids) as surface data (Civil 3D's Add DEM File;
//! Road has none): independent checks, values worked by hand.

use civil_engine::points::PointStore;
use civil_engine::surface::{parse_ascii_grid, Definition, DrawingObjects, ObjectKind, SurfaceData, DEM_MAX_POINTS};
use civil_engine::Point;

/// 3 columns × 2 rows, 10 m cells, lower-left corner at (1000, 5000).
const CORNER: &str = "ncols 3\nnrows 2\nxllcorner 1000\nyllcorner 5000\ncellsize 10\nNODATA_value -9999\n1 2 3\n4 -9999 6\n";

#[test]
fn cells_become_points_at_their_centers() {
    let g = parse_ascii_grid(CORNER, 1).unwrap();
    assert_eq!((g.header.x0, g.header.y0, g.header.dx, g.header.dy), (1005.0, 5005.0, 10.0, 10.0));
    // The first row is north; [northing, easting, z]; the NODATA cell is left out.
    assert_eq!(g.points, vec![[5015.0, 1005.0, 1.0], [5015.0, 1015.0, 2.0], [5015.0, 1025.0, 3.0], [5005.0, 1005.0, 4.0], [5005.0, 1025.0, 6.0]]);
    assert_eq!(g.no_data, 1);
}

#[test]
fn center_headers_any_case_and_wrapped_rows() {
    // The same grid given by its lower-left cell's center, keys in other
    // cases and order, values not one row per line.
    let t = "NROWS 2\r\nNCOLS 3\r\nXLLCENTER 1005\r\nYllCenter 5005\r\nCellSize 10\r\nnodata_value -9999\r\n1 2 3 4\r\n-9999 6";
    assert_eq!(parse_ascii_grid(t, 1).unwrap(), parse_ascii_grid(CORNER, 1).unwrap());
    // Without NODATA_value every number is data; dx and dy may differ.
    let g = parse_ascii_grid("ncols 2 nrows 2 xllcorner 0 yllcorner 0 dx 2 dy 4\n1 2\n3 -9999", 1).unwrap();
    assert_eq!(g.header.nodata, None);
    assert_eq!(g.points, vec![[6.0, 1.0, 1.0], [6.0, 3.0, 2.0], [2.0, 1.0, 3.0], [2.0, 3.0, -9999.0]]);
}

#[test]
fn step_keeps_every_nth_row_and_column_from_the_north_west() {
    // 5 × 3, cell size 1, centers at 0.5…; z = 10 × row + column.
    let mut t = String::from("ncols 5\nnrows 3\nxllcorner 0\nyllcorner 0\ncellsize 1\n");
    for r in 0..3 {
        t += &(0..5).map(|c| (10 * r + c).to_string()).collect::<Vec<_>>().join(" ");
        t += "\n";
    }
    let g = parse_ascii_grid(&t, 2).unwrap();
    assert_eq!(g.points, vec![[2.5, 0.5, 0.0], [2.5, 2.5, 2.0], [2.5, 4.5, 4.0], [0.5, 0.5, 20.0], [0.5, 2.5, 22.0], [0.5, 4.5, 24.0]]);
    assert_eq!(parse_ascii_grid(&t, 3).unwrap().points.len(), 2);
    assert!(parse_ascii_grid(&t, 0).unwrap_err().to_string().contains("STEP"));
}

#[test]
fn bad_files_say_what_is_wrong() {
    for (t, want) in [
        ("", "no ncols"),
        ("x,y,z\n1,2,3", "unknown header 'x,y,z'"),
        ("ncols 2\nnrows 1\nxllcorner 0\ncellsize 1\n1 2", "no yllcorner or yllcenter"),
        ("ncols 2\nnrows 1\nxllcorner 0\nyllcorner 0\n1 2", "no cellsize"),
        ("ncols 2\nnrows 1\nxllcorner 0\nxllcenter 0\nyllcorner 0\ncellsize 1\n1 2", "given twice"),
        ("ncols 2.5\nnrows 1\nxllcorner 0\nyllcorner 0\ncellsize 1\n1 2", "'ncols': '2.5'"),
        ("ncols 0\nnrows 1\nxllcorner 0\nyllcorner 0\ncellsize 1\n", "above 0"),
        ("ncols 2\nnrows 1\nxllcorner 0\nyllcorner 0\ncellsize -1\n1 2", "'cellsize' must be above 0"),
        ("ncols 2\nnrows 1\nxllcorner 0\nyllcorner 0\ncellsize 1\ndx 1\n1 2", "cellsize, or dx and dy"),
        ("ncols 2\nnrows 1\nxllcorner 0\nyllcorner 0\ncellsize\n", "'cellsize' has no value"),
        ("ncols nrows 1", "'ncols': 'nrows'"),
        ("ncols 2\nnrows 2\nxllcorner 0\nyllcorner 0\ncellsize 1\n1 2 3", "3 values, but ncols × nrows = 2 × 2 = 4"),
        ("ncols 2\nnrows 1\nxllcorner 0\nyllcorner 0\ncellsize 1\n1 2 3", "more than ncols × nrows = 2"),
        ("ncols 2\nnrows 2\nxllcorner 0\nyllcorner 0\ncellsize 1\n1 2\n3 4,5", "row 2, column 2: '4,5'"),
    ] {
        let msg = parse_ascii_grid(t, 1).unwrap_err().to_string();
        assert!(msg.contains(want), "{t:?}: {msg}");
    }
}

#[test]
fn too_many_points_names_the_step_that_fits() {
    // 500 × 500 = 250 000 cells; STEP=2 keeps 250 × 250 = 62 500.
    let mut t = String::from("ncols 500\nnrows 500\nxllcorner 0\nyllcorner 0\ncellsize 1\n");
    t += &"1 ".repeat(500 * 500);
    let msg = parse_ascii_grid(&t, 1).unwrap_err().to_string();
    assert!(msg.contains("250000 points") && msg.contains(&DEM_MAX_POINTS.to_string()) && msg.contains("STEP=2 or more"), "{msg}");
    assert_eq!(parse_ascii_grid(&t, 2).unwrap().points.len(), 62_500);
    // NODATA cells don't count: with the bottom 100 rows empty, 400 × 500 fits.
    let mut t = String::from("ncols 500\nnrows 500\nxllcorner 0\nyllcorner 0\ncellsize 1\nNODATA_value -1\n");
    t += &"1 ".repeat(400 * 500);
    t += &"-1 ".repeat(100 * 500);
    let g = parse_ascii_grid(&t, 1).unwrap();
    assert_eq!((g.points.len(), g.no_data), (200_000, 50_000));
}

#[test]
fn a_dem_set_builds_a_surface_and_round_trips() {
    // A plane z = 100 + N/10 + E/20 on a 4 × 4 grid.
    let mut t = String::from("ncols 4\nnrows 4\nxllcorner 0\nyllcorner 0\ncellsize 10\n");
    for r in 0..4 {
        let n = 35.0 - 10.0 * r as f64;
        t += &(0..4).map(|c| (100.0 + n / 10.0 + (5.0 + 10.0 * c as f64) / 20.0).to_string()).collect::<Vec<_>>().join(" ");
        t += "\n";
    }
    let g = parse_ascii_grid(&t, 1).unwrap();
    let o = DrawingObjects { kind: ObjectKind::Dem, points: g.points, edges: vec![], source: Some("plane.asc, STEP=1".into()) };
    let def = Definition::Points { groups: vec![], breaklines: vec![], contours: vec![], objects: vec![o], max_length: 500.0, max_angle: 180.0 };
    let js = serde_json::to_string(&def).unwrap();
    assert!(js.contains(r#""kind":"dem""#) && js.contains(r#""source":"plane.asc, STEP=1""#), "{js}");
    assert_eq!(serde_json::from_str::<Definition>(&js).unwrap(), def);
    let (s, _, _) = SurfaceData::build("DEM", def, &PointStore::default()).unwrap();
    assert_eq!(s.tin.vertices.len(), 16);
    let z = s.tin.elevation_at(Point::new(17.0, 22.0)).unwrap();
    assert!((z - (100.0 + 1.7 + 1.1)).abs() < 1e-9, "{z}");
}

#[test]
fn a_header_claiming_a_huge_grid_is_refused_without_allocating_it() {
    // 4e18 cells: allocating per cell up front aborted the plugin.
    let t = "ncols 2000000000\nnrows 2000000000\nxllcorner 0\nyllcorner 0\ncellsize 1\n1 2 3";
    let msg = parse_ascii_grid(t, 1).unwrap_err().to_string();
    assert!(msg.contains("3 values") && msg.contains("the file is short"), "{msg}");
}

#[test]
fn gdal_nan_nodata_and_nan_or_inf_cells_are_no_data() {
    // GDAL writes `NODATA_value nan`; a first value of nan or inf is data,
    // not a header key.
    for first in ["nan", "NaN", "inf", "-inf", "Infinity"] {
        let t = format!("ncols 2\nnrows 2\nxllcorner 0\nyllcorner 0\ncellsize 1\nNODATA_value nan\n{first} 2\n3 nan\n");
        let g = parse_ascii_grid(&t, 1).unwrap_or_else(|e| panic!("{first}: {e}"));
        assert_eq!(g.header.nodata, None, "{first}");
        assert_eq!(g.no_data, 2, "{first}");
        assert_eq!(g.points, vec![[1.5, 1.5, 2.0], [0.5, 0.5, 3.0]], "{first}");
    }
    // A finite NODATA_value still marks its cells; nan cells are no data too.
    let t = CORNER.replace("4 -9999", "nan -9999");
    assert_eq!(parse_ascii_grid(&t, 1).unwrap().no_data, 2);
}

#[test]
fn a_leading_byte_order_mark_is_skipped() {
    let t = format!("\u{feff}{CORNER}");
    assert_eq!(parse_ascii_grid(&t, 1).unwrap(), parse_ascii_grid(CORNER, 1).unwrap());
}
