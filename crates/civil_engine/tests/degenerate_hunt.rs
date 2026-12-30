// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunt 51: no panic on empty or degenerate data.
//!
//! A panic in the plugin kills it, and every later command is "Unknown".
//! Each case feeds the engine an empty list, one point, a zero-length
//! element, an empty surface or an empty assembly, and fails when it
//! panics. An error with a message is fine; a panic is not.

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::corridor::{self, Assembly, CorridorData, Targets};
use civil_engine::grading::{self, Criteria};
use civil_engine::profile::{Profile, Pvi};
use civil_engine::surface::Tin;
use civil_engine::Point;
use std::panic::{catch_unwind, AssertUnwindSafe};

fn pi(n: f64, e: f64) -> Pi {
    Pi::new(Point::new(n, e), None)
}

fn alignment_of(pis: &[Pi]) -> Option<Alignment> {
    let data = AlignmentData { name: Some("A".into()), coord_geom: from_pis(pis).ok()?, ..Default::default() };
    Alignment::new(&data).ok()
}

/// Run `f`; collect the case name when it panics.
fn check(failed: &mut Vec<String>, name: &str, f: impl FnOnce()) {
    eprintln!("case: {name}");
    if catch_unwind(AssertUnwindSafe(f)).is_err() {
        failed.push(name.to_string());
    }
}

fn alignments() -> Vec<(&'static str, Option<Alignment>)> {
    let empty = Alignment::new(&AlignmentData { name: Some("A".into()), ..Default::default() }).ok();
    vec![
        ("empty alignment", empty),
        ("no PIs", alignment_of(&[])),
        ("one PI", alignment_of(&[pi(0.0, 0.0)])),
        ("two equal PIs", alignment_of(&[pi(0.0, 0.0), pi(0.0, 0.0)])),
        ("two PIs", alignment_of(&[pi(0.0, 0.0), pi(0.0, 100.0)])),
    ]
}

fn pvi_lists() -> Vec<(&'static str, Vec<Pvi>)> {
    vec![
        ("no PVIs", vec![]),
        ("one PVI", vec![Pvi::new(0.0, 10.0)]),
        ("two equal PVIs", vec![Pvi::new(0.0, 10.0), Pvi::new(0.0, 10.0)]),
        ("two PVIs", vec![Pvi::new(0.0, 10.0), Pvi::new(100.0, 12.0)]),
    ]
}

fn tins() -> Vec<(&'static str, Option<Tin>)> {
    let pts = |v: &[(f64, f64, f64)]| Tin::build(&v.iter().map(|&(n, e, z)| (Point::new(n, e), z)).collect::<Vec<_>>(), &[], 0.0, 0.0).ok().map(|t| t.0);
    vec![
        ("no points", pts(&[])),
        ("one point", pts(&[(0.0, 0.0, 1.0)])),
        ("two points", pts(&[(0.0, 0.0, 1.0), (10.0, 0.0, 2.0)])),
        ("collinear points", pts(&[(0.0, 0.0, 1.0), (10.0, 0.0, 2.0), (20.0, 0.0, 3.0)])),
        ("one triangle", pts(&[(0.0, 0.0, 1.0), (10.0, 0.0, 2.0), (0.0, 10.0, 3.0)])),
        ("default tin", Some(Tin::default())),
    ]
}

#[test]
fn the_engine_does_not_panic_on_degenerate_input() {
    let mut failed = Vec::new();

    // Alignments.
    for (name, a) in alignments() {
        let Some(a) = a else {
            eprintln!("no alignment: {name}");
            continue;
        };
        check(&mut failed, &format!("view::element_rows, {name}"), || {
            civil_engine::view::element_rows(&a);
        });
        check(&mut failed, &format!("view::element_strokes, {name}"), || {
            civil_engine::view::element_strokes(&a);
        });
        check(&mut failed, &format!("view::plan_labels, {name}"), || {
            civil_engine::view::plan_labels(&a);
        });
        check(&mut failed, &format!("rail_cant::calculate, {name}"), || {
            civil_engine::rail_cant::calculate(&a, &Default::default());
        });
        check(&mut failed, &format!("superelevation::calculate, {name}"), || {
            civil_engine::superelevation::calculate(&a, &Default::default());
        });
        check(&mut failed, &format!("balance::alignment_curve_info, {name}"), || {
            civil_engine::balance::alignment_curve_info(&a);
        });
        check(&mut failed, &format!("pi_table::unchanged, {name}"), || {
            civil_engine::pi_table::unchanged(&a, &[]);
        });
        for (pname, pvis) in pvi_lists() {
            let Ok(p) = Profile::new(&pvis) else {
                eprintln!("no profile: {pname}");
                continue;
            };
            let case = format!("{name} with {pname}");
            check(&mut failed, &format!("sight::sight_distances, {case}"), || {
                let _ = civil_engine::sight::sight_distances(&a, &p, None, &Default::default());
            });
            check(&mut failed, &format!("superimpose, {case}"), || {
                let _ = civil_engine::superimpose::superimpose(&a, &p, &a, 10.0);
            });
            check(&mut failed, &format!("corridor::build with an empty assembly, {case}"), || {
                let asm = Assembly { name: "Empty".into(), components: vec![] };
                let d = CorridorData {
                    name: "C".into(),
                    alignment: "A".into(),
                    profile: "P".into(),
                    assembly: "Empty".into(),
                    surface: None,
                    start: None,
                    end: None,
                    frequency: 10.0,
                    ..serde_json::from_str::<CorridorData>(r#"{"name":"C","alignment":"A","profile":"P","assembly":"Empty","frequency":10.0}"#).unwrap()
                };
                let t = Targets { width: vec![], elevation: vec![], superelevation: None };
                let _ = corridor::build(&a, &p, &[asm], &d, None, &t);
            });
        }
    }

    // Profiles.
    for (name, pvis) in pvi_lists() {
        check(&mut failed, &format!("Profile::new, {name}"), || {
            if let Ok(p) = Profile::new(&pvis) {
                p.polylines(1.0);
            }
        });
        check(&mut failed, &format!("profile::pvi_report, {name}"), || {
            let _ = civil_engine::profile::pvi_report(&pvis);
        });
        check(&mut failed, &format!("profile_edit::*, {name}"), || {
            use civil_engine::profile_edit as e;
            let _ = e::nearest(&pvis, 5.0);
            let _ = e::insert(&pvis, 5.0, 11.0);
            let _ = e::delete(&pvis, 0);
            let _ = e::delete(&pvis, 5);
            let _ = e::move_to(&pvis, 0, 1.0, 1.0);
            let _ = e::move_to(&pvis, 5, 1.0, 1.0);
            let _ = e::set_curve(&pvis, 0, None);
            let _ = e::set_curve(&pvis, 5, None);
            let _ = e::cut(&pvis, None, None);
            let _ = e::cut(&pvis, Some(1.0), Some(2.0));
            let _ = e::raise(&pvis, 1.0, None, None);
            let _ = e::offset_pvis(&pvis, 1.0);
        });
    }

    // Surfaces.
    for (name, t) in tins() {
        let Some(t) = t else {
            eprintln!("no tin: {name}");
            continue;
        };
        let ground = |p: Point| -> Option<f64> { civil_engine::surface::TinIndex::new(&t).elevation_at(p) };
        check(&mut failed, &format!("TinIndex, {name}"), || {
            let i = civil_engine::surface::TinIndex::new(&t);
            let _ = i.elevation_at(Point::new(1.0, 1.0));
        });
        check(&mut failed, &format!("tin_volume, {name}"), || {
            let _ = civil_engine::surface::tin_volume(&t, &t);
        });
        check(&mut failed, &format!("grid_volume, {name}"), || {
            let _ = civil_engine::surface::grid_volume(&t, &t, 5.0);
        });
        for (fname, fp) in [
            ("no footprint", vec![]),
            ("one point", vec![[0.0, 0.0, 1.0]]),
            ("two points", vec![[0.0, 0.0, 1.0], [10.0, 0.0, 1.0]]),
            ("three equal points", vec![[0.0, 0.0, 1.0]; 3]),
            ("a triangle", vec![[0.0, 0.0, 1.0], [10.0, 0.0, 1.0], [0.0, 10.0, 1.0]]),
        ] {
            let c = Criteria::default();
            check(&mut failed, &format!("grading::build_with, {name}, {fname}"), || {
                let _ = grading::build_with(&fp, &c, &ground);
            });
            check(&mut failed, &format!("grading::balance, {name}, {fname}"), || {
                let _ = grading::balance(&fp, &c, &t, 1.0, 10.0);
            });
            check(&mut failed, &format!("grading::offset_footprint, {fname}"), || {
                let _ = grading::offset_footprint(&fp, 1.0);
            });
        }
    }

    assert!(failed.is_empty(), "panics:\n{}", failed.join("\n"));
}

fn tri() -> Tin {
    Tin { vertices: vec![[0.0, 0.0, 1.0], [10.0, 0.0, 2.0], [0.0, 10.0, 3.0]], triangles: vec![[0, 1, 2]] }
}

/// Vertices but no triangles, as a surface of loose points loads.
fn loose() -> Tin {
    Tin { vertices: tri().vertices, triangles: vec![] }
}

#[test]
fn surface_operations_do_not_panic_on_empty_or_tiny_surfaces() {
    use civil_engine::surface::*;
    let mut failed = Vec::new();
    let p0 = Point::new(1.0, 1.0);
    let polys: Vec<(&str, Vec<Point>)> = vec![
        ("empty polygon", vec![]),
        ("one-point polygon", vec![p0]),
        ("two-point polygon", vec![p0, Point::new(5.0, 5.0)]),
        ("repeated polygon", vec![p0, p0, p0]),
        ("polygon", vec![Point::new(-1.0, -1.0), Point::new(20.0, -1.0), Point::new(20.0, 20.0), Point::new(-1.0, 20.0)]),
    ];
    for (tname, t0) in [("default tin", Tin::default()), ("loose points", loose()), ("one triangle", tri())] {
        let n = |what: &str| format!("{what}, {tname}");
        check(&mut failed, &n("slope_at"), || {
            t0.slope_at(p0);
        });
        check(&mut failed, &n("grade_between"), || {
            t0.grade_between(p0, p0);
            t0.grade_between(p0, Point::new(5.0, 5.0));
        });
        check(&mut failed, &n("statistics, z_range, boundary, area, border_loops"), || {
            t0.statistics();
            t0.z_range();
            t0.contours_at(1.5);
            t0.boundary();
            t0.area();
            t0.border_loops();
            t0.flat_count();
        });
        check(&mut failed, &n("nearest_vertex"), || {
            t0.nearest_vertex(p0);
        });
        check(&mut failed, &n("analysis"), || {
            for kind in [AnalysisKind::Elevation, AnalysisKind::Slope, AnalysisKind::Direction] {
                for r in [1, 2, 5] {
                    let a = Analysis::equal(kind, r);
                    t0.analysis(&a);
                    t0.analysis_areas(&a);
                    t0.analysis_pieces(&a);
                }
            }
        });
        check(&mut failed, &n("watersheds"), || {
            let w = t0.watersheds();
            t0.clone().watersheds();
            let _ = w.divides(&t0);
            let _ = w.flat_outline(&t0, 0);
        });
        check(&mut failed, &n("contour_levels"), || {
            let _ = contour_levels(&t0, &Default::default());
        });
        check(&mut failed, &n("water_drop, catchment"), || {
            let _ = water_drop(&t0, p0);
            let _ = catchment(&t0, p0);
        });
        check(&mut failed, &n("NaturalNeighbour"), || {
            if let Ok(nn) = NaturalNeighbour::new(&t0) {
                nn.z(p0);
            }
        });
        check(&mut failed, &n("TinIndex, sample_alignment, drape"), || {
            let _ = TinIndex::new(&t0).elevation_at(p0);
            let _ = drape_points(&t0, &[p0]);
            let _ = drape_points(&t0, &[]);
        });
        check(&mut failed, &n("bounded"), || {
            for (_, poly) in &polys {
                bounded(&t0, poly);
            }
        });
        check(&mut failed, &n("volumes"), || {
            let _ = tin_volume(&t0, &tri());
            let _ = tin_volume(&tri(), &t0);
            let _ = grid_volume(&t0, &tri(), 1.0);
            let _ = grid_volume(&tri(), &t0, 1.0);
            let _ = grid_volume_within(&tri(), &tri(), 1.0, Some(&[]));
            let _ = grid_volume_within(&tri(), &tri(), 1.0, Some(&[p0]));
        });
        for (pname, poly) in &polys {
            let m = |what: &str| format!("{what}, {tname}, {pname}");
            check(&mut failed, &m("delete_in_polygon, clip, cut_along, delete_lines_in_polygon"), || {
                let _ = t0.clone().delete_in_polygon(poly);
                t0.clone().clip(poly);
                t0.clone().clip_many(&[poly.clone()]);
                t0.clone().cut_along(poly);
                t0.clone().cut_along_open(poly);
                let _ = t0.clone().delete_lines_in_polygon(poly);
            });
            check(&mut failed, &m("simplify, smooth, set_elev, paste"), || {
                let _ = t0.clone().simplify(0.1, None, Some(poly), &[]);
                let _ = t0.clone().simplify(0.1, None, None, &[poly.clone()]);
                let _ = t0.clone().smooth(2, 0.5);
                let _ = t0.clone().set_elev(p0, 5.0);
                let _ = t0.clone().paste(&tri());
                let mut base = tri();
                let _ = base.paste(&t0);
            });
            check(&mut failed, &m("smooth_natural, minimize_flat, add_line"), || {
                let _ = t0.clone().smooth_natural(SmoothMethod::Centroids, Some(poly), &[]);
                let _ = t0.clone().smooth_natural(SmoothMethod::Grid { dx: 2.0, dy: 2.0 }, Some(poly), &[]);
                let _ = t0.clone().minimize_flat(FlatOptions { fill_gaps: Some(1.0), swap_edges: true, flat_tris: true, flat_edges: true }, &[poly.clone()], &[]);
                let _ = t0.clone().add_line(p0, p0, &[poly.clone()]);
                let _ = t0.clone().add_line(p0, Point::new(5.0, 5.0), &[poly.clone()]);
            });
            check(&mut failed, &m("Boundary::new"), || {
                if let Ok(b) = Boundary::new("B", BoundaryKind::Outer, false, poly) {
                    b.contains(p0);
                    b.area();
                    let _ = t0.clone().apply_boundaries(&[b]);
                }
            });
        }
    }
    for line in [vec![], vec![[0.0, 0.0, 0.0]], vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]], vec![[0.0, 0.0, 0.0]; 3]] {
        let name = format!("line of {}", line.len());
        check(&mut failed, &format!("weed, supplement, wall_lines, proximity_line, {name}"), || {
            weed(&line, 1.0, 5.0);
            supplement(&line, 1.0);
            supplement(&line, 0.0);
            let _ = wall_lines(&line, 2.0, Side::Left);
            let _ = proximity_line(&line, &[]);
            let _ = proximity_line(&line, &[(Point::new(0.0, 0.0), 1.0)]);
        });
    }
    assert!(failed.is_empty(), "panics:\n{}", failed.join("\n"));
}

#[test]
fn renumbering_by_an_enormous_offset_is_refused_not_an_overflow() {
    use civil_engine::points::{CogoPoint, PointStore};
    let mut store = PointStore::default();
    let p: CogoPoint = serde_json::from_str(r#"{"number":3,"northing":1,"easting":2}"#).unwrap();
    store.points.push(p);
    for offset in [i64::MAX, i64::MIN, i64::MAX - 1] {
        let e = store.renumber(&[3], offset).unwrap_err().to_string();
        assert!(e.contains("Point 3") && e.contains("not a valid point number"), "{e}");
    }
    assert_eq!(store.points[0].number, 3);
}

#[test]
fn list_functions_do_not_panic_on_empty_input() {
    use civil_engine::profile_designer::{design_profile, find_anchors, moving_average, DesignParams, GroundPoint};
    let mut failed = Vec::new();
    let g = |s: f64, z: f64| GroundPoint { station: s, elevation: z };
    for (name, ground) in [
        ("no ground", vec![]),
        ("one ground point", vec![g(0.0, 1.0)]),
        ("two ground points", vec![g(0.0, 1.0), g(10.0, 2.0)]),
        ("one station twice", vec![g(5.0, 1.0), g(5.0, 2.0), g(5.0, 1.5)]),
        ("flat ground", vec![g(0.0, 1.0), g(10.0, 1.0), g(20.0, 1.0), g(30.0, 1.0)]),
    ] {
        let params = DesignParams::default();
        check(&mut failed, &format!("profile designer, {name}"), || {
            moving_average(&ground, 20.0);
            moving_average(&ground, 0.0);
            find_anchors(&ground, &params);
            let _ = design_profile(&ground, &params, &[]);
            let _ = design_profile(&ground, &params, &[5.0]);
        });
    }
    check(&mut failed, "corridor and section lists", || {
        let _ = corridor::quantities(&[]);
        let _ = corridor::feature_lines(&[]);
        let _ = corridor::feature_line_runs(&[]);
        let _ = corridor::link_codes(&[]);
        let _ = corridor::code_surface(&[], "TOP");
        let _ = corridor::code_surfaces(&[]);
        let _ = corridor::surface(&[]);
        let _ = corridor::corridor_points(&[], None, None, None);
        let _ = corridor::polygon_area(&[]);
        let _ = civil_engine::section::average_end_area(&[]);
        let _ = civil_engine::section::average_end_area(&[(0.0, 1.0, 1.0)]);
        let _ = civil_engine::section::sections(&[], &[]);
        let _ = civil_engine::section::elevation_at(&[], 0.0);
        let _ = civil_engine::section::elevation_at(&[vec![]], 0.0);
        let _ = civil_engine::section::area_between(&[], &[]);
        let _ = civil_engine::section::area_between(&[vec![]], &[vec![(0.0, 1.0)]]);
        let _ = civil_engine::drainage::section_cuts(&[]);
        let _ = civil_engine::rail_cant::cant_at(&[], 0.0);
        let _ = civil_engine::balance::balance(&[], &Default::default());
        let _ = civil_engine::balance::balance_and_fix(&[], &Default::default());
        let _ = civil_engine::superelevation::cross_slopes(&[], &Default::default(), 0.0);
        let _ = civil_engine::pi_table::rows(&[]);
        let _ = civil_engine::pi_table::from_rows(&[]);
        let _ = civil_engine::pi_table::from_rows(&[vec![]]);
        let _ = civil_engine::pi_table::from_rows(&[vec![String::new()]]);
        let _ = civil_engine::pi_table::same(&[], &[]);
        let _ = civil_engine::profile_layout::pvis_from_chain(&[]);
    });
    check(&mut failed, "points lists", || {
        use civil_engine::points::*;
        let _ = parse_range("");
        let _ = parse_range("-");
        let _ = parse_range("5-");
        let _ = parse_range("1-0");
        let _ = parse_range(",,");
        let _ = describe_numbers(&[]);
        let mut s = PointStore::default();
        let _ = s.renumber(&[], 1);
        let _ = s.edit(&[], &PointEdit::default());
        s.delete(&[]);
        s.free_numbers(None, 0);
        s.free_numbers(Some(u32::MAX), 5);
        let _ = s.select(None);
        let _ = s.members("none");
    });
    check(&mut failed, "figures", || {
        let (set, _) = civil_engine::figures::parse_code_set("");
        let _ = civil_engine::figures::build(&[], None, &set);
        let _ = civil_engine::figures::build(&[], Some(&[]), &set);
        let _ = civil_engine::figures::parse_code_set("\n\n,,\n");
    });
    check(&mut failed, "profile file text", || {
        let _ = civil_engine::profile_edit::parse_profile_file("");
        let _ = civil_engine::profile_edit::parse_profile_file("\n,\n,,\n");
        let _ = civil_engine::profile_edit::parse_profile_file("a,b\n");
    });
    assert!(failed.is_empty(), "panics:\n{}", failed.join("\n"));
}

#[test]
fn a_point_numbered_u32_max_does_not_overflow_the_next_number() {
    use civil_engine::points::{CogoPoint, PointStore};
    let pt = |n: u32| -> CogoPoint { serde_json::from_str(&format!(r#"{{"number":{n},"northing":1,"easting":2}}"#)).unwrap() };
    let mut s = PointStore::default();
    s.points.push(pt(u32::MAX));
    // After the largest number there is nothing: the count goes on from 1.
    assert_eq!(s.free_numbers(None, 2), vec![1, 2]);
    assert_eq!(s.free_numbers(Some(u32::MAX), 2), vec![1, 2]);
    let (given, renumbered) = s.add(vec![pt(u32::MAX), pt(0)], None);
    assert_eq!((given, renumbered), (vec![1, 2], 1));
}

#[test]
fn fitting_and_designing_do_not_panic_on_short_lists() {
    use civil_engine::profile_designer::{
        design_elev, enforce_flow_to_cbs, repair_grades, run_design, simplify_design, tune_catch_basins, validate_design, CbMap, DesignParams, GroundPoint, Pvi as DPvi,
    };
    use civil_engine::{alignment::best_fit as afit, profile_best_fit as pfit};
    let mut failed = Vec::new();
    let g = |s: f64, z: f64| GroundPoint { station: s, elevation: z };
    let grounds = [vec![], vec![g(0.0, 1.0)], vec![g(0.0, 1.0), g(10.0, 2.0)], vec![g(0.0, 1.0), g(10.0, 2.0), g(20.0, 1.0), g(30.0, 3.0)]];
    let note = civil_engine::profile_designer::PviNote::Anchor;
    let d = |s: f64, z: f64| DPvi { station: s, elevation: z, note };
    let pvi_sets = [vec![], vec![d(0.0, 1.0)], vec![d(0.0, 1.0), d(10.0, 2.0)], vec![d(5.0, 1.0), d(5.0, 2.0)]];
    let params = DesignParams::default();
    for (gi, ground) in grounds.iter().enumerate() {
        for (pi_, pvis) in pvi_sets.iter().enumerate() {
            let cb = CbMap(vec![]);
            let case = format!("ground {gi}, pvis {pi_}");
            check(&mut failed, &format!("design_elev, {case}"), || {
                let _ = design_elev(pvis, 5.0);
            });
            check(&mut failed, &format!("tune_catch_basins, {case}"), || {
                let _ = tune_catch_basins(ground, pvis, &params, &cb);
                let _ = tune_catch_basins(ground, pvis, &params, &CbMap(vec![(5.0, 1.0)]));
            });
            check(&mut failed, &format!("repair_grades, {case}"), || {
                let _ = repair_grades(ground, pvis, &params, &cb);
            });
            check(&mut failed, &format!("simplify_design, {case}"), || {
                let _ = simplify_design(ground, pvis, &params);
            });
            check(&mut failed, &format!("enforce_flow_to_cbs, {case}"), || {
                let _ = enforce_flow_to_cbs(ground, pvis, &params, &cb);
            });
            check(&mut failed, &format!("validate_design, {case}"), || {
                let _ = validate_design(ground, pvis, &params, &cb);
            });
        }
        check(&mut failed, &format!("run_design, ground {gi}"), || {
            let _ = run_design(ground, None, None, &params);
        });
    }
    let runs: [Vec<(f64, f64)>; 4] = [vec![], vec![(0.0, 1.0)], vec![(0.0, 1.0), (10.0, 1.0)], vec![(0.0, 1.0), (0.0, 2.0), (0.0, 3.0)]];
    for (i, run) in runs.iter().enumerate() {
        check(&mut failed, &format!("profile_best_fit, {i} points"), || {
            if let Ok(lines) = pfit::fit(run, 0.1) {
                let _ = pfit::pvis(&lines, Some(20.0));
                let _ = pfit::pvis(&lines, None);
            }
            let _ = pfit::pvis(&[], None);
        });
        check(&mut failed, &format!("ProfileData::from_runs, {i} points"), || {
            let _ = civil_engine::profile::ProfileData::from_runs("P", "A", Default::default(), &[run.clone()]);
            let _ = civil_engine::profile::ProfileData::from_runs("P", "A", Default::default(), &[run.clone(), vec![]]);
            let _ = civil_engine::profile::ProfileData::from_runs("P", "A", Default::default(), &[vec![], run.clone()]);
            let _ = civil_engine::profile::ProfileData::from_runs("P", "A", Default::default(), &[vec![], vec![]]);
            let _ = civil_engine::profile::ProfileData::from_runs("P", "A", Default::default(), &[run.clone(), run.clone()]);
        });
        let plan: Vec<Point> = run.iter().map(|&(s, z)| Point::new(s, z)).collect();
        check(&mut failed, &format!("alignment best_fit, {i} points"), || {
            if let Ok(lines) = afit::fit(&plan, 0.1) {
                let _ = afit::pis(&lines, Some(20.0));
                let _ = afit::pis(&lines, None);
            }
            let _ = afit::pis(&[], None);
            let _ = afit::fit_arc(&plan, 0, 0);
            let _ = afit::fit_arc(&plan, 0, 5);
            let _ = afit::fit_arc(&plan, 1, 0);
        });
    }
    assert!(failed.is_empty(), "panics:\n{}", failed.join("\n"));
}

#[test]
fn an_empty_run_is_not_a_run_and_no_pvis_have_no_level() {
    use civil_engine::profile::ProfileData;
    let d = ProfileData::from_runs("P", "A", Default::default(), &[vec![], vec![(0.0, 1.0), (10.0, 2.0)], vec![], vec![(20.0, 2.0), (30.0, 3.0)]]).unwrap();
    assert_eq!(d.pvis.len(), 4);
    assert_eq!(d.gaps, vec![[10.0, 20.0]], "the gap lies between the runs that have samples");
    let e = ProfileData::from_runs("P", "A", Default::default(), &[vec![], vec![]]).unwrap_err().to_string();
    assert!(e.contains("does not cross the surface"), "{e}");
    assert!(civil_engine::profile_designer::design_elev(&[], 5.0).is_nan());
}

/// A small deterministic generator (no crate): the same garbage every run.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn pick<'a>(&mut self, v: &[&'a str]) -> &'a str {
        v[self.next() as usize % v.len()]
    }
}

/// Text made of the tokens a point, profile or grid file is made of, and
/// the ones that break them: blanks, signs, huge and non-numbers, a number
/// of columns that is too few or too many, a stray byte.
fn garbage(r: &mut Lcg) -> String {
    const TOK: &[&str] = &[
        "0", "1", "-1", "2.5", "1e308", "-1e308", "1e-320", "nan", "NaN", "inf", "-inf", "99999999999", "4294967296", "-", "+", ".", "..", "1-", "-5-3", "5-1",
        "1,", ",", ",,", ";", "\t", " ", "  ", "\n", "\r\n", "\n\n", "#", "//", "ncols", "nrows", "xllcorner", "yllcorner", "cellsize", "NODATA_value", "dx",
        "dy", "PNEZD", "TOP", "x", "é", "\u{0}", "P1", "A,B", "\"", "'", "%", "50%", "-3%", "1/0", "0/0",
    ];
    let n = r.next() % 40;
    let mut s = String::new();
    for _ in 0..n {
        s.push_str(r.pick(TOK));
        if r.next() % 3 == 0 {
            s.push(' ');
        }
    }
    s
}

#[test]
fn parsers_do_not_panic_on_garbage() {
    use civil_engine::points::*;
    use civil_engine::profile_designer::{parse_catch_basins, parse_ground};
    let mut failed = Vec::new();
    let mut r = Lcg(12345);
    let formats: Vec<PointFormat> = ["PNEZD", "PENZ", "NEZ", "NE", "ZNE", "D", "PNEZDD", "PPNE"].iter().filter_map(|f| PointFormat::parse(f).ok()).collect();
    for i in 0..4000 {
        let text = garbage(&mut r);
        let t = &text;
        check(&mut failed, &format!("parse_range {t:?}"), || {
            let _ = parse_range(t);
        });
        check(&mut failed, &format!("parse_slope {t:?}"), || {
            let _ = parse_slope(t);
        });
        check(&mut failed, &format!("PointFormat::parse {t:?}"), || {
            let _ = PointFormat::parse(t);
        });
        check(&mut failed, &format!("parse_points {t:?}"), || {
            for f in &formats {
                let _ = parse_points(t, f);
                let _ = preview_rows(t, f, 5);
                let _ = preview_rows(t, f, 0);
            }
        });
        check(&mut failed, &format!("parse_ground/catch basins {t:?}"), || {
            let _ = parse_ground(t);
            let _ = parse_catch_basins(t);
        });
        check(&mut failed, &format!("profile file / code set {t:?}"), || {
            let _ = civil_engine::profile_edit::parse_profile_file(t);
            let _ = civil_engine::figures::parse_code_set(t);
        });
        check(&mut failed, &format!("parse_ascii_grid {t:?}"), || {
            let _ = civil_engine::surface::parse_ascii_grid(t, 1);
            let _ = civil_engine::surface::parse_ascii_grid(t, 3);
        });
        check(&mut failed, &format!("unit text {t:?}"), || {
            let _ = civil_engine::alignment::data::AlignmentData::default();
            let _ = civil_engine::pi_table::from_rows(&[t.split(',').map(str::to_string).collect()]);
            let _ = civil_engine::pi_table::from_rows(&[vec![t.clone(); 12]]);
        });
        // A header for a grid, then rows of garbage.
        if i % 4 == 0 {
            let grid = format!("ncols {}\nnrows {}\nxllcorner 0\nyllcorner 0\ncellsize {}\n{}", r.pick(&["0", "1", "2", "3", "-1", "99999999999"]), r.pick(&["0", "1", "2", "3", "-1"]), r.pick(&["0", "1", "-1", "nan"]), text);
            check(&mut failed, &format!("grid with a header {grid:?}"), || {
                let _ = civil_engine::surface::parse_ascii_grid(&grid, 1);
            });
        }
        if failed.len() > 30 {
            break;
        }
    }
    failed.sort();
    failed.dedup();
    assert!(failed.is_empty(), "{} panics (first 30):\n{}", failed.len(), failed.iter().take(30).cloned().collect::<Vec<_>>().join("\n"));
}

#[test]
fn the_archive_reader_does_not_panic_on_garbage() {
    let mut failed = Vec::new();
    let mut r = Lcg(777);
    let codes = civil_engine::subassembly::PCodeLibrary::default();
    let bytes_of = |r: &mut Lcg, n: usize| -> Vec<u8> { (0..n).map(|_| r.next() as u8).collect() };
    for i in 0..400 {
        let len = (r.next() % 300) as usize;
        let mut b = bytes_of(&mut r, len);
        match i % 4 {
            1 => {
                let mut v = b"PK\x03\x04".to_vec();
                v.extend(b.drain(..));
                b = v;
            }
            2 => {
                // A real-looking local header with lying sizes.
                let mut v = b"PK\x03\x04\x14\x00\x00\x00\x08\x00".to_vec();
                v.extend(bytes_of(&mut r, 40));
                v.extend(b"PK\x05\x06");
                v.extend(bytes_of(&mut r, 30));
                b = v;
            }
            3 => b.clear(),
            _ => {}
        }
        let b2 = b.clone();
        check(&mut failed, &format!("import_pkt_bytes {b2:?}"), || {
            let _ = civil_engine::pkt::import_pkt_bytes("x", "x", &b, &codes);
        });
    }
    assert!(failed.is_empty(), "{} panics:\n{}", failed.len(), failed.iter().take(10).cloned().collect::<Vec<_>>().join("\n"));
}

#[test]
fn alignment_editing_does_not_panic_on_empty_or_tiny_alignments() {
    use civil_engine::alignment::build::*;
    use civil_engine::edit_session::EditSession;
    let mut failed = Vec::new();
    let mut curvy = pi(100.0, 0.0);
    curvy.radius = Some(40.0);
    let data_of = |pis: &[Pi]| AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(pis).unwrap_or_default(), ..Default::default() };
    let datas = [
        ("default data", AlignmentData::default()),
        ("no elements", data_of(&[])),
        ("one line", data_of(&[pi(0.0, 0.0), pi(0.0, 100.0)])),
        ("a curve", data_of(&[pi(0.0, 0.0), curvy, pi(100.0, 100.0)])),
    ];
    let lists: [(&str, Vec<Pi>); 5] = [
        ("no PIs", vec![]),
        ("one PI", vec![pi(0.0, 0.0)]),
        ("two equal PIs", vec![pi(0.0, 0.0), pi(0.0, 0.0)]),
        ("two PIs", vec![pi(0.0, 0.0), pi(0.0, 100.0)]),
        ("three PIs", vec![pi(0.0, 0.0), pi(100.0, 0.0), pi(100.0, 100.0)]),
    ];
    let at = Point::new(0.0, 0.0);
    for (name, pis) in &lists {
        check(&mut failed, &format!("PI list edits, {name}"), || {
            let _ = from_pis(pis);
            let _ = insert_pi(pis, at);
            let _ = delete_pi(pis, at);
            let _ = move_pi(pis, at, Point::new(5.0, 5.0));
            let _ = set_pi_curve(pis, at, Some(20.0), Some(10.0));
            let _ = set_pi_curve(pis, at, None, None);
            let _ = fit_pi_curve(pis, at, None, None);
        });
    }
    for (name, d) in &datas {
        check(&mut failed, &format!("data edits, {name}"), || {
            let _ = reverse(d);
            for s in [-5.0, 0.0, 50.0, 100.0, 1e9] {
                let _ = split_alignment(d, s);
            }
            let _ = join_alignments(d, d);
            let _ = join_alignments(d, &AlignmentData::default());
            let _ = join_alignments(&AlignmentData::default(), d);
            let _ = rebuild_around_edited(d, &[]);
            let _ = rebuild_around_edited(d, &[pi(0.0, 0.0)]);
            let _ = radius_around(d, 0, Some(10.0));
            let _ = radius_around(d, 9, None);
            let _ = move_pi_around(d, 0, at);
            let _ = move_pi_around(d, 9, at);
            let _ = civil_engine::alignment::tangent_rebuild::rebuild_as_tangent(d, &[]);
            let _ = civil_engine::alignment::restation(d, 0.0, &[]);
            let _ = civil_engine::edit_session::round_trip(d);
        });
        check(&mut failed, &format!("edit session, {name}"), || {
            if let Ok(s) = EditSession::open(d) {
                let _ = s.pis().len();
            }
            let _ = EditSession::open_around(d);
        });
        check(&mut failed, &format!("segments, {name}"), || {
            let seg = Segment { start: Point::new(0.0, 0.0), end: Point::new(0.0, 0.0), bulge: 0.0 };
            let seg2 = Segment { start: Point::new(0.0, 0.0), end: Point::new(10.0, 0.0), bulge: 0.5 };
            for s in [seg, seg2] {
                let _ = touched_end(d, &s, 1.0);
                let _ = nearest_gap(d, &s);
                let _ = add_segment(d, s, 1.0);
            }
        });
        if let Ok(a) = Alignment::new(d) {
            check(&mut failed, &format!("checks, {name}"), || {
                civil_engine::alignment::warnings::geometry_warnings(&a);
                civil_engine::alignment::design::check(&a, 0.06);
                civil_engine::alignment::design::check(&a, 0.0);
            });
        }
    }
    assert!(failed.is_empty(), "panics:\n{}", failed.join("\n"));
}

#[test]
fn drainage_and_assemblies_do_not_panic_when_empty() {
    use civil_engine::subassembly::{Subassembly, AssemblyFile, PCodeLibrary};
    let mut failed = Vec::new();
    let p = Profile::new(&[Pvi::new(0.0, 10.0), Pvi::new(100.0, 12.0)]).unwrap();
    check(&mut failed, "drainage with no sections", || {
        let _ = civil_engine::drainage::drainage(&p, &[], Default::default());
        let _ = civil_engine::drainage::section_cuts(&[]);
    });
    check(&mut failed, "assembly from nothing", || {
        for side in [corridor::Side::Right, corridor::Side::Left] {
            let _ = Subassembly::from_geometry("S", side, [0.0, 0.0], &[]);
        }
        let file: AssemblyFile = serde_json::from_str(r#"{"version":1,"name":"Empty","pieces":[]}"#).unwrap();
        let _ = file.resolve(&[]);
        let _ = file.resolve_with(&[], &PCodeLibrary::default());
        let _ = file.resolve_slots(&[], &PCodeLibrary::default());
    });
    assert!(failed.is_empty(), "panics:\n{}", failed.join("\n"));
}
