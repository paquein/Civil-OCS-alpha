// SPDX-License-Identifier: GPL-3.0-only
//! Tests of the shape tool, the point drag and the measure
//! (composer_shapes.rs), on a synthetic piece in a temporary library.

use super::*;
use civil_engine::corridor::Side;
use civil_engine::subassembly::{
    LinkTemplate, Mark, ParamValue, Parameter, ParameterValue, PointTemplate, RuleTemplate, Subassembly, VERSION,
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

/// A hand-written box 1 m wide and 0.3 m deep: P1 on the origin, P2 out,
/// P3 under P2, P4 under P1.
fn slab() -> Subassembly {
    Subassembly {
        version: VERSION,
        name: "Slab".to_owned(),
        side: Side::Right,
        parameters: vec![Parameter::new("Width".to_owned(), ParameterValue::Number(1.0))],
        targets: Vec::new(),
        geometry: Vec::new(),
        points: vec![
            point("P1", None, 0.0, 0.0),
            point("P2", Some("P1"), 1.0, 0.0),
            point("P3", Some("P2"), 0.0, -0.3),
            point("P4", Some("P1"), 0.0, -0.3),
        ],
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

fn at(app: &ComposerApp, name: &str) -> egui::Pos2 {
    let (x, y) = placed(app, name);
    app.screen_of(x, y, VIEW)
}

fn placed(app: &ComposerApp, name: &str) -> (f64, f64) {
    app.open.as_ref().unwrap().bones.as_ref().unwrap().get(name).unwrap()
}

fn sub(app: &ComposerApp) -> &Subassembly {
    &app.open.as_ref().unwrap().sub
}

fn status(app: &ComposerApp) -> String {
    app.status.as_ref().map(|s| s.text.clone()).unwrap_or_default()
}

fn rule<'a>(app: &'a ComposerApp, name: &str) -> &'a RuleTemplate {
    &sub(app).points.iter().find(|p| p.name == name).unwrap().rule
}

fn steps(app: &ComposerApp) -> usize {
    app.draw.history_depth().0
}

#[test]
fn a_shape_is_clicked_point_by_point_or_taken_from_the_loop_under_a_click() {
    let dir = TempDir::new("shapes-click");
    let mut app = open(&dir, &slab());
    app.draw.tool = Tool::AddShape;
    for name in ["P1", "P2", "P3"] {
        app.shape_click(at(&app, name), VIEW);
    }
    assert!(status(&app).contains("P1, P2, P3"), "{}", status(&app));
    app.shape_click(at(&app, "P2"), VIEW);
    assert!(status(&app).contains("in the outline already"));
    app.shape_click(at(&app, "P4"), VIEW);
    assert!(sub(&app).shapes.is_empty(), "nothing is made before the outline closes");
    app.shape_click(at(&app, "P1"), VIEW);
    assert_eq!(sub(&app).shapes.len(), 1);
    assert_eq!(sub(&app).shapes[0].points, ["P1", "P2", "P3", "P4"]);
    assert_eq!((sub(&app).shapes[0].name.as_str(), sub(&app).shapes[0].code.as_deref()), ("S1", None));
    assert_eq!(app.selected, Selection::Shape(1));
    assert_eq!(steps(&app), 1);
    app.subassembly_undo();
    assert!(sub(&app).shapes.is_empty());
    assert_eq!(app.selected.kept(sub(&app)), Selection::None);

    // Enter closes an outline too; three points are enough.
    app.selected = Selection::None;
    for name in ["P2", "P3", "P4"] {
        app.shape_click(at(&app, name), VIEW);
    }
    app.finish_shape();
    assert_eq!(sub(&app).shapes[0].points, ["P2", "P3", "P4"]);
    app.subassembly_undo();

    // A shape code from codes.json, then one click inside the loop.
    app.new_code_name = "Pavement".to_owned();
    app.add_shape_code();
    assert_eq!(app.codes.shapes, ["Pavement"]);
    assert_eq!(PCodeLibrary::load(&PCodeLibrary::path(dir.path())).unwrap().shapes, ["Pavement"]);
    app.new_code_name = "pavement".to_owned();
    app.add_shape_code();
    assert!(status(&app).contains("already in the library"));
    app.stools.code = Some("Pavement".to_owned());
    app.shape_click(app.screen_of(0.5, -0.15, VIEW), VIEW);
    assert_eq!(sub(&app).shapes.len(), 1, "{}", status(&app));
    assert_eq!(sub(&app).shapes[0].code.as_deref(), Some("Pavement"));
    assert_eq!(sub(&app).shapes[0].points.len(), 4);
    app.shape_click(app.screen_of(0.5, 0.2, VIEW), VIEW);
    assert!(status(&app).contains("No closed loop"), "{}", status(&app));
    assert_eq!(sub(&app).shapes.len(), 1);

    // Saved, it is in the file, and the corridor reads its code as the
    // quantity material.
    app.request_save();
    app.save_anyway();
    let saved = Subassembly::load(&dir.path().join("Slab.json")).unwrap();
    assert_eq!(saved.shapes, sub(&app).shapes);
    assert_eq!(saved.resolve().unwrap().components[0].shapes[0].material(), "Pavement");
}

#[test]
fn a_shape_is_selected_by_its_area_edited_and_deleted_with_the_selection() {
    let dir = TempDir::new("shapes-edit");
    let mut piece = slab();
    piece.shapes.push(ShapeTemplateFor::triangle());
    let mut app = open(&dir, &piece);
    let inside = app.screen_of(0.8, -0.1, VIEW);
    app.click_select(inside, VIEW, false);
    assert_eq!(app.selected, Selection::Shape(1));
    app.click_select(app.screen_of(0.5, 0.2, VIEW), VIEW, false);
    assert_eq!(app.selected, Selection::None);
    // A point or a link under the click still wins over the area.
    app.click_select(at(&app, "P2"), VIEW, false);
    assert_eq!(app.selected, Selection::Point("P2".to_owned()));

    app.set_shape(1, "Base", Some("Gravel"));
    assert_eq!((sub(&app).shapes[0].name.as_str(), sub(&app).shapes[0].code.as_deref()), ("Base", Some("Gravel")));
    app.shape_point(1, "P4", true);
    assert_eq!(sub(&app).shapes[0].points, ["P1", "P2", "P3", "P4"]);
    app.shape_point(1, "P2", false);
    assert_eq!(sub(&app).shapes[0].points, ["P1", "P3", "P4"]);
    app.shape_point(1, "P1", false);
    assert!(status(&app).contains("at least three points"), "{}", status(&app));
    assert_eq!(steps(&app), 3, "each change is one Undo step; a refused one is none");

    // Shift+click adds the shape to a selection; Delete takes all of it.
    app.selected = Selection::Link(1);
    app.click_select(app.screen_of(0.3, -0.25, VIEW), VIEW, true);
    assert_eq!(app.selected, Selection::Many { points: Vec::new(), links: vec![1], shapes: vec![1] });
    let before = sub(&app).clone();
    app.delete_selected();
    assert!(sub(&app).shapes.is_empty());
    assert_eq!(sub(&app).links.len(), 3);
    assert!(status(&app).contains("link 1 and shape 'Base'"), "{}", status(&app));
    app.subassembly_undo();
    assert_eq!(sub(&app), &before);
    // A shape alone goes with Delete too.
    app.selected = Selection::Shape(1);
    app.delete_selected();
    assert!(sub(&app).shapes.is_empty());
    assert_eq!(app.selected, Selection::None);
}

/// The test shape: the slab's upper right half.
struct ShapeTemplateFor;
impl ShapeTemplateFor {
    fn triangle() -> civil_engine::subassembly::ShapeTemplate {
        civil_engine::subassembly::ShapeTemplate { rme: Vec::new(),
            name: "S1".to_owned(),
            code: None,
            points: ["P1", "P2", "P3"].map(str::to_owned).to_vec(),
            look: None,
        }
    }
}

#[test]
fn dragging_a_selected_point_moves_it_live_and_is_one_undo_step() {
    let dir = TempDir::new("shapes-drag");
    let mut app = open(&dir, &slab());
    let before = sub(&app).clone();
    // Only a selected point drags: elsewhere the drag is the selection box.
    assert!(!app.drag_begin(at(&app, "P2"), VIEW));
    app.selected = Selection::Point("P2".to_owned());
    assert!(!app.drag_begin(app.screen_of(0.5, 0.2, VIEW), VIEW));
    assert!(!app.drag_begin(at(&app, "P3"), VIEW));
    assert!(app.drag_begin(at(&app, "P2"), VIEW));
    app.drag_to(app.screen_of(1.2, 0.05, VIEW), VIEW, false);
    let (x, y) = placed(&app, "P2");
    assert!((x - 1.2).abs() < 1e-6 && (y - 0.05).abs() < 1e-6, "live: {x}, {y}");
    app.drag_to(app.screen_of(1.5, 0.1, VIEW), VIEW, false);
    assert_eq!(steps(&app), 0, "no Undo step while the button is down");
    app.drag_end();
    let RuleTemplate::DeltaXY { dx: ParamValue::Number(dx), dy: ParamValue::Number(dy) } = rule(&app, "P2") else { panic!("the rule type is kept") };
    assert!((dx - 1.5).abs() < 1e-6 && (dy - 0.1).abs() < 1e-6);
    let (x3, y3) = placed(&app, "P3");
    assert!((x3 - 1.5).abs() < 1e-6 && (y3 + 0.2).abs() < 1e-6, "P3 starts from P2 and comes along");
    assert_eq!(steps(&app), 1);
    assert!(status(&app).starts_with("Moved point 'P2' to X 1.500, Y 0.100."), "{}", status(&app));
    app.subassembly_undo();
    assert_eq!(sub(&app), &before);
    app.subassembly_redo();
    assert!((placed(&app, "P2").0 - 1.5).abs() < 1e-6);
    app.subassembly_undo();

    // Esc puts it back; a drag that ends where it began is no step.
    assert!(app.drag_begin(at(&app, "P2"), VIEW));
    app.drag_to(app.screen_of(2.0, 0.3, VIEW), VIEW, false);
    app.shapes_escape();
    assert_eq!(sub(&app), &before);
    assert!(app.drag_begin(at(&app, "P2"), VIEW));
    app.drag_to(app.screen_of(2.0, 0.3, VIEW), VIEW, false);
    app.drag_to(app.screen_of(1.0, 0.0, VIEW), VIEW, false);
    app.drag_end();
    assert_eq!(sub(&app), &before);
    assert_eq!(steps(&app), 0);

    // The grid rounds the place; another point takes it before the grid.
    app.draw.grid_text = "0.5".to_owned();
    assert!(app.drag_begin(at(&app, "P2"), VIEW));
    app.drag_to(app.screen_of(1.6, 0.2, VIEW), VIEW, false);
    assert_eq!(placed(&app, "P2"), (1.5, 0.0));
    let near_p4 = at(&app, "P4") + egui::vec2(4.0, -3.0);
    app.drag_to(near_p4, VIEW, false);
    assert_eq!(placed(&app, "P2"), (0.0, -0.3));
    app.shapes_escape();
}

#[test]
fn a_drag_keeps_a_value_that_follows_a_name_unless_shift_is_held() {
    let dir = TempDir::new("shapes-drag-bound");
    let mut piece = slab();
    let name = |text: &str| ParamValue::Name(text.to_owned());
    piece.points[1].rule = RuleTemplate::WidthSlope { width: name("Width"), slope: ParamValue::Number(0.0) };
    let mut app = open(&dir, &piece);
    app.selected = Selection::Point("P2".to_owned());
    // The width follows 'Width': the drag changes the slope only.
    assert!(app.drag_begin(at(&app, "P2"), VIEW));
    app.drag_to(app.screen_of(1.4, -0.02, VIEW), VIEW, false);
    let (x, y) = placed(&app, "P2");
    assert!((x - 1.0).abs() < 1e-6 && (y + 0.02).abs() < 1e-6, "{x}, {y}");
    app.drag_end();
    assert_eq!(rule(&app, "P2"), &RuleTemplate::WidthSlope { width: name("Width"), slope: ParamValue::Number(-2.0) });
    assert!(status(&app).contains("Width follows 'Width'") && status(&app).contains("Shift-drag"), "{}", status(&app));
    app.subassembly_undo();

    // Shift: the width becomes a number and the point goes all the way.
    assert!(app.drag_begin(at(&app, "P2"), VIEW));
    app.drag_to(app.screen_of(1.4, -0.028, VIEW), VIEW, true);
    app.drag_end();
    assert_eq!(rule(&app, "P2"), &RuleTemplate::WidthSlope { width: ParamValue::Number(1.4), slope: ParamValue::Number(-2.0) });
    assert!(status(&app).contains("no longer follows Width (Width)"), "{}", status(&app));
    app.subassembly_undo();

    // Both values follow names: the drag is refused, naming the field, and
    // leaves no Undo step.
    let doc = app.open.as_mut().unwrap();
    doc.sub.parameters.push(Parameter::new("Fall".to_owned(), ParameterValue::Number(0.0)));
    doc.sub.points[1].rule = RuleTemplate::WidthSlope { width: name("Width"), slope: name("Fall") };
    let before = doc.sub.clone();
    let depth = steps(&app);
    assert!(app.drag_begin(at(&app, "P2"), VIEW));
    app.drag_to(app.screen_of(1.4, -0.02, VIEW), VIEW, false);
    app.drag_end();
    assert_eq!(sub(&app), &before);
    assert_eq!(steps(&app), depth);
    assert!(status(&app).contains("Width follows 'Width'") && status(&app).contains("cannot move it"), "{}", status(&app));
}

#[test]
fn measure_takes_two_clicks_and_esc_clears_it() {
    let dir = TempDir::new("shapes-measure");
    let mut app = open(&dir, &slab());
    app.draw.tool = Tool::Measure;
    assert!(app.measure_now().is_none());
    app.measure_click(at(&app, "P1"), VIEW);
    assert!(status(&app).contains("click the other end"));
    // Before the second click the measure follows the pointer.
    app.stools.hover = Some(app.anchor_at(app.screen_of(0.5, 0.5, VIEW), VIEW));
    let (live, ..) = app.measure_now().unwrap();
    assert!((live.dx - 0.5).abs() < 1e-6 && (live.slope.unwrap() - 100.0).abs() < 1e-3);
    app.measure_click(at(&app, "P3"), VIEW);
    let (measure, from, to) = app.measure_now().unwrap();
    assert_eq!((from, to), ((0.0, 0.0), (1.0, -0.3)), "both ends are on their points exactly");
    assert!((measure.distance - 1.09_f64.sqrt()).abs() < 1e-12);
    assert_eq!(status(&app), "Measure P1 to P3: \u{394}X 1.000  \u{394}Y -0.300  distance 1.044  slope -30.00%  angle -16.70\u{b0}");
    // A third click starts another measure; a bare place is an end too.
    app.measure_click(app.screen_of(0.25, 0.1, VIEW), VIEW);
    assert_eq!(app.stools.measure.len(), 1);
    assert_eq!(app.stools.measure[0].name, None);
    app.points_escape();
    assert!(app.stools.measure.is_empty() && app.measure_now().is_none());
    assert_eq!(sub(&app), &slab(), "a measure changes nothing");
}

/// One frame of the canvas with these pointer events.
fn frame(app: &mut ComposerApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    let input = egui::RawInput { screen_rect: Some(VIEW), events, ..Default::default() };
    let mut output = ctx.run_ui(input, |ui| {
        app.canvas(ui, VIEW);
        let ctx = ui.ctx().clone();
        app.properties_window(&ctx);
    });
    output.textures_delta.clear();
}

fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() }
}

#[test]
fn the_canvas_drags_a_selected_point_boxes_elsewhere_and_draws_every_tool() {
    let dir = TempDir::new("shapes-frames");
    let mut piece = slab();
    piece.shapes.push(ShapeTemplateFor::triangle());
    let mut app = open(&dir, &piece);
    let ctx = egui::Context::default();
    frame(&mut app, &ctx, Vec::new());
    let before = sub(&app).clone();

    // A left drag from P2, selected, to (1.5, 0.1).
    app.selected = Selection::Point("P2".to_owned());
    let (from, to) = (at(&app, "P2"), app.screen_of(1.5, 0.1, VIEW));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(from)]);
    frame(&mut app, &ctx, vec![button(from, true)]);
    for k in 1..=4 {
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(from + (to - from) * (k as f32 / 4.0))]);
    }
    assert!(app.stools.drag.is_some(), "the drag is on while the button is down");
    assert_ne!(sub(&app), &before, "and the point follows live");
    frame(&mut app, &ctx, vec![button(to, false)]);
    assert!(app.stools.drag.is_none());
    let (x, y) = placed(&app, "P2");
    assert!((x - 1.5).abs() < 0.01 && (y - 0.1).abs() < 0.01, "{x}, {y}");
    assert_eq!(steps(&app), 1);
    assert_eq!(app.selected, Selection::Point("P2".to_owned()), "no selection box was made");
    app.subassembly_undo();
    assert_eq!(sub(&app), &before);

    // The same drag from empty space is the selection box.
    let (from, to) = (app.screen_of(0.6, 0.2, VIEW), app.screen_of(1.3, -0.5, VIEW));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(from)]);
    frame(&mut app, &ctx, vec![button(from, true)]);
    for k in 1..=4 {
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(from + (to - from) * (k as f32 / 4.0))]);
    }
    frame(&mut app, &ctx, vec![button(to, false)]);
    assert_eq!(sub(&app), &before);
    assert_eq!(app.selected, Selection::Many { points: vec!["P2".to_owned(), "P3".to_owned()], links: vec![2], shapes: Vec::new() });

    // Every tool's overlay and the shape's Properties draw without a panic.
    app.selected = Selection::Shape(1);
    app.view_rect = Some(VIEW);
    frame(&mut app, &ctx, Vec::new());
    let shown = ctx.memory(|memory| memory.areas().visible_layer_ids().iter().any(|layer| layer.id == egui::Id::new(super::super::PROPERTIES_AREA)));
    assert!(shown, "a selected shape has a Properties window");
    app.draw.tool = Tool::AddShape;
    app.shape_click(at(&app, "P1"), VIEW);
    app.shape_click(at(&app, "P3"), VIEW);
    let hover = app.screen_of(0.4, -0.2, VIEW);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(hover)]);
    app.points_escape();
    // (The Properties window would cover P3: nothing selected hides it.)
    app.selected = Selection::None;
    app.draw.tool = Tool::Measure;
    let (a, b) = (at(&app, "P1"), at(&app, "P3"));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(a)]);
    frame(&mut app, &ctx, vec![button(a, true)]);
    frame(&mut app, &ctx, vec![button(a, false)]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(b)]);
    assert!(app.measure_now().is_some(), "one click, then the pointer");
    frame(&mut app, &ctx, vec![button(b, true)]);
    frame(&mut app, &ctx, vec![button(b, false)]);
    assert!(status(&app).starts_with("Measure P1 to P3"), "{}", status(&app));
}

/// F3.4: a swatch gives the shape its colour (the view fills with it), the
/// fill takes a pattern, Auto clears it; each is one Undo step.
#[test]
fn a_swatch_colours_the_shape_and_auto_clears_it() {
    use civil_engine::corridor::ShapeLook;
    let dir = TempDir::new("shapes-look");
    let mut s = slab();
    s.shapes.push(ShapeTemplateFor::triangle());
    let mut app = open(&dir, &s);
    assert_eq!(shape_fill(&sub(&app).shapes[0]), fill_colour("S1"), "no look: the code's (name's) colour");
    app.set_shape_look(1, Some(ShapeLook { color: 30, pattern: None }));
    assert_eq!(sub(&app).shapes[0].look, Some(ShapeLook { color: 30, pattern: None }));
    assert_eq!(shape_fill(&sub(&app).shapes[0]), egui::Color32::from_rgb(255, 127, 0));
    assert!(status(&app).starts_with("Shape 'S1' is orange."), "{}", status(&app));
    app.set_shape_look(1, Some(ShapeLook { color: 30, pattern: Some("GRAVEL".into()) }));
    assert!(status(&app).contains("filled GRAVEL"), "{}", status(&app));
    app.set_shape_look(1, None);
    assert_eq!(sub(&app).shapes[0].look, None);
    assert_eq!(steps(&app), 3);
    app.subassembly_undo();
    assert_eq!(sub(&app).shapes[0].look.as_ref().and_then(|l| l.pattern.as_deref()), Some("GRAVEL"));
}

/// F5: an RME code typed on a shape, a link and a point is kept in the
/// piece (one Undo step each), survives a save and a fresh open, and the
/// rates under the box come from the placed section.
#[test]
fn rme_codes_are_typed_on_a_shape_a_link_and_a_point() {
    use civil_engine::corridor::RmeKind;
    use civil_engine::subassembly::{parse_rme_codes, Subassembly};
    let dir = TempDir::new("shapes-rme");
    let mut s = slab();
    s.shapes.push(ShapeTemplateFor::triangle());
    let mut app = open(&dir, &s);
    let point = sub(&app).points[0].name.clone();
    app.set_rme(RmeKind::Shape, 1, "", &parse_rme_codes("CON-19, sub-2, con-19"));
    assert_eq!(sub(&app).shapes[0].rme, ["CON-19", "sub-2"]);
    assert_eq!(status(&app), "Shape 'S1' is measured for RME item CON-19, sub-2.");
    app.set_rme(RmeKind::Link, 1, "", &["SOD-1".to_owned()]);
    app.set_rme(RmeKind::Point, 0, &point, &["CURB-1".to_owned()]);
    assert_eq!((sub(&app).links[0].rme.as_slice(), sub(&app).points[0].rme.as_slice()), (&["SOD-1".to_owned()][..], &["CURB-1".to_owned()][..]));
    assert_eq!(steps(&app), 3);
    // The rates the box shows, from the bones as placed now.
    let doc = app.open.as_ref().unwrap();
    let bones = doc.bones.as_ref().unwrap();
    let rate = doc.sub.rme_rate(bones, RmeKind::Shape, 1, "").expect("the shape is placed");
    assert!(rate.contains("m\u{b3}/m") && rate.contains("m\u{b2}/m") && rate.ends_with("m thick"), "{rate}");
    assert_eq!(doc.sub.rme_rate(bones, RmeKind::Point, 0, &point).as_deref(), Some("1 m/m"));
    // Round trip through the file the composer writes.
    let path = dir.path().join("rme-round-trip.json");
    sub(&app).save(&path).unwrap();
    assert_eq!(&Subassembly::load(&path).unwrap(), sub(&app));
    // Clearing is an edit too; Undo brings the code back.
    app.set_rme(RmeKind::Shape, 1, "", &[]);
    assert!(sub(&app).shapes[0].rme.is_empty());
    assert_eq!(status(&app), "Shape 'S1' is no longer measured for RME.");
    app.subassembly_undo();
    assert_eq!(sub(&app).shapes[0].rme, ["CON-19", "sub-2"]);
}
