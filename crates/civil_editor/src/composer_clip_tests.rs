// SPDX-License-Identifier: GPL-3.0-only
//! Headless frame tests of copy/paste, mirror, Move up/down and the Shapes
//! table (composer_clip.rs), on a synthetic piece in a temporary library.

use super::super::TableView;
use super::*;
use civil_engine::corridor::Side;
use civil_engine::subassembly::{
    CodeWarning, LinkTemplate, Mark, ParamValue, PointTemplate, RuleTemplate, ShapeTemplate, Subassembly, VERSION,
};
use civil_engine::test_support::TempDir;

const VIEW: egui::Rect = egui::Rect { min: egui::Pos2::ZERO, max: egui::pos2(800.0, 600.0) };

fn point(name: &str, from: Option<&str>, dx: f64, dy: f64) -> PointTemplate {
    PointTemplate { rme: Vec::new(),
        name: name.to_owned(),
        codes: Vec::new(),
        line_by_name: false,
        from: from.map(str::to_owned),
        rule: RuleTemplate::DeltaXY { dx: ParamValue::Number(dx), dy: ParamValue::Number(dy) },
        reverse: false,
        superelevation: false,
        shoulder: false,
        target: None,
        elevation_target: None,
        mark: Mark::Always,
        auxiliary: false,
    }
}

fn link(from: &str, to: &str) -> LinkTemplate {
    LinkTemplate { rme: Vec::new(), from: from.to_owned(), to: to.to_owned(), codes: Vec::new(), mark: Mark::Always, auxiliary: false }
}

/// A box 1 m wide and 0.3 m deep: P1 on the origin, P2 out, P3 under P2,
/// P4 under P1.
fn slab(name: &str) -> Subassembly {
    Subassembly {
        version: VERSION,
        name: name.to_owned(),
        side: Side::Right,
        parameters: Vec::new(),
        targets: Vec::new(),
        geometry: Vec::new(),
        points: vec![point("P1", None, 0.0, 0.0), point("P2", Some("P1"), 1.0, 0.0), point("P3", Some("P2"), 0.0, -0.3), point("P4", Some("P1"), 0.0, -0.3)],
        links: vec![link("P1", "P2"), link("P2", "P3"), link("P3", "P4"), link("P4", "P1")],
        shapes: Vec::new(),
        logic: None,
    }
}

fn open(dir: &TempDir, sub: &Subassembly) -> ComposerApp {
    sub.save(&dir.path().join(format!("{}.json", sub.name))).unwrap();
    let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
    app.open_named(&sub.name);
    app.fit(VIEW);
    app.draw.grid_text = "0".to_owned();
    app
}

fn sub(app: &ComposerApp) -> &Subassembly {
    &app.open.as_ref().unwrap().sub
}

fn placed(app: &ComposerApp, name: &str) -> (f64, f64) {
    app.open.as_ref().unwrap().bones.as_ref().unwrap().get(name).unwrap()
}

fn at(app: &ComposerApp, name: &str) -> egui::Pos2 {
    let (x, y) = placed(app, name);
    app.screen_of(x, y, VIEW)
}

fn status(app: &ComposerApp) -> String {
    app.status.as_ref().map(|s| s.text.clone()).unwrap_or_default()
}

fn order(app: &ComposerApp) -> String {
    sub(app).points.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(" ")
}

fn many(points: &[&str]) -> Selection {
    Selection::of(points.iter().map(|p| (*p).to_owned()).collect(), Vec::new())
}

/// One frame of the canvas and the keys with these events; with none, the
/// table is drawn too (it would lie over the canvas and take its clicks).
fn frame(app: &mut ComposerApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    let table = events.is_empty();
    let input = egui::RawInput { screen_rect: Some(VIEW), events, ..Default::default() };
    let mut output = ctx.run_ui(input, |ui| {
        app.canvas(ui, VIEW);
        app.draw_keys(ui);
        if table {
            app.table_panel(ui);
        }
    });
    output.textures_delta.clear();
}

fn click(app: &mut ComposerApp, ctx: &egui::Context, pos: egui::Pos2) {
    let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() };
    frame(app, ctx, vec![egui::Event::PointerMoved(pos)]);
    frame(app, ctx, vec![button(true)]);
    frame(app, ctx, vec![button(false)]);
}

#[test]
fn ctrl_c_and_ctrl_v_paste_on_a_clicked_point_here_and_in_another_piece() {
    let dir = TempDir::new("clip-paste");
    let mut app = open(&dir, &slab("Slab"));
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    let before = sub(&app).clone();

    // Ctrl+V with nothing copied says so; Ctrl+C with nothing selected too.
    frame(&mut app, &ctx, vec![egui::Event::Paste("some other text".to_owned())]);
    assert!(status(&app).contains("Nothing is copied yet"), "{}", status(&app));
    frame(&mut app, &ctx, vec![egui::Event::Copy]);
    assert!(status(&app).contains("Select points"), "{}", status(&app));

    app.selected = many(&["P2", "P3"]);
    frame(&mut app, &ctx, vec![egui::Event::Copy]);
    assert!(status(&app).starts_with("Copied 2 points, 1 link and 0 shapes"), "{}", status(&app));
    let text = serde_json::to_string(app.clip.clip.as_ref().unwrap()).unwrap();
    frame(&mut app, &ctx, vec![egui::Event::Paste(text.clone())]);
    assert_eq!(app.clip.pick, Some(Pick::Paste));
    assert!(status(&app).starts_with("Paste: click the point"), "{}", status(&app));

    // A click on nothing keeps waiting; Esc cancels; the piece is as it was.
    let empty = app.screen_of(0.5, -0.15, VIEW);
    click(&mut app, &ctx, empty);
    assert!(status(&app).starts_with("No point is there."), "{}", status(&app));
    assert_eq!(app.clip.pick, Some(Pick::Paste));
    frame(&mut app, &ctx, vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::default() }]);
    assert_eq!(app.clip.pick, None);
    assert_eq!(sub(&app), &before);

    // The click on P4 pastes from it: fresh names, the same structure.
    app.paste_start(None);
    let p4 = at(&app, "P4");
    click(&mut app, &ctx, p4);
    assert_eq!(app.clip.pick, None);
    assert_eq!(order(&app), "P1 P2 P3 P4 P5 P6");
    let new = sub(&app);
    assert_eq!((new.points[4].from.as_deref(), new.points[5].from.as_deref()), (Some("P4"), Some("P5")));
    assert_eq!((new.links[4].from.as_str(), new.links[4].to.as_str()), ("P5", "P6"));
    assert_eq!(placed(&app, "P6"), (1.0, -0.6));
    assert_eq!(app.selected, Selection::Many { points: vec!["P5".to_owned(), "P6".to_owned()], links: vec![5], shapes: Vec::new() });
    assert!(status(&app).starts_with("Pasted 2 points from 'Slab' on 'P4'."), "{}", status(&app));
    assert_eq!(app.draw.history_depth().0, 1, "one Undo step");
    app.subassembly_undo();
    assert_eq!(sub(&app), &before);

    // Another piece (another window) takes the copy from the clipboard text.
    let mut other_piece = slab("Other");
    other_piece.points.truncate(1);
    other_piece.points[0] = point("A", None, 2.0, 0.5);
    other_piece.links.clear();
    let mut other = open(&dir, &other_piece);
    frame(&mut other, &ctx, vec![egui::Event::Paste(text)]);
    assert_eq!(other.clip.pick, Some(Pick::Paste));
    let a = at(&other, "A");
    click(&mut other, &ctx, a);
    assert_eq!(order(&other), "A P1 P2");
    assert_eq!(placed(&other, "P2"), (3.0, 0.2));
    assert!(status(&other).starts_with("Pasted 2 points from 'Slab' on 'A'."), "{}", status(&other));
}

#[test]
fn mirror_and_mirror_copy_take_the_line_from_a_clicked_point() {
    let dir = TempDir::new("clip-mirror");
    let mut app = open(&dir, &slab("Slab"));
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    let before = sub(&app).clone();

    app.mirror_start(true);
    assert!(status(&app).contains("Select the points"), "{}", status(&app));
    assert_eq!(app.clip.pick, None);

    app.selected = many(&["P2", "P3"]);
    app.mirror_start(true);
    assert_eq!(app.clip.pick, Some(Pick::Mirror { copy: true }));
    // The prompt is drawn, and a drag while waiting selects nothing.
    frame(&mut app, &ctx, Vec::new());
    let p1 = at(&app, "P1");
    click(&mut app, &ctx, p1);
    assert_eq!(order(&app), "P1 P2 P3 P4 P5 P6");
    assert_eq!((placed(&app, "P5"), placed(&app, "P6")), ((-1.0, 0.0), (-1.0, -0.3)));
    let ends: Vec<(&str, &str)> = sub(&app).links[4..].iter().map(|l| (l.from.as_str(), l.to.as_str())).collect();
    assert_eq!(ends, vec![("P1", "P5"), ("P5", "P6"), ("P6", "P4")], "the links to points on the line come along");
    assert_eq!(app.selected, Selection::Many { points: vec!["P5".to_owned(), "P6".to_owned()], links: vec![5, 6, 7], shapes: Vec::new() });
    assert!(status(&app).starts_with("Mirrored a copy about the vertical line through 'P1'."), "{}", status(&app));
    app.subassembly_undo();
    assert_eq!(sub(&app), &before);

    // Mirror (move) about the origin, by the origin's cross.
    app.selected = many(&["P2", "P3"]);
    app.mirror_start(false);
    app.pick_done(None);
    assert_eq!(order(&app), "P1 P2 P3 P4");
    assert_eq!((placed(&app, "P2"), placed(&app, "P3")), ((-1.0, 0.0), (-1.0, -0.3)));
    assert_eq!(sub(&app).links, before.links);
    assert_eq!(app.selected, many(&["P2", "P3"]));
}

#[test]
fn move_up_and_down_reorder_the_points_table_and_say_why_not() {
    let dir = TempDir::new("clip-order");
    let mut app = open(&dir, &slab("Slab"));
    let ctx = egui::Context::default();
    app.selected = Selection::Point("P4".to_owned());
    frame(&mut app, &ctx, Vec::new());
    app.move_selected_point(true);
    app.move_selected_point(true);
    assert_eq!(order(&app), "P1 P4 P2 P3");
    assert_eq!(status(&app), "Moved 'P4' up: it is point 2 of 4.");
    assert_eq!(app.selected, Selection::Point("P4".to_owned()));
    app.move_selected_point(true);
    assert_eq!(order(&app), "P1 P4 P2 P3");
    assert!(status(&app).contains("cannot go above 'P1': 'P4' starts from 'P1'"), "{}", status(&app));
    app.selected = Selection::Point("P2".to_owned());
    app.move_selected_point(false);
    assert!(status(&app).contains("cannot go below 'P3': 'P3' starts from 'P2'"), "{}", status(&app));
    assert_eq!(app.draw.history_depth().0, 2);
    app.subassembly_undo();
    assert_eq!(order(&app), "P1 P2 P4 P3");
    frame(&mut app, &ctx, Vec::new());
}

#[test]
fn the_shapes_table_selects_and_save_lists_a_shape_code_the_library_lacks() {
    let dir = TempDir::new("clip-shapes");
    let mut piece = slab("Slab");
    piece.shapes.push(ShapeTemplate { rme: Vec::new(), name: "S1".to_owned(), code: Some("Mystery".to_owned()), points: vec!["P1".into(), "P2".into(), "P3".into(), "P4".into()], look: None });
    piece.shapes.push(ShapeTemplate { rme: Vec::new(), name: "S2".to_owned(), code: None, points: vec!["P1".into(), "P2".into(), "P3".into()], look: None });
    let mut app = open(&dir, &piece);
    let ctx = egui::Context::default();
    app.table = TableView::Shapes;
    frame(&mut app, &ctx, Vec::new());
    app.shape_row_pick(1, false);
    assert_eq!(app.selected, Selection::Shape(1));
    app.shape_row_pick(2, true);
    assert_eq!(app.selected, Selection::Many { points: Vec::new(), links: Vec::new(), shapes: vec![1, 2] });
    app.shape_row_pick(1, true);
    assert_eq!(app.selected, Selection::Shape(2));
    frame(&mut app, &ctx, Vec::new());

    // The library must list shape codes for one to be missing from it.
    app.codes.add_shape("Asphalt").unwrap();
    assert!(app.request_save());
    let warnings = app.warnings.clone().expect("Save asks first");
    let shapes: Vec<&CodeWarning> = warnings.iter().filter(|w| matches!(w, CodeWarning::Shape { .. })).collect();
    assert_eq!(shapes, vec![&CodeWarning::Shape { shape: "S1".to_owned(), code: "Mystery".to_owned() }]);
    assert!(shapes[0].message().contains("'Mystery', which is not in the library"));
}

#[test]
fn auxiliary_points_and_links_are_added_drawn_listed_toggled_and_mirrored() {
    use super::super::draw::Tool;
    let dir = TempDir::new("clip-auxiliary");
    let mut app = open(&dir, &slab("Slab"));
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());

    // Add point with the Auxiliary tick: AP1, from P2, with an auxiliary link.
    app.draw.tool = Tool::AddPoint;
    app.ptools.auxiliary = true;
    app.selected = Selection::Point("P2".to_owned());
    let p2 = at(&app, "P2");
    app.point_tool_click(p2 + egui::vec2(60.0, -40.0), VIEW);
    let ap = sub(&app).points.last().unwrap().clone();
    assert_eq!(ap.name, "AP1", "{}", status(&app));
    assert!(ap.auxiliary && sub(&app).links.last().unwrap().auxiliary);
    assert!(status(&app).contains("auxiliary"), "{}", status(&app));

    // Add link with the tick: P3 to AP1, auxiliary.
    app.draw.tool = Tool::AddLink;
    let (p3, ap1) = (at(&app, "P3"), at(&app, "AP1"));
    app.point_tool_click(p3, VIEW);
    app.point_tool_click(ap1, VIEW);
    let last = sub(&app).links.last().unwrap();
    assert!((last.from.as_str(), last.to.as_str()) == ("P3", "AP1") && last.auxiliary, "{last:?} {}", status(&app));

    // The canvas (dashed, dim) and both tables (an Aux column) draw.
    app.draw.tool = Tool::Select;
    app.ptools.auxiliary = false;
    for table in [TableView::Points, TableView::Links] {
        app.table = table;
        frame(&mut app, &ctx, Vec::new());
    }
    assert_eq!(super::super::aux_cell(true), "aux");

    // AP1 is no corridor output and needs no code; a P point reads it.
    let piece = sub(&app).clone();
    assert!(piece.code_warnings(&Default::default()).iter().all(|w| !w.message().contains("AP1")));
    let placed = piece.resolve().unwrap().place(None).unwrap();
    assert!(placed.points.iter().all(|p| !p.0.starts_with("AP1")));
    assert_eq!(placed.links.len(), 4, "only the slab's own links");

    // Properties' tick: P4 auxiliary and back, one Undo step each.
    let depth = app.draw.history_depth().0;
    app.set_auxiliary(&["P4".to_owned()], &[], true);
    assert!(sub(&app).points[3].auxiliary, "{}", status(&app));
    assert_eq!(app.draw.history_depth().0, depth + 1);
    app.draw_history(true);
    assert!(!sub(&app).points[3].auxiliary);

    // Mirror copy of AP1 about the origin: an auxiliary AP2.
    let mirrored = sub(&app).mirror_selection(&["AP1".to_owned()], &[], &[], None, true).unwrap();
    let copy = mirrored.sub.points.last().unwrap();
    assert!(copy.auxiliary && copy.name == "AP2", "{}", copy.name);
}
