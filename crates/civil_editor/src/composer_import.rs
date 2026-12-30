// SPDX-License-Identifier: GPL-3.0-only
//! "Import from drawing" (Item 30): bring lines from the OCS drawing into
//! the piece that is open, instead of a new piece.
//!
//! The button writes a request file (see `civil_engine::composer_import`)
//! and waits. The user switches to OCS and runs Import Polylines; the
//! plugin answers with a reply file, and [`ComposerApp::poll_drawing_import`]
//! adds its lines to the piece as one undo step. The wait is only for the
//! piece that was open when the button was pressed: if that piece is closed
//! or another one opens, the request is withdrawn (so a later Import
//! Polylines opens a new composer as it always did).

use std::path::PathBuf;
use std::time::Duration;

use civil_engine::composer_import as hand_off;
use eframe::egui::{self, RichText};

use super::{ComposerApp, Status, Tab};
use crate::control::Named as _;
use crate::theme;

/// How often the wait looks for the reply.
const POLL: Duration = Duration::from_millis(250);

/// A wait for lines: the request, and the piece it was made for.
#[derive(Debug)]
struct Wait {
    request: hand_off::Request,
    file: PathBuf,
}

/// The "Import from drawing" state.
#[derive(Debug)]
pub struct State {
    /// Where the request and reply files live; tests point it elsewhere.
    dir: PathBuf,
    waiting: Option<Wait>,
}

impl Default for State {
    fn default() -> Self {
        Self { dir: hand_off::import_dir(), waiting: None }
    }
}

impl Drop for State {
    /// Leaving the window withdraws the request.
    fn drop(&mut self) {
        if let Some(wait) = self.waiting.take() {
            hand_off::clear(&self.dir, &wait.request);
        }
    }
}

impl ComposerApp {
    /// The button (and the wait text with its Cancel) in the tools panel.
    pub(super) fn drawing_import_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(wait) = &self.drawing_import.waiting {
            ui.label(
                RichText::new(format!("Waiting for lines for '{}'. Switch to OCS: the pick has started there. Pick the lines, then Enter.", wait.request.piece))
                    .size(theme::font::SMALL)
                    .color(theme::TEXT_DIM),
            );
            if ui.button("Cancel").named("Cancel").clicked() {
                self.cancel_drawing_import("Import from drawing cancelled.");
            }
            return;
        }
        let open = self.open.is_some();
        if ui
            .add_enabled(open, egui::Button::new("Import from drawing")).named("Import from drawing")
            .on_hover_text("Starts the pick in OCS: pick lines there and press Enter to add them to this piece")
            .on_disabled_hover_text("Open or start a piece first")
            .clicked()
        {
            self.start_drawing_import();
        }
    }

    /// Ask OCS for lines for the open piece.
    pub(super) fn start_drawing_import(&mut self) {
        if let Some(reason) = self.draw_blocked() {
            self.status = Some(Status::error(reason));
            return;
        }
        let Some(doc) = &self.open else { return };
        match hand_off::write_request(&self.drawing_import.dir, std::process::id(), &doc.sub.name) {
            Ok(request) => {
                self.status = Some(Status::info("Waiting for lines: switch to OCS, pick the lines and press Enter."));
                self.drawing_import.waiting = Some(Wait { request, file: doc.file.clone() });
            }
            Err(error) => self.status = Some(Status::error(error)),
        }
    }

    /// Withdraw the request and say why.
    pub(super) fn cancel_drawing_import(&mut self, message: &str) {
        if let Some(wait) = self.drawing_import.waiting.take() {
            hand_off::clear(&self.drawing_import.dir, &wait.request);
            self.status = Some(Status::info(message));
        }
    }

    /// Each frame while waiting: withdraw when the piece is gone, add the
    /// lines when the reply has come, and ask for another look soon.
    pub(super) fn poll_drawing_import(&mut self, ctx: &egui::Context) {
        let Some(wait) = &self.drawing_import.waiting else { return };
        if self.open.as_ref().map(|doc| &doc.file) != Some(&wait.file) {
            self.cancel_drawing_import("Import from drawing cancelled: the piece was closed.");
            return;
        }
        let reply = hand_off::take_reply(&self.drawing_import.dir, &wait.request);
        match reply {
            None => ctx.request_repaint_after(POLL),
            Some(reply) => {
                if let Some(wait) = self.drawing_import.waiting.take() {
                    hand_off::clear(&self.drawing_import.dir, &wait.request);
                }
                match reply {
                    Ok(lines) => self.add_drawing_lines(&lines),
                    Err(error) => self.status = Some(Status::error(format!("Cannot read the lines from OCS: {error}"))),
                }
            }
        }
    }

    /// Add the lines to the open piece as one drawing step.
    pub(super) fn add_drawing_lines(&mut self, lines: &[civil_engine::view::PlanLine]) {
        let polylines: Vec<(Vec<[f64; 2]>, bool)> =
            lines.iter().map(|line| (line.points.iter().map(|p| [p.e, p.n]).collect(), line.closed)).collect();
        if self.apply_draw(|sketch| sketch.add_polylines(&polylines)) {
            let count = lines.len();
            // Show the piece where the lines arrived, and refit to them.
            self.tab = Tab::Subassembly;
            self.fit_requested = true;
            self.status = Some(Status::info(format!(
                "Added {} from the drawing (one Undo step).",
                civil_engine::format::plural(count, "line")
            )));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::subassembly::Entity;
    use civil_engine::test_support::TempDir;
    use civil_engine::view::PlanLine;
    use civil_engine::Point;

    fn line(points: &[(f64, f64)]) -> PlanLine {
        PlanLine { points: points.iter().map(|&(e, n)| Point::new(n, e)).collect(), closed: false, layer: None }
    }

    /// A composer with `Mine` drawn (one line), its hand-off folder in `dir`.
    fn app_with_piece(dir: &TempDir) -> ComposerApp {
        let mut app = ComposerApp::assemble(dir.path().join("lib"), None);
        app.drawing_import.dir = dir.path().join("import");
        app.draw.new_name = "Mine".into();
        app.new_subassembly();
        app.draw.grid_text = "0".into();
        app.draw.tool = super::super::draw::Tool::Line;
        app.draw_click([0.0, 0.0], 0.01);
        app.draw_click([2.0, 0.0], 0.01);
        app
    }

    fn geometry(app: &ComposerApp) -> Vec<Entity> {
        app.open.as_ref().unwrap().sub.geometry.clone()
    }

    fn reply(app: &ComposerApp, lines: &[PlanLine]) {
        let wait = app.drawing_import.waiting.as_ref().unwrap();
        hand_off::write_reply(&app.drawing_import.dir, &wait.request, lines).unwrap();
    }

    /// Hunt (pattern 3): Insert in Drawing leaves the command for the
    /// plugin to start in OCS, and says what to do there.
    #[test]
    fn insert_in_drawing_asks_ocs_to_start_insert_assembly() {
        let dir = TempDir::new("composer-insert-run");
        let mut app = ComposerApp::assemble(dir.path().join("lib"), None);
        let runs = dir.path().join("import");
        let ctx = egui::Context::default();
        // Pressed twice: one request, the last (OCS never gets two).
        app.assembly_insert_in_drawing(&runs, "Other");
        app.assembly_insert_in_drawing(&runs, "Basic Road");
        app.poll_insert_in_drawing(&ctx);
        assert!(app.status.as_ref().unwrap().text.starts_with("Asking OCS"), "not started until OCS takes it");
        assert_eq!(hand_off::take_runs_with(&runs, |_| true), [format!("{} Basic Road", crate::ocs_path::INSERT_ASSEMBLY.command())]);
        app.poll_insert_in_drawing(&ctx);
        let status = app.status.as_ref().unwrap();
        assert!(!status.error && status.text.contains("has started in OCS for 'Basic Road'"), "{}", status.text);
        assert!(app.insert_asked.is_none());
    }

    #[test]
    fn a_reply_adds_its_lines_to_the_open_piece_as_one_undo_step() {
        let dir = TempDir::new("composer-from-drawing");
        let mut app = app_with_piece(&dir);
        let before = geometry(&app);
        app.start_drawing_import();
        assert!(app.drawing_import.waiting.is_some());
        let ctx = egui::Context::default();
        app.poll_drawing_import(&ctx);
        assert_eq!(geometry(&app), before, "nothing has come yet");

        reply(&app, &[line(&[(2.0, 0.0), (2.0, 1.0)]), line(&[(2.0, 1.0), (4.0, 1.0)])]);
        app.poll_drawing_import(&ctx);
        assert!(app.drawing_import.waiting.is_none());
        assert_eq!(geometry(&app).len(), before.len() + 2);
        assert_eq!(app.open.as_ref().unwrap().sub.name, "Mine", "the same piece, not a new one");
        assert!(hand_off::live_request_with(&app.drawing_import.dir, |_| true).is_none(), "the request is cleared");
    }

    #[test]
    fn one_undo_takes_the_whole_batch_back() {
        let dir = TempDir::new("composer-from-drawing-undo");
        let mut app = app_with_piece(&dir);
        let before = geometry(&app);
        app.add_drawing_lines(&[line(&[(2.0, 0.0), (2.0, 1.0)]), line(&[(2.0, 1.0), (4.0, 1.0)])]);
        assert_eq!(geometry(&app).len(), before.len() + 2);
        app.draw_history(true);
        assert_eq!(geometry(&app), before);
        assert_eq!(app.open.as_ref().unwrap().sub.points.len(), 1);
        app.draw_history(false);
        assert_eq!(geometry(&app).len(), before.len() + 2);
    }

    #[test]
    fn the_assembly_tab_may_be_open_while_waiting_and_shows_the_piece_when_lines_arrive() {
        let dir = TempDir::new("composer-from-drawing-tab");
        let mut app = app_with_piece(&dir);
        app.start_drawing_import();
        app.tab = Tab::Assembly;
        let ctx = egui::Context::default();
        app.poll_drawing_import(&ctx);
        assert!(app.drawing_import.waiting.is_some(), "switching tabs keeps the wait");
        reply(&app, &[line(&[(2.0, 0.0), (2.0, 1.0)])]);
        app.poll_drawing_import(&ctx);
        assert_eq!(geometry(&app).len(), 2);
        assert_eq!(app.tab, Tab::Subassembly);
    }

    #[test]
    fn closing_the_piece_while_waiting_withdraws_the_request() {
        let dir = TempDir::new("composer-from-drawing-closed");
        let mut app = app_with_piece(&dir);
        app.start_drawing_import();
        let request = app.drawing_import.waiting.as_ref().unwrap().request.clone();
        app.open = None;
        app.poll_drawing_import(&egui::Context::default());
        assert!(app.drawing_import.waiting.is_none());
        assert!(hand_off::live_request_with(&app.drawing_import.dir, |_| true).is_none(), "the request file is gone");
        // A late reply finds nobody: the plugin would open a new composer.
        hand_off::write_reply(&app.drawing_import.dir, &request, &[line(&[(0.0, 0.0), (1.0, 0.0)])]).unwrap();
        assert!(app.open.is_none());
        assert!(app.status.as_ref().is_some_and(|s| s.text.contains("closed")));
    }

    #[test]
    fn another_piece_opening_while_waiting_withdraws_the_request_and_gets_no_lines() {
        let dir = TempDir::new("composer-from-drawing-other");
        let mut app = app_with_piece(&dir);
        app.start_drawing_import();
        app.draw.new_name = "Other".into();
        app.draw.new_left = false;
        app.start_new_subassembly();
        reply(&app, &[line(&[(2.0, 0.0), (2.0, 1.0)])]);
        app.poll_drawing_import(&egui::Context::default());
        assert!(app.drawing_import.waiting.is_none());
        assert!(geometry(&app).is_empty(), "the new piece got nothing");
    }

    #[test]
    fn cancel_withdraws_the_request_and_dropping_the_window_does_too() {
        let dir = TempDir::new("composer-from-drawing-cancel");
        let mut app = app_with_piece(&dir);
        let import_dir = app.drawing_import.dir.clone();
        app.start_drawing_import();
        assert!(hand_off::live_request_with(&import_dir, |_| true).is_some());
        app.cancel_drawing_import("Import from drawing cancelled.");
        assert!(hand_off::live_request_with(&import_dir, |_| true).is_none());
        app.start_drawing_import();
        assert!(hand_off::live_request_with(&import_dir, |_| true).is_some());
        drop(app);
        assert!(hand_off::live_request_with(&import_dir, |_| true).is_none(), "closing the window withdraws it");
    }

    #[test]
    fn a_hand_written_piece_cannot_wait_for_lines() {
        let dir = TempDir::new("composer-from-drawing-blocked");
        let mut app = ComposerApp::assemble(dir.path().join("lib"), None);
        app.drawing_import.dir = dir.path().join("import");
        app.start_drawing_import();
        assert!(app.drawing_import.waiting.is_none(), "nothing is open");
    }
}
