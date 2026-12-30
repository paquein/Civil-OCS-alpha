// SPDX-License-Identifier: GPL-3.0-or-later
//! One version-history save per command (user, 2026-12-02): every command
//! that changes project data is one restorable line of the Restore list,
//! whichever writer it reaches the project folder through.
//!
//! The commands that were written with the history in mind call an
//! `apply_*` of [`super`] and name the files they are about to change. The
//! rest (Create Surface, the pipe and water networks, parcels, traverses,
//! river models, the placed views and tables) wrote straight to the
//! project folder and left nothing to restore. Naming the files in each of
//! them would be some two hundred call sites to keep right, and a new
//! command would be out of the history until someone noticed.
//!
//! So the history is kept where the files are written. The dispatcher opens
//! a command ([`begin`]) on the project before it runs a command line and
//! closes it ([`end`]) afterwards; the steps of a command the host calls
//! past the dispatcher (a click, a dialog's answer) run in [`scoped`]. In between every writer tells
//! [`about_to_write`] the path it is about to change: [`write_atomic`],
//! which all the project's JSON goes through, and [`remove_file`],
//! [`rename`] and [`remove_dir_all`], which stand in for the `std::fs`
//! calls of the same names. The first time a path is named its file is
//! copied aside, as it was before the command. When the command ends, the
//! files that really changed become one save under the command's plain
//! name; a command that changed nothing leaves no save.
//!
//! A command that also makes a save of its own (`apply_*`) stays one line:
//! the files that save recorded are left to it, and the other files the
//! command changed are added to that same save.
//!
//! With no command open (the editor window, a test fixture, a worker
//! thread) [`about_to_write`] does nothing.
//!
//! [`write_atomic`]: crate::project::write_atomic

use super::*;
use std::cell::RefCell;

/// Folders and files of the project folder that are not project data: a
/// command that writes only these has changed nothing a Restore should
/// take back, and they are never part of a save.
///
/// - `history/`: the saves themselves.
/// - `reports/`: what the report commands write out (CSV, HTML, text).
/// - `.civil-live/`: the live channel between the plugin and the editor
///   window (the section cut, the corridor region being dragged).
/// - `working.json`: which alignment the user last worked on.
/// - `rme/civil-ocs-estimate.json`, `rme/previous-export.json`: the
///   estimate exported for RoadMeasure and the copy of the export before.
pub fn is_project_data(rel: &str) -> bool {
    let first = rel.split('/').next().unwrap_or_default();
    if matches!(first, HISTORY_DIR | "reports" | crate::section_live::LIVE_DIR) {
        return false;
    }
    if rel == "working.json" || rel.ends_with(".tmp") || rel.ends_with(".part") {
        return false;
    }
    let rme = |file: &str| rel == format!("{}/{file}", crate::rme::FOLDER);
    !(rme(crate::rme::FILE) || rme(crate::rme::PREVIOUS_FILE))
}

/// The command being run on this thread.
struct Open {
    /// The project folder.
    dir: PathBuf,
    /// The id the command's own save would take, and the folder its copies
    /// are kept in until the command ends. Made at the first copy.
    staging: Option<(String, PathBuf)>,
    /// Whether `history/` existed before the staging folder was made.
    history_existed: bool,
    /// The files named so far, as they were before the command.
    kept: Vec<SaveFile>,
    /// Files a save of the command's own recorded (`apply_*`), in lower
    /// case: that save holds them as they were, so they are not kept twice.
    covered: Vec<String>,
    /// The ids of those saves, oldest first.
    own_saves: Vec<String>,
}

thread_local! {
    static COMMAND: RefCell<Option<Open>> = const { RefCell::new(None) };
}

/// Open a command on project folder `dir`: from here to [`end`], the files
/// this thread changes in it are kept for one save. A command left open (a
/// panic before its `end`) is dropped with its copies.
pub fn begin(dir: &Path) {
    let old = COMMAND.with(|c| c.borrow_mut().replace(Open { dir: dir.to_path_buf(), staging: None, history_existed: true, kept: Vec::new(), covered: Vec::new(), own_saves: Vec::new() }));
    if let Some(old) = old {
        old.discard();
    }
}

/// Close the command [`begin`] opened. The project files it changed that no
/// save of its own recorded become one save labelled `label`, marked
/// `drawn` (a command redraws what it changes); when the command made a
/// save of its own they are added to that save instead, so the command
/// stays one line of the Restore list. `None` when there is nothing to
/// record: no command open, or no file changed.
pub fn end(label: &str) -> Option<SaveManifest> {
    let open = COMMAND.with(|c| c.borrow_mut().take())?;
    let p = Project { name: String::new(), dir: open.dir.clone() };
    let (id, staging) = open.staging.clone()?;
    let changed: Vec<SaveFile> = open.kept.iter().filter(|f| open.changed(&staging, f)).cloned().collect();
    if changed.is_empty() {
        open.discard();
        return None;
    }
    let history = p.dir.join(HISTORY_DIR);
    // A save of the command's own: its line takes the other files too.
    for own in open.own_saves.iter().rev() {
        let Ok((dir, mut save)) = load_save(&p, own) else { continue };
        let mut added = true;
        for f in &changed {
            if f.existed {
                let to = dir.join(FILES_DIR).join(Path::new(&f.path));
                added &= to.parent().is_none_or(|d| std::fs::create_dir_all(d).is_ok()) && std::fs::copy(staging.join(FILES_DIR).join(Path::new(&f.path)), &to).is_ok();
            }
            // The command's copy is the older one: it was taken before
            // the command's first write.
            save.files.retain(|s| !s.path.eq_ignore_ascii_case(&f.path));
            save.files.push(f.clone());
        }
        if added && write_json(&dir.join(MANIFEST_FILE), &save).is_ok() {
            open.discard();
            return Some(save);
        }
    }
    let save = SaveManifest {
        id: id.clone(),
        time: now_rfc3339(),
        label: if label.trim().is_empty() { "Save".into() } else { label.trim().into() },
        alignments: Vec::new(),
        files: changed,
        deleted: Vec::new(),
        renamed: Vec::new(),
        view_alignments: Vec::new(),
        surfaces: Vec::new(),
        corridors: Vec::new(),
        networks: Vec::new(),
        drawn: true,
    };
    if write_json(&staging.join(MANIFEST_FILE), &save).is_err() || std::fs::rename(&staging, history.join(&id)).is_err() {
        open.discard();
        return None;
    }
    mark_finished(&p, &id);
    prune(&p);
    Some(save)
}

/// Run `f` as one command on project folder `dir`: [`begin`], `f`, then
/// [`end`] with `label`. For the steps of a command that run outside the
/// dispatcher (a click, a dialog's answer). When a command is already
/// open on this thread, `f` runs inside it and its writes join that
/// command's save.
pub fn scoped<T>(dir: &Path, label: &str, f: impl FnOnce() -> T) -> T {
    if COMMAND.with(|c| c.try_borrow().map_or(true, |c| c.is_some())) {
        return f();
    }
    begin(dir);
    let out = f();
    end(label);
    out
}

/// Tell the open command that `path` is about to be written, moved or
/// removed: the first time, the file is copied aside as it is now. A
/// folder names every file in it. Paths outside the project, files that
/// are not project data and files a save of the command's own holds are
/// passed over, and so is every path while no command is open. An error
/// means the copy could not be made: the caller must not write, as a save
/// that cannot be restored is refused before it changes the project.
pub fn about_to_write(path: &Path) -> Result<(), String> {
    COMMAND.with(|c| match c.try_borrow_mut() {
        Ok(mut c) => c.as_mut().map_or(Ok(()), |open| open.keep(path)),
        Err(_) => Ok(()),
    })
}

/// Called when a save was recorded: an open command on the same project
/// leaves the save's files to it.
pub(super) fn note_recorded(p: &Project, save: &SaveManifest) {
    COMMAND.with(|c| {
        if let Ok(mut c) = c.try_borrow_mut() {
            if let Some(open) = c.as_mut().filter(|o| o.dir == p.dir) {
                open.covered.extend(save.files.iter().map(|f| f.path.to_lowercase()));
                open.own_saves.push(save.id.clone());
            }
        }
    });
}

fn io_error(e: String) -> std::io::Error {
    std::io::Error::other(e)
}

/// `std::fs::write`, with the file kept for the open command's save. For
/// the few writers that do not go through
/// [`write_atomic`](crate::project::write_atomic) (a text table, an
/// image); what they write under `reports/` is passed over like any other
/// file that is not project data.
pub fn write(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> std::io::Result<()> {
    about_to_write(path.as_ref()).map_err(io_error)?;
    std::fs::write(path, contents)
}

/// `std::fs::remove_file`, with the file kept for the open command's save.
pub fn remove_file(path: impl AsRef<Path>) -> std::io::Result<()> {
    about_to_write(path.as_ref()).map_err(io_error)?;
    std::fs::remove_file(path)
}

/// `std::fs::remove_dir_all`, with the folder's files kept for the open
/// command's save.
pub fn remove_dir_all(path: impl AsRef<Path>) -> std::io::Result<()> {
    about_to_write(path.as_ref()).map_err(io_error)?;
    std::fs::remove_dir_all(path)
}

/// `std::fs::rename` of a file or a folder, with both ends kept for the
/// open command's save: the files that move away, and what they replace
/// (or that nothing was there).
pub fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> std::io::Result<()> {
    let (from, to) = (from.as_ref(), to.as_ref());
    about_to_write(from).map_err(io_error)?;
    if from.is_dir() {
        let mut files = Vec::new();
        files_under(from, &mut files);
        for f in files {
            if let Ok(rel) = f.strip_prefix(from) {
                about_to_write(&to.join(rel)).map_err(io_error)?;
            }
        }
    } else {
        about_to_write(to).map_err(io_error)?;
    }
    std::fs::rename(from, to)
}

/// Every file under `dir`, at any depth.
fn files_under(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = e.path();
        if path.is_dir() {
            files_under(&path, out);
        } else {
            out.push(path);
        }
    }
}

impl Open {
    fn keep(&mut self, path: &Path) -> Result<(), String> {
        let Ok(rel) = path.strip_prefix(&self.dir) else { return Ok(()) };
        let mut parts = Vec::new();
        for component in rel.components() {
            match component {
                std::path::Component::Normal(name) => parts.push(name.to_string_lossy().into_owned()),
                _ => return Ok(()),
            }
        }
        let rel = parts.join("/");
        if rel.is_empty() || !is_project_data(&rel) {
            return Ok(());
        }
        if path.is_dir() {
            let mut files = Vec::new();
            files_under(path, &mut files);
            return files.iter().try_for_each(|f| self.keep(f));
        }
        let lower = rel.to_lowercase();
        if self.covered.contains(&lower) || self.kept.iter().any(|f| f.path == rel) {
            return Ok(());
        }
        let existed = path.is_file();
        let staging = self.staging()?;
        if existed {
            let to = staging.join(FILES_DIR).join(Path::new(&rel));
            if let Some(d) = to.parent() {
                std::fs::create_dir_all(d).map_err(|e| format!("Cannot create {}: {e}", d.display()))?;
            }
            std::fs::copy(path, &to).map_err(|e| format!("Cannot copy {} into the history: {e}", path.display()))?;
        }
        self.kept.push(SaveFile { path: rel, existed });
        Ok(())
    }

    /// The folder the command's copies go to, made on first use.
    fn staging(&mut self) -> Result<PathBuf, String> {
        if let Some((_, dir)) = &self.staging {
            return Ok(dir.clone());
        }
        let history = self.dir.join(HISTORY_DIR);
        self.history_existed = history.exists();
        std::fs::create_dir_all(&history).map_err(|e| format!("Cannot create {}: {e}", history.display()))?;
        let id = new_id(&history);
        let dir = history.join(format!(".staging-{id}"));
        std::fs::create_dir_all(dir.join(FILES_DIR)).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        self.staging = Some((id, dir.clone()));
        Ok(dir)
    }

    /// Whether `f` is now other than the copy kept of it.
    fn changed(&self, staging: &Path, f: &SaveFile) -> bool {
        let now = self.dir.join(Path::new(&f.path));
        if !f.existed {
            return now.is_file();
        }
        match (std::fs::read(&now), std::fs::read(staging.join(FILES_DIR).join(Path::new(&f.path)))) {
            (Ok(now), Ok(before)) => now != before,
            _ => true,
        }
    }

    /// Drop the copies; nothing was recorded.
    fn discard(self) {
        if let Some((_, staging)) = &self.staging {
            abandon(staging, &self.dir.join(HISTORY_DIR), self.history_existed);
        }
    }
}
