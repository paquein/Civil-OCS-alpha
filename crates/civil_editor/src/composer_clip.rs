// SPDX-License-Identifier: GPL-3.0-only
//! The Subassembly tab's selection tools: copy and paste (Ctrl+C, Ctrl+V,
//! within a piece and between pieces), mirror about the vertical line
//! through a clicked point, Move up / Move down in the Points table, and
//! the Shapes table.
//!
//! Paste and mirror ask for one click on a point (or the origin) after they
//! are started; Esc cancels. The edits are the engine's
//! (`subassembly/clip_edit.rs`), each one Undo step. A copy also goes to
//! the system clipboard as text, so it can be pasted in another Composer
//! window.

use civil_engine::corridor::ORIGIN;
use civil_engine::subassembly::{polygon_area, Clip, SelectionEdit};
use eframe::egui::{self, Align2, FontId, RichText};

use super::{section, ComposerApp, Selection, Status};
use crate::control::{self, Named as _};
use crate::theme;

/// What the next click on a point is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pick {
    /// The point the pasted copy starts from.
    Paste,
    /// The point the mirror line goes through.
    Mirror { copy: bool },
}

impl Pick {
    fn prompt(self) -> &'static str {
        match self {
            Pick::Paste => "Paste: click the point the copy starts from (or the origin). Esc cancels.",
            Pick::Mirror { copy: false } => "Mirror: click the point the mirror line goes through (or the origin). Esc cancels.",
            Pick::Mirror { copy: true } => "Mirror copy: click the point the mirror line goes through (or the origin). Esc cancels.",
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct ClipTools {
    /// The last copy.
    pub(super) clip: Option<Clip>,
    /// The click being waited for.
    pub(super) pick: Option<Pick>,
}

use civil_engine::format::plural;

impl ComposerApp {
    fn selection_lists(&self) -> (Vec<String>, Vec<usize>, Vec<usize>) {
        (self.selected.points(), self.selected.links(), self.selected.shapes())
    }

    fn has_selection(&self) -> bool {
        let (points, links, shapes) = self.selection_lists();
        self.open.is_some() && !(points.is_empty() && links.is_empty() && shapes.is_empty())
    }

    /// Copy the selection (Ctrl+C). Returns the text for the system
    /// clipboard.
    pub(super) fn copy_selected(&mut self) -> Option<String> {
        let (points, links, shapes) = self.selection_lists();
        let doc = self.open.as_ref()?;
        if points.is_empty() && links.is_empty() && shapes.is_empty() {
            self.status = Some(Status::error("Select points, links or shapes to copy first."));
            return None;
        }
        match doc.sub.copy_selection(&points, &links, &shapes) {
            Ok(clip) => {
                self.status = Some(Status::info(format!(
                    "Copied {}, {} and {}. Ctrl+V pastes: here or in another subassembly.",
                    plural(clip.points.len(), "point"),
                    plural(clip.links.len(), "link"),
                    plural(clip.shapes.len(), "shape")
                )));
                let text = serde_json::to_string(&clip).ok();
                self.clip.clip = Some(clip);
                text
            }
            Err(error) => {
                self.status = Some(Status::error(error.to_string()));
                None
            }
        }
    }

    /// Start a paste (Ctrl+V): the next click picks the point the copy
    /// starts from. `text` is the system clipboard's, which wins when it
    /// holds a copy made in a Composer window.
    pub(super) fn paste_start(&mut self, text: Option<&str>) {
        if self.open.is_none() {
            return;
        }
        if let Some(clip) = text.and_then(|text| serde_json::from_str::<Clip>(text).ok()) {
            self.clip.clip = Some(clip);
        }
        if self.clip.clip.is_none() {
            self.status = Some(Status::error("Nothing is copied yet: select points, links or shapes and press Ctrl+C."));
            return;
        }
        self.start_pick(Pick::Paste);
    }

    /// Start a mirror of the selection: the next click picks the line.
    pub(super) fn mirror_start(&mut self, copy: bool) {
        if !self.has_selection() {
            self.status = Some(Status::error("Select the points, links or shapes to mirror first."));
            return;
        }
        self.start_pick(Pick::Mirror { copy });
    }

    fn start_pick(&mut self, pick: Pick) {
        self.points_escape();
        self.clip.pick = Some(pick);
        self.status = Some(Status::info(pick.prompt()));
    }

    /// The click a paste or a mirror waits for, at `pointer` on the canvas.
    pub(super) fn pick_click(&mut self, pointer: egui::Pos2, rect: egui::Rect) {
        let under = self.points_under(pointer, rect).into_iter().next().map(|(name, _)| name);
        if under.is_none() && !self.origin_under(pointer, rect) {
            let prompt = self.clip.pick.map_or("", Pick::prompt);
            self.status = Some(Status::error(format!("No point is there. {prompt}")));
            return;
        }
        self.pick_done(under.as_deref());
    }

    /// Finish the waiting paste or mirror on `point` (`None`: the origin).
    pub(super) fn pick_done(&mut self, point: Option<&str>) {
        let Some(pick) = self.clip.pick else { return };
        let (points, links, shapes) = self.selection_lists();
        let Some(doc) = &self.open else { return };
        let at = point.unwrap_or(ORIGIN);
        let (result, done) = match pick {
            Pick::Paste => {
                let Some(clip) = &self.clip.clip else { return };
                (doc.sub.paste(clip, point), format!("Pasted {} from '{}' on '{at}'.", plural(clip.points.len(), "point"), clip.piece))
            }
            Pick::Mirror { copy } => (
                doc.sub.mirror_selection(&points, &links, &shapes, point, copy),
                format!("Mirrored {}about the vertical line through '{at}'.", if copy { "a copy " } else { "" }),
            ),
        };
        let made: Option<SelectionEdit> = result.as_ref().ok().cloned();
        if self.apply_point_edit(result.map(|edit| edit.point_edit()), done).is_some() {
            self.clip.pick = None;
            if let Some(made) = made {
                self.selected = Selection::of_all(made.points, made.links, made.shapes);
            }
        }
    }

    /// Copy and paste keys, with nothing typed in.
    pub(super) fn clip_keys(&mut self, ui: &egui::Ui) {
        let (copy, paste) = ui.input(|input| {
            let ctrl = input.modifiers.command;
            let mut copy = ctrl && input.key_pressed(egui::Key::C);
            let mut paste = (ctrl && input.key_pressed(egui::Key::V)).then(String::new);
            // The window's backend turns the two keys into these events.
            for event in &input.events {
                match event {
                    egui::Event::Copy => copy = true,
                    egui::Event::Paste(text) => paste = Some(text.clone()),
                    _ => {}
                }
            }
            (copy, paste)
        });
        if copy {
            if let Some(text) = self.copy_selected() {
                ui.ctx().copy_text(text);
            }
        }
        if let Some(text) = paste {
            self.paste_start(Some(&text));
        }
    }

    /// The actions on the selection, under the point tools: Copy, Paste,
    /// Mirror, Mirror copy, Insert point (in a selected link) and Delete.
    pub(super) fn clip_bar(&mut self, ui: &mut egui::Ui) {
        let selection = self.has_selection();
        let link = matches!(self.selected, Selection::Link(_));
        let cells = [
            section::Cell { label: "Copy", name: "Copy selection".into(), hover: "Ctrl+C: the selected points, links and shapes", enabled: selection, selected: None },
            section::Cell {
                label: "Paste",
                name: "Paste".into(),
                hover: "Ctrl+V, then click the point the copy starts from. Works in another subassembly too.",
                enabled: self.clip.clip.is_some(),
                selected: None,
            },
            section::Cell {
                label: "Mirror",
                name: "Mirror selection".into(),
                hover: "Then click the point the vertical mirror line goes through (or the origin)",
                enabled: selection,
                selected: None,
            },
            section::Cell {
                label: "Mirror copy",
                name: "Mirror copy".into(),
                hover: "A mirrored copy: then click the point the vertical mirror line goes through (or the origin)",
                enabled: selection,
                selected: None,
            },
            section::Cell {
                label: "Insert point",
                name: "Tools: Insert point".into(),
                hover: "Select one link: adds a point in its middle, and the link becomes two",
                enabled: link,
                selected: None,
            },
            section::Cell { label: "Delete", name: "Tools: Delete".into(), hover: "Delete key: removes the selection. Undo brings it back.", enabled: selection, selected: None },
        ];
        let clicked = section::even_buttons(ui, 64.0, &cells);
        if let Some(pick) = self.clip.pick {
            ui.label(RichText::new(pick.prompt()).size(theme::font::SMALL).color(theme::SELECTED));
        }
        match clicked {
            Some(0) => {
                if let Some(text) = self.copy_selected() {
                    ui.ctx().copy_text(text);
                }
            }
            Some(1) => self.paste_start(None),
            Some(2) => self.mirror_start(false),
            Some(3) => self.mirror_start(true),
            Some(4) => self.insert_point_in_link(),
            Some(5) => self.delete_selected(),
            _ => {}
        }
    }

    /// The waiting click's prompt, on the view.
    pub(super) fn paint_pick(&self, painter: &egui::Painter, rect: egui::Rect) {
        if let Some(pick) = self.clip.pick {
            painter.text(rect.center_top() + egui::vec2(0.0, 10.0), Align2::CENTER_TOP, pick.prompt(), FontId::proportional(theme::font::LABEL), theme::SELECTED);
        }
    }

    /// Move the selected point one row up or down in the file.
    pub(super) fn move_selected_point(&mut self, up: bool) {
        let Selection::Point(name) = self.selected.clone() else { return };
        let Some(doc) = &self.open else { return };
        let result = doc.sub.shift_point(&name, up);
        if self.apply_point_edit(result, String::new()).is_some() {
            let (row, count) = self.open.as_ref().map_or((0, 0), |doc| {
                (doc.sub.points.iter().position(|p| p.name == name).map_or(0, |i| i + 1), doc.sub.points.len())
            });
            self.status = Some(Status::info(format!("Moved '{name}' {}: it is point {row} of {count}.", if up { "up" } else { "down" })));
            self.selected = Selection::Point(name);
        }
    }

    /// The Move up and Move down buttons beside the Points table's title.
    pub(super) fn move_buttons(&mut self, ui: &mut egui::Ui) {
        let one = matches!(self.selected, Selection::Point(_));
        let hover = "Moves the selected point one row in the file. A point stays below the ones it starts from or reads.";
        // Right to left: Down first puts Up on its left.
        let down = ui.add_enabled(one, egui::Button::new("Move down").small()).named("Point: Move down").on_hover_text(hover).clicked();
        let up = ui.add_enabled(one, egui::Button::new("Move up").small()).named("Point: Move up").on_hover_text(hover).clicked();
        if up || down {
            self.move_selected_point(up);
        }
    }

    /// A click on a Shapes table row: alone it selects the shape, with Ctrl
    /// it joins or leaves the selection.
    pub(super) fn shape_row_pick(&mut self, number: usize, ctrl: bool) {
        if !ctrl {
            self.selected = Selection::Shape(number);
            return;
        }
        let mut shapes = self.selected.shapes();
        match shapes.iter().position(|s| *s == number) {
            Some(index) => drop(shapes.remove(index)),
            None => shapes.push(number),
        }
        self.selected = Selection::of_all(self.selected.points(), self.selected.links(), shapes);
    }

    /// The Shapes table: name, code, area and outline points.
    pub(super) fn shapes_table(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.open else {
            ui.label(RichText::new("Open a subassembly to see its shapes.").size(theme::font::SMALL).color(theme::TEXT_DIM));
            return;
        };
        let cols = [("Name", 120.0), ("Code", 170.0), ("Area m\u{b2}", 100.0), ("Points", 420.0)];
        Self::table_header(ui, &cols);
        let mut clicked: Option<usize> = None;
        let mut seen_rows: Vec<Vec<String>> = Vec::new();
        egui::ScrollArea::both().id_salt("composer-shapes").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 1.0);
            if doc.sub.shapes.is_empty() {
                ui.label(RichText::new("No shapes yet: Add shape, then click inside a closed loop of links.").size(theme::font::SMALL).color(theme::TEXT_DIM));
            }
            for (i, shape) in doc.sub.shapes.iter().enumerate() {
                let number = i + 1;
                let area = doc.bones.as_ref().ok().and_then(|bones| doc.sub.shape_outline(bones, number)).map(|o| polygon_area(&o).abs());
                let warned = shape.code.as_deref().is_some_and(|code| self.codes.find_shape(code).is_none());
                let cells = [
                    (shape.name.clone(), cols[0].1, theme::TEXT),
                    (shape.code.clone().unwrap_or_else(|| "(no code)".to_owned()), cols[1].1, if warned { theme::WARNING } else { theme::TEXT }),
                    (area.map_or_else(|| "-".to_owned(), |a| format!("{a:.4}")), cols[2].1, theme::TEXT),
                    (shape.points.join(", "), cols[3].1, theme::TEXT),
                ];
                if control::enabled() {
                    seen_rows.push(cells.iter().map(|c| c.0.clone()).collect());
                }
                let selected = self.selected.has_shape(number);
                if Self::table_row(ui, &cells, selected, egui::Id::new(("composer-shape-row", i)), &format!("Shape row {number}")).is_some() {
                    clicked = Some(number);
                }
            }
        });
        control::table("Shape table", &["Name", "Code", "Area", "Points"], || seen_rows);
        if let Some(number) = clicked {
            let ctrl = ui.input(|input| input.modifiers.command);
            self.shape_row_pick(number, ctrl);
        }
    }
}

#[cfg(test)]
#[path = "composer_clip_tests.rs"]
mod tests;
