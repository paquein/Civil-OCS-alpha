// SPDX-License-Identifier: GPL-3.0-only
//! Renaming in the composer window (item 35): the open subassembly with its
//! library file, and a point inside the open piece.
//!
//! A subassembly rename is a library operation: the file is written under
//! the new name at once, with its `name` field new, and the old file goes.
//! Library assemblies that use the piece follow, so an assembly never names
//! a piece that is not there; a reference that differs only in case follows
//! only when no other library subassembly has that exact name (the lookup
//! falls back to case only when no exact name matches). Project copies are
//! read-only (the library is the only place assemblies and subassemblies are
//! edited), so the window never rewrites them: an open project copy refuses
//! the rename, and project copies of assemblies that still name the old
//! piece are listed for the Assembly tab's Update.
//!
//! A point rename is an edit of the open piece: the references inside the
//! file follow (the other points' From, both ends of the links and the
//! shapes), Save writes it, and Undo steps back over it. A target slot
//! (`Edge`, `Road`) is a name of its own, not a point, so it is left alone.
//! A point placed by its own name (a line-by-name or codeless point) is what
//! an assembly's `attach` stores, so the assemblies that attach to it are
//! named in the status line; their attach is theirs to change, not the
//! rename's.

use crate::theme;
use crate::control::{self, Kind, Named as _};
use std::path::{Path, PathBuf};

use civil_engine::subassembly::{AssemblyFile, PCodeLibrary, Subassembly};
use eframe::egui::{self, RichText};

use super::{scan_library, ComposerApp};

/// A rename box: the name as the file has it and the text typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Rename {
    pub(super) text: String,
    /// Whether the box has asked for the focus (it asks once, on opening).
    pub(super) focused: bool,
}

impl Rename {
    /// A box for `name`, focused on its next frame.
    pub(super) fn start(name: &str) -> Self {
        Self { text: name.to_owned(), focused: false }
    }
}

/// The box as the Properties window and the Subassembly panel draw it, with
/// OK / Cancel: Enter commits, Esc cancels.
pub(super) fn rename_row(ui: &mut egui::Ui, rename: &mut Rename, commit: &mut bool, cancel: &mut bool) {
    // Right to left from the row's end, so OK and Cancel stay inside a
    // narrow panel and the box takes what is left.
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let cancel_pressed = ui.button("Cancel").named("Cancel").clicked();
            let ok_pressed = ui.button("OK").named("OK").clicked();
            let response = ui.add(egui::TextEdit::singleline(&mut rename.text).desired_width(ui.available_width()));
            let response = control::seen_value(response, "Rename box", Kind::Field, || rename.text.clone());
            if !rename.focused {
                crate::ui_kit::focus_selected(ui, &response, &rename.text);
                rename.focused = true;
            }
            let (enter, escape) = ui.input(|input| (input.key_pressed(egui::Key::Enter), input.key_pressed(egui::Key::Escape)));
            if ok_pressed || (response.lost_focus() && enter) {
                *commit = true;
            } else if cancel_pressed || (response.has_focus() && escape) {
                *cancel = true;
            }
        });
    });
}

/// A subassembly's library name: a plain file stem, with no folder, no
/// leading dot, and not the shared code library's file.
fn subassembly_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    // ':' and NUL are refused too: the project's copy of a piece is a file
    // of this name, and those cannot be file names there.
    if name.is_empty() || civil_engine::names::windows_name_problem(name).is_some() || name.starts_with('.') || name.eq_ignore_ascii_case("codes") {
        return Err(
            "Give the subassembly a plain name (no folder, none of : * ? \" < > |, no dot at either end, not a device name such as CON; 'codes' is the code library's file)."
                .to_owned(),
        );
    }
    Ok(name.to_owned())
}

/// The library's subassemblies with their files: each file's own `name` is
/// what placed assemblies look it up by (not its stem). A file that cannot
/// be read is left out (it cannot place anything).
fn library_pieces(library: &Path) -> Vec<(PathBuf, Subassembly)> {
    scan_library(library)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|entry| Subassembly::load(&entry.file).ok().map(|sub| (entry.file, sub)))
        .collect()
}

/// The names the library's subassembly files give themselves (what the
/// lookup finds a piece by), for a copy's name check.
pub(super) fn library_names(library: &Path) -> Vec<String> {
    library_pieces(library).into_iter().map(|(_, sub)| sub.name).collect()
}

/// Whether a stored piece name follows a rename of `old`: an exact name
/// always does; a spelling that differs only in case does unless another
/// subassembly has that exact spelling (the lookup then meant that one).
fn follows(piece: &str, old: &str, names: &[String]) -> bool {
    piece == old || (piece.eq_ignore_ascii_case(old) && !names.iter().any(|name| name == piece))
}

/// Rename the open subassembly and its library file, and let the library
/// assemblies that use it follow. Returns a sentence for the status line.
pub(super) fn rename_subassembly(app: &mut ComposerApp, raw: &str) -> Result<String, String> {
    let name = subassembly_name(raw)?;
    let (old_name, old_file) = match &app.open {
        Some(doc) => (doc.sub.name.clone(), doc.file.clone()),
        None => return Err("Open a subassembly before renaming it.".to_owned()),
    };
    if name == old_name {
        return Ok(format!("The open subassembly is already called '{name}'."));
    }
    let new_file = app.library.join(format!("{name}.json"));
    // A project copy is read-only: the library is the only place a piece is
    // edited, so a window opened on one says so instead of renaming it.
    if app.project_subassemblies_dir().is_some_and(|dir| old_file.starts_with(dir)) {
        return Err("That file is a project copy, which is read-only. Rename the library's piece instead.".to_owned());
    }

    let pieces = library_pieces(&app.library);
    // The lookup finds a piece by its file's `name`, not its stem, and the
    // case fallback then turns ambiguous, so any other piece's name is taken
    // even when its file has a different name. The open piece is not
    // another piece: Lane to lane is allowed.
    if let Some((path, taken)) =
        pieces.iter().find(|(path, sub)| *path != old_file && sub.name.eq_ignore_ascii_case(&name))
    {
        return Err(format!(
            "The library already has a subassembly called '{}' ({}); pick another name.",
            taken.name,
            path.display()
        ));
    }
    if new_file.exists() {
        return Err(format!("{} already exists; pick another name.", new_file.display()));
    }

    let names: Vec<String> = pieces.iter().map(|(_, sub)| sub.name.clone()).collect();
    let follows_old = |piece: &str| follows(piece, &old_name, &names);

    // The file's saved content with the new name is what the new file holds;
    // unsaved edits stay in memory, so renaming never saves them.
    let mut saved = match &app.open {
        Some(doc) => doc.saved.clone(),
        None => return Err("Open a subassembly before renaming it.".to_owned()),
    };
    saved.name = name.clone();

    // The library assemblies that use the piece, loaded (and so checked)
    // before anything is written: a file that cannot be read is reported and
    // left as it is. A write that fails is reported too, after the rename.
    let (following, mut problems) = library_assemblies(&app.library, &follows_old, &name)?;

    if old_file.exists() {
        saved.save(&new_file).map_err(|error| format!("Cannot write {}: {error}", new_file.display()))?;
        if let Err(error) = std::fs::remove_file(&old_file) {
            // Leave the library as it was, with a single file.
            let _ = std::fs::remove_file(&new_file);
            return Err(format!("Cannot remove {}: {error}", old_file.display()));
        }
    }
    let mut updated = Vec::new();
    for (path, assembly) in following {
        match assembly.save(&path) {
            Ok(()) => updated.push(assembly.name.clone()),
            Err(error) => problems.push(format!("{} could not be written: {error}", path.display())),
        }
    }

    let file_text = new_file.display().to_string();
    {
        let doc = app.open.as_mut().expect("checked above");
        doc.sub.name = name.clone();
        doc.saved = saved;
        doc.file = new_file;
        doc.bones = doc.sub.bones().map_err(|error| error.to_string());
    }

    // The steps kept for Undo and Redo carry the old name: a step back over
    // an earlier edit must not bring it back, or Save writes the new file
    // saying the old name.
    app.draw.rename_history(&name);

    // The Assembly tab's open assembly follows in memory too, so its next
    // Save cannot write the old name back; its section is placed again.
    app.follow_subassembly_rename(follows_old, &name);
    let still_old = app.project_copies_using(&old_name);
    app.refresh();

    let mut text = format!("Renamed '{old_name}' to '{name}'; the file is {file_text}.");
    if !updated.is_empty() {
        text.push_str(&format!(" Assemblies that use it follow: {}.", updated.join(", ")));
    }
    if !problems.is_empty() {
        text.push_str(&format!(" {}.", problems.join(". ")));
    }
    if !still_old.is_empty() {
        text.push_str(&format!(
            " Project copies are read-only and still name '{old_name}': {}. Update them in the Assembly tab.",
            still_old.join(", ")
        ));
    }
    Ok(text)
}

/// A library assembly file that follows a rename, loaded with its pieces
/// already renamed, ready to write.
type Following = (PathBuf, AssemblyFile);

/// The library's assembly files that use the piece, each loaded with its
/// pieces that follow already renamed, ready to write. A file that cannot
/// be read is a problem, not a refusal: it was not placing anything
/// already.
fn library_assemblies(
    library: &Path,
    follows_old: &impl Fn(&str) -> bool,
    new: &str,
) -> Result<(Vec<Following>, Vec<String>), String> {
    let dir = library.join("assemblies");
    match std::fs::read_dir(&dir) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), Vec::new())),
        Err(error) => return Err(format!("Cannot read {}: {error}", dir.display())),
    }
    let mut following = Vec::new();
    let mut problems = Vec::new();
    for path in civil_engine::names::sorted_paths(&dir) {
        if path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
            continue;
        }
        if !path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("json")) {
            continue;
        }
        let mut assembly = match AssemblyFile::load(&path) {
            Ok(assembly) => assembly,
            Err(error) => {
                problems.push(format!("{} could not be read and was left as it is: {error}", path.display()));
                continue;
            }
        };
        let mut changed = false;
        for piece in &mut assembly.pieces {
            if follows_old(&piece.subassembly) {
                piece.subassembly = new.to_owned();
                changed = true;
            }
        }
        if changed {
            following.push((path, assembly));
        }
    }
    Ok((following, problems))
}

/// A renamed point, and the assemblies the rename leaves behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PointRenamed {
    /// The stored (trimmed) name.
    pub(super) name: String,
    /// A sentence naming the assemblies that attach to the point's placed
    /// name, which no longer exists; `None` when none do.
    pub(super) warning: Option<String>,
}

/// Rename point `old` in the open piece and remember the step for Undo.
pub(super) fn rename_point(app: &mut ComposerApp, old: &str, raw: &str) -> Result<PointRenamed, String> {
    let Some(doc) = app.open.as_mut() else { return Err("Open a subassembly first.".to_owned()) };
    let before = doc.sub.clone();
    // The saved file is what placed assemblies resolve against: an attach
    // can only name a point that has been written.
    let saved = doc.saved.clone();
    let new = doc.sub.rename_point(old, raw).map_err(|error| error.to_string())?;
    if new == old {
        return Ok(PointRenamed { name: new, warning: None });
    }
    doc.bones = doc.sub.bones().map_err(|error| error.to_string());
    // The placed name an assembly's `attach` stores, when the point is
    // placed by its own name; a point named by its code keeps that name, so
    // no attach can break.
    let placed = placed_by_name(&saved, &app.codes, old);
    let piece = doc.sub.name.clone();
    app.draw.record_edit(before);
    let warning = placed.and_then(|placed| {
        let assemblies = assemblies_attaching(app, &piece, old);
        if assemblies.is_empty() {
            return None;
        }
        let now = app.open.as_ref().and_then(|doc| placed_by_name(&doc.sub, &app.codes, &new));
        let change = match now {
            Some(now) => format!("changed to '{now}'"),
            None => "changed".to_owned(),
        };
        Some(format!(
            "Assemblies attach a piece to '{placed}', the name this point placed under; they will not place until their attach is {change}: {}.",
            assemblies.join(", ")
        ))
    });
    Ok(PointRenamed { name: new, warning })
}

/// The placed name of `point` when it comes from the point's own name (a
/// line-by-name or codeless point), named as `build_component` names it: the
/// point's name with its side (`P3_R`), numbered when another point took the
/// name first. `None` for a point named by a code: a rename leaves its
/// placed name alone.
fn placed_by_name(sub: &Subassembly, codes: &PCodeLibrary, point: &str) -> Option<String> {
    let index = sub.points.iter().position(|p| p.name == point)?;
    let p = &sub.points[index];
    let code = p.code().map(str::trim).filter(|code| !code.is_empty());
    if !p.line_by_name && code.is_some() {
        return None;
    }
    let placed = sub.resolve_with(codes).ok()?;
    placed.components.first()?.points.get(index).map(|point| point.name.clone())
}

/// The library assemblies, and the open one, that place the piece called
/// `piece` and attach a piece to a point it places by its own name `point`.
/// Read-only: the attach is the assembly's to change.
fn assemblies_attaching(app: &ComposerApp, piece: &str, point: &str) -> Vec<String> {
    let pieces = library_pieces(&app.library);
    let subs: Vec<Subassembly> = pieces.iter().map(|(_, sub)| sub.clone()).collect();
    let names: Vec<String> = pieces.iter().map(|(_, sub)| sub.name.clone()).collect();
    let follows_piece = |reference: &str| follows(reference, piece, &names);
    let open = app.open_assembly();
    let mut out = Vec::new();
    for path in civil_engine::names::sorted_paths(&app.library.join("assemblies")) {
        // The edited copy is checked below, not the file on disk.
        if open.is_some_and(|(open_file, _)| open_file == path.as_path()) {
            continue;
        }
        if path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
            continue;
        }
        if !path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("json")) {
            continue;
        }
        // A file that does not place as it stands has nothing to warn.
        let Ok(assembly) = AssemblyFile::load(&path) else { continue };
        if attaches_to(&assembly, &subs, &app.codes, &follows_piece, point) {
            out.push(assembly.name.clone());
        }
    }
    if let Some((_, assembly)) = open {
        if attaches_to(assembly, &subs, &app.codes, &follows_piece, point) && !out.contains(&assembly.name) {
            out.push(assembly.name.clone());
        }
    }
    out
}

/// Whether `assembly` places a piece `follows_piece` accepts and attaches a
/// piece to a point that piece places by its own name `point`, on either
/// side. False when the assembly does not place as it stands: a rename
/// cannot break what is already broken.
fn attaches_to(
    assembly: &AssemblyFile,
    subs: &[Subassembly],
    codes: &PCodeLibrary,
    follows_piece: &impl Fn(&str) -> bool,
    point: &str,
) -> bool {
    let Ok(resolved) = assembly.resolve_with(subs, codes) else { return false };
    // One component a piece, then the mirrored copy when the piece mirrors.
    let mut components = resolved.components.iter();
    let mut placed: Vec<&str> = Vec::new();
    for piece in &assembly.pieces {
        let Some(component) = components.next() else { break };
        let copy = piece.mirror.then(|| components.next()).flatten();
        if !follows_piece(&piece.subassembly) {
            continue;
        }
        // The assembly places, so the reference found its subassembly and
        // the point is in its place order as the component's points are.
        let Some(sub) = super::assembly::find_subassembly(subs, &piece.subassembly) else { continue };
        let Some(index) = sub.points.iter().position(|p| p.name == point) else { continue };
        for component in std::iter::once(component).chain(copy) {
            if let Some(placed_point) = component.points.get(index) {
                placed.push(&placed_point.name);
            }
        }
    }
    assembly.pieces.iter().any(|piece| {
        piece.attach.as_deref().is_some_and(|attach| placed.contains(&attach))
    })
}

/// A small button that opens a rename box, drawn beside a name.
pub(super) fn rename_button(ui: &mut egui::Ui) -> bool {
    ui.add(egui::Button::new(RichText::new("Rename").size(theme::font::TINY)).small()).named("Rename").on_hover_text("Rename it").clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    use civil_engine::corridor::Side;
    use civil_engine::subassembly::{
        LinkTemplate, Mark, ParamValue, Parameter, ParameterValue, PCodeLibrary, Piece, PointTemplate, RuleTemplate,
        ShapeTemplate,
        TargetDef, TargetKind, ASSEMBLY_VERSION, VERSION,
    };
    use civil_engine::test_support::TempDir;

    use crate::composer::Selection;

    fn point(name: &str, code: &str, from: Option<&str>, target: Option<&str>) -> PointTemplate {
        PointTemplate { rme: Vec::new(),
            name: name.to_owned(),
            codes: vec![code.to_owned()],
            line_by_name: false,
            from: from.map(str::to_owned),
            rule: RuleTemplate::WidthSlope {
                width: ParamValue::Number(1.0),
                slope: ParamValue::Number(0.0),
            },
            reverse: false,
            superelevation: false,
            shoulder: false,
            target: target.map(str::to_owned),
            elevation_target: None,
            mark: Mark::Always,
            auxiliary: false,
        }
    }

    /// P1, then P2 one metre out from it, a link each and a shape through
    /// both, so a rename has every kind of use to follow.
    fn lane(name: &str) -> Subassembly {
        Subassembly {
            version: VERSION,
            name: name.to_owned(),
            side: Side::Right,
            parameters: vec![Parameter::new("Width".to_owned(), ParameterValue::Number(1.0))],
            targets: vec![TargetDef { name: "Edge".to_owned(), kind: TargetKind::Offset }],
            geometry: Vec::new(),
            points: vec![
                point("P1", "EOP", None, Some("Edge")),
                point("P2", "CL", Some("P1"), None),
                point("P3", "CL", Some("P2"), None),
            ],
            links: vec![
                LinkTemplate { rme: Vec::new(), from: "Origin".to_owned(), to: "P1".to_owned(), codes: vec!["TOP".to_owned()], mark: Mark::Always, auxiliary: false },
                LinkTemplate { rme: Vec::new(), from: "P1".to_owned(), to: "P2".to_owned(), codes: Vec::new(), mark: Mark::Always, auxiliary: false },
                LinkTemplate { rme: Vec::new(), from: "P2".to_owned(), to: "P3".to_owned(), codes: Vec::new(), mark: Mark::Always, auxiliary: false },
            ],
            shapes: vec![ShapeTemplate { rme: Vec::new(),
                name: "Pavement".to_owned(),
                code: None,
                points: vec!["P1".to_owned(), "P2".to_owned(), "P3".to_owned()],
                look: None,
            }],
            logic: None,
        }
    }

    fn assembly(name: &str, pieces: &[&str]) -> AssemblyFile {
        AssemblyFile {
            version: ASSEMBLY_VERSION,
            name: name.to_owned(),
            pieces: pieces
                .iter()
                .map(|piece| Piece {
                    subassembly: (*piece).to_owned(),
                    side: None,
                    attach: None,
                    values: Vec::new(),
                    mirror: false,
                })
                .collect(),
        }
    }

    /// A library with `Lane.json` and the starter codes, open on Lane.
    fn open_lane(dir: &TempDir) -> ComposerApp {
        PCodeLibrary::default().save(&PCodeLibrary::path(dir.path())).unwrap();
        lane("Lane").save(&dir.join("Lane.json")).unwrap();
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        app
    }

    #[test]
    fn renaming_the_open_subassembly_moves_its_file_and_keeps_unsaved_edits() {
        let dir = TempDir::new("composer-rename-open");
        let mut app = open_lane(&dir);
        // An edit that is not saved yet: the rename must not write it.
        app.open.as_mut().unwrap().sub.points[1].codes = vec!["LOG_TOP".to_owned()];

        let message = rename_subassembly(&mut app, " Main Lane ").expect("the rename goes ahead");
        assert!(message.contains("Main Lane"), "{message}");
        assert!(!dir.join("Lane.json").exists(), "the old file goes");
        let written = Subassembly::load(&dir.join("Main Lane.json")).expect("the new file loads");
        assert_eq!(written.name, "Main Lane", "the file's name is new");
        assert_eq!(written.points[1].code(), Some("CL"), "the unsaved edit is not written");

        let doc = app.open.as_ref().expect("a piece stays open");
        assert_eq!(doc.sub.name, "Main Lane");
        assert_eq!(doc.file, dir.path().join("Main Lane.json"));
        assert_eq!(doc.saved.name, "Main Lane");
        assert!(doc.dirty(), "the unsaved edit is still unsaved");
        assert!(app.entries.iter().any(|entry| entry.label == "Main Lane"));
        assert!(!app.entries.iter().any(|entry| entry.label == "Lane"));

        // Save writes the open piece, with the edit, to the new file.
        assert!(app.request_save());
        let saved = Subassembly::load(&dir.join("Main Lane.json")).unwrap();
        assert_eq!(saved.name, "Main Lane");
        assert_eq!(saved.points[1].code(), Some("LOG_TOP"));
        assert!(!app.open.as_ref().unwrap().dirty());
    }

    #[test]
    fn an_unsaved_new_piece_can_be_renamed_before_its_first_save() {
        let dir = TempDir::new("composer-rename-new");
        PCodeLibrary::default().save(&PCodeLibrary::path(dir.path())).unwrap();
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        let lines = dir.join("lines.json");
        std::fs::write(&lines, r#"{"lines":[{"points":[[0,0],[0,4]],"closed":false}]}"#).unwrap();
        app.open_imported(&lines);
        assert_eq!(app.open.as_ref().unwrap().file, dir.path().join("Imported.json"));

        let message = rename_subassembly(&mut app, "Drawn").expect("an unsaved piece is renamed too");
        assert!(message.contains("Drawn"), "{message}");
        assert_eq!(app.open.as_ref().unwrap().file, dir.path().join("Drawn.json"));
        assert!(!dir.join("Imported.json").exists());
        assert!(!dir.join("Drawn.json").exists(), "nothing is written before Save");

        // Save writes the new name's file, and never the old one.
        app.request_save();
        if app.warnings.is_some() {
            app.save_anyway();
        }
        assert!(!dir.join("Imported.json").exists());
        let saved = Subassembly::load(&dir.join("Drawn.json")).expect("Save writes the new name");
        assert_eq!(saved.name, "Drawn");
    }

    #[test]
    fn renaming_a_subassembly_updates_the_library_assemblies_that_use_it() {
        let dir = TempDir::new("composer-rename-assemblies");
        let mut app = open_lane(&dir);
        std::fs::create_dir_all(dir.join("assemblies")).unwrap();
        // An exact name and a spelling that only the case fallback matches;
        // and a piece of another, unrelated subassembly.
        assembly("Sample", &["Lane", "lane", "Curb"]).save(&dir.join("assemblies").join("Sample.json")).unwrap();
        // An unreadable file is reported and left as it is.
        std::fs::write(dir.join("assemblies").join("Broken.json"), b"{ not an assembly").unwrap();

        let message = rename_subassembly(&mut app, "Road").expect("the rename goes ahead");
        assert!(message.contains("Sample"), "the followed assembly is named: {message}");
        assert!(message.contains("Broken.json") && message.contains("could not be read"), "{message}");

        let sample = AssemblyFile::load(&dir.join("assemblies").join("Sample.json")).unwrap();
        let pieces: Vec<&str> = sample.pieces.iter().map(|piece| piece.subassembly.as_str()).collect();
        assert_eq!(pieces, ["Road", "Road", "Curb"], "the exact and the case-only uses follow");
        assert_eq!(std::fs::read(dir.join("assemblies").join("Broken.json")).unwrap(), b"{ not an assembly");
    }

    #[test]
    fn a_case_spelling_of_another_library_piece_is_left_alone() {
        let dir = TempDir::new("composer-rename-case");
        std::fs::create_dir_all(dir.path()).unwrap();
        PCodeLibrary::default().save(&PCodeLibrary::path(dir.path())).unwrap();
        lane("Lane").save(&dir.join("Lane.json")).unwrap();
        // A second piece whose name is the piece's lower-case spelling:
        // 'lane' in an assembly means this file, not Lane.
        lane("lane").save(&dir.join("lane.json")).unwrap();
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        std::fs::create_dir_all(dir.join("assemblies")).unwrap();
        assembly("Sample", &["lane"]).save(&dir.join("assemblies").join("Sample.json")).unwrap();

        rename_subassembly(&mut app, "Road").expect("the rename goes ahead");
        let sample = AssemblyFile::load(&dir.join("assemblies").join("Sample.json")).unwrap();
        assert_eq!(sample.pieces[0].subassembly, "lane", "the exact spelling means the other file");
    }

    #[test]
    fn a_rename_refuses_a_name_the_library_already_has_and_a_project_copy() {
        let dir = TempDir::new("composer-rename-refused");
        let mut app = open_lane(&dir);
        lane("Curb").save(&dir.join("Curb.json")).unwrap();
        app.refresh();

        for (typed, wanted) in [
            ("Curb", "already has a subassembly called 'Curb'"),
            ("", "plain name"),
            ("a/b", "plain name"),
            ("a:b", "plain name"),
            (".hidden", "plain name"),
            ("codes", "plain name"),
        ] {
            let error = rename_subassembly(&mut app, typed).expect_err(typed);
            assert!(error.contains(wanted), "{typed}: {error}");
        }
        assert!(dir.join("Lane.json").exists(), "a refused rename leaves the file");
        assert_eq!(app.open.as_ref().unwrap().sub.name, "Lane");

        // A file under the project's read-only subassembly copies refuses too.
        let project = dir.join("job");
        let copies = project.join("composer").join("subassemblies");
        std::fs::create_dir_all(&copies).unwrap();
        lane("Copy").save(&copies.join("Copy.json")).unwrap();
        app.set_project(Some(project.clone()));
        app.library_text = copies.display().to_string();
        app.apply_folder();
        app.open_named("Copy");
        let error = rename_subassembly(&mut app, "Renamed").expect_err("a project copy is read-only");
        assert!(error.contains("project copy") && error.contains("read-only"), "{error}");
    }

    #[test]
    fn project_copies_that_still_use_the_piece_are_listed_and_not_rewritten() {
        let dir = TempDir::new("composer-rename-project");
        let mut app = open_lane(&dir);
        std::fs::create_dir_all(dir.join("assemblies")).unwrap();
        assembly("Sample", &["Lane"]).save(&dir.join("assemblies").join("Sample.json")).unwrap();
        let project = dir.join("job");
        std::fs::create_dir_all(&project).unwrap();
        app.set_project(Some(project.clone()));
        let p = civil_engine::project::Project::new("job", project.clone());
        p.save_assembly_copy(&app.library, "Sample").expect("the copy is made");

        let message = rename_subassembly(&mut app, "Road").expect("the rename goes ahead");
        assert!(message.contains("read-only") && message.contains("Sample"), "{message}");
        assert_eq!(app.project_copies_using("Lane"), ["Sample"], "the copy still names the old piece");
        // The copy keeps its own files, under the old name.
        let copy = std::fs::read_to_string(project.join("composer").join("assemblies").join("Sample.json")).unwrap();
        assert!(copy.contains("\"Lane\""), "the read-only copy is not rewritten");
    }

    #[test]
    fn a_point_rename_follows_links_shapes_and_from_and_undo_steps_back() {
        let dir = TempDir::new("composer-rename-point");
        let mut app = open_lane(&dir);
        let renamed = rename_point(&mut app, "P1", " Edge Point ").expect("the point is renamed");
        assert_eq!(renamed.name, "Edge Point", "the stored name is trimmed");
        assert_eq!(renamed.warning, None, "P1 is named by its code, so no attach can break");
        {
            let doc = app.open.as_ref().unwrap();
            assert_eq!(doc.sub.points[0].name, "Edge Point");
            assert_eq!(doc.sub.points[1].from.as_deref(), Some("Edge Point"));
            assert_eq!(doc.sub.links[0].to, "Edge Point");
            assert_eq!(doc.sub.links[1].from, "Edge Point");
            assert_eq!(doc.sub.shapes[0].points, ["Edge Point", "P2", "P3"]);
            assert_eq!(doc.sub.points[0].target.as_deref(), Some("Edge"), "a target slot is not a point");
            assert!(doc.bones.is_ok());
        }
        // The selection follows the point back on Undo, and forward on Redo.
        app.selected = Selection::Point("Edge Point".to_owned());
        app.draw_history(true);
        {
            let doc = app.open.as_ref().unwrap();
            assert_eq!(doc.sub.points[0].name, "P1");
            assert_eq!(doc.sub.points[1].from.as_deref(), Some("P1"));
            assert_eq!(doc.sub.links[1].from, "P1");
            assert_eq!(doc.sub.shapes[0].points, ["P1", "P2", "P3"]);
        }
        assert_eq!(app.selected, Selection::Point("P1".to_owned()));
        app.draw_history(false);
        assert_eq!(app.open.as_ref().unwrap().sub.points[0].name, "Edge Point");
        assert_eq!(app.selected, Selection::Point("Edge Point".to_owned()));

        // A name another point has, the origin's, and an empty one are refused.
        for (typed, wanted) in [("P2", "used twice"), ("origin", "origin"), ("", "empty")] {
            let error = rename_point(&mut app, "Edge Point", typed).expect_err(typed);
            assert!(error.contains(wanted), "{typed}: {error}");
        }
        assert_eq!(app.open.as_ref().unwrap().sub.points[0].name, "Edge Point");
    }

    #[test]
    fn a_subassembly_rename_renames_the_undo_and_redo_snapshots() {
        let dir = TempDir::new("composer-rename-history");
        let mut app = open_lane(&dir);
        rename_point(&mut app, "P1", "P1b").expect("the point is renamed");
        rename_subassembly(&mut app, "Road").expect("the subassembly is renamed");

        // A step back over the point rename must not bring the old name
        // back: Save would then write Road.json saying Lane.
        app.draw_history(true);
        assert_eq!(app.open.as_ref().unwrap().sub.name, "Road", "Undo keeps the new name");
        assert!(app.request_save());
        if app.warnings.is_some() {
            app.save_anyway();
        }
        let saved = Subassembly::load(&dir.join("Road.json")).expect("Save writes the new file");
        assert_eq!(saved.name, "Road", "the file never says the old name");

        // Redo puts the point back, and its snapshot carries the new name too.
        app.draw_history(false);
        assert_eq!(app.open.as_ref().unwrap().sub.name, "Road", "Redo keeps the new name");
        let saved = Subassembly::load(&dir.join("Road.json")).unwrap();
        assert_eq!(saved.name, "Road");
    }

    #[test]
    fn a_taken_name_is_refused_ignoring_case_but_the_pieces_own_spelling_is_allowed() {
        let dir = TempDir::new("composer-rename-taken");
        let mut app = open_lane(&dir);
        lane("Curb").save(&dir.join("Curb.json")).unwrap();
        // A piece whose file stem is not its name still holds the name.
        lane("Main").save(&dir.join("Elsewhere.json")).unwrap();
        app.refresh();

        for (typed, taken) in [("curb", "Curb"), ("MAIN", "Main")] {
            let error = rename_subassembly(&mut app, typed).expect_err(typed);
            assert!(error.contains(&format!("called '{taken}'")), "{typed}: {error}");
        }
        assert!(dir.join("Lane.json").exists(), "a refused rename leaves the file");

        // The open piece's own name in another spelling is no other piece's.
        rename_subassembly(&mut app, "lane").expect("Lane to lane stays allowed");
        assert!(!dir.join("Lane.json").exists());
        let saved = Subassembly::load(&dir.join("lane.json")).expect("the case-only file is written");
        assert_eq!(saved.name, "lane");
    }

    #[test]
    fn a_point_rename_warns_about_assemblies_that_attach_to_its_placed_name() {
        let dir = TempDir::new("composer-rename-attach");
        PCodeLibrary::default().save(&PCodeLibrary::path(dir.path())).unwrap();
        // P3 is a line by its own name, so it places as P3_R.
        let mut sub = lane("Lane");
        sub.points[2].line_by_name = true;
        sub.save(&dir.join("Lane.json")).unwrap();
        lane("Curb").save(&dir.join("Curb.json")).unwrap();
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        std::fs::create_dir_all(dir.join("assemblies")).unwrap();
        // Sample's curb attaches to the lane's named line; Plain places the
        // lane without attaching to it.
        let mut sample = assembly("Sample", &["Lane", "Curb"]);
        sample.pieces[1].attach = Some("P3_R".to_owned());
        sample.save(&dir.join("assemblies").join("Sample.json")).unwrap();
        assembly("Plain", &["Lane"]).save(&dir.join("assemblies").join("Plain.json")).unwrap();

        let renamed = rename_point(&mut app, "P3", "P4").expect("the point is renamed");
        let warning = renamed.warning.expect("the broken attach is reported");
        assert!(warning.contains("P3_R") && warning.contains("P4_R"), "{warning}");
        assert!(warning.contains("Sample"), "{warning}");
        assert!(!warning.contains("Plain"), "an assembly that does not attach is left out: {warning}");

        // The attach is the assembly's: the file still says the old name.
        let sample = AssemblyFile::load(&dir.join("assemblies").join("Sample.json")).unwrap();
        assert_eq!(sample.pieces[1].attach.as_deref(), Some("P3_R"), "the attach is not rewritten");
    }

    #[test]
    fn the_warning_lists_attaching_assemblies_in_name_order_every_time() {
        let dir = TempDir::new("composer-rename-order");
        PCodeLibrary::default().save(&PCodeLibrary::path(dir.path())).unwrap();
        let mut sub = lane("Lane");
        sub.points[2].line_by_name = true;
        sub.save(&dir.join("Lane.json")).unwrap();
        lane("Curb").save(&dir.join("Curb.json")).unwrap();
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        std::fs::create_dir_all(dir.join("assemblies")).unwrap();
        // Written out of name order; enough that filesystem order is not name order.
        let names: Vec<String> = (0..24).map(|i| format!("Asm{:02}", (i * 7) % 24)).collect();
        for name in &names {
            let mut a = assembly(name, &["Lane", "Curb"]);
            a.pieces[1].attach = Some("P3_R".to_owned());
            a.save(&dir.join("assemblies").join(format!("{name}.json"))).unwrap();
        }
        let renamed = rename_point(&mut app, "P3", "P4").expect("the point is renamed");
        let warning = renamed.warning.expect("the broken attaches are reported");
        let mut want = names.clone();
        want.sort();
        assert!(warning.ends_with(&format!("{}.", want.join(", "))), "{warning}");
    }

    /// `lane` with P3 placed only when P1 and the `Width` number allow it.
    fn lane_with_conditions() -> Subassembly {
        use civil_engine::subassembly::{Logic, WhenEntry};
        let mut sub = lane("Lane");
        sub.set_logic(Logic::new(vec![WhenEntry { point: "P3".into(), condition: "P1.Y > 0 and Width > 0 and Edge.OFFSET < 9".into() }]));
        sub
    }

    #[test]
    fn a_point_rename_rewrites_the_conditions_that_read_it_and_its_own_entry() {
        let dir = TempDir::new("composer-rename-conditions");
        PCodeLibrary::default().save(&PCodeLibrary::path(dir.path())).unwrap();
        let mut sub = lane_with_conditions();
        sub.set_logic(civil_engine::subassembly::Logic::new(vec![
            civil_engine::subassembly::WhenEntry { point: "P3".into(), condition: "P2.Y > 0 or P2.Y < -1".into() },
            civil_engine::subassembly::WhenEntry { point: "P2".into(), condition: "P1.CUT > 0".into() },
        ]));
        sub.save(&dir.join("Lane.json")).unwrap();
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        rename_point(&mut app, "P2", "Kerb_2").expect("the point is renamed");
        let doc = app.open.as_ref().unwrap();
        let when = doc.sub.logic().unwrap().unwrap().when;
        assert_eq!(when[0].condition, "Kerb_2.Y > 0 or Kerb_2.Y < -1", "every read follows");
        assert_eq!(when[1].point, "Kerb_2", "the point's own entry follows");
        assert_eq!(when[1].condition, "P1.CUT > 0");
        doc.sub.resolve().expect("the renamed piece still resolves");
        // A name a condition could not read is refused while one reads it.
        let error = rename_point(&mut app, "Kerb_2", "Kerb 2").expect_err("a space cannot be read");
        assert!(error.contains("P3"), "{error}");
        // Undo brings the old text back.
        app.draw_history(true);
        let when = app.open.as_ref().unwrap().sub.logic().unwrap().unwrap().when;
        assert_eq!(when[0].condition, "P2.Y > 0 or P2.Y < -1");
        assert_eq!(when[1].point, "P2");
    }

    #[test]
    fn a_v3_file_opens_renames_and_saves() {
        let dir = TempDir::new("composer-rename-v3");
        PCodeLibrary::default().save(&PCodeLibrary::path(dir.path())).unwrap();
        lane_with_conditions().save(&dir.join("Lane.json")).unwrap();
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named("Lane");
        assert_eq!(app.open.as_ref().unwrap().sub.version, civil_engine::subassembly::LOGIC_VERSION);
        rename_point(&mut app, "P1", "Edge1").expect("renamed");
        assert!(app.request_save());
        if app.warnings.is_some() {
            app.save_anyway();
        }
        let saved = Subassembly::load(&dir.join("Lane.json")).expect("the v3 file saved");
        assert_eq!(saved.version, civil_engine::subassembly::LOGIC_VERSION);
        assert_eq!(saved.logic().unwrap().unwrap().when[0].condition, "Edge1.Y > 0 and Width > 0 and Edge.OFFSET < 9");
    }
}
