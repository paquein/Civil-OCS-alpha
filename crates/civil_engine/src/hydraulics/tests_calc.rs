// SPDX-License-Identifier: GPL-3.0-or-later
//! The H2 calculator model: every calculation against the engine's own
//! functions, the JSON round trip, the files, the report and the source.

use super::calc::*;
use super::calc_out::*;
use super::*;
use crate::project::Project;
use crate::test_support::TempDir;

fn close(a: f64, b: f64, tol: f64) {
    assert!((a - b).abs() <= tol, "{a} vs {b}");
}

fn trap() -> PrismaticSection {
    PrismaticSection::new(Shape::Trapezoidal { b: 1.0, zl: 1.0, zr: 1.0 }, 0.015).unwrap()
}

#[test]
fn calc_json_round_trips_and_reads_missing_fields_as_defaults() {
    let mut c = Calc { kind: CalcKind::Gvf, shape: ShapeKind::Irregular, method: GvfMethod::DirectStep, q: 2.5, bank_left: Some(2.0), ..Calc::default() };
    c.xs = Some(XsSource { alignment: "Main".into(), group: "SL".into(), station: 40.0, surface: "EG".into() });
    c.notes = "check".into();
    c.s = 1.0 / 3.0;
    let back = Calc::from_json(&c.to_json()).unwrap();
    assert_eq!(back, c);
    let partial = Calc::from_json(r#"{"kind":"jump","q":3}"#).unwrap();
    assert_eq!((partial.kind, partial.q, partial.n, partial.shape), (CalcKind::Jump, 3.0, 0.015, ShapeKind::Trapezoidal));
    assert!(Calc::from_json(r#"{"kind":"nope"}"#).unwrap_err().contains("not a hydraulics calculation"));
}

#[test]
fn normal_depth_matches_the_engine() {
    let c = Calc::default();
    let o = compute(&c).unwrap();
    let u = Units::si();
    let yn = normal_depth(&trap(), 1.0, 0.001, &u).unwrap().depth();
    close(o.value("yn").unwrap(), yn, 1e-12);
    let p = trap().props(yn, &u);
    close(o.value("A").unwrap(), p.area, 1e-12);
    close(o.value("V").unwrap(), 1.0 / p.area, 1e-12);
    close(o.value("Fr").unwrap(), froude(&trap(), 1.0, yn, &u), 1e-12);
    close(o.value("yc").unwrap(), critical_depth(&trap(), 1.0, &u).unwrap(), 1e-12);
    close(o.value("Sc").unwrap(), critical_slope(&trap(), 1.0, &u).unwrap(), 1e-15);
    assert_eq!(o.text("regime").as_deref(), Some("Subcritical"));
    let d = o.drawing.as_ref().unwrap();
    assert_eq!(d.water, Some(yn));
    assert_eq!(d.marks.iter().map(|m| m.0.as_str()).collect::<Vec<_>>(), ["yn", "yc"]);
    // The water line spans the top width at yn.
    let lines = d.water_lines(yn);
    assert_eq!(lines.len(), 1);
    close(lines[0][1] - lines[0][0], p.top_width, 1e-9);
    // The rating curve passes through (Q, yn).
    let ch = o.chart.as_ref().unwrap();
    assert_eq!(ch.series[1].points, vec![[1.0, yn]]);
}

#[test]
fn a_pipe_reports_fill_and_capacity() {
    let c = Calc { shape: ShapeKind::Circular, d: 1.0, q: 0.5, s: 0.002, ..Calc::default() };
    let o = compute(&c).unwrap();
    let yn = o.value("yn").unwrap();
    close(o.value("y/D").unwrap(), yn, 1e-12);
    let cap = capacity(&c.section().unwrap(), 0.002, &Units::si()).unwrap();
    close(o.value("Qmax").unwrap(), cap.q, 1e-12);
    assert!(o.value("Qfull").unwrap() < cap.q);
    // Above the capacity: named, no result.
    let e = compute(&Calc { q: 10.0, ..c }).unwrap_err();
    assert!(e.contains("free-surface capacity"), "{e}");
}

#[test]
fn critical_and_energy_and_jump_match_the_engine() {
    let u = Units::si();
    let rect = PrismaticSection::new(Shape::Rectangular { b: 2.0 }, 0.015).unwrap();
    let base = Calc { shape: ShapeKind::Rectangular, b: 2.0, q: 4.0, ..Calc::default() };
    // yc = (q²/g)^(1/3), q = 2 m²/s.
    let o = compute(&Calc { kind: CalcKind::CriticalDepth, ..base.clone() }).unwrap();
    close(o.value("yc").unwrap(), critical_depth_rectangular(2.0, &u), 1e-9);
    close(o.value("Emin").unwrap(), 1.5 * critical_depth_rectangular(2.0, &u), 1e-9);
    close(o.value("Fr").unwrap(), 1.0, 1e-6);

    let o = compute(&Calc { kind: CalcKind::SpecificEnergy, y: 0.4, ..base.clone() }).unwrap();
    let e = specific_energy(&rect, 4.0, 0.4, &u);
    close(o.value("E").unwrap(), e, 1e-12);
    let alt = alternate_depths(&rect, 4.0, e, &u).unwrap().subcritical.unwrap();
    close(o.value("y_alt").unwrap(), alt, 1e-9);
    close(specific_energy(&rect, 4.0, o.value("y_alt").unwrap(), &u), e, 1e-9);
    assert!(o.chart.as_ref().unwrap().series.iter().any(|s| s.name == "alternate"));

    let o = compute(&Calc { kind: CalcKind::Jump, y: 0.3, ..base.clone() }).unwrap();
    let j = hydraulic_jump(&rect, 4.0, 0.3, &u).unwrap();
    close(o.value("y2").unwrap(), j.y2, 1e-12);
    close(o.value("ΔE").unwrap(), j.energy_loss, 1e-12);
    close(o.value("Ls").unwrap(), j.length_silvester.unwrap(), 1e-12);
    close(o.value("y2").unwrap(), belanger(0.3, j.fr1), 1e-6);
    // A subcritical depth is taken as y2.
    let o2 = compute(&Calc { kind: CalcKind::Jump, y: j.y2, ..base }).unwrap();
    close(o2.value("y1").unwrap(), 0.3, 1e-6);
    assert!(o2.notes[0].contains("taken as y2"));
}

#[test]
fn designs_match_the_engine() {
    let u = Units::si();
    let base = Calc { kind: CalcKind::Design, q: 2.0, n: 0.014, s: 0.0008, zl: 1.5, zr: 1.5, ..Calc::default() };
    let o = compute(&base).unwrap();
    let d = best_trapezoid(2.0, 0.014, 0.0008, 1.5, &u).unwrap();
    close(o.value("b").unwrap(), d.b, 1e-12);
    close(o.value("y").unwrap(), d.y, 1e-12);
    close(o.value("R").unwrap(), d.y / 2.0, 1e-9);
    close(o.value("fb").unwrap(), freeboard_usbr(2.0, d.y), 1e-12);
    let o = compute(&Calc { design: DesignMode::BottomWidth, y: 0.8, ..base.clone() }).unwrap();
    close(o.value("b").unwrap(), design_bottom_width(2.0, 0.014, 0.0008, 1.5, 1.5, 0.8, &u).unwrap().b, 1e-12);
    let o = compute(&Calc { design: DesignMode::Ratio, by_ratio: 3.0, ..base.clone() }).unwrap();
    close(o.value("b/y").unwrap(), 3.0, 1e-9);
    let o = compute(&Calc { design: DesignMode::Velocity, v: 0.8, ..base.clone() }).unwrap();
    close(o.value("V").unwrap(), 0.8, 1e-9);
    let o = compute(&Calc { design: DesignMode::PipeDiameter, shape: ShapeKind::Circular, fill: 0.75, ..base.clone() }).unwrap();
    close(o.value("Dpipe").unwrap(), circular_diameter(2.0, 0.014, 0.0008, 0.75, &u).unwrap(), 1e-12);
    assert!(o.value("Dc").unwrap() >= o.value("Dpipe").unwrap());
    // A shape the mode does not take is named.
    let e = compute(&Calc { design: DesignMode::PipeDiameter, ..base }).unwrap_err();
    assert!(e.contains("circular"), "{e}");
}

#[test]
fn gvf_matches_the_reach() {
    let c = Calc { kind: CalcKind::Gvf, q: 1.0, s: 0.001, y_control: 1.5, length: 200.0, dx: 20.0, ..Calc::default() };
    let o = compute(&c).unwrap();
    assert_eq!(o.text("profile").as_deref(), Some("M1"));
    let reach = PrismaticReach::new(Section::Prismatic(trap()), 1.0, 0.001);
    let p = reach.profile(0.0, 1.5, 200.0, 20.0).unwrap();
    let t = o.table.as_ref().unwrap();
    assert_eq!(t.rows.len(), p.points.len());
    assert_eq!(t.rows[0][0], -200.0, "upstream of the control");
    let at0 = t.rows.iter().find(|r| r[0] == 0.0).unwrap();
    close(at0[1], 1.5, 1e-9);
    let first = p.points.iter().min_by(|a, b| a.station.total_cmp(&b.station)).unwrap();
    close(t.rows[0][1], first.depth, 1e-12);
    let names: Vec<&str> = o.chart.as_ref().unwrap().series.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Bed", "Water surface", "Normal depth", "Critical depth", "EGL"]);
    // Direct step, 10 depth steps from 1.5 to 1.0 m.
    let o = compute(&Calc { method: GvfMethod::DirectStep, y_end: 1.0, steps: 10, ..c }).unwrap();
    let pts = reach.direct_step(1.5, 1.0, 10, 0.0).unwrap();
    let t = o.table.as_ref().unwrap();
    assert_eq!(t.rows.len(), 11);
    close(o.value("L").unwrap(), pts.iter().map(|p| p.station).fold(0.0, f64::max) - pts.iter().map(|p| p.station).fold(0.0, f64::min), 1e-9);
}

#[test]
fn properties_need_no_flow_and_bad_inputs_are_named() {
    let c = Calc { kind: CalcKind::Properties, q: 0.0, y: 0.6, ..Calc::default() };
    let o = compute(&c).unwrap();
    let p = trap().props(0.6, &Units::si());
    close(o.value("A").unwrap(), p.area, 1e-12);
    close(o.value("K").unwrap(), p.conveyance, 1e-12);
    assert!(o.value("V").is_none() && o.chart.is_none());
    let o = compute(&Calc { q: 1.0, ..c.clone() }).unwrap();
    assert!(o.value("yn").is_some() && o.value("V").is_some());
    let e = compute(&Calc { n: 0.0, ..c.clone() }).unwrap_err();
    assert_eq!(e, "Manning n: must be between 0 and 1");
    assert_eq!(Input::Steps.check(2.5).as_deref(), Some("a whole number from 1 to 5000"));
    assert!(Input::BankLeft.check(-3.0).is_none());
    // Normal depth needs a slope.
    assert!(compute(&Calc { s: 0.0, ..Calc::default() }).unwrap_err().contains("Slope S"));
}

#[test]
fn irregular_sections_compute_and_draw() {
    let c = Calc { shape: ShapeKind::Irregular, q: 0.5, s: 0.002, ..Calc::default() };
    let o = compute(&c).unwrap();
    let sec = c.section().unwrap();
    close(o.value("yn").unwrap(), normal_depth(&sec, 0.5, 0.002, &Units::si()).unwrap().depth(), 1e-12);
    let d = o.drawing.as_ref().unwrap();
    assert_eq!(d.outline.len(), 5);
    assert_eq!(d.outline[2], [4.0, 0.0]);
    // Two pools under a ridge are two wet runs.
    let w = Drawing { outline: vec![[0.0, 2.0], [1.0, 0.0], [2.0, 1.0], [3.0, 0.0], [4.0, 2.0]], water: Some(0.5), marks: vec![] };
    assert_eq!(w.wet_runs(0.5).len(), 2);
    assert_eq!(w.wet_runs(1.5).len(), 1);
    assert!(compute(&Calc { points: vec![[0.0, 1.0], [1.0, 0.0]], ..c }).unwrap_err().contains("three"));
}

#[test]
fn every_kind_and_shape_computes_on_defaults() {
    for kind in CalcKind::ALL {
        for shape in ShapeKind::ALL {
            let mut c = Calc { kind, shape, ..Calc::default() };
            if kind == CalcKind::Design {
                if !Calc::design_shapes(c.design).contains(&shape) {
                    continue;
                }
                if shape == ShapeKind::Circular {
                    c.design = DesignMode::PipeDiameter;
                }
            }
            if shape == ShapeKind::Circular {
                c.d = 1.5;
            }
            // H5 pages: only their own shapes; a transition needs a
            // subcritical downstream depth.
            if matches!(kind, CalcKind::Transition | CalcKind::Culvert) && !c.kind_shapes().contains(&shape) {
                continue;
            }
            if kind == CalcKind::Transition {
                c.y = 1.0;
            }
            let o = compute(&c).unwrap_or_else(|e| panic!("{kind:?} {shape:?}: {e}"));
            if matches!(kind, CalcKind::Culvert | CalcKind::Weir) {
                assert!(!o.rows.is_empty() && o.chart.is_some(), "{kind:?} {shape:?}");
                continue;
            }
            assert!(!o.rows.is_empty() && o.drawing.is_some(), "{kind:?} {shape:?}");
            let svg = section_svg(o.drawing.as_ref().unwrap());
            assert!(svg.starts_with("<svg") && svg.contains("<polyline"), "{kind:?} {shape:?}");
        }
    }
}

/// A project: "Main" east 0-100 along N 0, a V-shaped ground (99 + 0.1·|N|)
/// and a sample line group every 20 m, 20 m each side.
fn project(tag: &str) -> (TempDir, Project) {
    use crate::alignment::build::{from_pis, Pi};
    use crate::alignment::AlignmentData;
    use crate::surface::{Definition, SurfaceData, Tin};
    use crate::Point;
    let t = TempDir::new(tag);
    let p = Project::new("P", t.path());
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Main".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    let pts: Vec<(Point, f64)> = [(-30.0, -10.0), (30.0, -10.0), (30.0, 110.0), (-30.0, 110.0), (0.0, -10.0), (0.0, 110.0)]
        .iter()
        .map(|&(n, e): &(f64, f64)| (Point::new(n, e), 99.0 + 0.1 * n.abs()))
        .collect();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    let s = SurfaceData { name: "EG".into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin };
    crate::project::write_json(&p.surface_path("EG"), &s).unwrap();
    let mut g = crate::section::SampleLines::new("SL", "Main");
    g.inc_tangent = 20.0;
    p.save_sample_group(&g).unwrap();
    (t, p)
}

#[test]
fn a_project_cross_section_samples_the_ground() {
    let (_t, p) = project("hyd-xs");
    let xs = XsSource { alignment: "Main".into(), group: "SL".into(), station: 43.0, surface: "EG".into() };
    let (pts, sta) = sample_cross_section(&p, &xs).unwrap();
    assert_eq!(sta, 40.0, "the nearest line");
    assert!(pts.len() >= 3);
    close(pts[0][0], -20.0, 1e-9);
    close(pts[pts.len() - 1][0], 20.0, 1e-9);
    let low = pts.iter().map(|q| q[1]).fold(f64::INFINITY, f64::min);
    close(low, 99.0, 1e-9);
    close(pts[0][1], 101.0, 1e-9);
    // The sampled section computes as a V channel.
    let c = Calc { shape: ShapeKind::Irregular, points: pts, xs: Some(xs.clone()), q: 1.0, s: 0.001, ..Calc::default() };
    assert!(compute(&c).is_ok());
    assert!(c.section_text().contains("Main SL at 0+043.00 on EG"), "{}", c.section_text());
    let bad = XsSource { surface: "Nope".into(), ..xs.clone() };
    assert!(sample_cross_section(&p, &bad).unwrap_err().contains("No surface 'Nope'"));
    let bad = XsSource { group: "X".into(), ..xs };
    assert!(sample_cross_section(&p, &bad).unwrap_err().contains("no sample line group 'X'"));
}

#[test]
fn saved_calcs_list_load_and_feed_the_report_creator() {
    let (_t, p) = project("hyd-files");
    assert!(calc_names(&p.dir).is_empty());
    assert!(load_calc(&p.dir, "x").unwrap_err().contains("none saved yet"));
    let c = Calc::default();
    let path = save_calc(&p.dir, "Ditch A", &c).unwrap();
    assert!(path.ends_with("hydraulics/calcs/Ditch A.json"));
    assert!(save_calc(&p.dir, "a/b", &c).unwrap_err().contains("may hold letters"));
    save_calc(&p.dir, "Broken", &Calc { n: 0.0, ..Calc::default() }).unwrap();
    std::fs::write(calcs_dir(&p.dir).join("Junk.json"), "{").unwrap();
    assert_eq!(calc_names(&p.dir), ["Broken", "Ditch A", "Junk"]);
    let (real, back) = load_calc(&p.dir, "ditch_a").unwrap();
    assert_eq!((real.as_str(), &back), ("Ditch A", &c));
    assert_eq!(free_calc_name(&p.dir, "Ditch A"), "Ditch A 2");

    use crate::report::Cell;
    use crate::report_creator::sources::{load, Params, SourceKind};
    let set = load(&p, SourceKind::HydraulicCalcs, &Params::default()).unwrap();
    assert_eq!(set.rows.len(), 3);
    assert!(set.rows.iter().all(|r| r.len() == set.fields.len()));
    let row = &set.rows[1];
    let at = |f: &str| row[set.field(f).unwrap()].clone();
    assert_eq!(at("Calculation"), Cell::Text("Normal depth".into()));
    let yn = compute(&c).unwrap().value("yn").unwrap();
    assert_eq!(at("Depth"), Cell::Num(yn));
    assert_eq!(at("Normal Depth"), Cell::Num(yn));
    assert_eq!(at("Regime"), Cell::Text("Subcritical".into()));
    assert_eq!(set.rows[0][set.field("Problem").unwrap()], Cell::Text("Manning n: must be between 0 and 1".into()));
    assert!(matches!(&set.rows[2][set.field("Problem").unwrap()], Cell::Text(t) if t.contains("not a hydraulics calculation")));
    // Deleted calcs leave the list.
    delete_calc(&p.dir, "Junk").unwrap();
    assert_eq!(calc_names(&p.dir).len(), 2);
}

#[test]
fn export_rows_csv_and_html() {
    let c = Calc { kind: CalcKind::Gvf, length: 40.0, dx: 20.0, ..Calc::default() };
    let o = compute(&c).unwrap();
    let csv = to_csv("P", "Reach 1", &c, &o);
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(lines[0], "Item,Symbol,Value,Unit");
    assert_eq!(lines[1], "Calculation,,Gradually varied flow,");
    assert!(lines.contains(&"Discharge Q,,1,m³/s"), "{csv}");
    assert!(lines.iter().any(|l| l.starts_with("Profile type,profile,M1,")), "{csv}");
    let yc = o.value("yc").unwrap();
    assert!(lines.contains(&format!("Critical depth,yc,{yc:.4},m").as_str()), "{csv}");
    // The profile table after a blank line: three stations.
    let at = lines.iter().position(|l| l.starts_with("Station (m),Depth (m)")).expect("the profile heading");
    assert_eq!(lines[at + 1].split(',').next(), Some("-40.000"));
    assert_eq!(lines.len() - at - 1, 3, "{csv}");
    let html = to_html("P", "Reach 1", &c, &o);
    assert!(html.contains("<h1>Hydraulics - Reach 1</h1>"));
    assert_eq!(html.matches("<svg").count(), 2, "the section and the chart");
    assert!(html.contains("<h2>Profile</h2>") && html.find("<h2>Profile</h2>") < html.find("<p class=\"foot\">"));
    let text = results_text("Reach 1", &c, &Ok(o));
    assert!(text.starts_with("Hydraulics calculation\tReach 1\nCalculation\tGradually varied flow\t\n"), "{text}");
    assert!(text.contains("Station (m)\tDepth (m)"));
    assert!(results_text("x", &c, &Err("bad".into())).ends_with("No result: bad\n"));
}
