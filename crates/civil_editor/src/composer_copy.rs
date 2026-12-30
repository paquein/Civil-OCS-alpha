// SPDX-License-Identifier: GPL-3.0-only
//! Copying a whole library definition under a new name (composer audit
//! item 5): **Copy subassembly…** and **Copy assembly…** on the action row.
//!
//! The ask takes a new name (one the library already has is refused, ignoring
//! case, as the engine finds names) and, for a subassembly, a "Mirror to the
//! other side" tick. The copy opens at once as an unsaved new file: nothing is
//! written until Save, whose review lists it under "Writes" as a new file and
//! a copy of the original. The original is left as it is; when it has unsaved
//! edits the usual Save / Discard / Cancel ask comes first, and the copy is
//! made from the piece as it was shown.
//!
//! The other side's copy flips only the side (see
//! `civil_engine::subassembly::Subassembly::copied`): a piece is authored
//! outward-positive and the corridor mirrors a `Left` one, so the copy places
//! as the mirror image of the original.

use std::path::PathBuf;

use civil_engine::corridor::Side;
use civil_engine::subassembly::Subassembly;
use eframe::egui::{self, RichText};

use super::delete::DefKind;
use super::{AskNext, ComposerApp, OpenDoc, Selection, Status};
use crate::control::{self, Kind, Named as _};
use crate::theme;
use crate::ui_kit;

/// The Copy… ask on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CopyAsk {
    pub(super) kind: DefKind,
    /// The definition copied.
    pub(super) from: String,
    pub(super) text: String,
    /// Subassembly only: the copy is for the other side.
    pub(super) mirror: bool,
    pub(super) error: Option<String>,
    focused: bool,
}

/// A subassembly copy waiting for the unsaved-edits ask, or open and not
/// yet written.
#[derive(Debug, Clone)]
pub(super) struct SubCopy {
    pub(super) file: PathBuf,
    pub(super) from: String,
    pub(super) mirror: bool,
    /// The copy itself while it waits for the ask; taken when it opens.
    pending: Option<Subassembly>,
}

/// The copies' state.
#[derive(Debug, Default)]
pub(super) struct CopyState {
    pub(super) ask: Option<CopyAsk>,
    pub(super) sub: Option<SubCopy>,
}

/// A library definition's name: a plain file stem, with no folder, no
/// colon, no leading dot (and for a subassembly not the code library's
/// file).
fn plain_name(kind: DefKind, raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() || civil_engine::names::windows_name_problem(name).is_some() || name.starts_with('.') || (kind == DefKind::Subassembly && name.eq_ignore_ascii_case("codes")) {
        return Err(match kind {
            DefKind::Subassembly => "Give the copy a plain name (no folder, none of : * ? \" < > |, no dot at either end, not a device name such as CON; 'codes' is the code library's file).".to_owned(),
            DefKind::Assembly => "Give the copy a plain name (no folder, none of : * ? \" < > |, no dot at either end, not a device name such as CON).".to_owned(),
        });
    }
    Ok(name.to_owned())
}

impl ComposerApp {
    /// Copy subassembly… / Copy assembly…: open the ask for the open
    /// definition.
    pub(super) fn request_copy(&mut self, kind: DefKind) {
        let from = match kind {
            DefKind::Subassembly => self.open.as_ref().map(|doc| doc.sub.name.clone()),
            DefKind::Assembly => self.open_assembly_summary().map(|(_, name, _)| name),
        };
        let Some(from) = from else {
            self.status = Some(Status::error(format!("Open {} first.", if kind == DefKind::Subassembly { "a subassembly" } else { "an assembly" })));
            return;
        };
        let text = format!("{from} copy");
        self.copy.ask = Some(CopyAsk { kind, from, text, mirror: false, error: None, focused: false });
    }

    /// The ask's OK: check the name, then make the copy (after the
    /// unsaved-edits ask, when the original has edits). A refusal keeps the
    /// ask open with the reason.
    pub(super) fn commit_copy(&mut self) {
        let Some(ask) = self.copy.ask.clone() else { return };
        let done = match ask.kind {
            DefKind::Subassembly => self.copy_subassembly(&ask.text, ask.mirror),
            DefKind::Assembly => plain_name(DefKind::Assembly, &ask.text).and_then(|name| self.assembly_request_copy(&name)),
        };
        match done {
            Ok(()) => self.copy.ask = None,
            Err(error) => {
                if let Some(a) = &mut self.copy.ask {
                    a.error = Some(error);
                }
            }
        }
    }

    /// Check the new name against the library and keep the copy to open.
    fn copy_subassembly(&mut self, raw: &str, mirror: bool) -> Result<(), String> {
        let name = plain_name(DefKind::Subassembly, raw)?;
        let Some(doc) = &self.open else { return Err("Open a subassembly first.".to_owned()) };
        if let Some(taken) = super::rename::library_names(&self.library).into_iter().find(|n| n.eq_ignore_ascii_case(&name)) {
            return Err(format!("The library already has a subassembly called '{taken}'; pick another name."));
        }
        let file = self.library.join(format!("{name}.json"));
        if file.exists() || doc.file == file {
            return Err(format!("{} already exists; pick another name.", file.display()));
        }
        let copy = doc.sub.copied(&name, mirror);
        self.copy.sub = Some(SubCopy { file, from: doc.sub.name.clone(), mirror, pending: Some(copy) });
        self.request_leave(AskNext::Copy);
        Ok(())
    }

    /// Open the waiting copy as an unsaved new file (the ask's next step).
    pub(super) fn start_copy(&mut self) {
        let Some(copy) = self.copy.sub.as_mut().and_then(|c| c.pending.take()) else { return };
        let Some(info) = self.copy.sub.clone() else { return };
        // The file as it stands before Save: a new, empty piece, so the copy
        // is all unsaved and Save writes it.
        let saved = Subassembly { geometry: vec![], points: vec![], links: vec![], shapes: vec![], parameters: vec![], targets: vec![], logic: None, ..copy.clone() };
        let bones = copy.bones().map_err(|error| error.to_string());
        self.draw.reset();
        self.assign.reset();
        self.selected = Selection::None;
        self.edit = None;
        self.sub_rename = None;
        self.open_error = None;
        let side = match copy.side {
            Side::Left => "Left",
            Side::Right => "Right",
        };
        let mirrored = if info.mirror { format!(", for the other side ({side})") } else { String::new() };
        self.status = Some(Status::info(format!(
            "Copy of '{}' as '{}'{mirrored}. Nothing is written yet: Save writes {}.",
            info.from,
            copy.name,
            info.file.display()
        )));
        self.open = Some(OpenDoc { file: info.file, saved, sub: copy, bones });
    }

    /// The Save review's line for the open piece when it is a copy not yet
    /// written: `None` otherwise.
    pub(super) fn sub_copy_line(&self) -> Option<String> {
        let doc = self.open.as_ref()?;
        let c = self.copy.sub.as_ref().filter(|c| c.pending.is_none() && c.file == doc.file && !doc.file.exists())?;
        let side = if c.mirror { ", for the other side" } else { "" };
        Some(format!("New subassembly '{}' ({}), a copy of '{}'{side}", doc.sub.name, doc.file.display(), c.from))
    }

    /// The Copy… ask: the new name, the mirror tick for a subassembly, OK
    /// and Cancel. Enter is OK, Esc cancels.
    pub(super) fn copy_window(&mut self, ctx: &egui::Context) {
        let Some(ask) = &mut self.copy.ask else { return };
        let (mut ok, mut cancel) = (false, false);
        let word = ask.kind.word();
        egui::Modal::new(egui::Id::new("composer-copy")).show(ctx, |ui| {
            ui.set_min_width(460.0);
            ui.set_max_width(600.0);
            ui.label(ui_kit::dialog_title(format!("Copy {word} '{}'", ask.from)));
            ui.label(
                RichText::new(format!("The copy opens as a new {word}; Save writes it to the library. The original is left as it is."))
                    .size(theme::font::SMALL)
                    .color(theme::TEXT_DIM),
            );
            ui.add_space(theme::space::SM);
            ui.horizontal(|ui| {
                ui.label("New name:");
                let r = ui.add(egui::TextEdit::singleline(&mut ask.text).desired_width(ui.available_width()));
                let r = control::seen_value(r, "Copy: new name", Kind::Field, || ask.text.clone());
                if !ask.focused {
                    r.request_focus();
                    ask.focused = true;
                }
            });
            if ask.kind == DefKind::Subassembly {
                ui.checkbox(&mut ask.mirror, "Mirror to the other side")
                    .named("Copy: Mirror to the other side")
                    .on_hover_text("The copy is for the other side: Right becomes Left and back. It places as the mirror image of this piece.");
            }
            if let Some(error) = &ask.error {
                ui.add(egui::Label::new(RichText::new(error).size(theme::font::SMALL).color(theme::DANGER)).wrap());
            }
            ui.add_space(theme::space::MD);
            ui.horizontal(|ui| {
                ok = ui.add(ui_kit::primary_button("Copy")).named("Copy: OK").clicked();
                cancel = ui.button("Cancel").named("Copy: Cancel").clicked();
            });
            let (enter, escape) = ui.input(|input| (input.key_pressed(egui::Key::Enter), input.key_pressed(egui::Key::Escape)));
            ok |= enter;
            cancel |= escape;
        });
        if ok {
            self.commit_copy();
        } else if cancel {
            self.copy.ask = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::test_support::TempDir;

    /// A window on a fresh starter library in a temp folder.
    fn starter(tag: &str) -> (TempDir, ComposerApp) {
        let dir = TempDir::new(tag);
        let app = ComposerApp::assemble(dir.join("civil-library"), None);
        (dir, app)
    }

    fn ask(app: &mut ComposerApp, kind: DefKind, name: &str, mirror: bool) {
        app.request_copy(kind);
        let a = app.copy.ask.as_mut().expect("the ask opens");
        a.text = name.into();
        a.mirror = mirror;
        app.commit_copy();
    }

    #[test]
    fn a_subassembly_copy_opens_unsaved_and_save_writes_a_new_file() {
        let (_dir, mut app) = starter("composer-copy-sub");
        app.open_named("Lane");
        let lane_file = app.library.join("Lane.json");
        let lane_before = std::fs::read(&lane_file).unwrap();
        // A name the library has is refused, ignoring case; the ask stays.
        ask(&mut app, DefKind::Subassembly, "curb", false);
        assert!(app.copy.ask.as_ref().and_then(|a| a.error.as_deref()).is_some_and(|e| e.contains("already has a subassembly called 'Curb'")));
        ask(&mut app, DefKind::Subassembly, "codes", false);
        assert!(app.copy.ask.as_ref().unwrap().error.is_some());
        ask(&mut app, DefKind::Subassembly, "Lane L", true);
        assert!(app.copy.ask.is_none(), "the ask closes");
        let doc = app.open.as_ref().expect("the copy is open");
        assert_eq!((doc.sub.name.as_str(), doc.sub.side), ("Lane L", Side::Left));
        assert!(doc.dirty() && !doc.file.exists(), "nothing written yet");
        assert!(app.save_state().0, "Save is offered");
        // Save opens the review, which lists the new file as a copy.
        app.save_clicked();
        let lines: Vec<String> = {
            let (kind, dialog) = app.delete.review.as_ref().map(|(k, d)| (*k, d)).expect("the review opens");
            assert_eq!(kind, DefKind::Subassembly);
            dialog.sections.iter().find(|s| s.title == "Writes").unwrap().lines.iter().map(|l| l.text.clone()).collect()
        };
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("New subassembly 'Lane L'") && lines[0].contains("a copy of 'Lane', for the other side"), "{}", lines[0]);
        app.review_save(DefKind::Subassembly);
        let written = Subassembly::load(&app.library.join("Lane L.json")).expect("the copy is written");
        let lane = Subassembly::load(&lane_file).unwrap();
        assert_eq!(written, lane.copied("Lane L", true));
        assert_eq!(std::fs::read(&lane_file).unwrap(), lane_before, "the original is untouched");
        assert!(!app.open.as_ref().unwrap().dirty());
        assert!(app.sub_copy_line().is_none(), "written: no longer a new file");
    }

    #[test]
    fn a_copy_of_an_edited_piece_asks_about_the_edits_first() {
        let (_dir, mut app) = starter("composer-copy-edited");
        app.open_named("Lane");
        app.open.as_mut().unwrap().sub.points[0].codes = vec!["ETW".into()];
        ask(&mut app, DefKind::Subassembly, "Lane 2", false);
        assert_eq!(app.unsaved, Some(AskNext::Copy), "the unsaved ask comes first");
        assert_eq!(app.open.as_ref().unwrap().sub.name, "Lane");
        app.click_unsaved(super::super::UnsavedClick::Discard);
        let doc = app.open.as_ref().unwrap();
        assert_eq!((doc.sub.name.as_str(), doc.sub.side), ("Lane 2", Side::Right));
        assert_eq!(doc.sub.points[0].codes, ["ETW"], "copied as shown");
        assert!(!app.library.join("Lane 2.json").exists());
    }

    #[test]
    fn an_assembly_copy_opens_unsaved_and_save_writes_it() {
        let (_dir, mut app) = starter("composer-copy-asm");
        app.tab = super::super::Tab::Assembly;
        let sample = app.library.join("assemblies").join("Sample.json");
        app.assembly_open(&sample);
        ask(&mut app, DefKind::Assembly, "sample", false);
        assert!(app.copy.ask.as_ref().unwrap().error.as_deref().is_some_and(|e| e.contains("already")), "{:?}", app.copy.ask);
        ask(&mut app, DefKind::Assembly, "Sample 2", false);
        assert!(app.copy.ask.is_none());
        let (file, name, dirty) = app.open_assembly_summary().unwrap();
        assert_eq!(name, "Sample 2");
        assert!(dirty && !file.exists());
        app.save_clicked();
        let lines: Vec<String> = {
            let (kind, dialog) = app.delete.review.as_ref().map(|(k, d)| (*k, d)).expect("the review opens");
            assert_eq!(kind, DefKind::Assembly);
            dialog.sections.iter().find(|s| s.title == "Writes").unwrap().lines.iter().map(|l| l.text.clone()).collect()
        };
        assert!(lines[0].contains("New assembly 'Sample 2'") && lines[0].contains("a copy of 'Sample'"), "{lines:?}");
        app.review_save(DefKind::Assembly);
        let original = civil_engine::subassembly::AssemblyFile::load(&sample).unwrap();
        let written = civil_engine::subassembly::AssemblyFile::load(&file).expect("written");
        assert_eq!(written, original.copied("Sample 2"));
    }
}
