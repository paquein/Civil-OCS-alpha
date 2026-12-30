// SPDX-License-Identifier: GPL-3.0-only
//! The utilities designer: its geometry and edits against the engine on a
//! synthetic project, and a driven run headless (an egui context with no
//! display).

use super::*;
use crate::drive::Script;
use civil_engine::test_support::{utility_project, TempDir};

const W: f32 = 1600.0;
const H: f32 = 1000.0;

fn open(tag: &str) -> (TempDir, UtilApp) {
    let t = TempDir::new(tag);
    utility_project(t.path());
    let app = UtilApp::open_folder(t.path().to_path_buf(), Some("Main"), None, None).unwrap();
    (t, app)
}

fn net(app: &UtilApp, name: &str) -> usize {
    app.nets.iter().position(|n| n.name == name).unwrap()
}

/// Run `script` (lines; a short wait goes before each) on `app` headless.
fn drive(app: &mut UtilApp, script: &str) {
    let script: String = script.lines().filter(|l| !l.trim().is_empty()).map(|l| format!("wait 0.15\n{}\n", l.trim())).collect();
    let script = Script::parse(Path::new("/scripts/util.txt"), &script).unwrap();
    let ctx = egui::Context::default();
    let mut driver = Driver::new(script);
    control::enable_registry();
    let mut time = 0.0_f64;
    for _ in 0..3000 {
        if driver.finished() {
            break;
        }
        let mut raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(W, H))), time: Some(time), ..Default::default() };
        driver.tick(&ctx, &mut raw);
        time += 1.0 / 30.0;
        let mut output = ctx.run_ui(raw, |ui| app.draw(ui));
        output.textures_delta.clear();
    }
    assert!(driver.finished(), "the script stopped at line {:?}", driver.current_line());
}

#[test]
fn the_profile_draws_along_pipes_and_crossings_as_true_size_ellipses() {
    let (_t, app) = open("util-prof");
    let g = app.profile();
    let storm = net(&app, "Storm");
    let water = net(&app, "Water");
    // The storm network runs along Main: both pipes, all three structures.
    let along: Vec<&str> = g.along.iter().map(|p| app.nets[p.net].net.pipes[p.pipe].id.as_str()).collect();
    assert_eq!(along, ["P1", "P2"]);
    assert!(g.along.iter().all(|p| p.net == storm && p.rise == 0.6 && (p.wall - 0.05).abs() < 1e-12));
    let p1 = &g.along[0];
    // P1 starts at S1's face (x 20.6) at invert 98.0.
    assert!((p1.pts[0][0] - 20.6).abs() < 1e-6 && p1.pts[0][1] == 98.0, "{:?}", p1.pts);
    assert_eq!(g.structures.iter().filter(|s| s.net == storm).count(), 3);
    let s1 = g.structures.iter().find(|s| s.net == storm && s.structure == 0).unwrap();
    assert_eq!((s1.station, s1.rim, s1.invert), (20.0, 100.0, Some(98.0)));
    assert!((s1.bottom - (98.0 - 0.15)).abs() < 1e-9, "floor = lowest invert less the sump");
    // The water pipes cross: WP1 square at 60, WP2 at 45° at 90.
    let wp1 = g.crossings.iter().find(|e| e.net == water && e.pipe == 0).unwrap();
    let wp2 = g.crossings.iter().find(|e| e.net == water && e.pipe == 1).unwrap();
    assert!((wp1.station - 60.0).abs() < 5e-3 && (wp1.sin - 1.0).abs() < 1e-9);
    assert!((wp1.zc - 98.9).abs() < 1e-9 && (wp1.half_h - 0.11).abs() < 1e-12 && (wp1.half_w - 0.11).abs() < 1e-9);
    // The crossing search (as the plugin's views) is good to a few mm.
    assert!((wp2.station - 90.0).abs() < 5e-3, "{wp2:?}");
    let s45 = std::f64::consts::FRAC_1_SQRT_2;
    assert!((wp2.sin - s45).abs() < 1e-6 && (wp2.half_w - 0.11 / s45).abs() < 1e-6, "OD / 2 sin θ: {}", wp2.half_w);
    assert!((wp2.in_half_w - 0.1 / s45).abs() < 1e-6 && (wp2.in_half_h - 0.1).abs() < 1e-12);
    // The sewer is 50 m off: not in the profile.
    let sewer = net(&app, "Sewer");
    assert!(g.along.iter().chain([]).all(|p| p.net != sewer) && g.structures.iter().all(|s| s.net != sewer));
    // On the screen, under 5× exaggeration: heights × 5, widths × 1.
    let m = ProfMap::fit(Rect::from_min_size(Pos2::new(100.0, 50.0), egui::vec2(800.0, 300.0)), (0.0, 200.0, 96.0, 101.0), 5.0);
    let (hw, hh) = m.half(wp2.half_w, wp2.half_h);
    assert!(((hw as f64) - wp2.half_w * m.kx).abs() < 1e-3 && ((hh as f64) - wp2.half_h * m.kx * 5.0).abs() < 1e-3);
    assert!((hh / hw - (5.0 * s45) as f32).abs() < 1e-3, "an exaggerated ellipse: {hw} × {hh}");
    let c = m.p(wp2.station, wp2.zc);
    assert!((m.s_at(c.x) - wp2.station).abs() < 1e-3 && (m.z_at(c.y) - 98.9).abs() < 1e-3);
    // Ground and design lines.
    assert!(app.eg_line().iter().all(|q| (q[1] - 100.0).abs() < 1e-9) && app.eg_line().len() > 10);
    assert!(app.fg_line().iter().all(|q| (q[1] - 100.5).abs() < 1e-9));
}

#[test]
fn the_section_cuts_each_pipe_at_its_offset_and_elevation() {
    let (_t, mut app) = open("util-sect");
    app.station = 90.0;
    let (cuts, gaps) = app.section();
    assert_eq!(cuts.len(), 2, "{cuts:?}");
    let storm = net(&app, "Storm");
    // P1 at 5 m left (negative), WP2 on the centre line.
    let p1 = &cuts[0];
    assert_eq!((p1.net, p1.pipe), (storm, 0));
    assert!((p1.offset + 5.0).abs() < 1e-6, "{}", p1.offset);
    let n = &app.nets[storm].net;
    let u = (90.0 - 20.6) / (99.4 - 20.6);
    assert!((p1.invert - (98.0 + (97.6 - 98.0) * u)).abs() < 1e-6, "{}", p1.invert);
    assert!((p1.zc() - (p1.invert + 0.3)).abs() < 1e-12 && (p1.top() - (p1.invert + 0.65)).abs() < 1e-12);
    assert!((p1.cover.unwrap() - (100.0 - p1.top())).abs() < 1e-9);
    assert_eq!(n.pipes[0].id, "P1");
    let w = &cuts[1];
    assert!(w.offset.abs() < 1e-6 && (w.invert - 98.8).abs() < 1e-9 && (w.half().1 - 0.11).abs() < 1e-12);
    // Their gap: centre to centre less both outside radii, side by side,
    // so the horizontal water–storm rule (1.0) applies.
    assert_eq!(gaps.len(), 1);
    let gp = &gaps[0];
    let want = 5.0f64.hypot(w.zc() - p1.zc()) - 0.35 - 0.11;
    assert!((gp.clear - want).abs() < 1e-9 && !gp.vertical && gp.required == 1.0 && gp.ok());
    // Labels carry kind, size, material, invert / crown and cover.
    let label = app.cut_label(p1);
    assert!(label.contains("Storm") && label.contains("P1") && label.contains("600 mm") && label.contains("Concrete") && label.contains("inv ") && label.contains("crown") && label.contains("cover"), "{label}");
    // On the 1:1 section map a pipe is a circle at its offset.
    let m = section_map(Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 300.0)), 97.0, 100.0);
    let (a, b) = m.half(0.35, 0.35);
    assert!((a - b).abs() < 1e-4 && (m.s_at(m.p(p1.offset, 0.0).x) + 5.0).abs() < 1e-3);
}

#[test]
fn an_invert_drag_changes_the_slope_and_rechecks_only_what_moved() {
    let (_t, mut app) = open("util-drag");
    let storm = net(&app, "Storm");
    let sewer_cover = |app: &UtilApp| app.conflicts.iter().filter(|c| c.a.network == "Sewer").cloned().collect::<Vec<_>>();
    let before_sewer = sewer_cover(&app);
    assert!(!before_sewer.is_empty(), "the shallow sewer has cover findings");
    assert!(!app.conflicts.iter().any(|c| c.kind == ConflictType::Clearance && c.pipes().contains("Storm")), "{:?}", app.conflicts);
    let slope0 = app.nets[storm].net.slope(0);
    // Drag P1's upstream end up to 98.6: at WP1 (station 60) the storm crown
    // comes within the 0.3 m vertical rule of the water pipe.
    app.begin_drag(Grip::PipeEnd { net: storm, pipe: 0, end: false });
    app.drag_to(98.4);
    app.drag_to(98.6);
    app.end_drag();
    let n = &app.nets[storm].net;
    assert_eq!(n.pipes[0].inv_start, 98.6);
    assert!(n.pipes[0].locked);
    let len = n.length(0);
    assert!((n.slope(0) - (98.6 - 97.6) / len).abs() < 1e-12 && n.slope(0) > slope0);
    let r = app.last_recheck.clone().unwrap();
    assert_eq!((r.network.as_str(), r.pipes.clone(), r.structures.clone(), r.rules_for.clone()), ("Storm", vec!["P1".to_owned()], vec!["S1".to_owned(), "S2".to_owned()], vec!["Storm".to_owned()]));
    // The clash is found; the sewer's findings were kept, not rechecked.
    let clash = app.conflicts.iter().find(|c| c.what == "crossing" && c.pipes().contains("Storm pipe P1") && c.pipes().contains("Water pipe WP1")).expect("a crossing finding");
    assert!(matches!(clash.kind, ConflictType::Clearance | ConflictType::Hard));
    let after_sewer = sewer_cover(&app);
    assert_eq!(after_sewer.len(), before_sewer.len());
    for (a, b) in after_sewer.iter().zip(&before_sewer) {
        assert_eq!((a.kind, &a.a, a.measured, a.x, a.y), (b.kind, &b.a, b.measured, b.x, b.y));
    }
    assert!(r.kept >= before_sewer.len() && r.found >= 1);
    // The problems list holds it, and a click there zooms to it.
    let i = app.problems.iter().position(|p| p.text.contains("Water pipe WP1") && p.text.contains("Storm pipe P1")).unwrap();
    app.station = 10.0;
    app.zoom_to(i);
    assert!((app.station - 60.0).abs() < 0.5, "{}", app.station);
    assert!(matches!(app.selected, Some(Sel::Pipe(..))));
    // One drag is one undo step.
    assert!(app.can_undo());
    app.undo();
    assert_eq!(app.nets[storm].net.pipes[0].inv_start, 98.0);
}

#[test]
fn undo_and_redo_walk_the_edits() {
    let (_t, mut app) = open("util-undo");
    let storm = net(&app, "Storm");
    let water = net(&app, "Water");
    let c0 = app.conflicts.clone();
    app.set_struct_invert(storm, 1, 97.0).unwrap();
    // S2's lowest invert (P2's start 97.5) moves to 97.0: every end there by −0.5.
    let n = &app.nets[storm].net;
    assert_eq!((n.pipes[0].inv_end, n.pipes[1].inv_start), (97.1, 97.0));
    app.set_rim(storm, 1, 100.4).unwrap();
    app.set_size(storm, 0, 0.75).unwrap();
    let p = &app.nets[storm].net.pipes[0];
    assert_eq!((p.nominal, p.wall, p.shape), (Some(0.75), Some(0.06), PipeShapeCircular(0.75)));
    app.lower_water(water, 0, 20.0, 40.0, -0.8, 45.0).unwrap();
    assert!(!app.nets[water].net.pipes[0].profile.is_empty());
    assert_eq!(app.undo.len(), 4);
    let edited: Vec<PipeNetwork> = app.nets.iter().map(|n| n.net.clone()).collect();
    for _ in 0..4 {
        app.undo();
    }
    assert!(!app.dirty() && !app.can_undo() && app.can_redo());
    assert_eq!(app.conflicts, c0, "back to the first check");
    for _ in 0..4 {
        app.redo();
    }
    assert_eq!(app.nets.iter().map(|n| n.net.clone()).collect::<Vec<_>>(), edited);
    // A new edit drops the redo list.
    app.undo();
    app.set_sump(storm, 0, 0.3).unwrap();
    assert!(!app.can_redo());
    // A bad value is refused and changes nothing.
    assert!(app.set_sump(storm, 0, -1.0).is_err());
    assert!(app.set_material(storm, 0, "Unobtainium").is_err());
    assert!(app.lower_water(storm, 0, 1.0, 2.0, -1.0, 45.0).is_err());
}

#[allow(non_snake_case)]
fn PipeShapeCircular(d: f64) -> civil_engine::hydraulics::pipenet::PipeShape {
    civil_engine::hydraulics::pipenet::PipeShape::Circular { d }
}

#[test]
fn a_save_writes_the_changed_network_and_leaves_the_others() {
    let (t, mut app) = open("util-save");
    let storm = net(&app, "Storm");
    let file = |n: &str| std::fs::read(pipenet::network_path(t.path(), n)).unwrap();
    let (water0, sewer0) = (file("Water"), file("Sewer"));
    assert_eq!(app.save().unwrap(), "Nothing to save");
    app.set_pipe_invert(storm, 1, true, 96.9).unwrap();
    assert!(app.dirty());
    let msg = app.save().unwrap();
    assert!(msg.contains("Storm"), "{msg}");
    assert!(!app.dirty());
    let (_, back) = pipenet::load_network(t.path(), "Storm").unwrap();
    assert_eq!(back, app.nets[storm].net);
    assert_eq!(back.pipes[1].inv_end, 96.9);
    assert_eq!((file("Water"), file("Sewer")), (water0, sewer0), "the other networks are untouched");
    // One version-history save naming the network and the alignments
    // whose views show it, finished, so the plugin's watcher redraws it.
    let p = Project::new("x", t.path());
    let saves = history::saves(&p);
    assert_eq!(saves.len(), 1);
    assert_eq!(saves[0].networks, ["Storm"]);
    assert_eq!(saves[0].view_alignments, ["Main"]);
    assert!(history::finished(&p, &saves[0].id) && !saves[0].drawn);
    assert!(saves[0].files.iter().any(|f| f.path.ends_with("Storm.json") && f.existed));
    // Discard drops what is not saved.
    app.set_rim(storm, 0, 101.0).unwrap();
    app.discard();
    assert!(!app.dirty() && app.nets[storm].net.structures[0].rim == 100.0);
}

#[test]
fn open_refuses_unknown_names_and_selects_the_network() {
    let t = TempDir::new("util-open");
    utility_project(t.path());
    assert!(UtilApp::open_folder(t.path().to_path_buf(), Some("Nope"), None, None).err().unwrap().contains("No alignment 'Nope'"));
    assert!(UtilApp::open_folder(t.path().to_path_buf(), None, Some("Nope"), None).err().unwrap().contains("No pipe network 'Nope'"));
    let app = UtilApp::open_folder(t.path().to_path_buf(), None, Some("water"), None).unwrap();
    assert_eq!(app.alignment().map(|(n, _)| n.as_str()), Some("Main"));
    assert_eq!(app.selected, Some(Sel::Pipe(net(&app, "Water"), 0)));
    let empty = TempDir::new("util-empty");
    assert!(UtilApp::open_folder(empty.path().to_path_buf(), None, None, None).err().unwrap().contains("no pipe networks"));
}

#[test]
fn a_driven_window_selects_drags_and_saves() {
    let (t, mut app) = open("util-drive");
    let storm = net(&app, "Storm");
    // A first frame lays the panes out; then the grip's place on screen.
    drive(&mut app, "press Network: Storm");
    assert_eq!(app.selected, Some(Sel::Pipe(storm, 0)));
    let m = app.last_prof.expect("the profile was drawn");
    let g = app.profile();
    let (_, s, z) = app.grips(&g).into_iter().find(|(gr, _, _)| *gr == Grip::Rim(storm, 1)).unwrap();
    let from = m.p(s, z);
    // A driven drag's last move lands 1¼ of the way (drive.rs): aim at 0.4
    // to end 0.5 up.
    let to = m.p(s, z + 0.4);
    drive(
        &mut app,
        &format!(
            "drag {} {} {} {}
             press Problem 1
             press Save",
            from.x, from.y, to.x, to.y
        ),
    );
    let rim = app.nets[storm].net.structures[1].rim;
    assert!((rim - 100.5).abs() < 0.05, "the rim followed the drag: {rim}");
    assert!(!app.dirty(), "{:?}", app.status);
    let (_, back) = pipenet::load_network(t.path(), "Storm").unwrap();
    assert_eq!(back.structures[1].rim, rim);
    println!("{}", app.state_line());
    // Typed values in the properties panel.
    drive(
        &mut app,
        "press Network: Storm
         press Invert end
         key ctrl+a
         type 97.25
         key enter",
    );
    assert_eq!(app.nets[storm].net.pipes[0].inv_end, 97.25);
    drive(&mut app, "press Undo");
    assert_eq!(app.nets[storm].net.pipes[0].inv_end, 97.6);
}

/// Hunt 5: this window alone wrote a station as a plain number (`Section
/// at 147.34`); it reads as in every other window now.
#[test]
fn stations_read_as_in_every_other_window() {
    use crate::hunt5_tests::{value_of, Headless};
    let (_t, mut app) = open("util-station-text");
    app.station = 47.336;
    assert_eq!(app.station_text(app.station, 2), "0+047.34");
    let mut h = Headless::new();
    h.settle(&mut app, 4);
    assert!(h.reads("Section at 0+047.34"), "{:?}", h.texts);
    assert_eq!(value_of("Station").as_deref(), Some("0+047.34"));
}
