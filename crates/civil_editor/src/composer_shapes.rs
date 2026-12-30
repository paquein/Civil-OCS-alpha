// SPDX-License-Identifier: GPL-3.0-only
//! The Subassembly tab's shape tool, point drag and measure
//! (docs/composer-tool-audit.md).
//!
//! - **Add shape**: a click inside a closed loop of links takes the loop;
//!   or click the outline's points (or links) in order and close on the
//!   first one, or with Enter. A shape is drawn filled with its code, is
//!   selected by a click in its area, and has its name, code and points in
//!   the Properties window. Its code is its quantity material.
//! - **Point drag** (Select tool): a left drag that starts on a selected
//!   point moves it; its rule keeps its type and its numbers follow. One
//!   Undo step per drag.
//! - **Measure**: two clicks; ΔX, ΔY, distance, slope and angle.
//!
//! The edits are the engine's (`subassembly/shape_edit.rs`).

use civil_engine::corridor::{RmeKind, ORIGIN};
use civil_engine::subassembly::{polygon_area, triangulate, Bones, Measure, PCodeLibrary, PointEdit, Subassembly};
use eframe::egui::{self, RichText, Sense};

use super::draw::Tool;
use super::{rule_summary, ComposerApp, Selection, Status, HIT_POINT};
use crate::control::{self, Kind, Named as _};
use crate::theme;

/// One end of a measure: a place, and the point there if it is one.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Anchor {
    at: (f64, f64),
    name: Option<String>,
}

/// A point being dragged.
#[derive(Debug)]
struct PointDrag {
    name: String,
    /// The piece and its bones when the drag started: every frame moves
    /// the point from here, and Undo goes back to here.
    before: Subassembly,
    bones: Bones,
    /// Why the point is not under the pointer (a refused or limited move).
    note: Option<String>,
    unbound: Vec<String>,
    /// The point the drag is snapped onto.
    on: Option<String>,
}

/// The shape tool's, the drag's and the measure's state.
#[derive(Debug, Default)]
pub(super) struct ShapeTools {
    /// Add shape: the outline clicked so far.
    ring: Vec<String>,
    /// The code Add shape gives a new shape.
    pub(super) code: Option<String>,
    /// The measure's ends: none, the first, or both.
    measure: Vec<Anchor>,
    /// The pointer with Add shape or Measure, for the rubber line.
    hover: Option<Anchor>,
    drag: Option<PointDrag>,
    /// The Properties name box: the shape's number, its stored name and
    /// what is typed.
    name: Option<(usize, String, String)>,
}

/// A shape's fill in the view: its own colour when it has one (F3.4),
/// else steady for its code (or name).
fn shape_fill(shape: &civil_engine::subassembly::ShapeTemplate) -> egui::Color32 {
    match shape.look.as_ref().and_then(|l| civil_engine::corridor::swatch_rgb(l.color)) {
        Some([r, g, b]) => egui::Color32::from_rgb(r, g, b),
        None => fill_colour(shape.code.as_deref().unwrap_or(&shape.name)),
    }
}

/// A shape's fill colour, steady for a code (or a name).
pub(super) fn fill_colour(key: &str) -> egui::Color32 {
    let hash = key.to_ascii_lowercase().bytes().fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(usize::from(b)));
    theme::SHAPE_PALETTE[hash % theme::SHAPE_PALETTE.len()]
}

impl ComposerApp {
    fn world_at(&self, pointer: egui::Pos2, rect: egui::Rect) -> (f64, f64) {
        let world = self.camera.screen_to_world(pointer, rect);
        (world.e, world.n)
    }

    /// The point under the pointer (the origin's cross is `Origin`), else
    /// the bare place.
    fn anchor_at(&self, pointer: egui::Pos2, rect: egui::Rect) -> Anchor {
        let bones = self.open.as_ref().and_then(|doc| doc.bones.as_ref().ok());
        let name = self
            .points_under(pointer, rect)
            .into_iter()
            .next()
            .map(|(name, _)| name)
            .or_else(|| self.origin_under(pointer, rect).then(|| ORIGIN.to_owned()));
        match name.as_ref().and_then(|name| bones.and_then(|bones| bones.get(name))) {
            Some(at) => Anchor { at, name },
            None => Anchor { at: self.world_at(pointer, rect), name: None },
        }
    }

    // ----- Shapes ---------------------------------------------------------

    /// A Select click on no point and no link: the shape under it.
    pub(super) fn click_shape(&mut self, pointer: egui::Pos2, rect: egui::Rect, add: bool) {
        let at = self.world_at(pointer, rect);
        let shape = self.open.as_ref().and_then(|doc| doc.sub.shape_at(doc.bones.as_ref().ok()?, at));
        match (shape, add) {
            (Some(number), true) => {
                let mut shapes = self.selected.shapes();
                match shapes.iter().position(|s| *s == number) {
                    Some(index) => drop(shapes.remove(index)),
                    None => shapes.push(number),
                }
                self.selected = Selection::of_all(self.selected.points(), self.selected.links(), shapes);
            }
            (Some(number), false) => self.selected = Selection::Shape(number),
            (None, true) => {}
            (None, false) => self.selected = Selection::None,
        }
    }

    /// One click with Add shape.
    pub(super) fn shape_click(&mut self, pointer: egui::Pos2, rect: egui::Rect) {
        let anchor = self.anchor_at(pointer, rect);
        if let Some(name) = anchor.name {
            if self.stools.ring.len() >= 3 && self.stools.ring.first() == Some(&name) {
                self.finish_shape();
            } else if self.stools.ring.contains(&name) {
                self.status = Some(Status::error(format!(
                    "Add shape: '{name}' is in the outline already. Click '{}' again (or press Enter) to close it; Esc starts over.",
                    self.stools.ring[0]
                )));
            } else {
                self.stools.ring.push(name);
                self.ring_status();
            }
            return;
        }
        if let Some(number) = self.link_under(pointer, rect) {
            let Some((from, to)) =
                self.open.as_ref().and_then(|doc| doc.sub.links.get(number - 1)).map(|link| (link.from.clone(), link.to.clone()))
            else {
                return;
            };
            // The link's ends go on in the order that continues the outline.
            let ring = &mut self.stools.ring;
            let ends = if ring.last() == Some(&to) { [to, from] } else { [from, to] };
            for end in ends {
                if !ring.contains(&end) {
                    ring.push(end);
                }
            }
            self.ring_status();
            return;
        }
        if !self.stools.ring.is_empty() {
            self.status = Some(Status::error("Add shape: click the outline's next point, or Enter to close it. Esc starts over."));
            return;
        }
        let Some(doc) = &self.open else { return };
        match doc.sub.loop_around(anchor.at) {
            Ok(ring) => {
                self.stools.ring = ring;
                self.finish_shape();
            }
            Err(error) => self.status = Some(Status::error(error.to_string())),
        }
    }

    fn ring_status(&mut self) {
        let ring = &self.stools.ring;
        self.status = Some(Status::info(format!(
            "Add shape: {}. Click the next point; click '{}' again or press Enter to close. Esc starts over.",
            ring.join(", "),
            ring.first().map_or("", String::as_str)
        )));
    }

    /// Close the clicked outline into a shape, selected (Enter, or a click
    /// on the first point).
    pub(super) fn finish_shape(&mut self) {
        if self.stools.ring.is_empty() {
            return;
        }
        let Some(doc) = &self.open else { return };
        let ring = self.stools.ring.clone();
        let name = doc.sub.free_shape_name();
        let result = doc.sub.add_shape(Some(&name), self.stools.code.as_deref(), &ring);
        let code = match &self.stools.code {
            Some(code) => format!("code '{code}'"),
            None => "no code yet: pick it in Properties".to_owned(),
        };
        if self.apply_point_edit(result, format!("Added shape '{name}' through {} ({code}).", civil_engine::format::plural(ring.len(), "point"))).is_some() {
            self.stools.ring.clear();
            self.selected = Selection::Shape(self.open.as_ref().map_or(0, |doc| doc.sub.shapes.len()));
        }
    }

    /// Change the selected shape, as one Undo step.
    fn edit_shape(&mut self, result: civil_engine::Result<PointEdit>, done: String) -> bool {
        self.apply_point_edit(result, done).is_some()
    }

    /// Add the Codes box's name to `codes.json` as a shape code.
    pub(super) fn add_shape_code(&mut self) {
        let name = self.new_code_name.trim().to_owned();
        let mut codes = self.codes.clone();
        match codes.add_shape(&name).and_then(|()| codes.save(&PCodeLibrary::path(&self.library))) {
            Ok(()) => {
                self.codes = codes;
                self.new_code_name.clear();
                self.status = Some(Status::info(format!("Added shape code '{name}' to codes.json")));
            }
            Err(error) => self.status = Some(Status::error(format!("codes.json: {error}"))),
        }
    }

    /// A shape code picker: `(no code)`, the library's codes, and the
    /// current one when the library does not hold it.
    fn shape_code_combo(&self, ui: &mut egui::Ui, salt: &str, label: &str, current: Option<&str>) -> Option<Option<String>> {
        let mut picked = None;
        let shown = current.unwrap_or("(no code)").to_owned();
        let combo = egui::ComboBox::from_id_salt(salt).selected_text(shown.clone()).width(126.0).show_ui(ui, |ui| {
            if ui.selectable_label(current.is_none(), "(no code)").named(&format!("{label}: (no code)")).clicked() {
                picked = Some(None);
            }
            for code in &self.codes.shapes {
                if ui.selectable_label(current == Some(code.as_str()), code).named(&format!("{label}: {code}")).clicked() {
                    picked = Some(Some(code.clone()));
                }
            }
        });
        control::seen_value(combo.response, label, Kind::Button, || shown);
        picked
    }

    /// The Properties window for one shape: name, code, area, its points.
    pub(super) fn shape_panel(&mut self, ui: &mut egui::Ui, number: usize) {
        let Some(doc) = &self.open else { return };
        let Some(shape) = doc.sub.shapes.get(number.wrapping_sub(1)).cloned() else { return };
        let area = doc.bones.as_ref().ok().and_then(|bones| doc.sub.shape_outline(bones, number)).map(|o| polygon_area(&o).abs());
        let others: Vec<String> = std::iter::once(ORIGIN.to_owned())
            .chain(doc.sub.points.iter().map(|p| p.name.clone()))
            .filter(|name| !shape.points.contains(name))
            .collect();

        // Name: typed, taken on Enter or when the box is left.
        let mut text = match self.stools.name.take() {
            Some((n, stored, text)) if n == number && stored == shape.name => text,
            _ => shape.name.clone(),
        };
        let mut rename = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Name").size(theme::font::SMALL).color(theme::TEXT_DIM));
            let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(126.0));
            let r = control::seen_value(r, "Shape name", Kind::Field, || text.clone());
            rename = r.lost_focus() && text.trim() != shape.name;
        });
        let mut code = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Code").size(theme::font::SMALL).color(theme::TEXT_DIM));
            code = self.shape_code_combo(ui, "composer-shape-code", "Shape code", shape.code.as_deref());
        });
        match &shape.code {
            Some(code) if self.codes.find_shape(code).is_none() => {
                ui.label(
                    RichText::new(format!("'{code}' is not a shape code in codes.json: add it under Codes, or pick another."))
                        .size(theme::font::TINY)
                        .color(theme::WARNING),
                );
            }
            Some(_) => {}
            None => {
                ui.label(
                    RichText::new(format!("No code: quantities list this area as '{}', its name.", shape.name))
                        .size(theme::font::TINY)
                        .color(theme::TEXT_DIM),
                );
            }
        }
        // F5: the RME item this shape is measured for.
        let rme_commit = {
            let rate = doc.bones.as_ref().ok().and_then(|b| doc.sub.rme_rate(b, RmeKind::Shape, number, ""));
            super::rme::rme_field(ui, &mut self.rme_box, &self.rme_items, &format!("shape:{number}"), &shape.rme, rate.as_deref(), RmeKind::Shape)
        };
        // F3.4: its colour and fill in section views and the plan hatch.
        let mut look: Option<Option<civil_engine::corridor::ShapeLook>> = None;
        let current = shape.look.clone();
        ui.label(RichText::new("Colour (section views, plan hatch)").size(theme::font::SMALL).color(theme::TEXT_DIM));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
            let auto = ui
                .selectable_label(current.is_none(), "Auto")
                .named("Shape colour: Auto")
                .on_hover_text("The material's colour (by its code), solid");
            if auto.clicked() {
                look = Some(None);
            }
            for (index, [r, g, b], name) in civil_engine::corridor::SHAPE_SWATCHES {
                let on = current.as_ref().is_some_and(|l| l.color == index);
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), Sense::click());
                ui.painter().rect_filled(rect, 2.0, egui::Color32::from_rgb(r, g, b));
                if on {
                    ui.painter().rect_stroke(rect.expand(1.5), 2.0, egui::Stroke::new(2.0, theme::SELECTED), egui::StrokeKind::Outside);
                }
                let resp = resp.named(&format!("Shape colour: {name}")).on_hover_text(format!("{name} (colour {index})"));
                if resp.clicked() {
                    look = Some(Some(civil_engine::corridor::ShapeLook { color: index, pattern: current.as_ref().and_then(|l| l.pattern.clone()) }));
                }
            }
        });
        if let Some(l) = &current {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Fill").size(theme::font::SMALL).color(theme::TEXT_DIM));
                let text = l.pattern.clone().unwrap_or_else(|| "Solid".into());
                let combo = egui::ComboBox::from_id_salt("composer-shape-fill").selected_text(&text).width(110.0).show_ui(ui, |ui| {
                    for p in std::iter::once("Solid").chain(civil_engine::corridor::SHAPE_PATTERNS) {
                        if ui.selectable_label(text == p, p).named(&format!("Shape fill: {p}")).clicked() {
                            look = Some(Some(civil_engine::corridor::ShapeLook { color: l.color, pattern: (p != "Solid").then(|| p.to_owned()) }));
                        }
                    }
                });
                control::seen(combo.response, "Shape fill", Kind::Button).on_hover_text("Solid, or a hatch pattern for section views and the plan hatch");
            });
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Area").size(theme::font::SMALL).color(theme::TEXT_DIM));
            let text = area.map_or("needs a ground".to_owned(), |area| format!("{area:.4} m\u{b2}"));
            ui.label(RichText::new(text).size(theme::font::SMALL));
        });
        ui.label(RichText::new("Outline").size(theme::font::SMALL).color(theme::TEXT_DIM));
        let mut remove = None;
        for name in &shape.points {
            ui.horizontal(|ui| {
                ui.label(RichText::new(name).size(theme::font::SMALL));
                if ui
                    .small_button("Remove")
                    .named(&format!("Shape point remove: {name}"))
                    .on_hover_text("Takes the point out of the outline; the point itself stays")
                    .clicked()
                {
                    remove = Some(name.clone());
                }
            });
        }
        let mut add = None;
        if !others.is_empty() {
            let combo = egui::ComboBox::from_id_salt("composer-shape-add-point").selected_text("Add a point…").width(126.0).show_ui(ui, |ui| {
                for name in &others {
                    if ui.selectable_label(false, name).named(&format!("Shape point add: {name}")).clicked() {
                        add = Some(name.clone());
                    }
                }
            });
            control::seen(combo.response, "Shape point add", Kind::Button)
                .on_hover_text("Puts the point into the outline between the two neighbours nearest to it");
        }
        self.stools.name = Some((number, shape.name.clone(), text.clone()));

        let Some(doc) = &self.open else { return };
        if rename {
            let result = doc.sub.set_shape(number, &text, shape.code.as_deref());
            if !self.edit_shape(result, format!("Shape '{}' is now '{}'.", shape.name, text.trim())) {
                self.stools.name = None;
            }
        } else if let Some(code) = code {
            let result = doc.sub.set_shape(number, &shape.name, code.as_deref());
            let done = match &code {
                Some(code) => format!("Shape '{}' has code '{code}'.", shape.name),
                None => format!("Shape '{}' has no code.", shape.name),
            };
            self.edit_shape(result, done);
        } else if let Some(codes) = rme_commit {
            self.set_rme(RmeKind::Shape, number, "", &codes);
        } else if let Some(look) = look {
            self.set_shape_look(number, look);
        } else if let Some(point) = remove {
            self.shape_point(number, &point, false);
        } else if let Some(point) = add {
            self.shape_point(number, &point, true);
        }
    }

    /// Put a point into a shape's outline, or take it out.
    pub(super) fn shape_point(&mut self, number: usize, point: &str, add: bool) {
        let Some(doc) = &self.open else { return };
        let name = doc.sub.shapes.get(number.wrapping_sub(1)).map(|s| s.name.clone()).unwrap_or_default();
        let (result, done) = if add {
            (doc.sub.shape_add_point(number, point), format!("Shape '{name}' now goes through '{point}'."))
        } else {
            (doc.sub.shape_remove_point(number, point), format!("Shape '{name}' no longer goes through '{point}'."))
        };
        self.edit_shape(result, done);
    }

    /// A shape's colour and fill (the swatches), as one Undo step.
    pub(super) fn set_shape_look(&mut self, number: usize, look: Option<civil_engine::corridor::ShapeLook>) {
        let Some(doc) = &self.open else { return };
        let name = doc.sub.shapes.get(number.wrapping_sub(1)).map(|s| s.name.clone()).unwrap_or_default();
        let done = match &look {
            Some(l) => format!(
                "Shape '{name}' is {}{}.",
                civil_engine::corridor::SHAPE_SWATCHES.iter().find(|s| s.0 == l.color).map_or_else(|| format!("colour {}", l.color), |s| s.2.to_lowercase()),
                l.pattern.as_ref().map_or_else(String::new, |p| format!(", filled {p}"))
            ),
            None => format!("Shape '{name}' takes its material's colour."),
        };
        let result = doc.sub.set_shape_look(number, look);
        self.edit_shape(result, done);
    }

    /// Rename and code a shape (the Properties window's fields).
    #[cfg(test)]
    pub(super) fn set_shape(&mut self, number: usize, name: &str, code: Option<&str>) {
        let Some(doc) = &self.open else { return };
        let result = doc.sub.set_shape(number, name, code);
        self.edit_shape(result, format!("Shape {number} changed."));
    }

    /// The shapes, filled, each with its code (its name without one).
    pub(super) fn paint_shapes(&self, painter: &egui::Painter, rect: egui::Rect) {
        let Some(doc) = &self.open else { return };
        let Ok(bones) = &doc.bones else { return };
        for (index, shape) in doc.sub.shapes.iter().enumerate() {
            let Some(outline) = doc.sub.shape_outline(bones, index + 1) else { continue };
            let selected = self.selected.has_shape(index + 1);
            let colour = shape_fill(shape);
            let corners: Vec<egui::Pos2> = outline.iter().map(|(x, y)| self.screen_of(*x, *y, rect)).collect();
            let mut mesh = egui::Mesh::default();
            let fill = colour.gamma_multiply(if selected { 0.42 } else { 0.22 });
            for corner in &corners {
                mesh.colored_vertex(*corner, fill);
            }
            let triangles = triangulate(&outline);
            for [a, b, c] in &triangles {
                mesh.add_triangle(*a as u32, *b as u32, *c as u32);
            }
            painter.add(egui::Shape::mesh(mesh));
            let mut closed = corners.clone();
            closed.push(corners[0]);
            let stroke = if selected { egui::Stroke::new(2.0, theme::SELECTED) } else { egui::Stroke::new(1.0, colour.gamma_multiply(0.6)) };
            painter.add(egui::Shape::line(closed, stroke));
            // The label sits in the biggest triangle, so it is inside a
            // hollow-cornered shape too.
            let size = |t: &[usize; 3]| polygon_area(&[outline[t[0]], outline[t[1]], outline[t[2]]]).abs();
            let Some(biggest) = triangles.iter().max_by(|a, b| size(a).total_cmp(&size(b))) else { continue };
            let middle = (corners[biggest[0]].to_vec2() + corners[biggest[1]].to_vec2() + corners[biggest[2]].to_vec2()) / 3.0;
            let label = match &shape.code {
                Some(code) => code.clone(),
                None => format!("({})", shape.name),
            };
            painter.text(middle.to_pos2(), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(theme::font::TINY), colour);
        }
    }

    // ----- Measure --------------------------------------------------------

    /// One click with Measure: the first end, the second, then a new first.
    pub(super) fn measure_click(&mut self, pointer: egui::Pos2, rect: egui::Rect) {
        let anchor = self.anchor_at(pointer, rect);
        if self.stools.measure.len() >= 2 {
            self.stools.measure.clear();
        }
        self.stools.measure.push(anchor);
        self.status = Some(Status::info(match &self.stools.measure[..] {
            [a, b] => {
                let end = |anchor: &Anchor| anchor.name.clone().unwrap_or_else(|| format!("({:.3}, {:.3})", anchor.at.0, anchor.at.1));
                format!("Measure {} to {}: {}", end(a), end(b), Measure::between(a.at, b.at).text())
            }
            _ => "Measure: click the other end. Esc clears.".to_owned(),
        }));
    }

    /// The measure shown now: between the two ends, or from the first end
    /// to the pointer.
    pub(super) fn measure_now(&self) -> Option<(Measure, (f64, f64), (f64, f64))> {
        let from = self.stools.measure.first()?;
        let to = self.stools.measure.get(1).or(self.stools.hover.as_ref())?;
        Some((Measure::between(from.at, to.at), from.at, to.at))
    }

    // ----- The canvas with Add shape or Measure -----------------------------

    pub(super) fn shape_tool_canvas(&mut self, response: &egui::Response, rect: egui::Rect) {
        self.stools.hover = response.hover_pos().map(|pos| self.anchor_at(pos, rect));
        if response.clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                match self.draw.tool {
                    Tool::AddShape => self.shape_click(pos, rect),
                    Tool::Measure => self.measure_click(pos, rect),
                    _ => {}
                }
            }
        }
    }

    /// Esc: the outline in progress, the measure, and a drag under way.
    pub(super) fn shapes_escape(&mut self) {
        self.stools.ring.clear();
        self.stools.measure.clear();
        self.stools.hover = None;
        self.drag_cancel();
    }

    /// The right panel's lines for Add shape and Measure.
    pub(super) fn shape_tool_panel(&mut self, ui: &mut egui::Ui) {
        let text = if self.draw.tool == Tool::AddShape {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Code").size(theme::font::SMALL).color(theme::TEXT_DIM));
                let current = self.stools.code.clone();
                if let Some(code) = self.shape_code_combo(ui, "composer-new-shape-code", "New shape code", current.as_deref()) {
                    self.stools.code = code;
                }
            });
            match self.stools.ring.as_slice() {
                [] => "Click inside a closed loop of links to make it a shape. Or click the outline's points in order and close on the first one (or Enter). The code is the quantity material; add codes under Codes.".to_owned(),
                ring => format!("Outline: {}. Click the next point; '{}' again or Enter closes. Esc starts over.", ring.join(", "), ring[0]),
            }
        } else {
            match self.measure_now() {
                Some((measure, ..)) => measure.text(),
                None => "Click two places: a point, the origin or anywhere. Esc clears.".to_owned(),
            }
        };
        ui.label(RichText::new(text).size(theme::font::SMALL).color(theme::TEXT_DIM));
    }

    /// The outline in progress, the measure, and a drag's readout.
    pub(super) fn paint_shape_tools(&self, painter: &egui::Painter, rect: egui::Rect) {
        let stroke = egui::Stroke::new(1.5, theme::SELECTED);
        let thin = egui::Stroke::new(1.0, theme::TEXT_DIM);
        let font = egui::FontId::proportional(theme::font::TINY);
        let boxed = |at: egui::Pos2, text: String, colour: egui::Color32| {
            let galley = painter.layout_no_wrap(text, font.clone(), colour);
            let frame = egui::Rect::from_min_size(at, galley.size() + egui::vec2(8.0, 4.0));
            // Keep the readout on the canvas.
            let shift = egui::vec2((rect.right() - 4.0 - frame.right()).min(0.0), (rect.top() + 4.0 - frame.top()).max(0.0));
            let frame = frame.translate(shift);
            painter.rect_filled(frame, 3.0, theme::PANEL);
            painter.galley(frame.min + egui::vec2(4.0, 2.0), galley, colour);
            frame
        };
        let Some(Ok(bones)) = self.open.as_ref().map(|doc| &doc.bones) else { return };
        if self.draw.tool == Tool::AddShape && !self.stools.ring.is_empty() {
            let mut line: Vec<egui::Pos2> =
                self.stools.ring.iter().filter_map(|name| bones.get(name)).map(|(x, y)| self.screen_of(x, y, rect)).collect();
            if let Some(first) = line.first().copied() {
                painter.circle_stroke(first, 8.0, stroke);
            }
            if let Some(hover) = &self.stools.hover {
                line.push(self.screen_of(hover.at.0, hover.at.1, rect));
            }
            painter.add(egui::Shape::line(line, stroke));
        }
        if self.draw.tool == Tool::Measure {
            if let Some((measure, from, to)) = self.measure_now() {
                let (a, b) = (self.screen_of(from.0, from.1, rect), self.screen_of(to.0, to.1, rect));
                // The run and the rise, then the line itself.
                let corner = self.screen_of(to.0, from.1, rect);
                painter.extend(egui::Shape::dashed_line(&[a, corner, b], thin, 4.0, 3.0));
                painter.line_segment([a, b], stroke);
                painter.circle_stroke(a, 5.0, stroke);
                painter.circle_stroke(b, 5.0, stroke);
                let at = a + (b - a) * 0.5 + egui::vec2(12.0, -34.0);
                let slope = measure.slope.map_or("vertical".to_owned(), |slope| format!("{slope:.2}%"));
                let frame = boxed(at, format!("\u{394}X {:.3}   \u{394}Y {:.3}", measure.dx, measure.dy), theme::SELECTED);
                boxed(
                    frame.left_bottom(),
                    format!("distance {:.3}   slope {slope}   angle {:.2}\u{b0}", measure.distance, measure.angle),
                    theme::SELECTED,
                );
            } else if let Some(first) = self.stools.measure.first() {
                painter.circle_stroke(self.screen_of(first.at.0, first.at.1, rect), 5.0, stroke);
            }
        }
        if let Some(drag) = &self.stools.drag {
            let Some((x, y)) = bones.get(&drag.name) else { return };
            let at = self.screen_of(x, y, rect);
            painter.circle_stroke(at, 12.0, stroke);
            // Where it started.
            if let Some((x0, y0)) = drag.bones.get(&drag.name) {
                let was = self.screen_of(x0, y0, rect);
                painter.extend(egui::Shape::dashed_line(&[was, at], thin, 4.0, 3.0));
                painter.circle_stroke(was, 4.0, thin);
            }
            let rule = self.open.as_ref().and_then(|doc| doc.sub.points.iter().find(|p| p.name == drag.name)).map(|p| rule_summary(&p.rule));
            let mut text = format!("{}  X {x:.3}  Y {y:.3}", drag.name);
            if let Some(rule) = rule {
                text.push_str(&format!("   {rule}"));
            }
            if let Some(on) = &drag.on {
                text.push_str(&format!("   on {on}"));
            }
            let frame = boxed(at + egui::vec2(16.0, 14.0), text, theme::SELECTED);
            if let Some(note) = &drag.note {
                boxed(frame.left_bottom(), note.clone(), theme::WARNING);
            }
        }
    }

    // ----- Point drag -----------------------------------------------------

    /// Start dragging the selected point under `start`, if one is there.
    pub(super) fn drag_begin(&mut self, start: egui::Pos2, rect: egui::Rect) -> bool {
        let Some(name) = self.points_under(start, rect).into_iter().map(|(name, _)| name).find(|name| self.selected.has_point(name)) else {
            return false;
        };
        let Some(doc) = &self.open else { return false };
        let Ok(bones) = &doc.bones else { return false };
        self.stools.drag = Some(PointDrag { name, before: doc.sub.clone(), bones: bones.clone(), note: None, unbound: Vec::new(), on: None });
        true
    }

    /// The dragged point follows the pointer: snapped to another point,
    /// else to the grid. `unbind` (Shift) turns a value that follows a name
    /// into a number where the move needs it.
    pub(super) fn drag_to(&mut self, pointer: egui::Pos2, rect: egui::Rect, unbind: bool) {
        let cursor = self.world_at(pointer, rect);
        let tolerance = f64::from(HIT_POINT) / self.camera.scale;
        let grid = self.draw.grid();
        let Some(drag) = self.stools.drag.as_mut() else { return };
        let Some(doc) = self.open.as_mut() else { return };
        let (mut at, on) = drag.before.drag_snap(&drag.bones, &drag.name, cursor, tolerance, grid);
        // A free place is a pixel's, with the float noise of the screen:
        // a tenth of a millimetre keeps the rule's numbers readable.
        if on.is_none() && grid <= 0.0 {
            at = ((at.0 * 1e4).round() / 1e4, (at.1 * 1e4).round() / 1e4);
        }
        drag.on = on;
        match drag.before.move_point(&drag.name, at.0, at.1, unbind) {
            Ok(moved) => {
                drag.note = moved.limited;
                drag.unbound = moved.unbound;
                if moved.sub != doc.sub {
                    doc.bones = moved.sub.bones().map_err(|error| error.to_string());
                    doc.sub = moved.sub;
                    // The Properties window reads the rule's new numbers.
                    self.edit = None;
                }
            }
            // The point stays where the last good move left it.
            Err(error) => drag.note = Some(error.to_string()),
        }
    }

    /// Let go: the whole drag is one Undo step, or nothing when the point
    /// did not move.
    pub(super) fn drag_end(&mut self) {
        let Some(drag) = self.stools.drag.take() else { return };
        let Some(doc) = self.open.as_mut() else { return };
        let moved = std::mem::replace(&mut doc.sub, drag.before);
        doc.bones = Ok(drag.bones);
        if moved == doc.sub {
            self.edit = None;
            if let Some(note) = drag.note {
                self.status = Some(Status::error(note));
            }
            return;
        }
        let at = moved.bones().ok().and_then(|bones| bones.get(&drag.name));
        let mut notes = Vec::new();
        if !drag.unbound.is_empty() {
            notes.push(format!("It no longer follows {}: now a number.", drag.unbound.join(", ")));
        }
        notes.extend(drag.note);
        let done = match at {
            Some((x, y)) => format!("Moved point '{}' to X {x:.3}, Y {y:.3}.", drag.name),
            None => format!("Moved point '{}'.", drag.name),
        };
        self.apply_point_edit(Ok(PointEdit { sub: moved, notes, added: None }), done);
    }

    /// Esc while dragging: the point goes back.
    fn drag_cancel(&mut self) {
        let Some(drag) = self.stools.drag.take() else { return };
        let Some(doc) = self.open.as_mut() else { return };
        doc.sub = drag.before;
        doc.bones = Ok(drag.bones);
        self.edit = None;
        self.status = Some(Status::info(format!("The drag of '{}' was cancelled.", drag.name)));
    }

    /// The Select tool's left drag when it starts on a selected point.
    /// Returns whether a point drag has the button (so no selection box).
    pub(super) fn point_drag(&mut self, ui: &egui::Ui, response: &egui::Response, rect: egui::Rect) -> bool {
        if response.drag_started_by(egui::PointerButton::Primary) && self.stools.drag.is_none() {
            let start = ui.input(|input| input.pointer.press_origin()).or(response.interact_pointer_pos());
            if let Some(start) = start {
                self.drag_begin(start, rect);
            }
        }
        if self.stools.drag.is_none() {
            return false;
        }
        if response.dragged_by(egui::PointerButton::Primary) {
            if let Some(pos) = response.interact_pointer_pos() {
                let unbind = ui.input(|input| input.modifiers.shift);
                self.drag_to(pos, rect, unbind);
            }
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) || !ui.input(|input| input.pointer.primary_down()) {
            self.drag_end();
        }
        true
    }
}

#[cfg(test)]
#[path = "composer_shapes_tests.rs"]
mod tests;
