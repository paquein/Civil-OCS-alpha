// SPDX-License-Identifier: GPL-3.0-only
//! The hydraulics window: its state logic against the engine, and a
//! driven run headless (an egui context with no display).

use super::*;
use crate::drive::Script;
use civil_engine::hydraulics::{self as h, FlowSection};
use civil_engine::test_support::TempDir;

fn drive(app: &mut HydroApp, script: &str) {
    let script: String = script.lines().filter(|l| !l.trim().is_empty()).map(|l| format!("wait 0.15\n{}\n", l.trim())).collect();
    let script = Script::parse(Path::new("/scripts/hyd.txt"), &script).unwrap();
    let ctx = egui::Context::default();
    let mut driver = Driver::new(script);
    control::enable_registry();
    let mut time = 0.0_f64;
    for _ in 0..3000 {
        if driver.finished() {
            break;
        }
        let mut raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1700.0, 3000.0))), time: Some(time), ..Default::default() };
        driver.tick(&ctx, &mut raw);
        time += 1.0 / 30.0;
        let mut output = ctx.run_ui(raw, |ui| app.draw(ui));
        output.textures_delta.clear();
    }
    assert!(driver.finished(), "the script stopped at line {:?}", driver.current_line());
}

fn value(app: &mut HydroApp, symbol: &str) -> f64 {
    match app.result() {
        Ok(o) => o.value(symbol).unwrap_or_else(|| panic!("no {symbol} in {:?}", o.rows.iter().map(|r| &r.symbol).collect::<Vec<_>>())),
        Err(e) => panic!("no result: {e}"),
    }
}

#[test]
fn picking_a_calculation_and_a_section_updates_the_results() {
    let mut app = HydroApp::open_folder(None, None, None);
    let u = h::Units::si();
    // The default: normal depth in the default trapezoid.
    let trap = h::PrismaticSection::new(h::Shape::Trapezoidal { b: 1.0, zl: 1.0, zr: 1.0 }, 0.015).unwrap();
    let yn = h::normal_depth(&trap, 1.0, 0.001, &u).unwrap().depth();
    assert_eq!(value(&mut app, "yn"), yn);
    // Rectangular, b = 2: the field's text drives the calc.
    app.c.shape = ShapeKind::Rectangular;
    app.type_input(Input::B, "2");
    let rect = h::PrismaticSection::new(h::Shape::Rectangular { b: 2.0 }, 0.015).unwrap();
    assert_eq!(value(&mut app, "yn"), h::normal_depth(&rect, 1.0, 0.001, &u).unwrap().depth());
    // Critical depth: (q²/g)^(1/3) with q = 0.5.
    app.set_kind(CalcKind::CriticalDepth);
    assert!((value(&mut app, "yc") - h::critical_depth_rectangular(0.5, &u)).abs() < 1e-9);
    // A bad value is named and gives no result; fixing it brings it back.
    app.type_input(Input::Q, "-1");
    assert_eq!(app.result().clone().unwrap_err(), "Discharge Q: must be zero or more");
    app.type_input(Input::Q, "abc");
    assert_eq!(app.result().clone().unwrap_err(), "Discharge Q: not a number");
    app.type_input(Input::Q, "1");
    assert!(app.result().is_ok());
    // Design: a pipe mode moves the shape to circular.
    app.set_kind(CalcKind::Design);
    app.set_design(DesignMode::PipeDiameter);
    assert_eq!(app.c.shape, ShapeKind::Circular);
    assert_eq!(value(&mut app, "Dpipe"), h::circular_diameter(1.0, 0.015, 0.001, 0.75, &u).unwrap());
    app.set_design(DesignMode::BestSection);
    assert_eq!(app.c.shape, ShapeKind::Trapezoidal);
    // Irregular points typed in: a bad line is named.
    app.set_kind(CalcKind::Properties);
    app.c.shape = ShapeKind::Irregular;
    app.type_points("0, 2\n1 0\n2;2\n");
    app.type_input(Input::Y, "1");
    let sec = h::IrregularSection::new(vec![(0.0, 2.0), (1.0, 0.0), (2.0, 2.0)], 0.0, 2.0, 0.035, 0.015, 0.035).unwrap();
    assert!((value(&mut app, "A") - sec.props(1.0, &u).area).abs() < 1e-12);
    app.type_points("0, 2\n1\n");
    assert_eq!(app.result().clone().unwrap_err(), "Points: line 2: give station, elevation");
    assert_eq!(parse_points("0 1\n-1 2").unwrap_err(), "line 2: stations must not go back (left to right)");
    assert!(parse_points("0,5; 1,25").unwrap_err().contains("decimal point"));
    assert_eq!(parse_points("0, 1\r\n1, 2\r\n").unwrap(), [[0.0, 1.0], [1.0, 2.0]]);
}

/// A project with one alignment, a V ground and a sample line group.
fn project(tag: &str) -> TempDir {
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::AlignmentData;
    use civil_engine::surface::{Definition, SurfaceData, Tin};
    use civil_engine::Point;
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
    let path = p.surface_path("EG");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, serde_json::to_string(&s).unwrap()).unwrap();
    let mut g = civil_engine::section::SampleLines::new("SL", "Main");
    g.inc_tangent = 20.0;
    p.save_sample_group(&g).unwrap();
    t
}

#[test]
fn a_driven_window_computes_saves_and_exports() {
    let t = project("hyd-window-drive");
    let mut app = HydroApp::open_folder(Some(t.path().to_path_buf()), None, None);
    assert_eq!(app.name, "New calculation");
    drive(
        &mut app,
        "press Calc: Hydraulic jump
         press Shape: Rectangular
         press Bottom width b
         key ctrl+a
         type 2
         press Discharge Q
         key ctrl+a
         type 4
         press Depth y1 (either side)
         key ctrl+a
         type 0.3
         press Calculation name
         key ctrl+a
         type Stilling basin
         press Save
         press Export CSV
         press Export HTML
         press Copy results",
    );
    assert_eq!(app.c.kind, CalcKind::Jump);
    assert_eq!((app.c.shape, app.c.b, app.c.q, app.c.y), (ShapeKind::Rectangular, 2.0, 4.0, 0.3));
    let rect = h::PrismaticSection::new(h::Shape::Rectangular { b: 2.0 }, 0.015).unwrap();
    let j = h::hydraulic_jump(&rect, 4.0, 0.3, &h::Units::si()).unwrap();
    assert_eq!(value(&mut app, "y2"), j.y2);
    let (name, saved) = out::load_calc(t.path(), "Stilling basin").unwrap();
    assert_eq!((name.as_str(), &saved), ("Stilling basin", &app.c));
    assert!(!app.dirty());
    assert!(app.status.as_ref().is_some_and(|s| s.0 == "Results copied to the clipboard"), "{:?}", app.status);
    let csv = std::fs::read_to_string(t.path().join("reports").join("Stilling basin_Hydraulics.csv")).unwrap();
    assert!(csv.lines().any(|l| l == format!("Conjugate depth,y2,{:.4},m", j.y2)), "{csv}");
    let html = std::fs::read_to_string(t.path().join("reports").join("Stilling basin_Hydraulics.html")).unwrap();
    assert_eq!(html.matches("<svg").count(), 2);
    println!("{}", app.state_line());
}

#[test]
fn a_driven_window_samples_a_project_cross_section() {
    let t = project("hyd-window-xs");
    let mut app = HydroApp::open_folder(Some(t.path().to_path_buf()), Some("Creek"), None);
    assert_eq!((app.name.as_str(), app.file.as_deref()), ("Creek", None));
    drive(
        &mut app,
        "press Shape: Irregular
         press Alignment
         press Alignment: Main
         press Sample line group
         press Sample line group: SL
         press Cross section station
         type 61
         press Surface
         press Surface: EG
         press Sample cross section",
    );
    let xs = app.c.xs.clone().expect("sampled");
    assert_eq!((xs.alignment.as_str(), xs.group.as_str(), xs.station, xs.surface.as_str()), ("Main", "SL", 60.0, "EG"));
    assert!(app.c.points.len() >= 3 && app.c.points[0][0] == -20.0, "{:?}", app.c.points);
    let sec = app.c.section().unwrap();
    let yn = h::normal_depth(&sec, 1.0, 0.001, &h::Units::si()).unwrap().depth();
    assert_eq!(value(&mut app, "yn"), yn);
    assert!(app.status.as_ref().is_some_and(|s| s.0.starts_with("Sampled")), "{:?}", app.status);
}

#[test]
fn saved_calculations_reopen_and_unsaved_changes_ask() {
    let t = project("hyd-window-files");
    let mut app = HydroApp::open_folder(Some(t.path().to_path_buf()), None, None);
    app.name = "One".into();
    app.type_input(Input::Q, "2");
    app.save().unwrap();
    app.want(Pending::New);
    assert!(app.pending.is_none(), "saved: no ask");
    app.name = "Two".into();
    app.c.kind = CalcKind::Gvf;
    app.save().unwrap();
    assert_eq!(app.names, ["One", "Two"]);
    // Another open with unsaved edits asks first.
    app.type_input(Input::Q, "3");
    app.want(Pending::Open("One".into()));
    assert_eq!(app.pending, Some(Pending::Open("One".into())));
    app.go(Pending::Open("One".into()));
    assert_eq!((app.file.as_deref(), app.c.q, app.texts[&Input::Q].as_str()), (Some("One"), 2.0, "2"));
    // Save under a taken name is refused.
    app.name = "Two".into();
    assert!(app.save().unwrap_err().contains("already exists"));
    // --open of a saved name opens it.
    let app2 = HydroApp::open_folder(Some(t.path().to_path_buf()), Some("two"), None);
    assert_eq!((app2.file.as_deref(), app2.c.kind), (Some("Two"), CalcKind::Gvf));
    // Without a project there is nothing to save to.
    let mut lone = HydroApp::open_folder(None, None, None);
    assert!(lone.save().unwrap_err().contains("no project"));
    assert!(lone.export(true).unwrap_err().contains("no project"));
}

#[test]
fn wet_strips_shade_only_the_water() {
    // A pipe over half full: the strips never leave the circle.
    let c = Calc { kind: CalcKind::Properties, shape: ShapeKind::Circular, d: 2.0, y: 1.6, q: 0.0, ..Calc::default() };
    let o = compute(&c).unwrap();
    let d = o.drawing.unwrap();
    for s in wet_strips(&d.outline, 1.6, 40) {
        let z = (s[0] + s[1]) / 2.0;
        let half = (1.0 - (z - 1.0) * (z - 1.0)).sqrt();
        assert!(s[2] >= -half - 1e-6 && s[3] <= half + 1e-6, "{s:?}");
    }
    // Two pools under a ridge: two strips at the bottom.
    let v = vec![[0.0, 2.0], [1.0, 0.0], [2.0, 1.0], [3.0, 0.0], [4.0, 2.0]];
    assert_eq!(wet_strips(&v, 0.5, 4).iter().filter(|s| s[0] == 0.0).count(), 2);
}

/// Bug hunt on copies of real projects (#ignored): `HUNT_ROOT` names a
/// folder of project copies (it writes calculations and exports there).
/// For each sample line group, the window samples the cross section at a
/// few stations on the first surface that covers it, runs every
/// calculation on it, saves and exports; non-finite numbers are printed.
#[test]
#[ignore]
fn copies_hydraulics_window_hunt() {
    let Ok(root) = std::env::var("HUNT_ROOT") else { return };
    for e in std::fs::read_dir(&root).unwrap().flatten().filter(|e| e.path().join("project.json").is_file()) {
        let mut app = HydroApp::open_folder(Some(e.path()), Some("hunt xs"), None);
        let Some(lists) = app.project.as_ref().map(Lists::of) else { continue };
        let pname = app.project.as_ref().map(|p| p.name.clone()).unwrap_or_default();
        for (a, g, stations) in lists.groups.iter().take(4) {
            for &st in [stations.first(), stations.get(stations.len() / 2), stations.last()].into_iter().flatten() {
                for s in &lists.surfaces {
                    app.c.shape = ShapeKind::Irregular;
                    app.xs = XsForm { alignment: Some(a.clone()), group: Some(g.clone()), station: format!("{st}"), surface: Some(s.clone()) };
                    let t = std::time::Instant::now();
                    app.sample();
                    let status = app.status.clone().unwrap_or_default();
                    if status.1 {
                        eprintln!("[xs] {}/{a}/{g} {st} {s}: {}", pname, status.0);
                        continue;
                    }
                    eprintln!("[xs] {}/{a}/{g} {st} {s}: {} ({}ms)", pname, status.0, t.elapsed().as_millis());
                    for kind in CalcKind::ALL {
                        app.c.kind = kind;
                        app.out = None;
                        let t = std::time::Instant::now();
                        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.result().clone()));
                        let ms = t.elapsed().as_millis();
                        match r {
                            Err(_) => eprintln!("   [PANIC] {kind:?}"),
                            Ok(Err(e)) => eprintln!("   [refused] {kind:?} {ms}ms: {e}"),
                            Ok(Ok(o)) => {
                                let bad: Vec<String> = o.rows.iter().filter(|r| matches!(r.value, civil_engine::hydraulics::calc::Val::Num(v, _) if !v.is_finite())).map(|r| r.symbol.clone()).collect();
                                let notes = if o.notes.is_empty() { String::new() } else { format!(" notes {:?}", o.notes) };
                                let vals: Vec<String> = o.rows.iter().take(8).map(|r| format!("{}={}", r.symbol, r.text())).collect();
                                eprintln!("   [{}] {kind:?} {ms}ms: {:?} bad {bad:?}{notes}", if bad.is_empty() { "ok" } else { "BADNUM" }, vals);
                            }
                        }
                    }
                    app.c.kind = CalcKind::NormalDepth;
                    app.out = None;
                    app.name = format!("hunt {a} {st:.0}");
                    app.file = None;
                    match (app.save(), app.export(true), app.export(false)) {
                        (Ok(_), Ok(c), Ok(h)) => {
                            let text = std::fs::read_to_string(&c).unwrap_or_default() + &std::fs::read_to_string(&h).unwrap_or_default();
                            if text.contains("NaN") || text.contains("inf") {
                                eprintln!("   [BADNUM] export {}", c.display());
                            }
                        }
                        (s, c, h) => eprintln!("   [save/export] {:?} {:?} {:?}", s.err(), c.err(), h.err()),
                    }
                    break;
                }
            }
        }
    }
}
