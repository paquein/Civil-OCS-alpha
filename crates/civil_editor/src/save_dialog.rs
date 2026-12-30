// SPDX-License-Identifier: GPL-3.0-only
//! The Save review's window part, shared by the editor windows: a modal that
//! lists what a save will change, what is updated with it and what is left
//! as it is, then one tick per corridor the save touches, with Save and
//! Cancel. It holds text only; the window that owns it builds the sections
//! and does the writing. Cancel never writes.

use std::path::Path;

use eframe::egui::{self, RichText};
use civil_engine::corridor_state;
use civil_engine::save_review::NamedOnAlignment;

use crate::control::{self, Kind};
use crate::theme;
use crate::ui_kit;

/// How a review line reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// What the save does.
    Plain,
    /// Something the save leaves as it is, or a refusal it reports.
    Warning,
}

/// One line of a review section.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewLine {
    pub text: String,
    pub tone: Tone,
}

impl ReviewLine {
    pub fn plain(text: impl Into<String>) -> Self {
        Self { text: text.into(), tone: Tone::Plain }
    }

    pub fn warning(text: impl Into<String>) -> Self {
        Self { text: text.into(), tone: Tone::Warning }
    }
}

/// A titled group of review lines. An empty section is not drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewSection {
    pub title: String,
    pub lines: Vec<ReviewLine>,
}

impl ReviewSection {
    pub fn new(title: impl Into<String>, lines: Vec<ReviewLine>) -> Self {
        Self { title: title.into(), lines }
    }
}

/// A corridor the save touches, with its rebuild tick.
#[derive(Debug, Clone, PartialEq)]
pub struct CorridorTick {
    pub name: String,
    pub alignment: String,
    pub rebuild: bool,
}

impl CorridorTick {
    /// The tick's label. The corridor's alignment is not said: the review
    /// is about that alignment, or a profile on it.
    pub fn label(&self) -> String {
        format!("Rebuild corridor '{}' after the save", self.name)
    }
}

/// What a corridor tick does, as its hover text (it was a paragraph over
/// the ticks).
pub const REBUILD_HOVER: &str = "The save makes this corridor out of date. Ticked: OCS rebuilds the corridor and its corridor surface right after the save. Unticked, or if the rebuild fails or OCS is closed: it stays marked out of date in the Project Browser until you rebuild it.";

/// What the user chose in the dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewAction {
    /// The dialog is still open; nothing was clicked.
    None,
    Save,
    Cancel,
}

/// A modal review. [`Self::show`] returns the button pressed; the owner
/// decides what Save does and closes the dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct SaveDialog {
    pub title: String,
    /// A line under the title; left out when empty (the alignment and
    /// profile reviews have none: the title and the buttons say it).
    pub intro: String,
    pub sections: Vec<ReviewSection>,
    /// The corridors the save touches, each with its tick. Save stores the
    /// ticks ([`Self::store_corridor_ticks`]).
    pub corridors: Vec<CorridorTick>,
    /// Why the last Save attempt did not write, shown above the buttons.
    pub error: Option<String>,
}

impl SaveDialog {
    pub fn new(title: impl Into<String>, intro: impl Into<String>) -> Self {
        Self { title: title.into(), intro: intro.into(), sections: Vec::new(), corridors: Vec::new(), error: None }
    }

    pub fn section(&mut self, title: impl Into<String>, lines: Vec<ReviewLine>) {
        self.sections.push(ReviewSection::new(title, lines));
    }

    /// List `corridors` with the tick each has stored in project folder
    /// `dir` (ticked when it has none).
    pub fn set_corridors(&mut self, dir: &Path, corridors: &[NamedOnAlignment]) {
        self.corridors = corridors
            .iter()
            .map(|c| CorridorTick {
                name: c.name.clone(),
                alignment: c.alignment.clone(),
                rebuild: corridor_state::read(dir, &c.name).rebuild_after_save,
            })
            .collect();
    }

    /// Store each corridor's tick in project folder `dir`. Called when Save
    /// is pressed, before the write marks the corridors out of date.
    pub fn store_corridor_ticks(&self, dir: &Path) -> Result<(), String> {
        for c in &self.corridors {
            corridor_state::set_rebuild_after_save(dir, &c.name, c.rebuild)?;
        }
        Ok(())
    }

    /// The review as rows of (heading, line), in the order it is drawn: the
    /// title (with the intro, if any), the error, each section that has
    /// lines, then the corridor ticks. A section with no lines has no row,
    /// as it has no heading on screen.
    pub fn rows(&self) -> Vec<Vec<String>> {
        let mut rows = vec![vec![self.title.clone(), self.intro.clone()]];
        if let Some(error) = &self.error {
            rows.push(vec!["Error".to_owned(), error.clone()]);
        }
        for section in &self.sections {
            for line in &section.lines {
                rows.push(vec![section.title.clone(), line.text.clone()]);
            }
        }
        for c in &self.corridors {
            rows.push(vec![if c.rebuild { "Ticked" } else { "Unticked" }.to_owned(), c.label()]);
        }
        rows
    }

    /// The headings the review shows, in order: the sections that have
    /// lines. For the tests.
    #[cfg(test)]
    pub fn headings(&self) -> Vec<&str> {
        self.sections.iter().filter(|s| !s.lines.is_empty()).map(|s| s.title.as_str()).collect()
    }

    /// Draw the dialog and say which button was pressed. Only button clicks
    /// act; a click on the backdrop does nothing. Escape cancels.
    pub fn show(&mut self, ctx: &egui::Context) -> ReviewAction {
        let mut action = ReviewAction::None;
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            return ReviewAction::Cancel;
        }
        control::table("Save review", &["Section", "Line"], || self.rows());
        egui::Modal::new(egui::Id::new("save-review")).show(ctx, |ui| {
            ui.set_min_width(560.0);
            ui.set_max_width(680.0);
            ui.label(ui_kit::dialog_title(&self.title));
            if !self.intro.is_empty() {
                ui.label(RichText::new(&self.intro).size(theme::font::SMALL).color(theme::TEXT_DIM));
            }
            if let Some(error) = &self.error {
                ui.add_space(theme::space::SM);
                theme::notice_frame()
                    .show(ui, |ui| {
                        ui.label(RichText::new(error).size(theme::font::SMALL).color(theme::WARNING));
                    });
            }
            ui.add_space(theme::space::MD);
            egui::ScrollArea::vertical().max_height(420.0).auto_shrink([false, true]).show(ui, |ui| {
                let sections = &self.sections;
                let corridors = &mut self.corridors;
                for section in sections {
                    if section.lines.is_empty() {
                        continue;
                    }
                    ui.add_space(theme::space::XS);
                    ui.label(RichText::new(&section.title).size(theme::font::LABEL).strong());
                    for line in &section.lines {
                        let color = match line.tone {
                            Tone::Plain => theme::TEXT,
                            Tone::Warning => theme::WARNING,
                        };
                        ui.add(egui::Label::new(RichText::new(&line.text).size(theme::font::SMALL).color(color)).wrap());
                    }
                }
                if !corridors.is_empty() {
                    ui.add_space(theme::space::SM);
                    for c in corridors.iter_mut() {
                        let label = c.label();
                        let ticked = c.rebuild;
                        let tick = ui.checkbox(&mut c.rebuild, &label).on_hover_text(REBUILD_HOVER);
                        control::seen_value(tick, &label, Kind::Button, || if ticked { "on" } else { "off" }.to_owned());
                    }
                }
            });
            ui.add_space(theme::space::MD);
            ui.separator();
            ui.horizontal(|ui| {
                let save = ui.add(ui_kit::primary_button("Save"));
                if control::seen(save, "Review: Save", Kind::Button).clicked() {
                    action = ReviewAction::Save;
                }
                if control::seen(ui.button("Cancel"), "Review: Cancel", Kind::Button).clicked() {
                    action = ReviewAction::Cancel;
                }
            });
        });
        action
    }
}

/// Lines shown in the tools panel after a save: the summary and anything
/// that was left as it was. Generic, like the dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub lines: Vec<ReviewLine>,
}

impl Notice {
    pub fn new(lines: Vec<ReviewLine>) -> Self {
        Self { lines }
    }

    /// Draw the notice; true when its Dismiss button was pressed.
    pub fn show(&self, ui: &mut egui::Ui) -> bool {
        let mut dismissed = false;
        theme::notice_frame()
            .show(ui, |ui| {
                for line in &self.lines {
                    let color = match line.tone {
                        Tone::Plain => theme::TEXT,
                        Tone::Warning => theme::WARNING,
                    };
                    ui.add(egui::Label::new(RichText::new(&line.text).size(theme::font::SMALL).color(color)).wrap());
                }
                if control::seen(ui.button("Dismiss"), "Notice: Dismiss", Kind::Button).clicked() {
                    dismissed = true;
                }
            });
        dismissed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_sections_are_allowed_and_keep_their_tone() {
        let mut dialog = SaveDialog::new("Save 'Main'?", "Nothing is written yet.");
        dialog.section("Changes", vec![ReviewLine::plain("element 1: offset 0.2 m")]);
        dialog.section("Left as it is", Vec::new());
        assert_eq!(dialog.sections.len(), 2);
        assert_eq!(dialog.sections[0].lines[0].tone, Tone::Plain);
        assert!(dialog.sections[1].lines.is_empty());
        assert_eq!(dialog.error, None);
    }

    #[test]
    fn corridor_ticks_start_from_the_stored_tick_and_are_stored_on_save() {
        let t = civil_engine::test_support::TempDir::new("dialog-ticks");
        let list = vec![
            NamedOnAlignment { alignment: "Main".into(), name: "Main Road".into() },
            NamedOnAlignment { alignment: "Main".into(), name: "Side Road".into() },
        ];
        corridor_state::set_rebuild_after_save(t.path(), "Side Road", false).unwrap();
        let mut dialog = SaveDialog::new("Save 'Main'?", "");
        dialog.set_corridors(t.path(), &list);
        assert_eq!(dialog.corridors.iter().map(|c| c.rebuild).collect::<Vec<_>>(), [true, false], "default on, a stored off stays off");

        dialog.corridors[0].rebuild = false;
        dialog.corridors[1].rebuild = true;
        dialog.store_corridor_ticks(t.path()).unwrap();
        assert!(!corridor_state::read(t.path(), "Main Road").rebuild_after_save);
        assert!(corridor_state::read(t.path(), "Side Road").rebuild_after_save);
    }

    #[test]
    fn the_review_is_one_list_of_filled_sections_then_the_corridor_ticks() {
        let mut dialog = SaveDialog::new("Save 'Main'?", "");
        dialog.section("Changes", vec![ReviewLine::plain("element 1: 0.2 m longer")]);
        dialog.section("Also updated", Vec::new());
        dialog.section("Left as it is", vec![ReviewLine::warning("Sample line group 'SL' on 'Main': kept as it is.")]);
        dialog.corridors = vec![
            CorridorTick { name: "Main Road".into(), alignment: "Main".into(), rebuild: true },
            CorridorTick { name: "Side Road".into(), alignment: "Main".into(), rebuild: false },
        ];
        // An empty section has no heading and no row.
        assert_eq!(dialog.headings(), ["Changes", "Left as it is"]);
        let rows = dialog.rows();
        let rows: Vec<(&str, &str)> = rows.iter().map(|r| (r[0].as_str(), r[1].as_str())).collect();
        assert_eq!(
            rows,
            [
                ("Save 'Main'?", ""),
                ("Changes", "element 1: 0.2 m longer"),
                ("Left as it is", "Sample line group 'SL' on 'Main': kept as it is."),
                ("Ticked", "Rebuild corridor 'Main Road' after the save"),
                ("Unticked", "Rebuild corridor 'Side Road' after the save"),
            ]
        );
        // The long sentence is the tick's hover text, not a line.
        assert!(REBUILD_HOVER.contains("out of date") && REBUILD_HOVER.contains("Project Browser"));
        assert!(!rows.iter().any(|(_, line)| line.contains("Cancel writes nothing") || line.contains("Project Browser")), "{rows:?}");
    }
}
