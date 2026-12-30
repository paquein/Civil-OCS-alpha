// SPDX-License-Identifier: GPL-3.0-only
//! The Subassembly tab's point tools (user findings 22): selecting several
//! points and links (Shift/Ctrl+click, a box drag, the tables' rows),
//! deleting them as one Undo step, a point on the origin so the origin's
//! place can carry a P-code, and adding a point by a rule, a link between
//! two points and a point in a link's middle by clicking.
//!
//! The edits themselves are the engine's (`subassembly/point_edit.rs`).
//! They work on the points and links directly, so they also work on a piece
//! with no drawn geometry (an imported PKT). On a drawn piece the drawing is
//! replaced by one line per link after each edit, so the drawing tools go on
//! from what the points say; Undo puts the old drawing back.

use civil_engine::corridor::ORIGIN;
use civil_engine::subassembly::{Entity, PointEdit, RuleKind, MERGE_TOLERANCE};
use civil_engine::Point;
use eframe::egui::{self, RichText};

use super::draw::Tool;
use super::{distance_to_segment, section, ComposerApp, Selection, Status, TableView, HIT_LINK, HIT_POINT};
use crate::control::{self, Kind, Named as _};
use crate::sketch::{Sketch, P};
use crate::theme;

/// Points drawn this close on screen (points) are one stack: a click goes
/// through them one by one.
const STACK_PIXELS: f32 = 1.5;

/// The point tools' state.
#[derive(Debug)]
pub(super) struct PointTools {
    /// The rule type Add point gives a new point.
    pub(super) kind: RuleKind,
    /// Whether Add point links the new point to its start.
    pub(super) link: bool,
    /// Whether Add point and Add link make auxiliary geometry (Civil 3D's
    /// AP and AL: placed and readable, never output to the corridor).
    pub(super) auxiliary: bool,
    /// The selection box being dragged: where it started and where it is.
    drag: Option<(egui::Pos2, egui::Pos2)>,
    /// The table row a Shift+click extends from (and whether it is a point
    /// row).
    anchor: Option<(bool, usize)>,
    /// Add link's first point (`Origin` is one).
    link_from: Option<String>,
    /// Add point with the Intersection rule: the first link clicked.
    cross_from: Option<usize>,
    /// The pointer in drawing coordinates, snapped, while a point tool is on.
    hover: Option<P>,
}

impl Default for PointTools {
    fn default() -> Self {
        Self { kind: RuleKind::DeltaXY, link: true, auxiliary: false, drag: None, anchor: None, link_from: None, cross_from: None, hover: None }
    }
}

/// What an auxiliary point or link is, as the ticks' tooltip.
pub(super) const AUXILIARY_HOVER: &str = "Construction geometry (Civil 3D's AP1, AL1): placed by its rule, later points can start from it and read it (AP1.Y), but the corridor outputs nothing for it: no feature line, section point, link, shape or code. A link with an auxiliary point at an end is left out too. Drawn dashed.";

use civil_engine::format::plural;

impl ComposerApp {
    pub(super) fn screen_of(&self, x: f64, y: f64, rect: egui::Rect) -> egui::Pos2 {
        self.camera.world_to_screen(Point::new(y, x), rect)
    }

    /// The points under the pointer, nearest first, with where they are
    /// drawn; the origin's cross is not one.
    pub(super) fn points_under(&self, pointer: egui::Pos2, rect: egui::Rect) -> Vec<(String, egui::Pos2)> {
        let Some(Ok(bones)) = self.open.as_ref().map(|doc| &doc.bones) else { return Vec::new() };
        let mut near: Vec<(f32, String, egui::Pos2)> = bones
            .points
            .iter()
            .filter(|(name, ..)| name != ORIGIN)
            .map(|(name, x, y)| {
                let at = self.screen_of(*x, *y, rect);
                (at.distance(pointer), name.clone(), at)
            })
            .filter(|(distance, ..)| *distance <= HIT_POINT)
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        near.into_iter().map(|(_, name, at)| (name, at)).collect()
    }

    pub(super) fn origin_under(&self, pointer: egui::Pos2, rect: egui::Rect) -> bool {
        self.open.as_ref().and_then(|doc| doc.bones.as_ref().ok()).and_then(|bones| bones.get(ORIGIN)).is_some_and(|(x, y)| {
            self.screen_of(x, y, rect).distance(pointer) <= HIT_POINT
        })
    }

    pub(super) fn link_under(&self, pointer: egui::Pos2, rect: egui::Rect) -> Option<usize> {
        let bones = self.open.as_ref()?.bones.as_ref().ok()?;
        let mut best: Option<(f32, usize)> = None;
        for (i, (from, to, _)) in bones.links.iter().enumerate() {
            let (Some(from), Some(to)) = (bones.get(from), bones.get(to)) else { continue };
            let distance = distance_to_segment(pointer, self.screen_of(from.0, from.1, rect), self.screen_of(to.0, to.1, rect));
            if distance <= HIT_LINK && best.is_none_or(|(closest, _)| distance < closest) {
                best = Some((distance, i + 1));
            }
        }
        best.map(|(_, number)| number)
    }

    fn toggle(&mut self, point: Option<&str>, link: Option<usize>) {
        let (mut points, mut links) = (self.selected.points(), self.selected.links());
        if let Some(name) = point {
            match points.iter().position(|p| p == name) {
                Some(index) => drop(points.remove(index)),
                None => points.push(name.to_owned()),
            }
        }
        if let Some(number) = link {
            match links.iter().position(|l| *l == number) {
                Some(index) => drop(links.remove(index)),
                None => links.push(number),
            }
        }
        self.selected = Selection::of_all(points, links, self.selected.shapes());
    }

    /// A click with the Select tool. A point wins over the origin's cross
    /// and over a link under it; where several points are drawn on one
    /// place, each further click takes the next one. With `add` (Shift or
    /// Ctrl) the point or link joins the selection, or leaves it.
    pub(super) fn click_select(&mut self, pointer: egui::Pos2, rect: egui::Rect, add: bool) {
        if self.open.as_ref().is_none_or(|doc| doc.bones.is_err()) {
            return;
        }
        let near = self.points_under(pointer, rect);
        if let Some((first, at)) = near.first() {
            if add {
                let first = first.clone();
                self.toggle(Some(&first), None);
                return;
            }
            let stack: Vec<&String> =
                near.iter().filter(|(_, other)| other.distance(*at) <= STACK_PIXELS).map(|(name, _)| name).collect();
            let next = match &self.selected {
                Selection::Point(current) => stack.iter().position(|name| *name == current).map(|i| stack[(i + 1) % stack.len()]),
                _ => None,
            }
            .unwrap_or(first)
            .clone();
            if stack.len() > 1 {
                let names: Vec<&str> = stack.iter().map(|name| name.as_str()).collect();
                self.status = Some(Status::info(format!(
                    "{} sit here ({}): '{next}' is selected; click again for the next one.",
                    plural(stack.len(), "point"),
                    names.join(", ")
                )));
            }
            self.selected = Selection::Point(next);
            return;
        }
        if self.origin_under(pointer, rect) && !add {
            self.selected = Selection::Origin;
            return;
        }
        match (self.link_under(pointer, rect), add) {
            (Some(number), true) => self.toggle(None, Some(number)),
            (Some(number), false) => self.selected = Selection::Link(number),
            // Nothing nearer: the shape whose area the click is in.
            (None, _) => self.click_shape(pointer, rect, add),
        }
    }

    /// Select what lies inside `area` (screen points): points in it, and
    /// links with both ends in it. With `add` they join the selection.
    pub(super) fn box_select(&mut self, area: egui::Rect, rect: egui::Rect, add: bool) {
        let Some(Ok(bones)) = self.open.as_ref().map(|doc| &doc.bones) else { return };
        let inside = |name: &str| bones.get(name).is_some_and(|(x, y)| area.contains(self.screen_of(x, y, rect)));
        let (mut points, mut links) = if add { (self.selected.points(), self.selected.links()) } else { (Vec::new(), Vec::new()) };
        let shapes = if add { self.selected.shapes() } else { Vec::new() };
        for (name, ..) in bones.points.iter().filter(|(name, ..)| name != ORIGIN) {
            if inside(name) && !points.contains(name) {
                points.push(name.clone());
            }
        }
        for (i, (from, to, _)) in bones.links.iter().enumerate() {
            if inside(from) && inside(to) && !links.contains(&(i + 1)) {
                links.push(i + 1);
            }
        }
        self.selected = Selection::of_all(points, links, shapes);
    }

    /// The Select tool's left drag: a selection box.
    pub(super) fn box_drag(&mut self, ui: &egui::Ui, response: &egui::Response, rect: egui::Rect) {
        if response.drag_started_by(egui::PointerButton::Primary) {
            let start = ui.input(|input| input.pointer.press_origin()).or(response.interact_pointer_pos());
            self.ptools.drag = start.map(|start| (start, start));
        }
        let Some((start, now)) = self.ptools.drag else { return };
        if response.dragged_by(egui::PointerButton::Primary) {
            if let Some(pos) = response.interact_pointer_pos() {
                self.ptools.drag = Some((start, pos));
            }
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) || !ui.input(|input| input.pointer.primary_down()) {
            self.ptools.drag = None;
            let add = ui.input(|input| input.modifiers.shift || input.modifiers.command);
            self.box_select(egui::Rect::from_two_pos(start, now), rect, add);
        }
    }

    /// A click on a table row: alone it selects the row, with Ctrl it adds
    /// or takes out the row, with Shift it selects the rows from the last
    /// clicked one to this one.
    pub(super) fn table_pick(&mut self, point_rows: bool, row: usize, ctrl: bool, shift: bool) {
        let Some(doc) = &self.open else { return };
        let name = |index: usize| doc.sub.points.get(index).map(|p| p.name.clone());
        let anchor = self.ptools.anchor.filter(|(points, _)| *points == point_rows).map(|(_, index)| index);
        match (shift, anchor) {
            (true, Some(anchor)) => {
                let range = anchor.min(row)..=anchor.max(row);
                self.selected = if point_rows {
                    Selection::of(range.filter_map(name).collect(), Vec::new())
                } else {
                    Selection::of(Vec::new(), range.map(|index| index + 1).filter(|n| *n <= doc.sub.links.len()).collect())
                };
                return;
            }
            _ if ctrl => {
                let picked = name(row);
                if point_rows {
                    self.toggle(picked.as_deref(), None);
                } else {
                    self.toggle(None, Some(row + 1));
                }
            }
            _ => {
                self.selected = match (point_rows, name(row)) {
                    (true, Some(name)) => Selection::Point(name),
                    (true, None) => Selection::None,
                    (false, _) => Selection::Link(row + 1),
                };
            }
        }
        self.ptools.anchor = Some((point_rows, row));
    }

    /// Put a point edit on the open piece as one Undo step, or show why it
    /// was refused (nothing changes then). `done` starts the status line;
    /// the edit's own notes follow it. Returns the point the edit added, in
    /// a `Some`, when it went through.
    pub(super) fn apply_point_edit(&mut self, result: civil_engine::Result<PointEdit>, done: String) -> Option<Option<String>> {
        let doc = self.open.as_mut()?;
        let mut edit = match result {
            Ok(edit) => edit,
            Err(error) => {
                self.status = Some(Status::error(error.to_string()));
                return None;
            }
        };
        let bones = edit.sub.bones().map_err(|error| error.to_string());
        // A drawn piece (or a new, empty one) keeps a drawing: one line per
        // link, so the drawing tools go on from the points as they are now.
        let mut swap = None;
        if !doc.sub.geometry.is_empty() || doc.sub.points.is_empty() {
            let Ok(placed) = &bones else {
                self.status = Some(Status::error("The bones cannot be placed after this edit, so it was not made."));
                return None;
            };
            edit.sub.geometry = placed
                .links
                .iter()
                .filter_map(|(from, to, _)| {
                    let (a, b) = (placed.get(from)?, placed.get(to)?);
                    let apart = (a.0 - b.0).abs() > MERGE_TOLERANCE || (a.1 - b.1).abs() > MERGE_TOLERANCE;
                    apart.then_some(Entity::Line { start: [a.0, a.1], end: [b.0, b.1] })
                })
                .collect();
            swap = Some(self.draw.replace_sketch(Sketch::from_entities(edit.sub.geometry.clone())));
        }
        let before = std::mem::replace(&mut doc.sub, edit.sub);
        doc.bones = bones;
        self.draw.record_point_edit(before, swap);
        self.edit = None;
        let mut text = vec![done];
        text.extend(edit.notes);
        self.status = Some(Status::info(text.join(" ")));
        Some(edit.added)
    }

    /// Delete everything selected, as one Undo step (the Delete key, and
    /// the Properties window's Delete).
    pub(super) fn delete_selected(&mut self) {
        let (points, links, shapes) = (self.selected.points(), self.selected.links(), self.selected.shapes());
        if points.is_empty() && links.is_empty() && shapes.is_empty() {
            return;
        }
        let Some(doc) = &self.open else { return };
        let result = doc.sub.delete_selection(&points, &links, &shapes);
        let mut what: Vec<String> = Vec::new();
        match points.as_slice() {
            [] => {}
            [one] => what.push(format!("point '{one}'")),
            many => what.push(plural(many.len(), "point")),
        }
        match links.as_slice() {
            [] => {}
            [one] => what.push(format!("link {one}")),
            many => what.push(plural(many.len(), "link")),
        }
        match shapes.as_slice() {
            [] => {}
            [one] => what.push(format!("shape '{}'", doc.sub.shapes.get(one - 1).map_or("", |s| s.name.as_str()))),
            many => what.push(plural(many.len(), "shape")),
        }
        if self.apply_point_edit(result, format!("Removed {}. Undo brings it back.", what.join(" and "))).is_some() {
            self.selected = Selection::None;
        }
    }

    /// Tick or clear Auxiliary on points and links, as one Undo step; the
    /// selection stays.
    pub(super) fn set_auxiliary(&mut self, points: &[String], links: &[usize], on: bool) {
        let Some(doc) = &self.open else { return };
        let result = doc.sub.set_auxiliary(points, links, on);
        let mut what: Vec<String> = points.iter().map(|p| format!("point '{p}'")).collect();
        what.extend(links.iter().map(|l| format!("link {l}")));
        let done = if on {
            format!("{} is auxiliary now: placed and readable, never in the corridor.", what.join(" and "))
        } else {
            format!("{} is output to the corridor again.", what.join(" and "))
        };
        let selected = self.selected.clone();
        if self.apply_point_edit(result, done).is_some() {
            self.selected = selected;
        }
    }

    /// A point on the origin, selected, ready for its P-code.
    pub(super) fn add_origin_point(&mut self) {
        let Some(doc) = &self.open else { return };
        let result = doc.sub.add_origin_point();
        if let Some(Some(name)) = self.apply_point_edit(result, "Added a point on the origin: pick its P-code.".to_owned()) {
            self.selected = Selection::Point(name);
            self.table = TableView::Points;
        }
    }

    /// A point in the middle of the selected link, selected.
    pub(super) fn insert_point_in_link(&mut self) {
        let Selection::Link(number) = self.selected else { return };
        let Some(doc) = &self.open else { return };
        let result = doc.sub.insert_point(number);
        if let Some(Some(name)) = self.apply_point_edit(result, format!("Added a point in the middle of link {number}.")) {
            self.status = Some(Status::info(format!(
                "Added point '{name}' in the middle of link {number}: set its rule in Properties to move it."
            )));
            self.selected = Selection::Point(name);
        }
    }

    /// What Save will remove from the file: the points and links gone from
    /// the open piece since it was loaded or last saved.
    pub(super) fn piece_removals(&self) -> Vec<String> {
        self.open.as_ref().map(|doc| doc.sub.removed_since(&doc.saved)).unwrap_or_default()
    }

    /// Esc with a point tool: forget the link's first point.
    pub(super) fn points_escape(&mut self) {
        self.ptools.link_from = None;
        self.ptools.cross_from = None;
        self.ptools.drag = None;
        self.clip.pick = None;
        self.shapes_escape();
    }

    /// The point a new one starts from: the selected point, else the origin.
    fn add_from(&self) -> Option<String> {
        match &self.selected {
            Selection::Point(name) => Some(name.clone()),
            _ => None,
        }
    }

    /// One click with Add point or Add link, at `pointer` on the canvas.
    pub(super) fn point_tool_click(&mut self, pointer: egui::Pos2, rect: egui::Rect) {
        let under = self.points_under(pointer, rect).into_iter().next().map(|(name, _)| name);
        let origin = self.origin_under(pointer, rect);
        match self.draw.tool {
            Tool::AddPoint if self.ptools.kind == RuleKind::Intersection => self.intersection_click(pointer, rect),
            Tool::AddPoint => {
                if let Some(name) = under {
                    self.status = Some(Status::info(format!("The next point starts from '{name}'.")));
                    self.selected = Selection::Point(name);
                    return;
                }
                let world = self.camera.screen_to_world(pointer, rect);
                let tolerance = f64::from(HIT_POINT) / self.camera.scale;
                let (at, _) = self.snapped([world.e, world.n], tolerance);
                let from = self.add_from();
                let Some(doc) = &self.open else { return };
                let result = doc.sub.add_point_as(from.as_deref(), self.ptools.kind, at[0], at[1], self.ptools.link, self.ptools.auxiliary);
                let start = from.unwrap_or_else(|| ORIGIN.to_owned());
                if let Some(Some(name)) = self.apply_point_edit(result, String::new()) {
                    let next = if self.ptools.auxiliary { "it is auxiliary: placed and readable, never in the corridor" } else { "pick its P-code in Properties" };
                    self.status = Some(Status::info(format!("Added point '{name}' from '{start}'. The next click goes on from it; {next}.")));
                    self.selected = Selection::Point(name);
                }
            }
            Tool::AddLink => {
                let Some(end) = under.or_else(|| origin.then(|| ORIGIN.to_owned())) else {
                    self.status = Some(Status::error("Add link: click a point (or the origin)."));
                    return;
                };
                let Some(from) = self.ptools.link_from.take() else {
                    self.status = Some(Status::info(format!("Add link: from '{end}'; click the other point.")));
                    self.ptools.link_from = Some(end);
                    return;
                };
                let Some(doc) = &self.open else { return };
                let result = doc.sub.add_link_as(&from, &end, self.ptools.auxiliary);
                if self.apply_point_edit(result, format!("Linked '{from}' and '{end}'. The next click links on from '{end}'; Esc starts over.")).is_some() {
                    let number = self.open.as_ref().map_or(0, |doc| doc.sub.links.len());
                    self.selected = Selection::Link(number);
                    self.ptools.link_from = Some(end);
                } else {
                    self.ptools.link_from = Some(from);
                }
            }
            _ => {}
        }
    }

    /// Add point with the Intersection rule: the first click picks a link,
    /// the second another; the new point is where their lines meet.
    fn intersection_click(&mut self, pointer: egui::Pos2, rect: egui::Rect) {
        let Some(number) = self.link_under(pointer, rect) else {
            self.status = Some(Status::error("Add point (Intersection): click a link; the point goes where two links' lines meet."));
            return;
        };
        let Some(first) = self.ptools.cross_from.take() else {
            self.ptools.cross_from = Some(number);
            self.selected = Selection::Link(number);
            self.status = Some(Status::info(format!("Intersection: link {number}; click the other link.")));
            return;
        };
        let Some(doc) = &self.open else { return };
        let result = doc.sub.add_intersection(first, number, self.ptools.auxiliary);
        match self.apply_point_edit(result, String::new()) {
            Some(Some(name)) => {
                self.status = Some(Status::info(format!(
                    "Added point '{name}' where the lines of links {first} and {number} meet; it follows them. Pick its P-code in Properties."
                )));
                self.selected = Selection::Point(name);
            }
            _ => self.ptools.cross_from = Some(first),
        }
    }

    /// The canvas with Add point or Add link.
    pub(super) fn point_tool_canvas(&mut self, response: &egui::Response, rect: egui::Rect) {
        let tolerance = f64::from(HIT_POINT) / self.camera.scale;
        self.ptools.hover = response.hover_pos().map(|pos| {
            let world = self.camera.screen_to_world(pos, rect);
            self.snapped([world.e, world.n], tolerance).0
        });
        if response.clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                self.point_tool_click(pos, rect);
            }
        }
    }

    /// The selection box, and the line from a point tool's start to the
    /// pointer.
    pub(super) fn paint_points(&self, painter: &egui::Painter, rect: egui::Rect) {
        let stroke = egui::Stroke::new(1.0, theme::SELECTED);
        if let Some((start, now)) = self.ptools.drag {
            let area = egui::Rect::from_two_pos(start, now);
            painter.rect_filled(area, 0.0, theme::SELECTED.gamma_multiply(0.08));
            painter.rect_stroke(area, 0.0, stroke, egui::StrokeKind::Middle);
        }
        let Some(Ok(bones)) = self.open.as_ref().map(|doc| &doc.bones) else { return };
        let start = match self.draw.tool {
            Tool::AddPoint if self.ptools.kind == RuleKind::Intersection => None,
            Tool::AddPoint => Some(self.add_from().unwrap_or_else(|| ORIGIN.to_owned())),
            Tool::AddLink => self.ptools.link_from.clone(),
            _ => None,
        };
        let (Some(start), Some(hover)) = (start.and_then(|name| bones.get(&name)), self.ptools.hover) else { return };
        let (a, b) = (self.screen_of(start.0, start.1, rect), self.screen_of(hover[0], hover[1], rect));
        painter.line_segment([a, b], egui::Stroke::new(1.5, theme::SELECTED));
        painter.circle_stroke(a, 7.0, stroke);
        if self.draw.tool == Tool::AddPoint {
            painter.circle_stroke(b, 4.0, stroke);
            painter.text(
                b + egui::vec2(10.0, -10.0),
                egui::Align2::LEFT_BOTTOM,
                format!("\u{394}X {:.3}, \u{394}Y {:.3}", hover[0] - start.0, hover[1] - start.1),
                egui::FontId::proportional(theme::font::TINY),
                theme::SELECTED,
            );
        }
    }

    /// Add point's and Add link's "Auxiliary" tick.
    fn auxiliary_tick(&mut self, ui: &mut egui::Ui) {
        let tick = ui.checkbox(&mut self.ptools.auxiliary, "Auxiliary").on_hover_text(AUXILIARY_HOVER);
        control::seen_value(tick, "New point: auxiliary", Kind::Button, || self.ptools.auxiliary.to_string());
    }

    /// The Tools section's Edit points & links group: the point tools as an
    /// even grid, what the active one wants, then the actions on the
    /// selection (composer_clip.rs). These work on every piece, drawn or
    /// not.
    pub(super) fn point_tools_panel(&mut self, ui: &mut egui::Ui) {
        if self.open.is_none() {
            return;
        }
        section::sub_heading(ui, "Edit points & links");
        let before = self.draw.tool;
        let tools = [
            (Tool::Select, "Select", "Click, Shift/Ctrl+click or drag a box to select; drag a selected point to move it"),
            (Tool::AddPoint, "Add point", "Click where a new point goes; it is placed by a rule from a point"),
            (Tool::AddLink, "Add link", "Click two points to link them"),
            (Tool::AddShape, "Add shape", "Click the points round a closed area"),
            (Tool::Measure, "Measure", "Click two places or points: \u{394}X, \u{394}Y, distance and slope"),
        ];
        let cells: Vec<section::Cell> = tools
            .iter()
            .map(|(tool, label, hover)| section::Cell {
                label,
                name: format!("Point tool: {label}"),
                hover,
                enabled: true,
                selected: Some(self.draw.tool == *tool),
            })
            .collect();
        if let Some(k) = section::even_buttons(ui, 64.0, &cells) {
            self.draw.tool = tools[k].0;
        }
        if self.draw.tool != before {
            self.points_escape();
        }
        match self.draw.tool {
            Tool::AddPoint => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Rule").size(theme::font::SMALL).color(theme::TEXT_DIM));
                    let combo = egui::ComboBox::from_id_salt("composer-new-point-rule")
                        .selected_text(self.ptools.kind.label())
                        .width(ui.available_width().min(150.0))
                        .show_ui(ui, |ui| {
                            for kind in RuleKind::ALL {
                                if ui.selectable_label(self.ptools.kind == kind, kind.label()).named(&format!("New point rule: {}", kind.label())).clicked() {
                                    self.ptools.kind = kind;
                                }
                            }
                        });
                    control::seen_value(combo.response, "New point rule", Kind::Button, || self.ptools.kind.label().to_owned());
                });
                let tick = ui.checkbox(&mut self.ptools.link, "Link it to its start");
                control::seen_value(tick, "New point: link", Kind::Button, || self.ptools.link.to_string());
                self.auxiliary_tick(ui);
                let start = self.add_from().unwrap_or_else(|| ORIGIN.to_owned());
                let text = match (self.ptools.kind, self.ptools.cross_from) {
                    (RuleKind::Intersection, None) => "Click two links: the point goes where their lines meet, and follows them.".to_owned(),
                    (RuleKind::Intersection, Some(first)) => format!("Link {first}: click the other link. Esc starts over."),
                    _ => format!("Click where the point goes: it starts from '{start}' (the selected point, else the origin). A click on a point starts the next one from it."),
                };
                section::hint(ui, text);
            }
            Tool::AddLink => {
                let text = match &self.ptools.link_from {
                    Some(from) => format!("From '{from}': click the other point. Esc starts over."),
                    None => "Click the link's two points.".to_owned(),
                };
                self.auxiliary_tick(ui);
                section::hint(ui, text);
            }
            Tool::AddShape | Tool::Measure => self.shape_tool_panel(ui),
            Tool::Select => section::hint(
                ui,
                "Click, Shift/Ctrl+click or drag a box; drag a selected point to move it (Shift+drag turns a value that follows a name into a number); Delete removes the selection.",
            ),
            _ => {}
        }
        self.clip_bar(ui);
    }

    /// Under a single point's or link's fields in the Properties window:
    /// Delete, and for a link a point in its middle.
    pub(super) fn item_actions(&mut self, ui: &mut egui::Ui) {
        let (mut delete, mut insert) = (false, false);
        ui.separator();
        ui.horizontal(|ui| {
            delete = ui.button("Delete").named("Delete selected").on_hover_text("Removes it from the piece (Delete key). Undo brings it back.").clicked();
            if matches!(self.selected, Selection::Link(_)) {
                insert = ui
                    .button("Insert point")
                    .named("Insert point in link")
                    .on_hover_text("Adds a point in the middle of this link; the link becomes two")
                    .clicked();
            }
        });
        if delete {
            self.delete_selected();
        } else if insert {
            self.insert_point_in_link();
        }
    }

    /// The Properties window with several things selected.
    pub(super) fn many_panel(&mut self, ui: &mut egui::Ui, points: usize, links: usize, shapes: usize) {
        let mut what = format!("{}, {}", plural(points, "point"), plural(links, "link"));
        if shapes > 0 {
            what.push_str(&format!(", {}", plural(shapes, "shape")));
        }
        ui.label(RichText::new(format!("{what} selected")).size(theme::font::LABEL));
        ui.label(
            RichText::new(
                "Delete removes them all as one Undo step. A point that started from a removed one starts from that one's start and stays in place.",
            )
            .size(theme::font::TINY)
            .color(theme::TEXT_DIM),
        );
        if ui.button("Delete").named("Delete selected").on_hover_text("Delete key").clicked() {
            self.delete_selected();
        }
    }

    /// The Properties window for the origin's cross with no point on it.
    pub(super) fn origin_panel(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("Where the piece attaches. The origin itself carries no P-code; a point on it does.")
                .size(theme::font::TINY)
                .color(theme::TEXT_DIM),
        );
        if ui
            .button("Add point at origin")
            .named("Add point at origin")
            .on_hover_text("A point on the origin (\u{394}X 0, \u{394}Y 0), selected so you can pick its P-code")
            .clicked()
        {
            self.add_origin_point();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::{parse_param, pick_rule_value, Tab};
    use civil_engine::corridor::Side;
    use civil_engine::subassembly::{
        IntersectLine, LinkTemplate, Logic, Mark, ParamValue, Parameter, ParameterValue, PointTemplate, RuleTemplate, ShapeTemplate, Subassembly, WhenEntry,
        LOGIC_VERSION, VERSION,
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

    /// A hand-written curb (no drawn geometry): P1 on the origin, P2-P4
    /// along the top, P5 under P1, P6 on P1 too.
    fn curb() -> Subassembly {
        Subassembly {
            version: VERSION,
            name: "Curb".to_owned(),
            side: Side::Right,
            parameters: vec![Parameter::new("Width".to_owned(), ParameterValue::Number(0.5))],
            targets: Vec::new(),
            geometry: Vec::new(),
            points: vec![
                point("P1", None, 0.0, 0.0),
                point("P2", Some("P1"), 0.3, -0.02),
                point("P3", Some("P2"), 0.5, 0.15),
                point("P4", Some("P3"), 1.0, 0.0),
                point("P5", Some("P1"), 0.0, -0.2),
            ],
            links: vec![link("P1", "P2"), link("P2", "P3"), link("P3", "P4"), link("P5", "P1")],
            shapes: vec![ShapeTemplate { rme: Vec::new(), name: "Concrete".to_owned(), code: None, points: ["P1", "P2", "P3", "P5"].map(str::to_owned).to_vec(), look: None }],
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
        let (x, y) = app.open.as_ref().unwrap().bones.as_ref().unwrap().get(name).unwrap();
        app.screen_of(x, y, VIEW)
    }

    fn sub(app: &ComposerApp) -> &Subassembly {
        &app.open.as_ref().unwrap().sub
    }

    fn names(app: &ComposerApp) -> Vec<&str> {
        sub(app).points.iter().map(|p| p.name.as_str()).collect()
    }

    fn status(app: &ComposerApp) -> String {
        app.status.as_ref().map(|s| s.text.clone()).unwrap_or_default()
    }

    fn many(points: &[&str], links: &[usize]) -> Selection {
        Selection::of(points.iter().map(|p| (*p).to_owned()).collect(), links.to_vec())
    }

    #[test]
    fn shift_clicks_and_a_box_select_several_and_delete_takes_them_in_one_undo_step() {
        let dir = TempDir::new("points-multi");
        let mut app = open(&dir, &curb());
        let before = sub(&app).clone();
        app.click_select(at(&app, "P2"), VIEW, false);
        app.click_select(at(&app, "P3"), VIEW, true);
        assert_eq!(app.selected, many(&["P2", "P3"], &[]));
        // A link joins, a second Shift+click on a point takes it out again.
        let middle = at(&app, "P3") + (at(&app, "P4") - at(&app, "P3")) * 0.5;
        app.click_select(middle, VIEW, true);
        assert_eq!(app.selected, many(&["P2", "P3"], &[3]));
        app.click_select(at(&app, "P2"), VIEW, true);
        assert_eq!(app.selected, many(&["P3"], &[3]));
        // A Shift+click on nothing keeps the selection; a plain one clears.
        app.click_select(egui::pos2(3.0, 3.0), VIEW, true);
        assert_eq!(app.selected, many(&["P3"], &[3]));

        // A box around P2 and P3 takes both and the link between them.
        let area = egui::Rect::from_two_pos(at(&app, "P2"), at(&app, "P3")).expand(5.0);
        app.box_select(area, VIEW, false);
        assert_eq!(app.selected, many(&["P2", "P3"], &[2]));
        assert_eq!(app.draw.history_depth().0, 0);
        app.delete_selected();
        assert_eq!(names(&app), ["P1", "P4", "P5"]);
        assert_eq!(sub(&app).links, vec![link("P5", "P1")]);
        assert_eq!(app.selected, Selection::None);
        assert_eq!(app.draw.history_depth().0, 1, "one Undo step for the batch");
        let said = status(&app);
        assert!(said.starts_with("Removed 2 points and link 2."), "{said}");
        assert!(said.contains("Point 'P4' now starts from 'P1'"), "{said}");
        assert!(said.contains("Removed shape 'Concrete'"), "{said}");
        // P4 has not moved.
        assert_eq!(sub(&app).bones().unwrap().get("P4"), before.bones().unwrap().get("P4"));
        app.subassembly_undo();
        assert_eq!(sub(&app), &before);
        app.subassembly_redo();
        assert_eq!(names(&app), ["P1", "P4", "P5"]);
    }

    #[test]
    fn table_rows_take_ctrl_and_shift_clicks() {
        let dir = TempDir::new("points-table");
        let mut app = open(&dir, &curb());
        app.table_pick(true, 1, false, false);
        assert_eq!(app.selected, Selection::Point("P2".to_owned()));
        app.table_pick(true, 3, false, true);
        assert_eq!(app.selected, many(&["P2", "P3", "P4"], &[]));
        app.table_pick(true, 2, true, false);
        assert_eq!(app.selected, many(&["P2", "P4"], &[]));
        app.table_pick(false, 0, true, false);
        assert_eq!(app.selected, many(&["P2", "P4"], &[1]));
        // Shift in the other table has no row to start from there: the row alone.
        app.table_pick(false, 2, false, false);
        app.table_pick(false, 0, false, true);
        assert_eq!(app.selected, many(&[], &[1, 2, 3]));
    }

    #[test]
    fn a_delete_a_condition_reads_is_refused_whole_and_says_which() {
        let dir = TempDir::new("points-condition");
        let mut piece = curb();
        piece.version = LOGIC_VERSION;
        piece.set_logic(Logic::new(vec![WhenEntry { point: "P4".to_owned(), condition: "P2.Y < 1".to_owned() }]));
        let mut app = open(&dir, &piece);
        app.selected = many(&["P5", "P2"], &[]);
        app.delete_selected();
        assert_eq!(sub(&app), &piece, "nothing changed");
        assert_eq!(app.selected, many(&["P5", "P2"], &[]));
        assert_eq!(app.draw.history_depth().0, 0);
        let status = app.status.clone().unwrap();
        assert!(status.error);
        assert_eq!(status.text, "Cannot remove point 'P2': the condition of 'P4' reads it. Change or remove that condition first.");
    }

    #[test]
    fn a_click_on_the_origin_takes_the_point_there_and_goes_through_a_stack() {
        let dir = TempDir::new("points-origin");
        let mut piece = curb();
        piece.points.push(point("P6", None, 0.0, 0.0));
        let mut app = open(&dir, &piece);
        let origin = at(&app, "Origin");
        app.click_select(origin, VIEW, false);
        assert_eq!(app.selected, Selection::Point("P1".to_owned()), "the point, not the origin's cross");
        assert!(status(&app).contains("2 points sit here (P1, P6)"), "{}", status(&app));
        app.click_select(origin, VIEW, false);
        assert_eq!(app.selected, Selection::Point("P6".to_owned()));
        app.click_select(origin, VIEW, false);
        assert_eq!(app.selected, Selection::Point("P1".to_owned()));
    }

    #[test]
    fn the_origin_with_no_point_offers_one_and_it_survives_the_next_drawing_step() {
        let dir = TempDir::new("points-origin-add");
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.draw.new_name = "Drawn".to_owned();
        app.new_subassembly();
        app.draw.grid_text = "0".to_owned();
        app.draw_click([0.0, 0.0], 0.01);
        app.draw_click([1.0, 0.0], 0.01);
        assert_eq!(sub(&app).links, vec![link("Origin", "P1")]);
        app.draw.tool = Tool::Select;
        app.fit(VIEW);
        app.click_select(at(&app, "Origin"), VIEW, false);
        assert_eq!(app.selected, Selection::Origin);
        app.add_origin_point();
        assert_eq!(app.selected, Selection::Point("P2".to_owned()));
        assert_eq!(names(&app), ["P2", "P1"]);
        assert_eq!(sub(&app).links, vec![link("P2", "P1")]);
        // A second one is refused.
        app.add_origin_point();
        assert!(app.status.as_ref().unwrap().error);
        // Give it a code, then draw on: the point, its code and the link's
        // end stay.
        app.open.as_mut().unwrap().sub.points[0].codes = vec!["CL".to_owned()];
        app.draw.tool = Tool::Line;
        app.draw_click([1.0, 0.0], 0.01);
        app.draw_click([1.0, -0.5], 0.01);
        assert_eq!(names(&app), ["P2", "P1", "P3"]);
        assert_eq!(sub(&app).points[0].code(), Some("CL"));
        assert_eq!(sub(&app).links, vec![link("P2", "P1"), link("P1", "P3")]);
        // Undo goes back through the drawing step, the origin point and
        // the first line.
        app.subassembly_undo();
        assert_eq!(names(&app), ["P2", "P1"]);
        app.subassembly_undo();
        assert_eq!(names(&app), ["P1"]);
        assert_eq!(sub(&app).links, vec![link("Origin", "P1")]);
        app.subassembly_undo();
        assert!(names(&app).is_empty());
    }

    #[test]
    fn add_point_with_the_intersection_rule_takes_two_links_clicked() {
        let dir = TempDir::new("points-intersection");
        let mut app = open(&dir, &curb());
        app.draw.tool = Tool::AddPoint;
        app.ptools.kind = RuleKind::Intersection;
        let middle = |app: &ComposerApp, a: &str, b: &str| {
            let (p, q) = (at(app, a), at(app, b));
            p + (q - p) * 0.5
        };
        // Not on a link: nothing is picked.
        app.point_tool_click(egui::pos2(5.0, 5.0), VIEW);
        assert_eq!(app.ptools.cross_from, None);
        // Link 3 (P3-P4, level at 0.13), then link 4 (P5-P1, plumb at 0).
        app.point_tool_click(middle(&app, "P3", "P4"), VIEW);
        assert_eq!(app.ptools.cross_from, Some(3));
        // The same link again gives no point; the first stays picked.
        app.point_tool_click(middle(&app, "P3", "P4"), VIEW);
        assert_eq!(sub(&app).points.len(), 5);
        assert_eq!(app.ptools.cross_from, Some(3));
        app.point_tool_click(middle(&app, "P5", "P1"), VIEW);
        let new = sub(&app).points.last().unwrap();
        assert_eq!(new.name, "P6");
        assert_eq!(
            new.rule,
            RuleTemplate::Intersection {
                a: IntersectLine::Points { from: "P3".into(), to: "P4".into() },
                b: IntersectLine::Points { from: "P5".into(), to: "P1".into() },
            }
        );
        assert_eq!(app.selected, Selection::Point("P6".to_owned()));
        let (x, y) = sub(&app).bones().unwrap().get("P6").unwrap();
        assert!(x.abs() < 1e-9 && (y - 0.13).abs() < 1e-9, "({x}, {y})");
        // It follows: P4 lower makes link 3 slope, and the point moves.
        let mut moved = sub(&app).clone();
        moved.points[3].rule = RuleTemplate::DeltaXY { dx: ParamValue::Number(1.0), dy: ParamValue::Number(-0.1) };
        let (_, y) = moved.bones().unwrap().get("P6").unwrap();
        assert!((y - 0.21).abs() < 1e-9, "{y}");
        // One Undo takes it away.
        app.subassembly_undo();
        assert_eq!(sub(&app).points.len(), 5);
    }

    #[test]
    fn add_point_and_add_link_draw_a_piece_by_clicks_on_a_hand_written_file() {
        let dir = TempDir::new("points-tools");
        let mut app = open(&dir, &curb());
        assert!(app.draw_blocked().is_some(), "no drawn geometry: the drawing tools stay off");
        // From P4, a point 0.5 m further out by a width and slope.
        app.draw.tool = Tool::AddPoint;
        app.ptools.kind = RuleKind::WidthSlope;
        app.point_tool_click(at(&app, "P4"), VIEW);
        assert_eq!(app.selected, Selection::Point("P4".to_owned()));
        let (x, y) = sub(&app).bones().unwrap().get("P4").unwrap();
        let target = app.screen_of(x + 0.5, y - 0.01, VIEW);
        app.point_tool_click(target, VIEW);
        assert_eq!(app.selected, Selection::Point("P6".to_owned()));
        let new = sub(&app).points.last().unwrap();
        assert_eq!((new.from.as_deref(), new.rule.kind()), (Some("P4"), RuleKind::WidthSlope));
        let placed = sub(&app).bones().unwrap().get("P6").unwrap();
        assert!((placed.0 - (x + 0.5)).abs() < 0.01 && (placed.1 - (y - 0.01)).abs() < 0.01, "{placed:?}");
        assert_eq!(sub(&app).links.last().unwrap(), &link("P4", "P6"));
        assert!(sub(&app).geometry.is_empty(), "a hand-written piece stays one");

        // Close the outline: link P6 to P5, then on to P3.
        app.draw.tool = Tool::AddLink;
        app.point_tool_click(at(&app, "P6"), VIEW);
        app.point_tool_click(at(&app, "P5"), VIEW);
        assert_eq!(sub(&app).links.last().unwrap(), &link("P6", "P5"));
        app.point_tool_click(at(&app, "P3"), VIEW);
        assert_eq!(sub(&app).links.last().unwrap(), &link("P5", "P3"));
        // The same two again are refused, and nothing is added.
        let count = sub(&app).links.len();
        app.points_escape();
        app.point_tool_click(at(&app, "P3"), VIEW);
        app.point_tool_click(at(&app, "P5"), VIEW);
        assert!(app.status.as_ref().unwrap().error);
        assert_eq!(sub(&app).links.len(), count);

        // A point in the middle of the first link.
        app.selected = Selection::Link(1);
        app.insert_point_in_link();
        assert_eq!(app.selected, Selection::Point("P7".to_owned()));
        assert_eq!(&sub(&app).links[..2], &[link("P1", "P7"), link("P7", "P2")]);
        // Each was one Undo step: four back is the file.
        for _ in 0..4 {
            app.subassembly_undo();
        }
        assert_eq!(sub(&app), &curb());
        assert!(!app.open.as_ref().unwrap().dirty());
    }

    #[test]
    fn a_point_edit_on_a_drawn_piece_keeps_the_drawing_in_step_and_undo_puts_it_back() {
        let dir = TempDir::new("points-drawn");
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.draw.new_name = "Drawn".to_owned();
        app.new_subassembly();
        app.draw.grid_text = "0".to_owned();
        app.draw.tool = Tool::Polyline;
        for p in [[0.0, 0.0], [1.0, 0.0], [1.0, -0.3], [2.0, -0.3]] {
            app.draw_click(p, 0.01);
        }
        app.finish_polyline();
        assert_eq!(names(&app), ["P1", "P2", "P3"]);
        let drawn = sub(&app).clone();
        app.selected = Selection::Point("P2".to_owned());
        app.delete_selected();
        assert_eq!(names(&app), ["P1", "P3"]);
        // The drawing is the one link left, so a later line does not bring
        // P2 back.
        assert_eq!(sub(&app).geometry, vec![Entity::Line { start: [0.0, 0.0], end: [1.0, 0.0] }]);
        assert!(app.draw_blocked().is_none());
        app.draw.tool = Tool::Line;
        app.draw_click([2.0, -0.3], 0.01);
        app.draw_click([2.0, -0.6], 0.01);
        assert_eq!(names(&app), ["P1", "P3", "P2"], "the new end takes the free name; the old P2 is not back");
        assert_eq!(sub(&app).links, vec![link("Origin", "P1"), link("P3", "P2")]);
        app.subassembly_undo();
        app.subassembly_undo();
        assert_eq!(sub(&app), &drawn);
        // And the drawing's own history still goes back from there.
        app.subassembly_undo();
        assert!(names(&app).is_empty());
        app.subassembly_redo();
        app.subassembly_redo();
        assert_eq!(names(&app), ["P1", "P3"]);
    }

    #[test]
    fn save_lists_the_removed_points_before_it_writes() {
        let dir = TempDir::new("points-review");
        let mut app = open(&dir, &curb());
        assert!(app.piece_removals().is_empty());
        app.selected = many(&["P4"], &[1]);
        app.delete_selected();
        assert_eq!(app.piece_removals(), ["Point 'P4' is removed", "2 links are removed or re-ended"]);
        app.tab = Tab::Subassembly;
        app.save_clicked();
        assert!(app.delete.asking(), "the review is open");
        let file = dir.path().join("Curb.json");
        assert_eq!(Subassembly::load(&file).unwrap(), curb(), "nothing is written yet");
        app.review_save(super::super::delete::DefKind::Subassembly);
        // No codes on the points: the code-warning ask comes first.
        if app.warnings.is_some() {
            app.save_anyway();
        }
        assert_eq!(Subassembly::load(&file).unwrap().points.len(), 4);
        assert!(app.piece_removals().is_empty());
    }

    #[test]
    fn the_properties_window_draws_the_summary_and_the_origin_offer() {
        let dir = TempDir::new("points-properties");
        let mut piece = curb();
        piece.points.remove(0);
        for p in &mut piece.points {
            if p.from.as_deref() == Some("P1") {
                p.from = None;
            }
        }
        piece.links = vec![link("Origin", "P2"), link("P2", "P3")];
        piece.shapes.clear();
        let mut app = open(&dir, &piece);
        app.view_rect = Some(VIEW);
        let ctx = egui::Context::default();
        for selected in [many(&["P2", "P3"], &[1]), Selection::Origin, Selection::Link(1), Selection::Point("P2".to_owned())] {
            app.selected = selected;
            for _ in 0..2 {
                let input = egui::RawInput { screen_rect: Some(VIEW), ..Default::default() };
                let mut output = ctx.run_ui(input, |ui| {
                    let ctx = ui.ctx().clone();
                    app.properties_window(&ctx);
                });
                output.textures_delta.clear();
            }
            let shown = ctx.memory(|memory| memory.areas().visible_layer_ids().iter().any(|layer| layer.id == egui::Id::new(super::super::PROPERTIES_AREA)));
            assert!(shown, "{:?}", app.selected);
        }
    }

    #[test]
    fn a_rule_value_takes_a_parameter_in_any_case_and_a_near_miss_is_suggested() {
        let parameters = curb().parameters;
        // Stored as the piece spells it, sign kept.
        assert_eq!(parse_param("width", &parameters), Ok(ParamValue::Name("Width".to_owned())));
        assert_eq!(parse_param(" -WIDTH ", &parameters), Ok(ParamValue::Name("-Width".to_owned())));
        assert_eq!(parse_param("Width", &parameters), Ok(ParamValue::Name("Width".to_owned())));
        assert_eq!(
            parse_param("Widht", &parameters),
            Err("'Widht' is not a Subassembly Parameter in this piece. Did you mean Width?".to_owned())
        );
        assert_eq!(parse_param("Depth", &parameters), Err("'Depth' is not a Subassembly Parameter in this piece".to_owned()));
        // An expression is kept as typed once its syntax reads.
        assert_eq!(parse_param("Width-0.1", &parameters), Ok(ParamValue::Name("Width-0.1".to_owned())));
        assert_eq!(parse_param("P4.Y - 0.13", &parameters), Ok(ParamValue::Name("P4.Y - 0.13".to_owned())));
        assert!(parse_param("Width -", &parameters).unwrap_err().contains("ends early"));
    }

    #[test]
    fn an_expression_in_a_rule_field_moves_the_point_and_a_bad_name_blocks_save() {
        let dir = TempDir::new("points-expression");
        let mut app = open(&dir, &curb());
        let type_dx = |app: &mut ComposerApp, text: &str| {
            app.selected = Selection::Point("P4".to_owned());
            app.sync_edit();
            let Some(super::super::Draft::Point(mut draft)) = app.edit.take() else { panic!("no draft") };
            draft.values[0] = text.to_owned();
            draft.touched[0] = true;
            draft.rule_dirty = true;
            super::super::apply_point_draft(&mut draft, app.open.as_mut().unwrap());
            app.edit = Some(super::super::Draft::Point(draft));
        };
        let p3 = sub(&app).bones().unwrap().get("P3").unwrap();
        // The user's case: a width of Width-0.1 (0.4 here), in any case.
        type_dx(&mut app, "width-0.1");
        assert!(app.edit_problem().is_none(), "{:?}", app.edit_problem());
        let p4 = sub(&app).bones().unwrap().get("P4").unwrap();
        assert!((p4.0 - p3.0 - 0.4).abs() < 1e-9, "{p4:?}");
        assert!((sub(&app).rule_value_now("P4", 0).unwrap() - 0.4).abs() < 1e-9, "the hint's number");
        // An earlier point's coordinate.
        type_dx(&mut app, "P2.X + 1");
        assert!(app.edit_problem().is_none(), "{:?}", app.edit_problem());
        assert!((sub(&app).rule_value_now("P4", 0).unwrap() - 1.3).abs() < 1e-9);
        // An unknown name inside an expression: the point keeps its rule
        // and Save is blocked with the reason.
        type_dx(&mut app, "Widht-0.1");
        let problem = app.edit_problem().expect("Widht is no parameter");
        assert!(problem.contains("'Widht'"), "{problem}");
        assert!((sub(&app).rule_value_now("P4", 0).unwrap() - 1.3).abs() < 1e-9);
    }

    #[test]
    fn the_rule_fields_dropdown_picks_a_parameter_or_goes_back_to_its_number() {
        let values = vec![("Width".to_owned(), 0.5)];
        assert_eq!(pick_rule_value("0.3", Some("Width"), &values), Some("Width".to_owned()));
        assert_eq!(pick_rule_value("Width", Some("Width"), &values), None);
        assert_eq!(pick_rule_value("-width", None, &values), Some("-0.5".to_owned()));
        // Already a number: "number" changes nothing.
        assert_eq!(pick_rule_value("0.3", None, &values), None);
    }
}
