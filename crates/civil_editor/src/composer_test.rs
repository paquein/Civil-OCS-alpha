// SPDX-License-Identifier: GPL-3.0-only
//! The composer's live test, in a window of its own (composer plan, phase 4b;
//! ORCHESTRATOR.md Q9, Item 33).
//!
//! The Subassembly panel's **Live test** button opens a window (an egui
//! immediate viewport) that puts the open subassembly through the corridor's
//! own placement, [`Assembly::place_section`], against a made-up ground, and
//! draws the section with a handle per generic target (an offset slot is a
//! vertical line, an elevation slot a horizontal one); sliders move the ground
//! (cut and fill) and the cross slope (superelevation). The section follows at
//! once. The main window's view stays the plain bones throughout, and closing
//! this window ends the test.
//!
//! Nothing here is saved or written back: the test reads the open
//! subassembly and keeps its own values, so [`ComposerApp::has_unsaved`] is
//! what it was before. The values are dropped when another file opens.
//!
//! This is a child of `composer`, like `composer_draw.rs`; `composer.rs`
//! keeps only small hooks into it.

use std::collections::{BTreeMap, HashMap};

use civil_engine::corridor::{Placed, SectionSlopes, ORIGIN};
use civil_engine::subassembly::{PCodeLibrary, Subassembly, TargetKind, TOP_LINK};
use civil_engine::Point;
use eframe::egui::{self, Align2, FontId, RichText};

use super::ComposerApp;
use crate::control::{self, Kind, Named as _};
use crate::camera::Camera;
use crate::theme;

/// The window's viewport id, its starting size and the smallest it may be
/// made.
const VIEWPORT: &str = "composer-live-test";
const WINDOW_SIZE: [f32; 2] = [760.0, 520.0];
const WINDOW_MIN: [f32; 2] = [460.0, 300.0];
/// The inputs column's width, and the sliders' (so the labelled sliders fit
/// beside their values in it).
const INPUTS_WIDTH: f32 = 260.0;
const SLIDER_WIDTH: f32 = 90.0;
/// Screen points the fitted section keeps clear of the view's edge: enough
/// for a point's name, drawn beside it, to show whole at Fit.
const FIT_MARGIN: f32 = 64.0;
/// The handles are drawn big, labelled and picked generously, so a target is
/// easy to catch in the window's own view.
const HANDLE_RADIUS: f32 = 9.0;
const HANDLE_PICK: f32 = 16.0;
/// The ground slider's range (m above the origin), and the slope's (%).
const GROUND_RANGE: std::ops::RangeInclusive<f64> = -5.0..=5.0;
const GROUND_SLOPE_RANGE: std::ops::RangeInclusive<f64> = -50.0..=50.0;
/// The cross-slope slider's range (%).
const CROSS_RANGE: std::ops::RangeInclusive<f64> = -10.0..=10.0;

/// What the test is set to. `offsets` and `heights` are the target values
/// the user has dragged, by slot name; a slot with no entry is left as
/// designed.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveInputs {
    /// Whether there is a ground at all (marks and surface rules need one).
    pub ground_on: bool,
    /// The ground's height above the origin at offset 0, in metres.
    pub ground_level: f64,
    /// The ground's cross slope, percent (rising away from the centreline
    /// when positive on the right).
    pub ground_slope: f64,
    /// Whether the points marked for superelevation use `cross_slope`.
    pub super_on: bool,
    /// The lane cross slope, percent; negative goes down away from the
    /// centreline.
    pub cross_slope: f64,
    pub offsets: BTreeMap<String, f64>,
    pub heights: BTreeMap<String, f64>,
}

impl Default for LiveInputs {
    fn default() -> Self {
        Self {
            ground_on: true,
            ground_level: 0.0,
            ground_slope: 0.0,
            super_on: false,
            cross_slope: -2.0,
            offsets: BTreeMap::new(),
            heights: BTreeMap::new(),
        }
    }
}

/// The live test's state. The window's own camera lives here too: it is
/// fitted to the section when the window opens, and moved or zoomed on its
/// own so the main view's camera is never touched.
#[derive(Debug)]
pub struct LiveState {
    /// Whether the test window is open.
    pub on: bool,
    pub inputs: LiveInputs,
    /// The slot whose handle is being dragged.
    drag: Option<String>,
    camera: Camera,
    /// The window's view is fitted when it first draws at a size, and again
    /// when that size changes unless the user moved it.
    fitted: bool,
    fit_size: egui::Vec2,
    camera_touched: bool,
    /// The side and target state the Subassembly canvas and the Properties
    /// window's live condition check preview the piece as
    /// (composer_logic.rs).
    pub(super) preview_as: super::logic::PreviewAs,
}

impl Default for LiveState {
    fn default() -> Self {
        Self {
            on: false,
            inputs: LiveInputs::default(),
            drag: None,
            camera: Camera { center: Point::new(0.0, 0.0), scale: 1.0 },
            fitted: false,
            fit_size: egui::Vec2::ZERO,
            camera_touched: false,
            preview_as: super::logic::PreviewAs::default(),
        }
    }
}

impl LiveState {
    /// The **Live test** button: show the window. The values are kept from
    /// the last time it was open; the view frames the section again.
    pub fn open(&mut self) {
        self.on = true;
        self.drag = None;
        self.fitted = false;
        self.camera_touched = false;
    }

    /// The window closed (its own close, or the test ended): the main view is
    /// the plain bones again. The values stay for the next open.
    pub fn close(&mut self) {
        self.on = false;
        self.drag = None;
    }

    /// Another file opened: the test values belong to the old one.
    pub fn reset(&mut self) {
        self.inputs = LiveInputs::default();
        self.preview_as = super::logic::PreviewAs::default();
        self.drag = None;
        self.fitted = false;
        self.camera_touched = false;
    }
}

/// A target slot's handle on the canvas.
#[derive(Debug, Clone, PartialEq)]
pub struct Handle {
    pub slot: String,
    pub kind: TargetKind,
    /// The corridor's names of the points that follow this slot.
    pub points: Vec<String>,
    /// Where the handle sits: for an offset slot x is the target and y the
    /// first point's height; for an elevation slot y is the target and x the
    /// first point's offset. Surface slots have no handle (the ground does
    /// that), so this is the first point's own place.
    pub at: (f64, f64),
    /// The dragged value, if the slot has one.
    pub value: Option<f64>,
}

/// The subassembly placed by the corridor's own placement.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveSection {
    pub placed: Placed,
    pub handles: Vec<Handle>,
}

/// Which of the corridor's two target maps a slot feeds.
#[derive(Clone, Copy)]
enum Feeds {
    Offset,
    Height,
    Ground,
}

/// Place `sub` as the corridor would, with the test's ground, cross slope
/// and dragged targets. A subassembly the engine refuses, or a placement
/// that fails, is an `Err` with the engine's own words.
pub fn live_section(sub: &Subassembly, codes: &PCodeLibrary, inputs: &LiveInputs) -> Result<LiveSection, String> {
    let assembly = sub.resolve_with(codes).map_err(|error| format!("The subassembly does not resolve: {error}"))?;
    let component = assembly.components.first().ok_or_else(|| "The subassembly has no component".to_owned())?;
    if component.points.len() != sub.points.len() {
        return Err("The resolved points do not match the file's points".to_owned());
    }
    // The corridor's name of each template point, by position.
    let placed_name = |i: usize| component.points[i].name.clone();

    // The slots, and the points following each.
    let feeds = |kind: TargetKind, elevation_slot: bool| match (kind, elevation_slot) {
        (_, true) | (TargetKind::Elevation, _) => Feeds::Height,
        (TargetKind::Offset, _) => Feeds::Offset,
        (TargetKind::Surface, _) => Feeds::Ground,
    };
    let mut offset_targets: HashMap<String, f64> = HashMap::new();
    let mut height_targets: HashMap<String, f64> = HashMap::new();
    let mut slots: Vec<(String, TargetKind, Vec<String>)> = Vec::new();
    for def in &sub.targets {
        let mut points = Vec::new();
        for (i, p) in sub.points.iter().enumerate() {
            let uses = p.target.as_deref() == Some(def.name.as_str()) || p.elevation_target.as_deref() == Some(def.name.as_str());
            if !uses {
                continue;
            }
            let elevation_slot = p.elevation_target.as_deref() == Some(def.name.as_str());
            let (map, value) = match feeds(def.kind, elevation_slot) {
                Feeds::Offset => (Some(&mut offset_targets), inputs.offsets.get(&def.name)),
                Feeds::Height => (Some(&mut height_targets), inputs.heights.get(&def.name)),
                Feeds::Ground => (None, None),
            };
            if let (Some(map), Some(value)) = (map, value) {
                map.insert(placed_name(i), *value);
            }
            points.push(placed_name(i));
        }
        slots.push((def.name.clone(), def.kind, points));
    }

    let level = inputs.ground_level;
    let slope = inputs.ground_slope / 100.0;
    let ground = move |x: f64| Some(level + slope * x);
    let ground_ref: Option<&dyn Fn(f64) -> Option<f64>> = if inputs.ground_on { Some(&ground) } else { None };
    let slopes = inputs.super_on.then_some(SectionSlopes { left: inputs.cross_slope, right: inputs.cross_slope, rollover: None });

    let place = |offsets: &HashMap<String, f64>, heights: &HashMap<String, f64>| {
        assembly.place_section(ground_ref, offsets, heights, slopes).map_err(|error| format!("The placement was refused: {error}"))
    };
    let placed = place(&offset_targets, &height_targets)?;
    // Where the points sit with no target at all: a handle not yet dragged
    // starts there.
    let designed = if offset_targets.is_empty() && height_targets.is_empty() {
        placed.clone()
    } else {
        place(&HashMap::new(), &HashMap::new())?
    };

    let mut handles = Vec::new();
    for (slot, kind, points) in slots {
        let Some(first) = points.first() else { continue };
        let value = match kind {
            TargetKind::Offset => inputs.offsets.get(&slot).copied(),
            TargetKind::Elevation => inputs.heights.get(&slot).copied(),
            TargetKind::Surface => None,
        };
        // A slot an elevation_target names is an elevation handle even if
        // its kind says otherwise; the kind check at Save keeps that rare.
        let (px, py) = placed.get(first).or_else(|| designed.get(first)).unwrap_or((0.0, 0.0));
        let (dx, dy) = designed.get(first).unwrap_or((px, py));
        let at = match (kind, value) {
            (TargetKind::Offset, Some(v)) => (v, py),
            (TargetKind::Elevation, Some(v)) => (px, v),
            _ => (dx, dy),
        };
        handles.push(Handle { slot, kind, points, at, value });
    }
    Ok(LiveSection { placed, handles })
}

/// The section's bounds in the camera's world (northing up, easting right),
/// with the origin and the handles in them.
pub fn section_bounds(section: &LiveSection) -> Option<(Point, Point)> {
    let mut all: Vec<(f64, f64)> = section.placed.points.iter().map(|p| (p.1, p.2)).collect();
    all.extend(section.handles.iter().map(|h| h.at));
    let (mut min_x, mut min_y) = *all.first()?;
    let (mut max_x, mut max_y) = (min_x, min_y);
    for (x, y) in all {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    Some((Point::new(min_y, min_x), Point::new(max_y, max_x)))
}

impl ComposerApp {
    /// The test section, computed for the open file (`None` with no file).
    pub(super) fn live_result(&self) -> Option<Result<LiveSection, String>> {
        let doc = self.open.as_ref()?;
        Some(live_section(&doc.sub, &self.codes, &self.live.inputs))
    }

    /// The bounds the window's view frames while the test is on.
    pub(super) fn live_bounds(&self) -> Option<(Point, Point)> {
        if !self.live.on {
            return None;
        }
        self.live_result()?.ok().as_ref().and_then(section_bounds)
    }

    /// The live test's own window, while the test is on. An immediate egui
    /// viewport: the main window pauses while this one draws, in a real OS
    /// window of its own through eframe's glow backend.
    pub(super) fn live_window(&mut self, ctx: &egui::Context) {
        if !self.live.on {
            return;
        }
        let title = match &self.open {
            Some(doc) => format!("Live test — {}", doc.sub.name),
            None => "Live test".to_owned(),
        };
        let builder = egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size(WINDOW_SIZE)
            .with_min_inner_size(WINDOW_MIN);
        // The same UI for both classes: a window of its own in a real run,
        // and an egui window inside the main one in a driven run (`--drive`'s
        // `embed` step), where the shots and clicks can reach it.
        ctx.show_viewport_immediate(egui::ViewportId::from_hash_of(VIEWPORT), builder, |ui, class| {
            self.live_ui(ui, class);
        });
    }

    /// The window: the hint line at the top, the inputs on the left and the
    /// section with its handles in the rest.
    fn live_ui(&mut self, ui: &mut egui::Ui, class: egui::ViewportClass) {
        // The window's own close (its title bar's X) ends the test; the main
        // view is the plain bones again next frame. An embedded window has
        // no close of its own, and the main window's close is the main app's
        // to answer (it may still be cancelled).
        if class == egui::ViewportClass::Immediate && ui.ctx().input(|input| input.viewport().close_requested()) {
            self.live.close();
            return;
        }
        egui::Panel::top("composer-live-hint")
            .frame(theme::dock_frame())
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Drag the purple handles to move each target.").size(theme::font::HEADING).strong());
                    ui.label(RichText::new("Nothing here is saved.").size(theme::font::SMALL).color(theme::TEXT_DIM));
                });
            });
        egui::Panel::left("composer-live-inputs")
            .resizable(false)
            .exact_size(INPUTS_WIDTH)
            .frame(theme::side_frame())
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("composer-live-inputs-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.live_inputs(ui));
            });
        egui::CentralPanel::default().frame(theme::canvas_frame()).show(ui, |ui| {
            let rect = ui.available_rect_before_wrap();
            self.live_canvas(ui, rect);
        });
    }

    /// The inputs column: ground, superelevation, the target values and the
    /// buttons, then the engine's reason when the section cannot place.
    fn live_inputs(&mut self, ui: &mut egui::Ui) {
        if self.open.is_none() {
            ui.label(RichText::new("Open a subassembly to test it.").size(theme::font::SMALL).color(theme::TEXT_DIM));
            return;
        }
        // The value box and the slider's own text share the column with the
        // slider itself; a narrower slider keeps "cross slope %" whole.
        ui.spacing_mut().slider_width = SLIDER_WIDTH;
        let result = self.live_result();
        let slots: Vec<(String, TargetKind)> = match &result {
            Some(Ok(section)) => section.handles.iter().map(|h| (h.slot.clone(), h.kind)).collect(),
            _ => Vec::new(),
        };
        let inputs = &mut self.live.inputs;
        let response = ui.checkbox(&mut inputs.ground_on, "Ground");
        let on = inputs.ground_on;
        control::seen_value(response, "Live ground", Kind::Button, || on.to_string());
        ui.add_enabled_ui(inputs.ground_on, |ui| {
            let level = ui
                .add(egui::Slider::new(&mut inputs.ground_level, GROUND_RANGE).text("level m").step_by(0.05))
                .on_hover_text("Ground height above the origin: raise it for cut, lower it for fill");
            let value = inputs.ground_level;
            control::seen_value(level, "Live ground level", Kind::Field, || format!("{value:.2}"));
            let slope = ui
                .add(egui::Slider::new(&mut inputs.ground_slope, GROUND_SLOPE_RANGE).text("slope %").step_by(0.5))
                .on_hover_text("Ground cross slope, rising away from the centreline when positive");
            let value = inputs.ground_slope;
            control::seen_value(slope, "Live ground slope", Kind::Field, || format!("{value:.1}"));
        });
        let response = ui.checkbox(&mut inputs.super_on, "Superelevation");
        let on = inputs.super_on;
        control::seen_value(response, "Live superelevation", Kind::Button, || on.to_string());
        ui.add_enabled_ui(inputs.super_on, |ui| {
            let cross = ui
                .add(egui::Slider::new(&mut inputs.cross_slope, CROSS_RANGE).text("cross slope %").step_by(0.5))
                .on_hover_text("The slope the points marked for superelevation take; negative goes down away from the centreline");
            let value = inputs.cross_slope;
            control::seen_value(cross, "Live cross slope", Kind::Field, || format!("{value:.1}"));
        });
        ui.separator();
        if slots.is_empty() {
            ui.label(RichText::new("The file declares no targets.").size(theme::font::SMALL).color(theme::TEXT_DIM));
        } else {
            ui.label(RichText::new("Targets").size(theme::font::LABEL).strong());
            for (slot, kind) in &slots {
                let value = match kind {
                    TargetKind::Offset => self.live.inputs.offsets.get(slot).copied(),
                    TargetKind::Elevation => self.live.inputs.heights.get(slot).copied(),
                    TargetKind::Surface => None,
                };
                let text = match (kind, value) {
                    (TargetKind::Offset, Some(v)) => format!("{slot}: offset {v:.2} m"),
                    (TargetKind::Elevation, Some(v)) => format!("{slot}: height {v:.2} m"),
                    (TargetKind::Surface, _) => format!("{slot}: follows the ground"),
                    _ => format!("{slot}: as designed"),
                };
                let response = ui.label(RichText::new(text.clone()).size(theme::font::SMALL).monospace());
                control::seen_value(response, &format!("Live target: {slot}"), Kind::Field, || text);
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Reset test").named("Reset test").on_hover_text("Targets back to as designed, ground flat at 0, no superelevation").clicked() {
                self.live.reset();
            }
            if ui.button("Fit").named("Fit").on_hover_text("Frame the section (F)").clicked() {
                self.live.fitted = false;
            }
        });
        if let Some(Err(error)) = &result {
            let response = ui.label(RichText::new(error).size(theme::font::SMALL).color(theme::DANGER));
            control::seen_value(response, "Live error", Kind::Field, || error.clone());
        }
    }

    /// The window's section view: pan, wheel zoom, Fit, the handles and the
    /// section drawn with the window's own camera.
    fn live_canvas(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        let response = ui.interact(rect, egui::Id::new("composer-live-canvas"), egui::Sense::click_and_drag());
        control::seen(response.clone(), "Live canvas", Kind::Canvas);
        if !self.live.fitted {
            self.live_fit(rect);
            self.live.fitted = true;
        } else if !self.live.camera_touched && rect.size() != self.live.fit_size {
            // The compositor may give the window its final size after the
            // first fit; frame the section again unless the user moved it.
            self.live_fit(rect);
        }
        if !ui.ctx().egui_wants_keyboard_input() && ui.input(|input| input.key_pressed(egui::Key::F)) {
            self.live_fit(rect);
        }
        let handle_drag = self.live_input(&response, rect);
        // A handle under the pointer says it can be dragged (the hint says
        // purple; the cursor says grab).
        if self.live.drag.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if response.hover_pos().is_some_and(|pointer| self.live_handle_at(pointer, rect).is_some()) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        if !handle_drag && (response.dragged_by(egui::PointerButton::Middle) || response.dragged_by(egui::PointerButton::Primary)) {
            self.live.camera.pan(response.drag_delta());
            self.live.camera_touched = true;
        }
        if response.hovered() {
            let scroll = ui.input(|input| input.smooth_scroll_delta().y);
            if scroll != 0.0 {
                if let Some(pointer) = response.hover_pos() {
                    self.live.camera.zoom_at(pointer, (scroll as f64 * 0.004).exp(), rect);
                    self.live.camera_touched = true;
                }
            }
        }
        self.paint_live(&ui.painter().with_clip_rect(rect), rect);
    }

    /// Frame the section in the window's view.
    fn live_fit(&mut self, rect: egui::Rect) {
        self.live.camera = Camera::fit_capped(self.live_bounds(), rect, FIT_MARGIN);
        self.live.fit_size = rect.size();
        self.live.camera_touched = false;
    }

    /// Pointer input while the test is on: a drag that starts on a handle
    /// moves that target; anything else pans. Returns whether the drag was
    /// taken.
    fn live_input(&mut self, response: &egui::Response, rect: egui::Rect) -> bool {
        if response.drag_started_by(egui::PointerButton::Primary) {
            // Where the button went down, not where the pointer is by the
            // time egui reports the drag.
            let pressed = response.ctx.input(|input| input.pointer.press_origin());
            if let Some(pointer) = pressed.or(response.interact_pointer_pos()) {
                self.live.drag = self.live_handle_at(pointer, rect);
            }
        }
        let Some(slot) = self.live.drag.clone() else { return false };
        if response.drag_stopped() || !response.dragged() {
            self.live.drag = None;
            return true;
        }
        if let (Some(pointer), Some(Ok(section))) = (response.interact_pointer_pos(), self.live_result()) {
            let world = self.live.camera.screen_to_world(pointer, rect);
            if let Some(handle) = section.handles.iter().find(|h| h.slot == slot) {
                // Snap to the centimetre so the readout is a clean number.
                let round = |v: f64| (v * 100.0).round() / 100.0;
                match handle.kind {
                    TargetKind::Offset => self.live.inputs.offsets.insert(slot, round(world.e)),
                    TargetKind::Elevation => self.live.inputs.heights.insert(slot, round(world.n)),
                    TargetKind::Surface => None,
                };
            }
        }
        true
    }

    /// The slot of the handle under `pointer`, if one is close enough.
    fn live_handle_at(&self, pointer: egui::Pos2, rect: egui::Rect) -> Option<String> {
        let Some(Ok(section)) = self.live_result() else { return None };
        section
            .handles
            .iter()
            .filter(|h| h.kind != TargetKind::Surface)
            .map(|h| (self.live_handle_distance(h, pointer, rect), h))
            .filter(|(distance, _)| *distance <= HANDLE_PICK)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, h)| h.slot.clone())
    }

    /// Screen distance from `pointer` to a handle's dot.
    fn live_handle_distance(&self, handle: &Handle, pointer: egui::Pos2, rect: egui::Rect) -> f32 {
        self.live.camera.world_to_screen(Point::new(handle.at.1, handle.at.0), rect).distance(pointer)
    }

    /// Draw the placed section, the ground and the handles with the window's
    /// own camera.
    fn paint_live(&self, painter: &egui::Painter, rect: egui::Rect) {
        let screen = |x: f64, y: f64| self.live.camera.world_to_screen(Point::new(y, x), rect);
        let result = match self.live_result() {
            Some(result) => result,
            None => return,
        };
        let section = match result {
            Ok(section) => section,
            Err(error) => {
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    format!("Test: {error}"),
                    FontId::proportional(theme::font::BODY),
                    theme::WARNING,
                );
                return;
            }
        };
        let inputs = &self.live.inputs;
        if inputs.ground_on {
            let left = self.live.camera.screen_to_world(rect.left_center(), rect).e;
            let right = self.live.camera.screen_to_world(rect.right_center(), rect).e;
            let y = |x: f64| inputs.ground_level + inputs.ground_slope / 100.0 * x;
            painter.line_segment([screen(left, y(left)), screen(right, y(right))], egui::Stroke::new(1.5, theme::TEXT_DIM));
            painter.text(
                rect.left_top() + egui::vec2(10.0, 10.0),
                Align2::LEFT_TOP,
                format!("Ground {:.2} m, {:.1} %", inputs.ground_level, inputs.ground_slope),
                FontId::proportional(theme::font::TINY),
                theme::TEXT_DIM,
            );
        }
        // The target lines under the section.
        for handle in &section.handles {
            let Some(value) = handle.value else { continue };
            let (a, b) = match handle.kind {
                TargetKind::Offset => (screen(value, rect_world_y(&self.live.camera, rect, true)), screen(value, rect_world_y(&self.live.camera, rect, false))),
                TargetKind::Elevation => (
                    screen(self.live.camera.screen_to_world(rect.left_center(), rect).e, value),
                    screen(self.live.camera.screen_to_world(rect.right_center(), rect).e, value),
                ),
                TargetKind::Surface => continue,
            };
            painter.line_segment([a, b], egui::Stroke::new(1.0, theme::SELECTED));
        }
        let placed = &section.placed;
        for (i, &(a, b)) in placed.links.iter().enumerate() {
            let (pa, pb) = (placed.points[a].clone(), placed.points[b].clone());
            let is_top = civil_engine::corridor::link_has(placed, i, TOP_LINK);
            let color = if is_top { theme::PRIMARY } else { theme::TEXT_DIM };
            painter.line_segment([screen(pa.1, pa.2), screen(pb.1, pb.2)], egui::Stroke::new(2.0, color));
        }
        for (name, x, y) in &placed.points {
            let at = screen(*x, *y);
            if name == ORIGIN {
                painter.line_segment([at - egui::vec2(6.0, 0.0), at + egui::vec2(6.0, 0.0)], egui::Stroke::new(1.5, theme::TEXT_DIM));
                painter.line_segment([at - egui::vec2(0.0, 6.0), at + egui::vec2(0.0, 6.0)], egui::Stroke::new(1.5, theme::TEXT_DIM));
                continue;
            }
            painter.circle_filled(at, 3.5, theme::POINT);
            painter.text(at + egui::vec2(6.0, -6.0), Align2::LEFT_BOTTOM, name, FontId::proportional(theme::font::TINY), theme::TEXT);
        }
        // The handles are large, purple and named, so the hint's "purple
        // handles" is what the eye finds first.
        for handle in section.handles.iter().filter(|h| h.kind != TargetKind::Surface) {
            let at = screen(handle.at.0, handle.at.1);
            let active = self.live.drag.as_deref() == Some(handle.slot.as_str());
            painter.circle_filled(at, HANDLE_RADIUS, theme::WARNING);
            painter.circle_stroke(at, HANDLE_RADIUS, egui::Stroke::new(1.5, theme::CANVAS));
            if active {
                painter.circle_stroke(at, HANDLE_RADIUS + 4.0, egui::Stroke::new(2.5, theme::SELECTED));
            }
            let text = match (handle.kind, handle.value) {
                (TargetKind::Offset, Some(v)) | (TargetKind::Elevation, Some(v)) => format!("{} {v:.2} m", handle.slot),
                _ => handle.slot.clone(),
            };
            // A filled box keeps the name readable over the point labels it
            // shares its place with.
            let galley = painter.layout_no_wrap(text, FontId::proportional(theme::font::LABEL), theme::WARNING);
            let pos = at + egui::vec2(HANDLE_RADIUS + 5.0, 0.0);
            let box_rect = egui::Rect::from_min_size(pos, galley.size()).expand(2.0);
            painter.rect_filled(box_rect, 3.0, theme::CANVAS);
            painter.galley(pos, galley, theme::WARNING);
        }
    }
}

/// The world northing at the canvas's top (`true`) or bottom edge.
fn rect_world_y(camera: &Camera, rect: egui::Rect, top: bool) -> f64 {
    let at = if top { rect.center_top() } else { rect.center_bottom() };
    camera.screen_to_world(at, rect).n
}

#[cfg(test)]
mod tests {
    use super::*;

    use civil_engine::corridor::Side;
    use civil_engine::subassembly::{LinkTemplate, Mark, ParamValue, PointTemplate, RuleTemplate, TargetDef, VERSION};

    fn num(v: f64) -> ParamValue {
        ParamValue::Number(v)
    }

    fn point(name: &str, from: Option<&str>, rule: RuleTemplate) -> PointTemplate {
        PointTemplate { rme: Vec::new(),
            name: name.to_owned(),
            codes: Vec::new(),
            line_by_name: true,
            from: from.map(str::to_owned),
            rule,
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

    /// A lane edge `P1` 3.5 m out at -2 % (so at (3.5, -0.07)), a point `M`
    /// straight down from it marked cut-only, and a daylight `D` at 50 %
    /// cut and fill from it.
    fn piece() -> Subassembly {
        let mut p1 = point("P1", None, RuleTemplate::WidthSlope { width: num(3.5), slope: num(-2.0) });
        p1.target = Some("Edge".to_owned());
        p1.superelevation = true;
        let mut m = point("M", Some("P1"), RuleTemplate::Depth { depth: num(0.3) });
        m.mark = Mark::CutOnly;
        let d = point("D", Some("P1"), RuleTemplate::SlopeToSurface { cut: num(50.0), fill: num(50.0) });
        Subassembly {
            version: VERSION,
            name: "Test piece".to_owned(),
            side: Side::Right,
            parameters: Vec::new(),
            targets: vec![TargetDef { name: "Edge".to_owned(), kind: TargetKind::Offset }],
            geometry: Vec::new(),
            points: vec![p1, m, d],
            links: vec![link("Origin", "P1"), link("P1", "M"), link("P1", "D")],
            shapes: Vec::new(),
            logic: None,
        }
    }

    /// A point by its template name; the corridor names it with the side.
    fn at(section: &LiveSection, name: &str) -> Option<(f64, f64)> {
        section.placed.get(&format!("{name}_R"))
    }

    fn close(a: (f64, f64), b: (f64, f64)) {
        assert!((a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6, "{a:?} is not {b:?}");
    }

    fn run(inputs: &LiveInputs) -> LiveSection {
        live_section(&piece(), &PCodeLibrary::default(), inputs).unwrap()
    }

    #[test]
    fn a_flat_ground_above_makes_a_cut_and_keeps_the_cut_only_point() {
        // Ground 0.5 m above the origin: P1 (3.5, -0.07) is below it, so the
        // daylight climbs at 50 %: -0.07 + 0.5 d = 0.5 gives d = 1.14.
        let section = run(&LiveInputs { ground_level: 0.5, ..Default::default() });
        close(at(&section, "P1").unwrap(), (3.5, -0.07));
        close(at(&section, "M").unwrap(), (3.5, -0.37));
        close(at(&section, "D").unwrap(), (4.64, 0.5));
    }

    #[test]
    fn a_flat_ground_below_makes_a_fill_and_drops_the_cut_only_point() {
        // Ground at -1: fill. The daylight falls at 50 %: -0.07 - 0.5 d = -1
        // gives d = 1.86. The cut-only point is not placed.
        let section = run(&LiveInputs { ground_level: -1.0, ..Default::default() });
        close(at(&section, "D").unwrap(), (5.36, -1.0));
        assert!(at(&section, "M").is_none(), "a cut-only point stays out of a fill");
    }

    #[test]
    fn without_a_ground_every_marked_point_stays() {
        let section = run(&LiveInputs { ground_on: false, ..Default::default() });
        close(at(&section, "M").unwrap(), (3.5, -0.37));
        assert!(at(&section, "D").is_none(), "a daylight needs a ground");
    }

    #[test]
    fn an_offset_target_moves_the_point_and_keeps_its_slope() {
        // Edge at 5 m: P1 keeps -2 %, so it sits at (5, -0.10) and M under it.
        let mut inputs = LiveInputs { ground_level: 0.5, ..Default::default() };
        inputs.offsets.insert("Edge".to_owned(), 5.0);
        let section = run(&inputs);
        close(at(&section, "P1").unwrap(), (5.0, -0.10));
        close(at(&section, "M").unwrap(), (5.0, -0.40));
        // The handle is the target line, at the point's height.
        let handle = &section.handles[0];
        assert_eq!((handle.slot.as_str(), handle.value), ("Edge", Some(5.0)));
        close(handle.at, (5.0, -0.10));
    }

    #[test]
    fn an_undragged_handle_sits_where_the_point_is_designed() {
        let section = run(&LiveInputs::default());
        let handle = &section.handles[0];
        assert_eq!(handle.value, None);
        assert_eq!(handle.points, vec!["P1_R".to_owned()]);
        close(handle.at, (3.5, -0.07));
    }

    #[test]
    fn the_cross_slope_slider_moves_a_superelevation_point() {
        // P1 is marked for superelevation: at -4 % it sits at 3.5 * -0.04.
        let section = run(&LiveInputs { super_on: true, cross_slope: -4.0, ground_on: false, ..Default::default() });
        close(at(&section, "P1").unwrap(), (3.5, -0.14));
        // Off, it keeps its own -2 %.
        let section = run(&LiveInputs { super_on: false, ground_on: false, ..Default::default() });
        close(at(&section, "P1").unwrap(), (3.5, -0.07));
    }

    #[test]
    fn an_elevation_target_sets_the_height() {
        let mut sub = piece();
        sub.targets.push(TargetDef { name: "Grade".to_owned(), kind: TargetKind::Elevation });
        sub.points[0].target = None;
        sub.points[0].elevation_target = Some("Grade".to_owned());
        let mut inputs = LiveInputs { ground_on: false, ..Default::default() };
        inputs.heights.insert("Grade".to_owned(), 0.2);
        let section = live_section(&sub, &PCodeLibrary::default(), &inputs).unwrap();
        // The width stays 3.5 and the slope follows: the point is at 0.2.
        close(at(&section, "P1").unwrap(), (3.5, 0.2));
        close(section.handles[0].at, (3.5, 0.2));
    }

    #[test]
    fn a_refused_resolve_says_why() {
        let mut sub = piece();
        sub.points[1].from = Some("Nowhere".to_owned());
        let error = live_section(&sub, &PCodeLibrary::default(), &LiveInputs::default()).unwrap_err();
        assert!(error.starts_with("The subassembly does not resolve:"), "{error}");
        assert!(error.contains("Nowhere"), "{error}");
    }

    #[test]
    fn the_test_does_not_touch_the_subassembly() {
        let sub = piece();
        let before = sub.clone();
        let mut inputs = LiveInputs { ground_level: 0.5, super_on: true, ..Default::default() };
        inputs.offsets.insert("Edge".to_owned(), 5.0);
        let _ = live_section(&sub, &PCodeLibrary::default(), &inputs).unwrap();
        assert_eq!(sub, before);
    }

    #[test]
    fn section_bounds_cover_the_points_and_the_handles() {
        let section = run(&LiveInputs { ground_level: 0.5, ..Default::default() });
        let (min, max) = section_bounds(&section).unwrap();
        // Easting is the offset, northing the height.
        assert!((min.e - 0.0).abs() < 1e-9 && (max.e - 4.64).abs() < 1e-6, "{min:?} {max:?}");
        assert!((min.n + 0.37).abs() < 1e-9 && (max.n - 0.5).abs() < 1e-9, "{min:?} {max:?}");
    }

    #[test]
    fn opening_the_window_keeps_the_last_values_and_frames_the_section_again() {
        let mut live = LiveState::default();
        live.inputs.ground_level = 0.5;
        live.camera_touched = true;
        live.open();
        assert!(live.on, "the button shows the window");
        assert!(!live.fitted && !live.camera_touched, "the view frames the section again");
        live.close();
        assert!(!live.on, "closing the window ends the test");
        assert_eq!(live.inputs.ground_level, 0.5, "the values stay for the next open");
        assert!(live.drag.is_none(), "a drag does not outlive the window");
    }

    #[test]
    fn another_file_opened_drops_the_test_values() {
        let mut live = LiveState::default();
        live.open();
        live.inputs.ground_level = 0.5;
        live.inputs.super_on = true;
        live.reset();
        assert_eq!(live.inputs, LiveInputs::default());
        assert!(!live.fitted, "the next section is framed afresh");
        assert!(live.on, "a file opening does not close the window");
    }

    #[test]
    fn a_dragged_target_hides_the_points_whose_condition_fails_and_those_after_them() {
        use civil_engine::subassembly::{Logic, WhenEntry};
        let mut sub = piece();
        sub.points.push(point("W", Some("P1"), RuleTemplate::Depth { depth: num(0.2) }));
        sub.points.push(point("C", Some("W"), RuleTemplate::Depth { depth: num(0.2) }));
        sub.links.push(link("P1", "W"));
        sub.links.push(link("W", "C"));
        sub.set_logic(Logic::new(vec![WhenEntry { point: "W".into(), condition: "P1.OFFSET < 4".into() }]));
        let codes = PCodeLibrary::default();
        // Undragged, the point sits where it was designed (P1 at 3.5 m).
        let section = live_section(&sub, &codes, &LiveInputs::default()).unwrap();
        assert!(at(&section, "W").is_some() && at(&section, "C").is_some());
        // The edge dragged out to 5 m: W's condition fails and C, which
        // starts from W, goes with it.
        let mut inputs = LiveInputs::default();
        inputs.offsets.insert("Edge".to_owned(), 5.0);
        let section = live_section(&sub, &codes, &inputs).unwrap();
        assert!(at(&section, "P1").is_some());
        assert!(at(&section, "W").is_none(), "the condition fails");
        assert!(at(&section, "C").is_none(), "a point after a missing one is missing too");
        // Dragged in, they come back.
        inputs.offsets.insert("Edge".to_owned(), 3.0);
        let section = live_section(&sub, &codes, &inputs).unwrap();
        assert!(at(&section, "W").is_some() && at(&section, "C").is_some());
    }
}
