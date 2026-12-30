// SPDX-License-Identifier: GPL-3.0-only
//! Deleting library definitions in the composer (user #2).
//!
//! **Delete subassembly…** and **Delete assembly…** on the action row mark
//! the open definition's library file for delete. Nothing leaves the disk
//! until Save: the file drops out of the library list, Undo brings it back,
//! and the Save review lists it under "Deletes from the library". Closing
//! the window with deletes marked asks Save, Discard or Cancel first.
//!
//! A delete is refused, naming why, when:
//! * the definition is a built-in starter (the files the starter library
//!   seeds; [`civil_engine::starter`]);
//! * a subassembly is used by a library assembly (or the open, unsaved one).
//!   Refusing is the safer choice: removing the uses would change those
//!   assemblies without the user looking at them;
//! * an assembly is used by a project corridor (by name).
//!
//! Project copies (`<project>/composer/`) are never touched: corridors keep
//! building from them, and the Assembly tab's Update lists a copy whose
//! library file is gone.
//!
//! The Subassembly tab's Undo and Redo run one history: the drawing steps
//! ([`super::draw`]) and these deletes, in the order they were made.

use std::path::PathBuf;

use eframe::egui::{self, RichText};

use super::{ComposerApp, OpenDoc, Selection, Status, Tab, UnsavedClick};
use crate::control::Named as _;
use crate::save_dialog::{ReviewAction, ReviewLine, SaveDialog};
use crate::theme;
use crate::ui_kit;

/// Which kind of library definition a delete is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DefKind {
    Subassembly,
    Assembly,
}

impl DefKind {
    pub(super) fn word(self) -> &'static str {
        match self {
            DefKind::Subassembly => "subassembly",
            DefKind::Assembly => "assembly",
        }
    }
}

/// A library file marked for delete; Save removes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LibDelete {
    pub(super) kind: DefKind,
    pub(super) name: String,
    pub(super) file: PathBuf,
}

/// One step of the Subassembly tab's history: a drawing step (kept by the
/// drawing tools themselves), or a definition delete with the piece that
/// was open, so Undo puts it back as it was, unsaved edits included.
#[derive(Debug)]
enum SubStep {
    Draw,
    Delete(LibDelete, Option<Box<OpenDoc>>),
}

/// The Delete… confirmation: what goes, or why it cannot.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Confirm {
    pub(super) delete: LibDelete,
    /// Why the delete is refused; empty when it can go ahead.
    pub(super) refused: Vec<String>,
    /// What else the user should know (unsaved edits dropped, project copy).
    pub(super) notes: Vec<String>,
}

/// The deletes' state.
#[derive(Debug, Default)]
pub(super) struct DeleteState {
    /// Marked files, oldest first.
    pub(super) pending: Vec<LibDelete>,
    sub_log: Vec<SubStep>,
    sub_redo: Vec<SubStep>,
    pub(super) confirm: Option<Confirm>,
    /// The Save review for a tab whose Save also deletes files.
    pub(super) review: Option<(DefKind, SaveDialog)>,
    /// Closing with deletes marked: Save, Discard or Cancel.
    pub(super) close_ask: bool,
}

impl DeleteState {
    /// Whether `file` is marked for delete.
    pub(super) fn marked(&self, file: &std::path::Path) -> bool {
        self.pending.iter().any(|d| d.file == file)
    }

    /// Whether a `kind` with this name is marked (ignoring case, as the
    /// engine finds library names).
    pub(super) fn marked_name(&self, kind: DefKind, name: &str) -> bool {
        self.pending.iter().any(|d| d.kind == kind && d.name.eq_ignore_ascii_case(name))
    }

    pub(super) fn has(&self, kind: DefKind) -> bool {
        self.pending.iter().any(|d| d.kind == kind)
    }

    /// Whether an ask of this module is on screen (the keys wait for it).
    pub(super) fn asking(&self) -> bool {
        self.confirm.is_some() || self.review.is_some() || self.close_ask
    }
}

/// Whether `name` is one of the starter library's own definitions, which
/// cannot be deleted. Read from the starter files, so a starter added there
/// is protected too.
pub(super) fn is_builtin(kind: DefKind, name: &str) -> bool {
    let Ok(files) = civil_engine::starter::files() else { return false };
    files.iter().any(|(relative, _)| {
        let relative = std::path::Path::new(relative);
        let in_assemblies = relative.parent().is_some_and(|parent| parent == std::path::Path::new("assemblies"));
        let stem = relative.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let kind_matches = match kind {
            DefKind::Subassembly => relative.parent().is_none_or(|p| p.as_os_str().is_empty()) && stem != "codes",
            DefKind::Assembly => in_assemblies,
        };
        kind_matches && stem.eq_ignore_ascii_case(name)
    })
}

impl ComposerApp {
    // -----------------------------------------------------------------------
    // Asking
    // -----------------------------------------------------------------------

    /// Delete subassembly…: the open subassembly, if it is a library file.
    pub(super) fn request_delete_subassembly(&mut self) {
        let Some(doc) = &self.open else {
            self.status = Some(Status::error("Open a subassembly to delete it."));
            return;
        };
        let delete = LibDelete { kind: DefKind::Subassembly, name: doc.sub.name.clone(), file: doc.file.clone() };
        let mut refused = Vec::new();
        let mut notes = Vec::new();
        if !doc.file.is_file() {
            refused.push(format!(
                "'{}' is not in the library yet (it was never saved). Open another piece to drop it.",
                delete.name
            ));
        }
        if is_builtin(DefKind::Subassembly, &delete.name) || is_builtin(DefKind::Subassembly, &stem(&delete.file)) {
            refused.push(format!("'{}' is a built-in starter piece; it cannot be deleted.", delete.name));
        }
        let users = self.assemblies_using_subassembly(&stem(&delete.file), &delete.name);
        if !users.is_empty() {
            refused.push(format!(
                "Used by assembl{} {}. Remove the piece from {} first (Assembly tab, Remove piece).",
                if users.len() == 1 { "y" } else { "ies" },
                quoted(&users),
                if users.len() == 1 { "it" } else { "them" },
            ));
        }
        if doc.dirty() {
            notes.push("Its unsaved edits go with it (Undo brings them back).".to_owned());
        }
        if self.project_has_subassembly_copy(&delete.name) {
            notes.push(
                "The project keeps its own copy: assemblies saved to the project still build with it.".to_owned(),
            );
        }
        self.delete.confirm = Some(Confirm { delete, refused, notes });
    }

    /// Delete assembly…: the open assembly, if it is a library file.
    pub(super) fn request_delete_assembly(&mut self) {
        let Some((file, assembly, dirty)) = self.open_assembly_summary() else {
            self.status = Some(Status::error("Open an assembly to delete it."));
            return;
        };
        let delete = LibDelete { kind: DefKind::Assembly, name: assembly.clone(), file: file.clone() };
        let mut refused = Vec::new();
        let mut notes = Vec::new();
        if !file.is_file() {
            refused.push(format!("'{assembly}' is not in the library yet (it was never saved)."));
        }
        if is_builtin(DefKind::Assembly, &assembly) || is_builtin(DefKind::Assembly, &stem(&file)) {
            refused.push(format!("'{assembly}' is a built-in starter assembly; it cannot be deleted."));
        }
        let corridors = self.corridors_using_assembly_name(&assembly);
        if !corridors.is_empty() {
            refused.push(format!(
                "Used by corridor{} {}. Give {} another assembly first.",
                if corridors.len() == 1 { "" } else { "s" },
                quoted(&corridors),
                if corridors.len() == 1 { "it" } else { "them" },
            ));
        }
        if dirty {
            notes.push("Its unsaved edits go with it (Undo brings them back).".to_owned());
        }
        if self.project_copies_named(&assembly) {
            notes.push("The project keeps its own copy; the Update offer will list the library file as gone.".to_owned());
        }
        self.delete.confirm = Some(Confirm { delete, refused, notes });
    }

    /// The confirmation's Delete: mark the file, close what was open.
    pub(super) fn confirm_delete(&mut self) {
        let Some(confirm) = self.delete.confirm.take() else { return };
        if !confirm.refused.is_empty() {
            return;
        }
        match confirm.delete.kind {
            DefKind::Subassembly => self.mark_subassembly_deleted(confirm.delete),
            DefKind::Assembly => self.assembly_mark_deleted(confirm.delete),
        }
    }

    /// Mark a subassembly deleted: it leaves the list, and the open piece
    /// closes into the history step so Undo can bring it back.
    fn mark_subassembly_deleted(&mut self, delete: LibDelete) {
        self.sync_sub_log();
        let doc = if self.open.as_ref().is_some_and(|doc| doc.file == delete.file) {
            let doc = self.open.take().map(Box::new);
            self.close_piece();
            doc
        } else {
            None
        };
        self.status = Some(Status::info(format!(
            "Subassembly '{}' is marked for delete: Save removes {}. Undo brings it back.",
            delete.name,
            file_name(&delete.file)
        )));
        self.delete.pending.push(delete.clone());
        self.delete.sub_log.push(SubStep::Delete(delete, doc));
        self.delete.sub_redo.clear();
        self.refresh();
    }

    /// Forget the open piece's window state (it was deleted).
    fn close_piece(&mut self) {
        self.selected = Selection::None;
        self.edit = None;
        self.sub_rename = None;
        self.draw.reset();
        self.assign.reset();
        self.live.reset();
        // The drawing history went with the piece.
        self.sync_sub_log();
    }

    // -----------------------------------------------------------------------
    // The Subassembly tab's history
    // -----------------------------------------------------------------------

    /// Bring the history's drawing marks in line with the drawing tools'
    /// own stacks: a new drawing step adds a mark (and ends any redo), and
    /// a piece opened or closed drops the marks of the old one.
    fn sync_sub_log(&mut self) {
        let (depth, redo_depth) = self.draw.history_depth();
        let marks = self.delete.sub_log.iter().filter(|step| matches!(step, SubStep::Draw)).count();
        if depth < marks {
            self.delete.sub_log.retain(|step| !matches!(step, SubStep::Draw));
            self.delete.sub_log.extend((0..depth).map(|_| SubStep::Draw));
        } else if depth > marks {
            self.delete.sub_log.extend((marks..depth).map(|_| SubStep::Draw));
            self.delete.sub_redo.clear();
        }
        let redo_marks = self.delete.sub_redo.iter().filter(|step| matches!(step, SubStep::Draw)).count();
        if redo_depth != redo_marks {
            self.delete.sub_redo.retain(|step| !matches!(step, SubStep::Draw));
            self.delete.sub_redo.extend((0..redo_depth).map(|_| SubStep::Draw));
        }
    }

    pub(super) fn subassembly_can_undo(&mut self) -> bool {
        self.sync_sub_log();
        !self.delete.sub_log.is_empty()
    }

    pub(super) fn subassembly_can_redo(&mut self) -> bool {
        self.sync_sub_log();
        !self.delete.sub_redo.is_empty()
    }

    /// The Subassembly tab's Undo: the last drawing step or delete.
    pub(super) fn subassembly_undo(&mut self) {
        self.sync_sub_log();
        let Some(step) = self.delete.sub_log.pop() else { return };
        match step {
            SubStep::Draw => {
                let before = self.draw.history_depth().0;
                self.draw_history(true);
                if self.draw.history_depth().0 < before {
                    self.delete.sub_redo.push(SubStep::Draw);
                } else {
                    self.delete.sub_log.push(SubStep::Draw);
                }
            }
            SubStep::Delete(delete, doc) => {
                self.delete.pending.retain(|d| d != &delete);
                let mut text = format!("'{}' is back in the library list.", delete.name);
                if let Some(doc) = doc {
                    if self.open.is_none() {
                        self.open = Some(*doc);
                        self.selected = Selection::None;
                        self.edit = None;
                        self.fitted = false;
                        self.camera_touched = false;
                        text = format!("'{}' is back, open as it was.", delete.name);
                    }
                }
                self.status = Some(Status::info(text));
                self.delete.sub_redo.push(SubStep::Delete(delete, None));
                self.refresh();
            }
        }
    }

    /// The Subassembly tab's Redo.
    pub(super) fn subassembly_redo(&mut self) {
        self.sync_sub_log();
        let Some(step) = self.delete.sub_redo.pop() else { return };
        match step {
            SubStep::Draw => {
                let before = self.draw.history_depth().1;
                self.draw_history(false);
                if self.draw.history_depth().1 < before {
                    self.delete.sub_log.push(SubStep::Draw);
                } else {
                    self.delete.sub_redo.push(SubStep::Draw);
                }
            }
            SubStep::Delete(delete, _) => {
                let users = self.assemblies_using_subassembly(&stem(&delete.file), &delete.name);
                if !users.is_empty() {
                    self.status = Some(Status::error(format!(
                        "Redo cannot delete '{}': {} {} {} it now.",
                        delete.name,
                        civil_engine::format::one_or(users.len(), "assembly", "assemblies"),
                        quoted(&users),
                        civil_engine::format::one_or(users.len(), "uses", "use"),
                    )));
                    self.delete.sub_redo.push(SubStep::Delete(delete, None));
                    return;
                }
                let redo = std::mem::take(&mut self.delete.sub_redo);
                self.mark_subassembly_deleted(delete);
                self.delete.sub_redo = redo;
            }
        }
    }

    // -----------------------------------------------------------------------
    // Save
    // -----------------------------------------------------------------------

    /// Save on the action row, and Ctrl+S: with deletes marked on this tab,
    /// the review comes first; otherwise the tab's own save.
    pub(super) fn save_clicked(&mut self) {
        match self.tab {
            // Points or links removed from the open piece are listed
            // before the file is written, as library deletes are.
            Tab::Subassembly if self.delete.has(DefKind::Subassembly) || !self.piece_removals().is_empty() || self.sub_copy_line().is_some() => {
                self.open_delete_review(DefKind::Subassembly)
            }
            Tab::Assembly if self.delete.has(DefKind::Assembly) || self.assembly_copy_line().is_some() => self.open_delete_review(DefKind::Assembly),
            _ => {
                self.request_save_active();
            }
        }
    }

    /// The Save review: the deletes, and the open file's write if it has
    /// edits.
    pub(super) fn open_delete_review(&mut self, kind: DefKind) {
        let mut dialog = SaveDialog::new(
            "Save the library?",
            "Nothing is written or deleted yet. Cancel keeps everything as it is; Undo still brings a delete back.",
        );
        let deletes: Vec<ReviewLine> = self
            .delete
            .pending
            .iter()
            .filter(|d| d.kind == kind)
            .map(|d| ReviewLine::plain(format!("{} '{}' ({})", capitalised(d.kind.word()), d.name, d.file.display())))
            .collect();
        dialog.section("Deletes from the library", deletes);
        if kind == DefKind::Subassembly {
            let removed: Vec<ReviewLine> = self.piece_removals().into_iter().map(ReviewLine::plain).collect();
            dialog.section("Removed from the open piece", removed);
        }
        let mut writes = Vec::new();
        let mut left = Vec::new();
        match kind {
            DefKind::Subassembly => {
                if let Some(doc) = self.open.as_ref().filter(|doc| doc.dirty()) {
                    match self.edit_problem() {
                        None => writes.push(ReviewLine::plain(
                            self.sub_copy_line().unwrap_or_else(|| format!("Subassembly '{}' ({})", doc.sub.name, doc.file.display())),
                        )),
                        Some(problem) => left.push(ReviewLine::warning(format!(
                            "The open piece '{}' keeps its unsaved edits: {problem}",
                            doc.sub.name
                        ))),
                    }
                }
                for d in self.delete.pending.iter().filter(|d| d.kind == kind) {
                    if self.project_has_subassembly_copy(&d.name) {
                        left.push(ReviewLine::warning(format!("The project's copy of '{}' stays.", d.name)));
                    }
                }
            }
            DefKind::Assembly => {
                if let Some((file, name, true)) = self.open_assembly_summary() {
                    writes.push(ReviewLine::plain(self.assembly_copy_line().unwrap_or_else(|| format!("Assembly '{name}' ({})", file.display()))));
                }
                for d in self.delete.pending.iter().filter(|d| d.kind == kind) {
                    if self.project_copies_named(&d.name) {
                        left.push(ReviewLine::warning(format!("The project's copy of '{}' stays.", d.name)));
                    }
                }
            }
        }
        dialog.section("Writes", writes);
        dialog.section("Left as it is", left);
        self.delete.review = Some((kind, dialog));
    }

    /// Remove the marked files of `kind` from disk. A file that cannot be
    /// removed stays marked, and the status names it.
    pub(super) fn perform_deletes(&mut self, kind: Option<DefKind>) -> bool {
        let wanted = |d: &LibDelete| kind.is_none_or(|k| d.kind == k);
        let mut done = Vec::new();
        let mut failed = Vec::new();
        let mut keep = Vec::new();
        for delete in std::mem::take(&mut self.delete.pending) {
            if !wanted(&delete) {
                keep.push(delete);
                continue;
            }
            match std::fs::remove_file(&delete.file) {
                Ok(()) => done.push(delete),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => done.push(delete),
                Err(error) => {
                    failed.push(format!("{}: {error}", delete.file.display()));
                    keep.push(delete);
                }
            }
        }
        self.delete.pending = keep;
        // A delete on disk is no longer a step to undo.
        let gone = |d: &LibDelete| done.iter().any(|x| x == d);
        self.delete.sub_log.retain(|step| !matches!(step, SubStep::Delete(d, _) if gone(d)));
        self.delete.sub_redo.retain(|step| !matches!(step, SubStep::Delete(d, _) if gone(d)));
        self.assembly_forget_deletes(&gone);
        self.refresh();
        if failed.is_empty() {
            if !done.is_empty() {
                let names: Vec<String> = done.iter().map(|d| d.name.clone()).collect();
                self.status = Some(Status::info(format!("Deleted {} from the library.", quoted(&names))));
            }
            true
        } else {
            self.status = Some(Status::error(format!("Could not delete {}", failed.join("; "))));
            false
        }
    }

    /// Discard every mark (the close ask's Discard): the files stay.
    fn discard_deletes(&mut self) {
        self.delete.pending.clear();
        self.delete.sub_log.retain(|step| !matches!(step, SubStep::Delete(..)));
        self.delete.sub_redo.retain(|step| !matches!(step, SubStep::Delete(..)));
        self.assembly_forget_deletes(&|_| true);
    }

    /// On the way to closing: with deletes marked, ask first.
    pub(super) fn deletes_close_asked(&mut self) -> bool {
        if self.delete.pending.is_empty() {
            return false;
        }
        self.delete.close_ask = true;
        true
    }

    // -----------------------------------------------------------------------
    // Windows
    // -----------------------------------------------------------------------

    /// The confirmation, the review and the close ask.
    pub(super) fn delete_windows(&mut self, ctx: &egui::Context) {
        self.confirm_window(ctx);
        self.review_window(ctx);
        self.close_ask_window(ctx);
    }

    fn confirm_window(&mut self, ctx: &egui::Context) {
        let Some(confirm) = &self.delete.confirm else { return };
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.delete.confirm = None;
            return;
        }
        let word = confirm.delete.kind.word();
        let (mut delete, mut cancel) = (false, false);
        egui::Modal::new(egui::Id::new("composer-delete-confirm")).show(ctx, |ui| {
            ui.set_min_width(520.0);
            ui.set_max_width(680.0);
            ui.label(ui_kit::dialog_title(format!("Delete {word} '{}'?", confirm.delete.name)));
            ui.label(
                RichText::new(format!(
                    "Save removes {} from the library. Until then it is only marked, and Undo brings it back.",
                    file_name(&confirm.delete.file)
                ))
                .size(theme::font::SMALL)
                .color(theme::TEXT_DIM),
            );
            ui.add_space(theme::space::MD);
            if !confirm.refused.is_empty() {
                ui.label(RichText::new("It cannot be deleted").size(theme::font::BODY).strong());
                for line in &confirm.refused {
                    ui.add(egui::Label::new(RichText::new(format!("• {line}")).size(theme::font::SMALL).color(theme::WARNING)).wrap());
                }
            }
            for line in &confirm.notes {
                ui.add(egui::Label::new(RichText::new(format!("• {line}")).size(theme::font::SMALL)).wrap());
            }
            ui.add_space(theme::space::LG);
            ui.horizontal(|ui| {
                if confirm.refused.is_empty() {
                    delete = ui
                        .add(ui_kit::danger_button("Delete"))
                        .named("Delete confirm: Delete")
                        .clicked();
                    cancel = ui.button("Cancel").named("Delete confirm: Cancel").clicked();
                } else {
                    cancel = ui.button("Close").named("Delete confirm: Close").clicked();
                }
            });
        });
        if delete {
            self.confirm_delete();
        } else if cancel {
            self.delete.confirm = None;
        }
    }

    fn review_window(&mut self, ctx: &egui::Context) {
        let Some((kind, dialog)) = &mut self.delete.review else { return };
        let kind = *kind;
        match dialog.show(ctx) {
            ReviewAction::None => {}
            ReviewAction::Cancel => self.delete.review = None,
            ReviewAction::Save => {
                self.delete.review = None;
                self.review_save(kind);
            }
        }
    }

    /// The review's Save: delete the marked files, then write the open
    /// file if it has edits.
    pub(super) fn review_save(&mut self, kind: DefKind) {
        if !self.perform_deletes(Some(kind)) {
            return;
        }
        let status = self.status.clone();
        match kind {
            DefKind::Subassembly => {
                if self.open.as_ref().is_some_and(OpenDoc::dirty) && self.edit_problem().is_none() {
                    self.request_save();
                } else {
                    self.status = status;
                }
            }
            DefKind::Assembly => {
                if self.assembly_dirty() {
                    self.assembly_request_save();
                } else {
                    self.status = status;
                }
            }
        }
    }

    fn close_ask_window(&mut self, ctx: &egui::Context) {
        if !self.delete.close_ask {
            return;
        }
        let names: Vec<String> = self.delete.pending.iter().map(|d| format!("{} '{}'", d.kind.word(), d.name)).collect();
        let mut click = None;
        egui::Modal::new(egui::Id::new("composer-delete-close")).show(ctx, |ui| {
            ui.set_min_width(470.0);
            ui.set_max_width(600.0);
            ui.label(ui_kit::dialog_title("Close the composer?"));
            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "Marked for delete and not saved: {}. Save deletes the files, Discard keeps them, Cancel stays.",
                        names.join(", ")
                    ))
                    .size(theme::font::SMALL)
                    .color(theme::TEXT_DIM),
                )
                .wrap(),
            );
            ui.add_space(theme::space::LG);
            ui.horizontal(|ui| {
                if ui
                    .add(ui_kit::primary_button("Save"))
                    .named("Delete ask: Save")
                    .clicked()
                {
                    click = Some(UnsavedClick::Save);
                }
                if ui.button("Discard").named("Delete ask: Discard").clicked() {
                    click = Some(UnsavedClick::Discard);
                }
                if ui.button("Cancel").named("Delete ask: Cancel").clicked() {
                    click = Some(UnsavedClick::Cancel);
                }
            });
        });
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            click = Some(UnsavedClick::Cancel);
        }
        if let Some(click) = click {
            self.click_delete_close(click);
        }
    }

    /// Carry out the close ask: Save deletes, Discard keeps the files;
    /// either goes on closing (the open file's own ask may follow).
    pub(super) fn click_delete_close(&mut self, click: UnsavedClick) {
        self.delete.close_ask = false;
        match click {
            UnsavedClick::Cancel => {}
            UnsavedClick::Save => {
                if self.perform_deletes(None) {
                    self.request_close();
                }
            }
            UnsavedClick::Discard => {
                self.discard_deletes();
                self.request_close();
            }
        }
    }

    /// The right column's list of marked definitions of `kind`.
    pub(super) fn pending_deletes_section(&self, ui: &mut egui::Ui, kind: DefKind) {
        let marked: Vec<&LibDelete> = self.delete.pending.iter().filter(|d| d.kind == kind).collect();
        if marked.is_empty() {
            return;
        }
        // The right column's framed section (composer_section.rs).
        let id = match kind {
            DefKind::Subassembly => "deletes-subassembly",
            DefKind::Assembly => "deletes-assembly",
        };
        let count = marked.len().to_string();
        super::section::section(ui, id, "Marked for delete", &count, |ui| {
            for d in marked {
                ui.add(egui::Label::new(RichText::new(&d.name).monospace().strikethrough().color(theme::TEXT_DIM)).truncate()).on_hover_text(&d.name);
            }
            super::section::hint(ui, "Save removes the files; Undo brings them back.");
        });
    }
}

/// A file's stem, the library's name for it.
pub(super) fn stem(file: &std::path::Path) -> String {
    file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn file_name(file: &std::path::Path) -> String {
    file.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| file.display().to_string())
}

/// `'A', 'B' and 'C'`.
pub(super) fn quoted(names: &[String]) -> String {
    let quoted: Vec<String> = names.iter().map(|n| format!("'{n}'")).collect();
    match quoted.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn capitalised(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    use civil_engine::subassembly::{AssemblyFile, Piece, Subassembly, ASSEMBLY_VERSION};
    use civil_engine::test_support::TempDir;

    /// A composer on a fresh starter library (Lane, Curb, assemblies/Sample).
    fn starter() -> (TempDir, ComposerApp) {
        let dir = TempDir::new("composer-delete");
        let app = ComposerApp::assemble(dir.join("civil-library"), None);
        (dir, app)
    }

    /// A user-made piece: the starter Lane saved under `name`.
    fn user_piece(app: &mut ComposerApp, name: &str) -> PathBuf {
        let mut sub = Subassembly::load(&app.library.join("Lane.json")).unwrap();
        sub.name = name.to_owned();
        let file = app.library.join(format!("{name}.json"));
        sub.save(&file).unwrap();
        app.refresh();
        file
    }

    /// A library assembly `name` with one mirrored piece of `piece`.
    fn user_assembly(app: &mut ComposerApp, name: &str, piece: &str) -> PathBuf {
        let file = app.library.join("assemblies").join(format!("{name}.json"));
        let assembly = AssemblyFile {
            version: ASSEMBLY_VERSION,
            name: name.to_owned(),
            pieces: vec![Piece { subassembly: piece.to_owned(), side: None, attach: None, values: Vec::new(), mirror: true }],
        };
        assembly.save(&file).unwrap();
        app.refresh();
        file
    }

    fn listed(app: &ComposerApp, name: &str) -> bool {
        app.entries.iter().any(|entry| entry.label == name)
    }

    fn pieces(app: &ComposerApp) -> Vec<(String, Option<String>, bool)> {
        let (_, file) = app.open_assembly().expect("an assembly is open");
        file.pieces.iter().map(|p| (p.subassembly.clone(), p.attach.clone(), p.mirror)).collect()
    }

    fn status(app: &ComposerApp) -> String {
        app.status.as_ref().map(|s| s.text.clone()).unwrap_or_default()
    }

    fn sample(app: &ComposerApp) -> PathBuf {
        app.library.join("assemblies").join("Sample.json")
    }

    #[test]
    fn removing_a_mirrored_piece_takes_both_sides_and_its_follower_closes_up_and_undo_brings_it_back() {
        let (_dir, mut app) = starter();
        app.tab = Tab::Assembly;
        app.assembly_open(&sample(&app));
        let before = pieces(&app);
        assert_eq!(before[0], ("Lane".to_owned(), None, true));
        assert_eq!(before[1], ("Curb".to_owned(), Some("EOP_R".to_owned()), true));

        // The Delete key removes the selected piece.
        app.assembly_select(Some(0));
        app.assembly_delete_key();
        assert_eq!(pieces(&app), [("Curb".to_owned(), None, true)], "the curb now attaches at the centreline");
        let text = status(&app);
        assert!(text.contains("both sides") && text.contains("1 (Curb)") && text.contains("Origin"), "{text}");
        assert!(app.assembly_dirty() && app.assembly_can_undo());

        // Undo puts the lane back exactly, and the curb back on its edge.
        app.assembly_history(true);
        assert_eq!(pieces(&app), before);
        assert!(!app.assembly_dirty(), "undone to the saved file");
        app.assembly_history(false);
        assert_eq!(pieces(&app).len(), 1, "redo removes it again");
        app.assembly_history(true);

        // A piece nothing attaches to goes alone; one Undo step each.
        app.assembly_select(Some(1));
        app.assembly_delete_key();
        assert_eq!(pieces(&app), [("Lane".to_owned(), None, true)]);
        app.assembly_history(true);
        assert_eq!(pieces(&app), before);
        app.assembly_select(None);
        app.assembly_delete_key();
        assert_eq!(pieces(&app), before, "Delete with nothing selected removes nothing");
    }

    #[test]
    fn opening_another_assembly_drops_the_edit_steps() {
        let (_dir, mut app) = starter();
        let other = user_assembly(&mut app, "Other", "Curb");
        app.assembly_open(&sample(&app));
        app.assembly_remove_piece(0);
        assert!(app.assembly_can_undo());
        app.assembly_open(&other);
        assert!(!app.assembly_can_undo(), "the Sample's step cannot apply to Other");
    }

    #[test]
    fn built_in_starters_cannot_be_deleted() {
        let (_dir, mut app) = starter();
        assert!(is_builtin(DefKind::Subassembly, "Lane") && is_builtin(DefKind::Subassembly, "curb"));
        assert!(is_builtin(DefKind::Assembly, "Sample") && !is_builtin(DefKind::Subassembly, "Sample"));
        assert!(!is_builtin(DefKind::Subassembly, "codes"));

        app.open_named("Lane");
        app.request_delete_subassembly();
        let confirm = app.delete.confirm.clone().expect("the confirmation opens");
        assert!(confirm.refused.iter().any(|r| r.contains("built-in")), "{:?}", confirm.refused);
        app.confirm_delete();
        assert!(app.delete.pending.is_empty() && listed(&app, "Lane"), "a refused delete marks nothing");

        app.assembly_open(&sample(&app));
        app.request_delete_assembly();
        let confirm = app.delete.confirm.clone().expect("the confirmation opens");
        assert!(confirm.refused.iter().any(|r| r.contains("built-in")), "{:?}", confirm.refused);
        app.confirm_delete();
        assert!(app.delete.pending.is_empty());
        assert!(sample(&app).is_file());
    }

    #[test]
    fn a_subassembly_an_assembly_uses_is_refused_and_named() {
        let (_dir, mut app) = starter();
        let file = user_piece(&mut app, "Shoulder Wide");
        let rural = user_assembly(&mut app, "Rural", "Shoulder Wide");
        app.open_named("Shoulder Wide");
        app.request_delete_subassembly();
        let confirm = app.delete.confirm.clone().expect("the confirmation opens");
        assert_eq!(confirm.refused.len(), 1, "{:?}", confirm.refused);
        assert!(confirm.refused[0].contains("'Rural'"), "{}", confirm.refused[0]);
        app.confirm_delete();
        assert!(app.delete.pending.is_empty() && file.is_file() && app.open.is_some());

        // The open assembly's unsaved use counts too.
        std::fs::remove_file(rural).unwrap();
        app.refresh();
        app.assembly_open(&sample(&app));
        app.assembly_add_piece("Shoulder Wide".to_owned());
        app.request_delete_subassembly();
        let refused = app.delete.confirm.clone().unwrap().refused;
        assert!(refused.iter().any(|r| r.contains("'Sample'")), "{refused:?}");
    }

    #[test]
    fn an_unused_subassembly_is_marked_undone_redone_and_deleted_at_save() {
        let (_dir, mut app) = starter();
        let file = user_piece(&mut app, "Ditch");
        app.open_named("Ditch");
        app.request_delete_subassembly();
        assert!(app.delete.confirm.as_ref().unwrap().refused.is_empty());
        app.confirm_delete();
        // Marked: gone from the list and closed, still on disk.
        assert!(!listed(&app, "Ditch") && app.open.is_none() && file.is_file());
        assert!(app.save_state().0, "Save is offered for the delete");
        // Undo brings it back, open as it was; Redo marks it again.
        assert!(app.subassembly_can_undo());
        app.subassembly_undo();
        assert!(listed(&app, "Ditch") && app.delete.pending.is_empty());
        assert_eq!(app.open.as_ref().map(|doc| doc.sub.name.as_str()), Some("Ditch"));
        app.subassembly_redo();
        assert!(!listed(&app, "Ditch") && app.delete.pending.len() == 1);

        // Save: the review lists it, and its Save removes the file.
        app.save_clicked();
        let (kind, dialog) = app.delete.review.as_ref().expect("the review opens");
        assert_eq!(*kind, DefKind::Subassembly);
        let deletes = &dialog.sections.iter().find(|s| s.title == "Deletes from the library").unwrap().lines;
        assert_eq!(deletes.len(), 1);
        assert!(deletes[0].text.contains("'Ditch'"), "{}", deletes[0].text);
        app.delete.review = None;
        app.review_save(DefKind::Subassembly);
        assert!(!file.exists(), "the file is deleted on disk");
        assert!(app.delete.pending.is_empty() && !app.subassembly_can_undo(), "a saved delete is not undone");
        // Everything else in the library is as it was.
        for kept in ["Lane.json", "Curb.json", "codes.json", "assemblies/Sample.json"] {
            assert!(app.library.join(kept).is_file(), "{kept} is kept");
        }
    }

    #[test]
    fn undo_runs_drawing_steps_and_deletes_in_the_order_they_were_made() {
        let (_dir, mut app) = starter();
        user_piece(&mut app, "Gone");
        user_piece(&mut app, "Drawn");
        app.open_named("Gone");
        app.request_delete_subassembly();
        app.confirm_delete();
        // A step on another piece, after the delete: a point rename.
        app.open_named("Drawn");
        let before = app.open.as_ref().unwrap().sub.clone();
        let point = before.points[0].name.clone();
        super::super::rename::rename_point(&mut app, &point, "Renamed").expect("the point is renamed");
        assert_ne!(app.open.as_ref().unwrap().sub, before, "the step changed the piece");
        // Undo takes the newer step first, then the delete.
        app.subassembly_undo();
        assert_eq!(app.open.as_ref().unwrap().sub, before);
        assert_eq!(app.delete.pending.len(), 1, "the delete is still marked");
        app.subassembly_undo();
        assert!(app.delete.pending.is_empty() && listed(&app, "Gone"));
        assert_eq!(app.open.as_ref().unwrap().sub.name, "Drawn", "the open piece stays open");
    }

    #[test]
    fn an_assembly_delete_is_refused_while_a_corridor_uses_it_and_works_when_unused() {
        let (dir, mut app) = starter();
        let job = dir.join("job");
        std::fs::create_dir_all(job.join("corridor")).unwrap();
        std::fs::write(
            job.join("corridor").join("Main Road.json"),
            r#"{"name":"Main Road","alignment":"A","profile":"FG","assembly":"Rural","frequency":10.0}"#,
        )
        .unwrap();
        std::fs::write(
            job.join("corridor").join("Side Road.json"),
            r#"{"name":"Side Road","alignment":"B","profile":"FG","assembly":"Other","frequency":10.0,
                "regions":[{"start":0.0,"end":50.0,"assembly":"rural"}]}"#,
        )
        .unwrap();
        app.set_project(Some(job));
        let rural = user_assembly(&mut app, "Rural", "Curb");
        app.assembly_open(&rural);
        app.request_delete_assembly();
        let refused = app.delete.confirm.clone().unwrap().refused;
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(refused[0].contains("'Main Road'") && refused[0].contains("'Side Road'"), "{}", refused[0]);
        app.confirm_delete();
        assert!(app.delete.pending.is_empty() && rural.is_file());

        let spare = user_assembly(&mut app, "Spare", "Curb");
        app.assembly_open(&spare);
        app.request_delete_assembly();
        assert!(app.delete.confirm.as_ref().unwrap().refused.is_empty());
        app.confirm_delete();
        assert!(app.open_assembly().is_none() && spare.is_file());
        // Undo reopens it; Redo marks it again; the close ask's Save deletes.
        app.assembly_history(true);
        assert!(app.open_assembly().is_some() && app.delete.pending.is_empty());
        app.assembly_history(false);
        assert_eq!(app.delete.pending.len(), 1);
        app.request_close();
        assert!(app.delete.close_ask && !app.close_now, "closing asks about the marked delete");
        app.click_delete_close(UnsavedClick::Save);
        assert!(!spare.exists() && rural.is_file());
        assert!(app.close_now, "the window closes once the delete is written");
    }

    #[test]
    fn discarding_marked_deletes_at_close_keeps_the_files() {
        let (_dir, mut app) = starter();
        let file = user_piece(&mut app, "Keep me");
        app.open_named("Keep me");
        app.request_delete_subassembly();
        app.confirm_delete();
        app.request_close();
        assert!(app.delete.close_ask);
        app.click_delete_close(UnsavedClick::Discard);
        assert!(file.is_file() && app.close_now);
    }

    #[test]
    fn a_marked_subassembly_comes_back_before_an_assembly_that_uses_it() {
        let (_dir, mut app) = starter();
        user_piece(&mut app, "Verge");
        let uses = user_assembly(&mut app, "Lane and verge", "Verge");
        app.assembly_open(&uses);
        app.request_delete_assembly();
        app.confirm_delete();
        // With the assembly marked, nothing uses the piece any more.
        app.open_named("Verge");
        app.request_delete_subassembly();
        assert!(app.delete.confirm.as_ref().unwrap().refused.is_empty());
        app.confirm_delete();
        // The assembly cannot come back while its piece is marked.
        app.assembly_history(true);
        assert!(app.status.as_ref().unwrap().error, "{}", status(&app));
        assert!(status(&app).contains("'Verge'"));
        assert_eq!(app.delete.pending.len(), 2);
        app.subassembly_undo();
        app.assembly_history(true);
        assert!(app.delete.pending.is_empty());
    }
}
