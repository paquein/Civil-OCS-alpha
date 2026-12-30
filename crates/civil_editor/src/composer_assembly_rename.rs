// SPDX-License-Identifier: GPL-3.0-only
//! **Rename** beside the open assembly's name (U9, the user: "how do i
//! rename a created assembly").
//!
//! An assembly is a library file with a read-only copy in each project
//! that builds with it, and the corridors name it. So a rename is three
//! things, in this order:
//!
//! 1. the library file is written under the new name with its `name` new,
//!    and the old file goes. Unsaved edits stay unsaved, and Undo still
//!    steps back over them;
//! 2. the open project's copy takes the new name, and every corridor and
//!    region that names the assembly follows, with the edge lines, the
//!    intersections and the RME capture. This is one save in the version
//!    history ([`civil_engine::history::apply_rename_assembly`]), so
//!    Restore puts the project back under the old name. The save carries
//!    a note of the library rename
//!    ([`civil_engine::history::note_library_rename`]), so the same
//!    Restore renames the library file back too;
//! 3. those corridors are marked out of date: the drawing rebuilds them.
//!
//! A name the library or the project already has is refused before
//! anything is written. Another project's copy is not reached from here: it
//! keeps the old name and reads *project only*.

use super::*;

impl ComposerApp {
    /// Why the open assembly cannot be renamed `name` now; `None` when it
    /// can. Nothing is written by the check.
    fn assembly_rename_problem(&self, name: &str) -> Option<String> {
        let Some(open) = &self.assembly.open else { return Some("Open an assembly before renaming it.".to_owned()) };
        if name.is_empty() || civil_engine::names::windows_name_problem(name).is_some() || name.starts_with('.') {
            return Some("Give the assembly a plain name (no folder, none of : * ? \" < > |, no dot at either end, not a device name such as CON).".to_owned());
        }
        let old = &open.assembly.name;
        // Another assembly's name, in any case: the project's copies are
        // found ignoring case, so two such names are one there.
        let own = |file: &Path| file == open.file;
        if let Some(taken) = self.assembly.entries.iter().find(|e| e.label.eq_ignore_ascii_case(name) && !own(&e.file)) {
            return Some(format!("The library already has an assembly called '{}'; pick another name.", taken.label));
        }
        let file = self.library.join(ASSEMBLIES).join(format!("{name}.json"));
        if file.exists() && !old.eq_ignore_ascii_case(name) {
            // A file the list does not show: one marked for delete.
            return Some(format!("{} already exists; pick another name.", file.display()));
        }
        if let Some(project) = &self.assembly.project {
            if let Some(problem) = project.assembly_rename_problem(old, name) {
                return Some(format!("{problem}; pick another name."));
            }
            // The Corridor tab's corridor is held in memory with the old
            // name: its Save would write that name back.
            if self.corridor_dirty() && project.names_assembly(old) {
                return Some("Save or discard the Corridor tab's edits first: the corridors that use this assembly are rewritten with its new name.".to_owned());
            }
        }
        None
    }

    /// Rename the open assembly: its library file, the project's copy, and
    /// every corridor and region that names it. Returns a sentence for the
    /// status line.
    pub(super) fn assembly_rename(&mut self, raw: &str) -> Result<String, String> {
        let name = raw.trim().to_owned();
        if let Some(problem) = self.assembly_rename_problem(&name) {
            return Err(problem);
        }
        let Some(open) = &self.assembly.open else { return Err("Open an assembly before renaming it.".to_owned()) };
        let (old, old_file) = (open.assembly.name.clone(), open.file.clone());
        if name == old {
            return Ok(format!("The assembly is already called '{name}'."));
        }
        let new_file = self.library.join(ASSEMBLIES).join(format!("{name}.json"));

        // 1. The library file, as it is on disk (the unsaved edits stay in
        //    the window). A new assembly not saved yet has no file: its
        //    first Save writes the new name.
        if old_file.exists() {
            let mut on_disk = AssemblyFile::load(&old_file).map_err(|e| format!("Cannot read {}: {e}", old_file.display()))?;
            on_disk.name = name.clone();
            // On a disk that ignores case the two paths are one file: it
            // takes the new spelling, and is then rewritten.
            if old_file != new_file && new_file.exists() {
                std::fs::rename(&old_file, &new_file).map_err(|e| format!("Cannot rename {}: {e}", old_file.display()))?;
            }
            on_disk.save(&new_file).map_err(|e| format!("Cannot write {}: {e}", new_file.display()))?;
            if old_file != new_file && old_file.exists() && !same_file(&old_file, &new_file) {
                std::fs::remove_file(&old_file).map_err(|e| format!("'{name}' is written, but {} could not be removed: {e}", old_file.display()))?;
            }
        }

        // The window: the open assembly, what Undo and Redo hold of it, and
        // a copy waiting for its first Save.
        if let Some(open) = &mut self.assembly.open {
            open.assembly.name = name.clone();
            open.saved.name = name.clone();
            open.file = new_file.clone();
        }
        for step in self.assembly.undo.iter_mut().chain(self.assembly.redo.iter_mut()) {
            match step {
                AsmStep::Edit { file, before, .. } if *file == old_file => {
                    *file = new_file.clone();
                    before.name = name.clone();
                }
                AsmStep::Delete(_, Some(was_open)) if was_open.file == old_file => {
                    was_open.file = new_file.clone();
                    was_open.assembly.name = name.clone();
                    was_open.saved.name = name.clone();
                }
                _ => {}
            }
        }
        if let Some((file, _)) = self.assembly.copy_of.as_mut().filter(|(file, _)| *file == old_file) {
            *file = new_file.clone();
        }
        self.assembly.save_as = None;

        // 2 and 3. The project: its copy, and everything that names it.
        let mut text = format!("Renamed assembly '{old}' to '{name}'.");
        let mut failed = None;
        if let Some(project) = self.assembly.project.as_ref().filter(|p| p.names_assembly(&old)) {
            match civil_engine::history::apply_rename_assembly(project, &old, &name) {
                Ok(recorded) => {
                    // The library file went with it: Restore renames it back.
                    let noted = new_file.exists();
                    let library = civil_engine::history::LibraryRename { folder: self.library.join(ASSEMBLIES), old: old.clone(), new: name.clone() };
                    let noted = noted && civil_engine::history::note_library_rename(project, &recorded.save.id, &library).is_ok();
                    let done = recorded.applied;
                    if done.uses.is_empty() {
                        text.push_str(" The project's copy follows.");
                    } else {
                        text.push_str(&format!(" The project follows: {}, now out of date", used_by_text(&done.uses)));
                        text.push_str(if civil_engine::update::auto_rebuild_on(&project.dir) { " (OCS rebuilds them)." } else { " (auto rebuild is paused: they wait for Resume or Rebuild now)." });
                    }
                    text.push_str(if noted {
                        " Restore (version history) puts the old name back, in the project and in the library."
                    } else {
                        " Restore (version history) puts the project back under the old name; the library keeps the new one."
                    });
                }
                Err(error) => failed = Some(format!("The library's assembly is now '{name}', but the project did not follow: {error}")),
            }
        }
        self.assembly_refresh();
        match failed {
            Some(error) => Err(error),
            None => Ok(text),
        }
    }

    /// The open assembly's name with **Rename** beside it, or the rename
    /// box while it is open.
    pub(super) fn assembly_name_row(&mut self, ui: &mut egui::Ui) {
        let Some(name) = self.assembly.open.as_ref().map(|open| open.assembly.name.clone()) else { return };
        let mut commit = None;
        match &mut self.assembly.rename {
            Some(box_) => {
                let (mut ok, mut cancel) = (false, false);
                super::super::rename::rename_row(ui, box_, &mut ok, &mut cancel);
                if ok {
                    commit = Some(box_.text.clone());
                } else if cancel {
                    self.assembly.rename = None;
                }
            }
            None => {
                // Right to left, so the button keeps its place and a long
                // name is cut short, not the button.
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let r = ui
                            .add(egui::Button::new(RichText::new("Rename").size(theme::font::TINY)).small())
                            .named("Rename assembly")
                            .on_hover_text("Rename this assembly. The project's copy and the corridors and regions that use it follow.");
                        if r.clicked() {
                            self.assembly.rename = Some(super::super::rename::Rename::start(&name));
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(egui::Label::new(RichText::new(&name).size(theme::font::BODY).strong()).truncate()).on_hover_text(&name);
                        });
                    });
                });
            }
        }
        if let Some(typed) = commit {
            match self.assembly_rename(&typed) {
                Ok(text) => {
                    self.assembly.rename = None;
                    self.status = Some(Status::info(text));
                }
                // The box stays open on a refusal, with what was typed.
                Err(error) => self.status = Some(Status::error(error)),
            }
        }
    }
}

/// Whether two paths are one file (a disk that ignores case).
fn same_file(a: &Path, b: &Path) -> bool {
    matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::test_support::TempDir;
    use civil_engine::{corridor_state, history};

    /// The starter library open on its Sample assembly, with a project that
    /// holds a copy of it and two corridors: Main Road builds regions 1 and
    /// 3 with it, Lane does not use it.
    fn app_with_project() -> (TempDir, ComposerApp, PathBuf) {
        let dir = TempDir::new("composer-assembly-rename");
        let mut app = ComposerApp::assemble(dir.join("civil-library"), None);
        let file = app.library.join(ASSEMBLIES).join("Sample.json");
        app.assembly_open(&file);
        let job = dir.join("job");
        app.set_project(Some(job.clone()));
        app.assembly_save_to_project();
        std::fs::write(job.join("project.json"), r#"{"name": "job"}"#).unwrap();
        std::fs::create_dir_all(job.join("corridor")).unwrap();
        let main = serde_json::json!({"name": "Main Road", "alignment": "A", "profile": "FG", "assembly": "Sample", "frequency": 10.0, "regions": [
            {"start": 0.0, "end": 50.0, "assembly": "Sample"},
            {"start": 50.0, "end": 80.0, "assembly": "Other"},
            {"start": 80.0, "end": 100.0, "assembly": "sample"},
        ]});
        std::fs::write(job.join("corridor").join("Main Road.json"), serde_json::to_string_pretty(&main).unwrap()).unwrap();
        let lane = serde_json::json!({"name": "Lane", "alignment": "A", "profile": "FG", "assembly": "Other", "frequency": 10.0});
        std::fs::write(job.join("corridor").join("Lane.json"), serde_json::to_string_pretty(&lane).unwrap()).unwrap();
        std::fs::create_dir_all(job.join("rme").join("corridors")).unwrap();
        let capture = serde_json::json!({"version": 1, "corridor": "Main Road", "regions": [{"region": 1, "start": 0.0, "end": 50.0, "assembly": "Sample", "length": 50.0}]});
        std::fs::write(job.join("rme").join("corridors").join("Main Road.json"), serde_json::to_string_pretty(&capture).unwrap()).unwrap();
        app.assembly_refresh();
        (dir, app, job)
    }

    fn regions(job: &Path) -> Vec<String> {
        let project = Project::new("job".to_owned(), job.to_path_buf());
        project.corridors().into_iter().find(|c| c.name == "Main Road").unwrap().regions.into_iter().map(|r| r.assembly).collect()
    }

    #[test]
    fn a_rename_moves_the_file_the_copy_and_the_corridors_and_restore_undoes_both() {
        let (_dir, mut app, job) = app_with_project();
        let folder = app.library.join(ASSEMBLIES);
        let text = app.assembly_rename("  Urban Road ").expect("renamed");
        assert!(text.starts_with("Renamed assembly 'Sample' to 'Urban Road'. The project follows: corridor Main Road, regions 1 and 3, now out of date (OCS rebuilds them)."), "{text}");
        assert!(text.ends_with("Restore (version history) puts the old name back, in the project and in the library."), "{text}");

        // The library: one file, under the new name, naming itself.
        assert!(!folder.join("Sample.json").exists());
        assert_eq!(AssemblyFile::load(&folder.join("Urban Road.json")).unwrap().name, "Urban Road");
        let open = app.assembly.open.as_ref().unwrap();
        assert_eq!((open.assembly.name.as_str(), open.file.as_path(), open.dirty()), ("Urban Road", folder.join("Urban Road.json").as_path(), false));
        assert!(app.assembly.entries.iter().any(|e| e.label == "Urban Road") && !app.assembly.entries.iter().any(|e| e.label == "Sample"));

        // The project: the copy, the regions, the RME capture, the mark.
        let project = Project::new("job".to_owned(), job.clone());
        assert_eq!(project.assembly_copies(), ["Urban Road"]);
        assert_eq!(regions(&job), ["Urban Road", "Other", "Urban Road"]);
        let capture: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(job.join("rme/corridors/Main Road.json")).unwrap()).unwrap();
        assert_eq!(capture["regions"][0]["assembly"], "Urban Road");
        assert_eq!(corridor_state::read(&job, "Main Road").out_of_date.as_deref(), Some("Assembly 'Sample' was renamed 'Urban Road'"));
        assert_eq!(corridor_state::read(&job, "Lane").out_of_date, None);
        assert_eq!(used_by_text(&app.assembly_used_by()), "corridor Main Road, regions 1 and 3", "Used by reads the new name");
        // The copy is the library's assembly: nothing to update.
        assert!(!app.assembly_can_update_corridors());

        // One save in the version history; Restore puts the project back.
        let saves = history::saves(&project);
        let save = saves.iter().find(|s| s.label == "Rename assembly Sample to Urban Road").expect("the rename is a save");
        let applied = history::restore(&project, &save.id).unwrap();
        assert_eq!(project.assembly_copies(), ["Sample"]);
        assert_eq!(regions(&job), ["Sample", "Other", "sample"]);
        // And the library file with it: one file, under the old name again.
        let library = applied.library.expect("the save noted the library rename");
        assert_eq!(library.sentence(), "The library's assembly 'Urban Road' is 'Sample' again.");
        assert!(!folder.join("Urban Road.json").exists());
        assert_eq!(AssemblyFile::load(&folder.join("Sample.json")).unwrap().name, "Sample");

        // Restoring the Restore renames both again.
        let again = history::restore(&project, &applied.save.id).unwrap();
        assert_eq!(again.library.unwrap().sentence(), "The library's assembly 'Sample' is 'Urban Road' again.");
        assert_eq!(project.assembly_copies(), ["Urban Road"]);
        assert!(!folder.join("Sample.json").exists());
        assert_eq!(AssemblyFile::load(&folder.join("Urban Road.json")).unwrap().name, "Urban Road");
    }

    /// Edits saved into the library file after the rename stay when Restore
    /// gives it its old name; a library that has another assembly under the
    /// old name by then, or has lost the renamed one, is left as it is and
    /// the Restore says why.
    #[test]
    fn restore_keeps_later_edits_and_leaves_the_library_alone_when_the_name_is_taken() {
        let (_dir, mut app, job) = app_with_project();
        let folder = app.library.join(ASSEMBLIES);
        app.assembly_rename("Urban Road").unwrap();
        let project = Project::new("job".to_owned(), job.clone());
        let rename = history::saves(&project).into_iter().find(|s| s.label == "Rename assembly Sample to Urban Road").unwrap();
        assert_eq!(history::library_rename(&project, &rename.id).map(|r| (r.folder, r.old, r.new)), Some((folder.clone(), "Sample".to_owned(), "Urban Road".to_owned())));

        // Someone makes a new 'Sample' in the library meanwhile.
        let mut other = AssemblyFile::load(&folder.join("Urban Road.json")).unwrap();
        other.name = "Sample".to_owned();
        other.pieces.truncate(1);
        other.save(&folder.join("Sample.json")).unwrap();
        let applied = history::restore(&project, &rename.id).unwrap();
        assert_eq!(project.assembly_copies(), ["Sample"], "the project is back");
        let library = applied.library.unwrap();
        assert!(library.problem.as_deref().is_some_and(|why| why.starts_with("the library already has another assembly in ")), "{library:?}");
        assert!(library.sentence().starts_with("The library's assembly keeps the name 'Urban Road': "), "{}", library.sentence());
        assert!(folder.join("Urban Road.json").exists(), "left under the new name");
        assert_eq!(AssemblyFile::load(&folder.join("Sample.json")).unwrap().pieces.len(), 1, "the other assembly is not written over");
        assert_eq!(history::library_rename(&project, &applied.save.id), None, "nothing to rename again");

        // Bring the rename back, clear the way, edit the library file, and
        // restore: the edit stays under the old name.
        history::restore(&project, &applied.save.id).unwrap();
        std::fs::remove_file(folder.join("Sample.json")).unwrap();
        let mut edited = AssemblyFile::load(&folder.join("Urban Road.json")).unwrap();
        let pieces = edited.pieces.len();
        edited.pieces.truncate(1);
        assert!(pieces > 1, "the sample has several pieces");
        edited.save(&folder.join("Urban Road.json")).unwrap();
        let applied = history::restore(&project, &rename.id).unwrap();
        assert_eq!(applied.library.unwrap().problem, None);
        let back = AssemblyFile::load(&folder.join("Sample.json")).unwrap();
        assert_eq!((back.name.as_str(), back.pieces.len()), ("Sample", 1));

        // The renamed file gone from the library: said, nothing made up.
        history::restore(&project, &applied.save.id).unwrap();
        std::fs::remove_file(folder.join("Urban Road.json")).unwrap();
        let applied = history::restore(&project, &rename.id).unwrap();
        assert!(applied.library.unwrap().problem.is_some_and(|why| why.starts_with("the library has no file ")));
        assert!(!folder.join("Sample.json").exists());
    }

    #[test]
    fn a_taken_name_is_refused_and_nothing_is_written() {
        let (_dir, mut app, job) = app_with_project();
        let folder = app.library.join(ASSEMBLIES);
        // Another library assembly, in any case.
        let open = app.assembly.open.as_ref().unwrap().assembly.copied("Rural");
        open.save(&folder.join("Rural.json")).unwrap();
        app.assembly_refresh();
        let e = app.assembly_rename("rural").unwrap_err();
        assert_eq!(e, "The library already has an assembly called 'Rural'; pick another name.");
        // A project assembly the library does not have.
        std::fs::copy(job.join("composer/assemblies/Sample.json"), job.join("composer/assemblies/Derived.json")).unwrap();
        let e = app.assembly_rename("derived").unwrap_err();
        assert_eq!(e, "The project already has an assembly called 'Derived'; pick another name.");
        // Not a file name.
        assert!(app.assembly_rename("a/b").unwrap_err().starts_with("Give the assembly a plain name"));
        assert!(app.assembly_rename("  ").unwrap_err().starts_with("Give the assembly a plain name"));
        // Nothing moved, and no save was recorded.
        assert!(folder.join("Sample.json").exists());
        assert_eq!(app.assembly.open.as_ref().unwrap().assembly.name, "Sample");
        assert_eq!(regions(&job), ["Sample", "Other", "sample"]);
        assert!(history::saves(app.assembly.project.as_ref().unwrap()).iter().all(|s| !s.label.starts_with("Rename assembly")));
        // Its own name: said, not an error.
        assert_eq!(app.assembly_rename("Sample").unwrap(), "The assembly is already called 'Sample'.");
    }

    #[test]
    fn unsaved_edits_stay_unsaved_and_undo_still_steps_back() {
        let (_dir, mut app, _job) = app_with_project();
        let folder = app.library.join(ASSEMBLIES);
        let saved_pieces = app.assembly.open.as_ref().unwrap().saved.pieces.clone();
        app.assembly_select(Some(0));
        let h = app.assembly_handles().into_iter().find(|h| h.kind == HandleKind::Width).expect("the lane has a width handle");
        app.assembly_set_handle(&h, h.value + 0.25, 1);
        assert!(app.assembly_dirty());
        let edited = app.assembly.open.as_ref().unwrap().assembly.pieces.clone();

        app.assembly_rename("Urban Road").unwrap();
        assert!(app.assembly_dirty(), "the edit is still not saved");
        assert_eq!(app.assembly.open.as_ref().unwrap().assembly.pieces, edited);
        let on_disk = AssemblyFile::load(&folder.join("Urban Road.json")).unwrap();
        assert_eq!((on_disk.name.as_str(), &on_disk.pieces), ("Urban Road", &saved_pieces), "the file holds what was saved, renamed");
        // Undo steps back over the edit and keeps the new name and file.
        app.assembly_history(true);
        let open = app.assembly.open.as_ref().unwrap();
        assert_eq!((open.assembly.name.as_str(), open.dirty()), ("Urban Road", false));
        assert_eq!(open.file, folder.join("Urban Road.json"));
        // Save writes the new file; the old name does not come back.
        app.assembly_history(false);
        assert!(app.assembly_request_save());
        assert!(!folder.join("Sample.json").exists());
        assert_eq!(AssemblyFile::load(&folder.join("Urban Road.json")).unwrap().pieces, edited);
    }

    #[test]
    fn with_no_project_only_the_library_is_renamed_and_a_new_assembly_needs_no_file() {
        let dir = TempDir::new("composer-assembly-rename-lib");
        let mut app = ComposerApp::assemble(dir.join("civil-library"), None);
        let folder = app.library.join(ASSEMBLIES);
        app.assembly_open(&folder.join("Sample.json"));
        assert_eq!(app.assembly_rename("Sample 2").unwrap(), "Renamed assembly 'Sample' to 'Sample 2'.");
        assert!(folder.join("Sample 2.json").exists() && !folder.join("Sample.json").exists());
        // Its own name in another case is not "taken".
        app.assembly_rename("SAMPLE 2").unwrap();
        assert_eq!(AssemblyFile::load(&folder.join("SAMPLE 2.json")).unwrap().name, "SAMPLE 2");
        assert!(!folder.join("Sample 2.json").exists());
        // A new assembly with no file yet: the name and where Save writes.
        app.assembly_start_new("Draft".to_owned());
        app.assembly_rename("Final").unwrap();
        let open = app.assembly.open.as_ref().unwrap();
        assert_eq!((open.assembly.name.as_str(), open.file.as_path()), ("Final", folder.join("Final.json").as_path()));
        assert!(!folder.join("Final.json").exists() && !folder.join("Draft.json").exists());
        // Nothing open: said.
        app.assembly.open = None;
        assert_eq!(app.assembly_rename("X").unwrap_err(), "Open an assembly before renaming it.");
    }

    /// The row is drawn in a headless pass with the box closed and open.
    #[test]
    fn the_name_row_draws_with_its_button_and_with_its_box() {
        let (_dir, mut app, _job) = app_with_project();
        let ctx = egui::Context::default();
        for open in [false, true] {
            app.assembly.rename = open.then(|| super::super::super::rename::Rename::start("Sample"));
            let mut output = ctx.run_ui(Default::default(), |ui| app.assembly_name_row(ui));
            output.textures_delta.clear();
        }
        assert_eq!(app.assembly.open.as_ref().unwrap().assembly.name, "Sample", "drawing renames nothing");
    }
}
