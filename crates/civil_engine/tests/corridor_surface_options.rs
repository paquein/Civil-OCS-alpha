// SPDX-License-Identifier: LGPL-2.1-or-later
//! WS13: Civil 3D's corridor surface settings on `RD_CORRIDORSURF`, the
//! outer boundary from a code pair and the overhang correction.
//!
//! Not in Road, so the values are worked by hand. Sections are built
//! straight from placed points: at station `n` (northing) a point at offset
//! `x` (easting) and height `y` is at (north `n`, east `x`, elevation
//! 100 + `y`).
//!
//! The overhang fixture is a curb over a gutter: the gutter runs from 0 to
//! 5 m at height 0, a vertical face rises at 5 m to 0.15 m, and the curb top
//! runs back to 4.8 m. Over the last 0.2 m the top sheet (0.15) lies over
//! the bottom sheet (0). Top correction keeps the curb top; bottom
//! correction keeps the gutter.

use civil_engine::corridor::{
    code_surface, code_surface_with, CorridorBoundary, CorridorSection, CorridorSurfaceOptions, OverhangCorrection, Placed, OVERHANG_NUDGE, TOP_CODE,
};
use civil_engine::surface::{Definition, Tin};
use civil_engine::Point;

/// A section at `station` on grade 100 m, with points (name, offset,
/// height), links (from, to, code) by point index and their below flags.
fn section(station: f64, pts: &[(&str, f64, f64)], links: &[(usize, usize, &str)], below: &[bool]) -> CorridorSection {
    let placed = Placed { rme: Vec::new(), missed: Vec::new(), also: Vec::new(), link_more_codes: Vec::new(),
        points: pts.iter().map(|&(n, x, y)| (n.to_owned(), x, y)).collect(),
        links: links.iter().map(|&(a, b, _)| (a, b)).collect(),
        link_codes: links.iter().map(|&(_, _, c)| Some(c.to_owned())).collect(),
        below: below.to_vec(),
        sides: [None, None],
        shapes: Vec::new(),
        shape_info: Vec::new(),
    };
    let world = pts.iter().map(|&(_, x, y)| (Point::new(station, x), 100.0 + y)).collect();
    CorridorSection { station, grade: 100.0, placed, world, gap_before: false }
}

/// The curb-over-gutter sections at stations 0, 10 and 20 (see the file
/// comment): Origin (0, 0), G (5, 0), CTF (5, 0.15), CTB (4.8, 0.15); the
/// vertical G–CTF link has no plan width.
fn overhang_sections() -> Vec<CorridorSection> {
    let pts = [("Origin", 0.0, 0.0), ("G", 5.0, 0.0), ("CTF", 5.0, 0.15), ("CTB", 4.8, 0.15)];
    let links = [(0, 1, "TOP"), (1, 2, "TOP"), (2, 3, "TOP")];
    [0.0, 10.0, 20.0].iter().map(|&s| section(s, &pts, &links, &[false; 4])).collect()
}

fn opts(overhang: Option<OverhangCorrection>, boundary: Option<CorridorBoundary>) -> CorridorSurfaceOptions {
    CorridorSurfaceOptions { boundary, overhang }
}

/// The plan area of a triangle (twice, in m²): a triangle that folds on
/// itself has none.
fn plan_area(tin: &Tin, t: &[u32; 3]) -> f64 {
    let ([n0, e0, _], [n1, e1, _], [n2, e2, _]) = (tin.vertices[t[0] as usize], tin.vertices[t[1] as usize], tin.vertices[t[2] as usize]);
    ((n1 - n0) * (e2 - e0) - (n2 - n0) * (e1 - e0)).abs()
}

#[test]
fn no_correction_is_the_surface_as_before() {
    let secs = overhang_sections();
    let plain = code_surface(&secs, TOP_CODE).expect("the uncorrected surface builds");
    let same = code_surface_with(&secs, TOP_CODE, &CorridorSurfaceOptions::default()).expect("the default builds");
    assert_eq!(plain.vertices, same.vertices);
    assert_eq!(plain.triangles, same.triangles);
    // Today's surface keeps the curb top's feature line at 4.8 m and 100.15
    // (the vertical face's own top point at 5 m shares the gutter's plan
    // position, so the TIN has one elevation there: the gutter's).
    assert!(plain.vertices.iter().any(|v| (v[1] - 4.8).abs() < 1e-9 && (v[2] - 100.15).abs() < 1e-9), "{:?}", plain.vertices);
}

#[test]
fn top_correction_keeps_the_top_sheet() {
    let secs = overhang_sections();
    let top = code_surface_with(&secs, TOP_CODE, &opts(Some(OverhangCorrection::Top), None)).expect("the corrected surface builds");
    // Over the overhang (4.8 to 5 m) the surface is the curb top, 0.15 m
    // above grade; before it, the gutter at grade.
    for e in [4.85, 4.9, 4.999] {
        let z = top.elevation_at(Point::new(10.0, e)).unwrap_or_else(|| panic!("no surface at {e}"));
        assert!((z - 100.15).abs() < 1e-9, "easting {e}: {z}");
    }
    for e in [0.1, 2.5, 4.5, 4.79] {
        let z = top.elevation_at(Point::new(10.0, e)).unwrap();
        assert!((z - 100.0).abs() < 1e-9, "easting {e}: {z}");
    }
    // The jump from the gutter to the curb top is 2 mm wide in plan, so the
    // two sheets do not share a plan point.
    let nudged = top
        .vertices
        .iter()
        .any(|v| (v[1] - (4.8 + OVERHANG_NUDGE)).abs() < 1e-9 && (v[2] - 100.15).abs() < 1e-9);
    assert!(nudged, "{:?}", top.vertices);
    // No triangle is degenerate in plan: nothing folds or crosses.
    for t in &top.triangles {
        assert!(plan_area(&top, t) > 1e-12, "zero-area triangle {t:?}");
    }
}

#[test]
fn bottom_correction_keeps_the_bottom_sheet() {
    let secs = overhang_sections();
    let bottom = code_surface_with(&secs, TOP_CODE, &opts(Some(OverhangCorrection::Bottom), None)).expect("the corrected surface builds");
    // Over the overhang the surface is the gutter, at grade; the curb top
    // is dropped everywhere.
    for e in [0.1, 2.5, 4.5, 4.85, 4.9, 4.999] {
        let z = bottom.elevation_at(Point::new(10.0, e)).unwrap();
        assert!((z - 100.0).abs() < 1e-9, "easting {e}: {z}");
    }
    assert!(!bottom.vertices.iter().any(|v| (v[2] - 100.15).abs() < 1e-9), "{:?}", bottom.vertices);
    for t in &bottom.triangles {
        assert!(plan_area(&bottom, t) > 1e-12, "zero-area triangle {t:?}");
    }
}

/// Two links that cross in plan: a crossing is a split too, so the top
/// envelope dips to the crossing and rises again (a bottom envelope the
/// other way). Points A (0, 0), B (4, 1), C (4, 0), D (0, 1); links A–B and
/// C–D meet at (2, 0.5).
#[test]
fn crossing_links_split_at_their_crossing() {    let pts = [("A", 0.0, 0.0), ("B", 4.0, 1.0), ("C", 4.0, 0.0), ("D", 0.0, 1.0)];
    let links = [(0, 1, "TOP"), (2, 3, "TOP")];
    let secs: Vec<CorridorSection> = [0.0, 10.0, 20.0].iter().map(|&s| section(s, &pts, &links, &[false; 4])).collect();
    let top = code_surface_with(&secs, TOP_CODE, &opts(Some(OverhangCorrection::Top), None)).unwrap();
    let at = |e: f64| top.elevation_at(Point::new(10.0, e)).expect("on the surface");
    for (e, want) in [(0.0, 101.0), (1.0, 100.75), (2.0, 100.5), (3.0, 100.75), (4.0, 101.0)] {
        assert!((at(e) - want).abs() < 1e-9, "top at {e}: {}", at(e));
    }
    let bottom = code_surface_with(&secs, TOP_CODE, &opts(Some(OverhangCorrection::Bottom), None)).unwrap();
    let at = |e: f64| bottom.elevation_at(Point::new(10.0, e)).expect("on the surface");
    for (e, want) in [(0.0, 100.0), (1.0, 100.25), (2.0, 100.5), (3.0, 100.25), (4.0, 100.0)] {
        assert!((at(e) - want).abs() < 1e-9, "bottom at {e}: {}", at(e));
    }
}

/// The curb of [`overhang_sections`] with its face moving in 0.1 m steps
/// between sections (5.0, 4.9, 4.8 m): the sheet lines are not parallel, so
/// without breaklines a triangle could cut from the gutter of one section to
/// the curb top of the next. The sheet's breaklines keep the surface on the
/// curb between them: at station 5 the face is at 4.95 m, the curb top runs
/// back to 4.75 m at 100.15 m, and 4.85 m mid-curb is 100.15 m.
#[test]
fn a_curb_that_moves_between_sections_keeps_its_face() {
    let secs: Vec<CorridorSection> = [5.0, 4.9, 4.8]
        .iter()
        .enumerate()
        .map(|(k, &f)| {
            let pts = [("Origin", 0.0, 0.0), ("G", f, 0.0), ("CTF", f, 0.15), ("CTB", f - 0.2, 0.15)];
            section(k as f64 * 10.0, &pts, &[(0, 1, "TOP"), (1, 2, "TOP"), (2, 3, "TOP")], &[false; 4])
        })
        .collect();
    let top = code_surface_with(&secs, TOP_CODE, &opts(Some(OverhangCorrection::Top), None)).expect("the corrected surface builds");
    let at = |n: f64, e: f64| top.elevation_at(Point::new(n, e)).expect("on the surface");
    // Mid-curb and the curb top either side of it are the top sheet.
    for e in [4.8, 4.85, 4.9] {
        assert!((at(5.0, e) - 100.15).abs() < 1e-9, "station 5, easting {e}: {}", at(5.0, e));
    }
    // The gutter stays at grade up to the face.
    for e in [0.0, 2.5, 4.7] {
        assert!((at(5.0, e) - 100.0).abs() < 1e-9, "station 5, easting {e}: {}", at(5.0, e));
    }
    // The same at the second step, where the face is at 4.85 m.
    for e in [4.7, 4.75, 4.8] {
        assert!((at(15.0, e) - 100.15).abs() < 1e-9, "station 15, easting {e}: {}", at(15.0, e));
    }
    for e in [2.5, 4.6] {
        assert!((at(15.0, e) - 100.0).abs() < 1e-9, "station 15, easting {e}: {}", at(15.0, e));
    }
    // Every triangle still has plan area.
    for t in &top.triangles {
        assert!(plan_area(&top, t) > 1e-12, "zero-area triangle {t:?}");
    }
}

/// The boundary fixture: the top runs to the outer points at ±5 m, with/// points every metre; the INNER code marks the lane edges at ±3 m, so a
/// boundary on INNER clips the shoulders (Civil 3D's Add Automatically
/// <code>). Triangles are one metre wide, so none straddles the boundary.
fn boundary_sections() -> Vec<CorridorSection> {
    let pts = [("Origin", 0.0, 0.0), ("A_L", -5.0, 0.0), ("M_L", -4.0, 0.0), ("E_L", -3.0, 0.0), ("A_R", 5.0, 0.0), ("M_R", 4.0, 0.0), ("E_R", 3.0, 0.0)];
    let links = [(0, 1, "TOP"), (1, 2, "TOP"), (2, 3, "TOP"), (0, 6, "TOP"), (6, 5, "TOP"), (5, 4, "TOP"), (3, 6, "INNER")];
    [0.0, 10.0, 20.0].iter().map(|&s| section(s, &pts, &links, &[false; 7])).collect()
}

#[test]
fn a_boundary_code_clips_to_its_points() {
    let secs = boundary_sections();
    let open = code_surface_with(&secs, TOP_CODE, &CorridorSurfaceOptions::default()).expect("no boundary builds");
    // The surface runs to the outer points: 4.5 m out is on it.
    for e in [-4.5, 4.5] {
        assert!(open.elevation_at(Point::new(10.0, e)).is_some(), "no boundary, easting {e}");
    }
    // One code on both sides: the boundary follows INNER's outermost
    // points, ±3 m, so the shoulders are outside it.
    let both = CorridorBoundary { left: "INNER".into(), right: "INNER".into() };
    let clipped = code_surface_with(&secs, TOP_CODE, &opts(None, Some(both))).expect("a boundary builds");
    for e in [-4.5, 4.5] {
        assert!(clipped.elevation_at(Point::new(10.0, e)).is_none(), "clipped, easting {e}");
    }
    for e in [-2.5, 0.0, 2.5] {
        assert!(clipped.elevation_at(Point::new(10.0, e)).is_some(), "inside, easting {e}");
    }
    // A left,right pair: the left boundary stays on TOP's outer point
    // (-5 m) and the right follows INNER (3 m).
    let pair = CorridorBoundary { left: "TOP".into(), right: "INNER".into() };
    let lopsided = code_surface_with(&secs, TOP_CODE, &opts(None, Some(pair))).expect("a code pair builds");
    assert!(lopsided.elevation_at(Point::new(10.0, -4.5)).is_some(), "left stays open");
    assert!(lopsided.elevation_at(Point::new(10.0, 4.5)).is_none(), "right is clipped");
}

#[test]
fn a_boundary_code_must_be_a_link_code() {
    let secs = boundary_sections();
    let missing = CorridorBoundary { left: "TOP".into(), right: "EDGE".into() };
    let e = code_surface_with(&secs, TOP_CODE, &opts(None, Some(missing))).unwrap_err();
    assert!(e.0.contains("no link code 'EDGE' for a boundary") && e.0.contains("TOP, INNER"), "{e}");
}

/// The options are stored with the surface definition (kept through a
/// rebuild) and old files, with neither field, still load as the top.
#[test]
fn the_options_round_trip_and_old_files_still_load() {
    let d = Definition::Corridor {
        corridor: "C".into(),
        code: Some("DATUM".into()),
        boundary: Some(CorridorBoundary { left: "EOP_L".into(), right: "EOP_R".into() }),
        overhang: Some(OverhangCorrection::Bottom),
    };
    let text = serde_json::to_string(&d).unwrap();
    let back: Definition = serde_json::from_str(&text).unwrap();
    assert_eq!(back, d);
    let old: Definition = serde_json::from_str(r#"{"type":"Corridor","corridor":"C1"}"#).unwrap();
    assert_eq!(old, Definition::Corridor { corridor: "C1".into(), code: None, boundary: None, overhang: None });
    assert_eq!(serde_json::to_string(&old).unwrap(), r#"{"type":"Corridor","corridor":"C1"}"#);
    // The options alone still write without the fields they do not use.
    let plain = Definition::Corridor { corridor: "C1".into(), code: None, boundary: None, overhang: Some(OverhangCorrection::Top) };
    let text = serde_json::to_string(&plain).unwrap();
    assert!(text.contains(r#""overhang":"top""#) && !text.contains("boundary"), "{text}");
}

/// With overhang correction a section's line is one sheet over each offset;
/// a corridor whose links are all vertical has no plan width and no surface.
#[test]
fn a_corridor_with_no_plan_width_is_refused() {
    let pts = [("Origin", 0.0, 0.0), ("U", 0.0, 1.0)];
    let secs: Vec<CorridorSection> = [0.0, 10.0].iter().map(|&s| section(s, &pts, &[(0, 1, "TOP")], &[false; 2])).collect();
    let e = code_surface_with(&secs, TOP_CODE, &opts(Some(OverhangCorrection::Top), None)).unwrap_err();
    assert!(e.0.contains("too few points"), "{e}");
}

/// B1 (workflow review): the Riverside corridor's first section, a skew
/// straight line of five points, triangulated into zero-width slivers along
/// it (float rounding puts the points a hair off the line), and
/// `RD_SURFSTATS` reported a max slope of 1.6e14 %. The world coordinates
/// below are that section's, read from the project; the next section is the
/// same line 10 m up the alignment.
fn skew_end_sections() -> Vec<CorridorSection> {
    let first = [
        ("DL", -6.4, [5143.91708258134, 10031.968002694271, 127.06667479292541]),
        ("E2", -5.0, [5145.242777407228, 10031.539101427074, 126.37]),
        ("E1", -3.5, [5146.66994418506, 10031.077370998952, 126.43]),
        ("C", 0.0, [5150.0, 10030.0, 126.5]),
        ("R1", 3.5, [5153.33005581494, 10028.922629001048, 126.43]),
    ];
    let step = [3.078202854147, 9.514445185545, 0.2777777777777];
    let links: Vec<(usize, usize, &str)> = (0..first.len() - 1).map(|i| (i, i + 1, "TOP")).collect();
    (0..2)
        .map(|k| {
            let k = k as f64;
            let pts: Vec<(&str, f64, f64)> = first.iter().map(|&(n, x, w)| (n, x, w[2] + k * step[2] - 100.0)).collect();
            let mut s = section(k * 10.0, &pts, &links, &[false; 5]);
            s.world = first.iter().map(|&(_, _, w)| (Point::new(w[0] + k * step[0], w[1] + k * step[1]), w[2] + k * step[2])).collect();
            s
        })
        .collect()
}

#[test]
fn a_straight_end_section_makes_no_sliver_triangles() {
    use civil_engine::surface::plan_degenerate;
    let secs = skew_end_sections();
    // The cause: the triangulator alone makes slivers along the line.
    let pts: Vec<(Point, f64)> = secs.iter().flat_map(|s| s.world.iter().copied()).collect();
    let (raw, _) = Tin::build(&pts, &[], f64::INFINITY, 180.0).unwrap();
    let slivers = raw.triangles.iter().filter(|t| {
        let [a, b, c] = t.map(|i| raw.vertices[i as usize]);
        plan_degenerate(a, b, c)
    });
    assert!(slivers.count() > 0, "the fixture no longer shows the slivers");
    let width = pts[0].0.distance(pts[4].0);
    for o in [None, Some(OverhangCorrection::Top)] {
        let tin = code_surface_with(&secs, TOP_CODE, &opts(o, None)).expect("the surface builds");
        for t in &tin.triangles {
            let [a, b, c] = t.map(|i| tin.vertices[i as usize]);
            assert!(!plan_degenerate(a, b, c), "{o:?}: sliver {a:?} {b:?} {c:?}");
        }
        let st = tin.statistics().unwrap();
        assert!(st.max_slope < 100.0, "{o:?}: max slope {}", st.max_slope);
        // Every point is still on a triangle: the slivers only had zero width.
        assert_eq!(tin.vertices.len(), 10, "{o:?}");
        assert!((st.area_2d - width * 10.0).abs() < 0.01, "{o:?}: {} vs {}", st.area_2d, width * 10.0);
    }
}

/// The slivers as the old build left them in `Main Top.json`: statistics,
/// slope analysis, slope arrows (no azimuth) and `drop_slivers` all leave
/// them out.
#[test]
fn stored_slivers_are_left_out_of_slopes() {
    use civil_engine::surface::{plan_degenerate, triangle_values, Analysis, AnalysisKind};
    let v = vec![
        [5150.0, 10030.0, 126.5],
        [5153.33005581494, 10028.922629001048, 126.43],
        [5145.242777407228, 10031.539101427074, 126.37],
        [5146.66994418506, 10031.077370998952, 126.43],
        [5143.91708258134, 10031.968002694271, 127.06667479292541],
        [5153.078202854147, 10039.514445185545, 126.77777777777777],
    ];
    let mut tin = Tin { vertices: v, triangles: vec![[2, 3, 4], [0, 4, 3], [1, 4, 0], [0, 1, 5]] };
    for t in &tin.triangles[..3] {
        let [a, b, c] = t.map(|i| tin.vertices[i as usize]);
        assert!(plan_degenerate(a, b, c));
        assert_eq!(triangle_values(a, b, c).1, f64::INFINITY);
        assert!(triangle_values(a, b, c).2.is_none(), "no slope arrow");
    }
    let st = tin.statistics().unwrap();
    let [a, b, c] = [0, 1, 5].map(|i| tin.vertices[i]);
    let real = triangle_values(a, b, c).1;
    assert!(real.is_finite() && (st.max_slope - real).abs() < 1e-9 && (st.min_slope - real).abs() < 1e-9, "{st:?}");
    let (idx, bounds) = tin.analysis(&Analysis { kind: AnalysisKind::Slope, ranges: 4, breaks: None, cut_fill_colors: Default::default() });
    assert!(idx[..3].iter().all(|i| i.is_none()) && idx[3].is_some(), "{idx:?}");
    assert!(bounds.iter().all(|&(lo, hi)| lo.is_finite() && hi.is_finite()), "{bounds:?}");
    assert_eq!(tin.drop_slivers(), 3);
    assert_eq!((tin.triangles.len(), tin.vertices.len()), (1, 3));
}
