// SPDX-License-Identifier: LGPL-2.1-or-later
//! Version history for saves: every save keeps the project files it is about
//! to change, so a later Restore can put them back.
//!
//! ```text
//! <project>/history/<id>/manifest.json
//! <project>/history/<id>/files/<project-relative path>
//! ```
//!
//! [`apply`] and [`apply_profile`] wrap [`save_review::apply`] and
//! [`save_review::apply_profile`]. Before the first write they copy every
//! file the save may change into a new history entry, then write the
//! manifest (time, label, the alignments it touches, each file with whether
//! it existed, and whether the command redrew the drawing itself). A file
//! the save will create is recorded as absent, so Restore removes it. A copy
//! that fails stops the save before any project file is written; a save that
//! fails after its copies were made keeps its entry, so the half-written
//! result can still be restored. [`apply_delete`] records the files it is
//! about to move to `align/deleted/` the same way, and marks the alignment
//! in the manifest's `deleted` list so a watcher erases its drawing
//! entities; Restore puts it back like any other save.
//!
//! The save review lists every file the save can write: the edited
//! alignment and the offsets rebuilt with it, the ground profiles
//! re-sampled, and the offset and superimposed profiles that follow. The
//! history entry is the same set; a profile that turns out not to need
//! rewriting is still recorded, and Restore writes it back byte for byte.
//!
//! The entry is renamed into place before the project files are written, so
//! a watcher can see it while the save is still running. When the writes are
//! over (or failed, since a failure may still have changed files) the engine
//! writes a marker into the entry; [`finished`] tells a watcher when it is
//! safe to read the files back.
//!
//! [`preview_restore`] lists what putting a save back would change without
//! writing. [`restore`] records itself as a save first (its files are the
//! ones it is about to change, with their current contents), then puts the
//! old files back, so restoring the restore is an undo.
//!
//! Each alignment keeps its last [`KEEP`] saves. A save that touches several
//! alignments counts for each and is kept while any of them still has it in
//! its last 20.
//!
//! History lives only in the project folder, never in the drawing, and the
//! project's other readers look in `align/`, `profile/`, `surface/` and the
//! like, so they never see it. [`saves`] ignores non-entry files and the
//! `.staging-` folder a save is built in.

pub mod command;
pub use command::{about_to_write, remove_dir_all, remove_file, rename, write};

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::alignment::AlignmentData;
use crate::names::file_stem;
use crate::profile::ProfileData;
use crate::project::Project;
use crate::save_review::{self, ProfileSaveApplied, ProfileSaveReview, SaveApplied, SaveReview};

/// How many saves each alignment keeps.
pub const KEEP: usize = 20;

const HISTORY_DIR: &str = "history";
const MANIFEST_FILE: &str = "manifest.json";
const FILES_DIR: &str = "files";
/// Marker file in an entry's folder, written when the save's project writes
/// have finished (successfully or not). A watcher waits for it before reading
/// the files back.
pub const DONE_FILE: &str = "done";

/// One file a save may change, as recorded in its manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveFile {
    /// Project-relative path, with `/` separators.
    pub path: String,
    /// Whether the file existed before the save. A file that didn't is
    /// removed when the save is restored.
    pub existed: bool,
}

/// A recorded save.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveManifest {
    /// The entry's folder name under `<project>/history/`.
    pub id: String,
    /// Time of the save, UTC in RFC 3339 (`2026-11-02T23:04:51Z`).
    pub time: String,
    /// The short label the caller gave.
    pub label: String,
    /// Every alignment the save touched, in the order found.
    pub alignments: Vec<String>,
    /// The files the save may change.
    pub files: Vec<SaveFile>,
    /// Alignments the save removed from the project, their files moved to
    /// `align/deleted/`: a version-history watcher erases their drawing
    /// entities. Empty for a save that changed alignments.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deleted: Vec<String>,
    /// Alignments the save renamed, `[old, new]`: a version-history watcher
    /// moves their drawing to the new name. A Restore of a rename records
    /// the pairs the other way round.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub renamed: Vec<[String; 2]>,
    /// Alignments whose drawn profile views the save changes without writing
    /// a profile file of theirs: the views of other alignments that marked a
    /// deleted profile where they cross. A watcher redraws these views too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub view_alignments: Vec<String>,
    /// Surfaces whose drawing changed: a deleted surface (gone from the
    /// project) has its tagged entities erased, and one a Restore wrote back
    /// is drawn again. Empty for a save that changed no surface drawing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub surfaces: Vec<String>,
    /// Corridors whose drawing changed (see `surfaces`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub corridors: Vec<String>,
    /// Pipe networks the save wrote (U4's Utilities window): a
    /// version-history watcher redraws their plan and 3D drawing, reruns
    /// the saved conflict check and redraws the section views; their
    /// profile views come in through `view_alignments`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub networks: Vec<String>,
    /// True when the command that made the save redrew the drawing itself
    /// (a plugin command): a version-history watcher then only marks the
    /// save seen, since the command's redraw is already the drawing's state.
    #[serde(default)]
    pub drawn: bool,
}

/// A save and what it did.
#[derive(Debug)]
pub struct Recorded<T> {
    pub save: SaveManifest,
    pub applied: T,
}

/// What a save that writes an alignment and a design profile did. Both
/// parts share the one history entry in [`Recorded::save`], so Restore puts
/// the whole save back.
#[derive(Debug)]
pub struct BothApplied {
    /// The alignment part, when the save wrote one.
    pub alignment: Option<SaveApplied>,
    /// The profile part, when the save wrote one.
    pub profile: Option<ProfileSaveApplied>,
}

/// One file a Restore changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreChange {
    pub path: String,
    pub action: RestoreAction,
}

/// What restoring does to a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RestoreAction {
    /// Put the saved copy back (the file may be missing now).
    Write,
    /// The file didn't exist when the save was made: remove it.
    Remove,
}

/// What [`preview_restore`] would change, in the save's file order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePreview {
    /// The save being restored.
    pub save: SaveManifest,
    pub changes: Vec<RestoreChange>,
}

/// What [`restore`] did.
#[derive(Debug)]
pub struct RestoreApplied {
    /// The save Restore itself recorded (restoring it undoes the restore).
    pub save: SaveManifest,
    /// The save put back.
    pub restored: SaveManifest,
    pub changes: Vec<RestoreChange>,
    /// The library assembly the save had renamed, and whether its old name
    /// is back ([`note_library_rename`]); `None` for any other save.
    pub library: Option<LibraryRestored>,
}

/// A library assembly a save renamed with the project's copy: the file
/// `<folder>/<old>.json` became `<folder>/<new>.json`. The library is not
/// in the project folder, so the entry keeps this note instead of a copy
/// (`library-rename.json`), and [`restore`] renames the file back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryRename {
    /// The library's assemblies folder.
    pub folder: PathBuf,
    pub old: String,
    pub new: String,
}

/// What a Restore did with the library assembly its save had renamed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryRestored {
    /// The name the library assembly had when the Restore started.
    pub from: String,
    /// The name the Restore gives back.
    pub to: String,
    /// Why the library file keeps `from`; `None` when it is `to` again.
    pub problem: Option<String>,
}

impl LibraryRestored {
    /// One sentence for the user: the name is back, or why it is not.
    pub fn sentence(&self) -> String {
        match &self.problem {
            None => format!("The library's assembly '{}' is '{}' again.", self.from, self.to),
            Some(why) => format!("The library's assembly keeps the name '{}': {why}. Rename it in the Assembly Composer if you want '{}' back there too.", self.from, self.to),
        }
    }
}

const LIBRARY_RENAME_FILE: &str = "library-rename.json";

/// Note on save `id` (an assembly rename, [`apply_rename_assembly`]) that
/// the library's assembly was renamed with it, so a Restore of the save
/// renames the library file back too.
pub fn note_library_rename(p: &Project, id: &str, rename: &LibraryRename) -> Result<(), String> {
    let (dir, _) = load_save(p, id)?;
    write_json(&dir.join(LIBRARY_RENAME_FILE), rename)
}

/// The library rename noted on save `id`, if any.
pub fn library_rename(p: &Project, id: &str) -> Option<LibraryRename> {
    let (dir, _) = load_save(p, id).ok()?;
    serde_json::from_str(&std::fs::read_to_string(dir.join(LIBRARY_RENAME_FILE)).ok()?).ok()
}

/// Rename the library assembly `rename` names back: `<new>.json` becomes
/// `<old>.json` with its `name` old again, whatever else it holds now
/// (edits saved since the rename stay). Left alone, with why, when the
/// library no longer has it under the new name or already has another
/// assembly under the old one.
fn undo_library_rename(rename: &LibraryRename) -> LibraryRestored {
    let (from, to) = (rename.folder.join(format!("{}.json", rename.new)), rename.folder.join(format!("{}.json", rename.old)));
    let same = matches!((std::fs::canonicalize(&from), std::fs::canonicalize(&to)), (Ok(a), Ok(b)) if a == b);
    let done = (|| -> Result<(), String> {
        if !from.is_file() {
            return Err(format!("the library has no file {} any more", from.display()));
        }
        if to.exists() && !same {
            return Err(format!("the library already has another assembly in {}", to.display()));
        }
        let text = std::fs::read_to_string(&from).map_err(|e| format!("cannot read {}: {e}", from.display()))?;
        let mut value: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("{} is not an assembly file ({e})", from.display()))?;
        match value.as_object_mut() {
            Some(map) => _ = map.insert("name".into(), serde_json::Value::String(rename.old.clone())),
            None => return Err(format!("{} is not an assembly file", from.display())),
        }
        let text = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?;
        if same {
            // One file on a disk that ignores case: it takes the old spelling.
            std::fs::rename(&from, &to).map_err(|e| format!("cannot rename {}: {e}", from.display()))?;
            crate::project::write_atomic(&to, text)
        } else {
            crate::project::write_atomic(&to, text)?;
            std::fs::remove_file(&from).map_err(|e| format!("'{}' is written, but {} could not be removed: {e}", rename.old, from.display()))
        }
    })();
    LibraryRestored { from: rename.new.clone(), to: rename.old.clone(), problem: done.err() }
}

/// Save an alignment through [`save_review::apply`], recording the files it
/// may change first. See the module documentation.
pub fn apply(
    p: &Project,
    name: &str,
    new: &AlignmentData,
    label: &str,
) -> Result<Recorded<SaveApplied>, String> {
    apply_with(p, name, new, label, false, &[])
}

/// [`apply`], for a command that redraws the saved alignment itself (a
/// plugin command): the manifest marks the save `drawn`, so the
/// version-history watcher only marks it seen instead of redrawing the
/// drawing again, a moment later, in a second undo group.
pub fn apply_drawn(
    p: &Project,
    name: &str,
    new: &AlignmentData,
    label: &str,
) -> Result<Recorded<SaveApplied>, String> {
    apply_with(p, name, new, label, true, &[])
}

/// [`apply_drawn`], for a command that also changes the stored data of the
/// alignments that follow `name` before the save rebuilds them: reversing an
/// alignment flips its offsets' side, and restationing it moves their link
/// stations. `adjust` is written after the history entry has copied the
/// files as they were (so Restore puts the originals back) and before
/// [`save_review::apply`] (so the offsets are rebuilt from the new links and
/// their existing-ground profiles are sampled on the new ground, rather than
/// at the place the old link names on the new stationing).
pub fn apply_drawn_adjusting(
    p: &Project,
    name: &str,
    new: &AlignmentData,
    label: &str,
    adjust: &[AlignmentData],
) -> Result<Recorded<SaveApplied>, String> {
    apply_with(p, name, new, label, true, adjust)
}

fn apply_with(
    p: &Project,
    name: &str,
    new: &AlignmentData,
    label: &str,
    drawn: bool,
    adjust: &[AlignmentData],
) -> Result<Recorded<SaveApplied>, String> {
    // The review lists every write the save can make, and writes nothing.
    let review = SaveReview::build(p, name, new)?;
    let stored = stored_name(p, name);

    let mut files = Vec::new();
    files.push(p.alignment_path(&stored));
    for n in &review.offset_alignments {
        files.push(p.alignment_path(n));
    }
    // An adjusted follower the rebuild would not reach (a broken link) is
    // changed all the same, so its file is in the entry too.
    for a in adjust {
        files.push(p.alignment_path(a.name.as_deref().unwrap_or_default()));
    }
    // The alignment's PI table is derived from it; a caller that rewrites it
    // after this save (the PI tools and a settled grip drag do) leaves it in
    // the entry, so Restore puts the alignment and its table back in step.
    let pi_table = p.pi_table_path(&stored);
    if pi_table.exists() {
        files.push(pi_table);
    }
    // The offsets that follow are rebuilt with it, and their own tables (if
    // any) are rewritten in step after the save, for the same reason.
    for n in &review.offset_alignments {
        let table = p.pi_table_path(n);
        if table.exists() {
            files.push(table);
        }
    }
    for q in &review.resample {
        files.push(profile_path(p, &q.alignment, &q.name));
    }
    for q in &review.offset_profiles {
        files.push(profile_path(p, &q.alignment, &q.name));
    }
    for q in &review.superimposed {
        files.push(profile_path(p, &q.alignment, &q.name));
    }

    let mut alignments = vec![stored];
    alignments.extend(review.offset_alignments.iter().cloned());
    for a in adjust {
        alignments.push(a.name.clone().unwrap_or_default());
    }
    alignments.extend(review.resample.iter().map(|q| q.alignment.clone()));
    alignments.extend(review.offset_profiles.iter().map(|q| q.alignment.clone()));
    alignments.extend(review.superimposed.iter().map(|q| q.alignment.clone()));

    let save = record(p, &files, &alignments, label, drawn, &[], &[])?;
    for a in adjust {
        if let Err(e) = p.save_alignment(a) {
            mark_finished(p, &save.id);
            prune(p);
            return Err(e);
        }
    }
    let applied = save_review::apply(p, name, new);
    mark_finished(p, &save.id);
    let applied = applied?;
    prune(p);
    Ok(Recorded { save, applied })
}

/// Save a design profile through [`save_review::apply_profile`], recording
/// the files it may change first. See the module documentation.
pub fn apply_profile(
    p: &Project,
    pr: &ProfileData,
    label: &str,
) -> Result<Recorded<ProfileSaveApplied>, String> {
    // The review lists every write the save can make, and writes nothing.
    let review = ProfileSaveReview::build(p, pr)?;
    let alignment = stored_alignment_name(p, &pr.alignment)
        .ok_or_else(|| format!("The alignment '{}' is not in the project", pr.alignment))?;
    let name = p.profile_name(&alignment, &pr.name);

    let mut files = vec![profile_path(p, &alignment, &name)];
    for q in &review.offset_profiles {
        files.push(profile_path(p, &q.alignment, &q.name));
    }
    for q in &review.superimposed {
        files.push(profile_path(p, &q.alignment, &q.name));
    }

    let mut alignments = vec![alignment];
    alignments.extend(review.offset_profiles.iter().map(|q| q.alignment.clone()));
    alignments.extend(review.superimposed.iter().map(|q| q.alignment.clone()));

    let save = record(p, &files, &alignments, label, false, &[], &[])?;
    let applied = save_review::apply_profile(p, pr);
    mark_finished(p, &save.id);
    let applied = applied?;
    prune(p);
    Ok(Recorded { save, applied })
}

/// What [`apply_delete`] did.
#[derive(Debug)]
pub struct DeleteApplied {
    /// The deleted alignment's name, as stored.
    pub name: String,
    /// The folder its files went to (`align/deleted/`).
    pub bin: PathBuf,
    /// The offsets that stopped following it.
    pub unlinked: Vec<String>,
}

/// Delete alignment `name`, recording the delete as a version-history save
/// first: every file it moves is copied into the entry, so Restore puts the
/// alignment back, and a version-history watcher erases its drawing
/// entities. Offsets that followed it keep their geometry and stop
/// following, as `RD_ALIGNDELETE` does. Reading and drawing stay with the
/// caller; this writes the project only.
pub fn apply_delete(p: &Project, name: &str, label: &str) -> Result<Recorded<DeleteApplied>, String> {
    let data = p.alignment_stored(name)?;
    let stored = data.name.clone().unwrap_or_else(|| name.to_owned());
    // The offsets that stop following it: their files are rewritten, so the
    // entry keeps them too.
    let children: Vec<AlignmentData> = p
        .alignments()
        .into_iter()
        .filter(|a| a.offset_of.as_ref().is_some_and(|l| l.parent.eq_ignore_ascii_case(&stored)))
        .collect();
    let mut files = p.alignment_files(&stored);
    let mut alignments = vec![stored.clone()];
    for child in &children {
        if let Some(n) = &child.name {
            files.push(p.alignment_path(n));
            alignments.push(n.clone());
        }
    }
    let save = record(p, &files, &alignments, label, false, std::slice::from_ref(&stored), &[])?;
    let mut failure = None;
    let bin = match p.delete_alignment(&stored) {
        Ok(bin) => Some(bin),
        Err(e) => {
            failure = Some(e);
            None
        }
    };
    let mut unlinked = Vec::new();
    if bin.is_some() {
        for mut child in p.alignments() {
            if child.offset_of.as_ref().is_some_and(|l| l.parent.eq_ignore_ascii_case(&stored)) {
                child.kind = Some(child.kind());
                child.offset_of = None;
                match p.save_alignment(&child) {
                    Ok(_) => unlinked.push(child.name.unwrap_or_default()),
                    Err(e) => {
                        failure = Some(e);
                        break;
                    }
                }
            }
        }
    }
    // A failed write may still have changed files, as a save's does: the
    // entry is finished either way, so the watcher can catch up.
    mark_finished(p, &save.id);
    prune(p);
    match (failure, bin) {
        (Some(e), _) => Err(e),
        (None, Some(bin)) => Ok(Recorded { save, applied: DeleteApplied { name: stored, bin, unlinked } }),
        (None, None) => unreachable!("a delete with no failure has its folder"),
    }
}

/// What [`apply_surface_delete`] did.
#[derive(Debug)]
pub struct SurfaceDeleteApplied {
    /// The deleted surface's name, as stored.
    pub name: String,
    /// The folder its files went to (`surface/deleted/`).
    pub bin: PathBuf,
}

/// Delete surface `name`, recording the delete as a version-history save
/// first: the surface and its labels are copied into the entry, so Restore
/// puts both back, and a version-history watcher erases its drawing
/// entities. Refused while something the project rebuilds from it uses it
/// (a corridor targeting it, a grading, a volume surface, a surface profile,
/// or the grading the surface itself belongs to). Reading and drawing stay
/// with the caller; this writes the project only.
pub fn apply_surface_delete(p: &Project, name: &str, label: &str) -> Result<Recorded<SurfaceDeleteApplied>, String> {
    let Recorded { save, mut applied } = apply_surface_deletes(p, &[name.to_owned()], label)?;
    Ok(Recorded { save, applied: applied.remove(0) })
}

/// [`apply_surface_delete`] for several surfaces in one version-history
/// save, so the watcher erases them in one undo group and one Restore puts
/// them all back. Every surface is found and its blockers read before
/// anything is recorded: one unknown or blocked surface refuses them all,
/// the message naming every blocker. A failed move stops the run; the
/// entry is finished either way.
pub fn apply_surface_deletes(p: &Project, names: &[String], label: &str) -> Result<Recorded<Vec<SurfaceDeleteApplied>>, String> {
    let mut stored: Vec<String> = Vec::new();
    for name in names {
        let s = p.surface_stored(name)?.name;
        if !stored.contains(&s) {
            stored.push(s);
        }
    }
    // A data reference refuses the lot before anything moves; found only
    // in the moves below, the surfaces before it were already gone.
    for s in &stored {
        p.refuse_referenced(crate::datarefs::RefKind::Surface, None, s).map_err(|e| format!("{e}; nothing was deleted."))?;
    }
    let blocked: Vec<String> = stored
        .iter()
        .filter_map(|s| {
            let deps = p.surface_dependents(s);
            deps.is_blocked().then(|| format!("Surface '{s}' is used by {}", deps.blockers().join(", ")))
        })
        .collect();
    if !blocked.is_empty() {
        return Err(format!("{}; change those first.", blocked.join("; ")));
    }
    let files: Vec<PathBuf> = stored.iter().flat_map(|s| p.surface_files(s)).collect();
    let save = record_with(p, &files, &[], label, false, &[], &[], &[], &stored, &[])?;
    let mut applied = Vec::new();
    for s in stored {
        match p.delete_surface(&s) {
            Ok(bin) => applied.push(SurfaceDeleteApplied { name: s, bin }),
            Err(e) => {
                // The entry is finished even after a failed move, as a
                // failed save's is: the watcher can catch up.
                mark_finished(p, &save.id);
                prune(p);
                return Err(e);
            }
        }
    }
    mark_finished(p, &save.id);
    prune(p);
    Ok(Recorded { save, applied })
}

/// What [`apply_corridor_delete`] did.
#[derive(Debug)]
pub struct CorridorDeleteApplied {
    /// The deleted corridor's name, as stored.
    pub name: String,
    /// The folder its file went to (`corridor/deleted/`).
    pub bin: PathBuf,
}

/// Delete corridor `name`, recording the delete as a version-history save
/// first: the corridor file is copied into the entry, so Restore puts it
/// back, and a version-history watcher erases its drawing entities. Refused
/// while a corridor surface is built from it. Reading and drawing stay with
/// the caller; this writes the project only.
pub fn apply_corridor_delete(p: &Project, name: &str, label: &str) -> Result<Recorded<CorridorDeleteApplied>, String> {
    let Recorded { save, mut applied } = apply_corridor_deletes(p, &[name.to_owned()], label)?;
    Ok(Recorded { save, applied: applied.remove(0) })
}

/// [`apply_corridor_delete`] for several corridors in one version-history
/// save (see [`apply_surface_deletes`]): all are found and their blockers
/// read before anything is recorded, and any blocker refuses them all.
pub fn apply_corridor_deletes(p: &Project, names: &[String], label: &str) -> Result<Recorded<Vec<CorridorDeleteApplied>>, String> {
    let mut stored: Vec<String> = Vec::new();
    for name in names {
        let s = p.corridor_stored(name)?.name;
        if !stored.contains(&s) {
            stored.push(s);
        }
    }
    let blocked: Vec<String> = stored
        .iter()
        .filter_map(|s| {
            let deps = p.corridor_dependents(s);
            deps.is_blocked().then(|| format!("Corridor '{s}' is used by {}", deps.blockers().join(", ")))
        })
        .collect();
    if !blocked.is_empty() {
        return Err(format!("{}; change those first.", blocked.join("; ")));
    }
    // Each corridor's file and its edge lines: one Restore puts both back.
    let files: Vec<PathBuf> = stored.iter().flat_map(|s| corridor_files(p, s)).collect();
    let save = record_with(p, &files, &[], label, false, &[], &[], &[], &[], &stored)?;
    let mut applied = Vec::new();
    for s in stored {
        match p.delete_corridor(&s) {
            Ok(bin) => applied.push(CorridorDeleteApplied { name: s, bin }),
            Err(e) => {
                mark_finished(p, &save.id);
                prune(p);
                return Err(e);
            }
        }
    }
    mark_finished(p, &save.id);
    prune(p);
    Ok(Recorded { save, applied })
}

/// The files a save of corridor `stored` keeps a copy of: its own, and its
/// edge lines ([`crate::corridor_edge`]). The corridor's regions name the
/// edge lines they follow, so an entry holding one without the other would
/// restore regions that follow lines that are gone, or leave lines nothing
/// follows.
fn corridor_files(p: &Project, stored: &str) -> Vec<PathBuf> {
    vec![p.corridor_path(stored), crate::corridor_edge::path(&p.dir, stored)]
}

/// What [`apply_corridor_slots`] did.
#[derive(Debug)]
pub struct CorridorSlotsApplied {
    /// The corridor's name, as stored.
    pub name: String,
}

/// Save corridor `new` (an edit of its slot choices) as a version-history
/// save: the old file is copied into the entry first, so Restore puts it
/// back, and the corridor is marked out of date so a ticked one is rebuilt
/// like after an alignment save. The slot maps are checked first
/// ([`Project::check_corridor_slots`]); a refusal writes nothing. Only the
/// slot maps of `new` are taken: the stored corridor is otherwise kept.
pub fn apply_corridor_slots(p: &Project, new: &crate::corridor::CorridorData, label: &str) -> Result<Recorded<CorridorSlotsApplied>, String> {
    let mut data = p.corridor_stored(&new.name)?;
    if data.regions.len() != new.regions.len() {
        return Err(format!("Corridor '{}' changed its regions since it was opened; open it again", data.name));
    }
    data.slots = new.slots.clone();
    for (d, n) in data.regions.iter_mut().zip(&new.regions) {
        d.slots = n.slots.clone();
    }
    p.check_corridor_slots(&data).map_err(|e| e.to_string())?;
    let stored = data.name.clone();
    let files = corridor_files(p, &stored);
    let save = record_with(p, &files, &[], label, false, &[], &[], &[], &[], &[])?;
    let written = write_json(&files[0], &data);
    if written.is_ok() {
        let _ = crate::corridor_state::mark_out_of_date(&p.dir, &stored, "Slot lines were edited in the composer");
    }
    mark_finished(p, &save.id);
    written?;
    prune(p);
    Ok(Recorded { save, applied: CorridorSlotsApplied { name: stored } })
}

/// Save the Sections window's range and override edits of corridor
/// `picked.name` as a version-history save: the old file is copied into the
/// entry first, so Restore puts it back, and the corridor is marked out of
/// date (the drawing is not touched by the save itself).
///
/// `picked` is the corridor as the window read it. If the stored file says
/// anything else now (RD_CORRIDOR or the composer changed it while the
/// window was open), nothing is written and the error says to reopen. Only
/// the regions are taken from `regions`
/// ([`crate::corridor::CorridorData::store_regions`]); everything else is
/// kept as stored. The regions are checked as the build checks them
/// ([`crate::corridor::region_problems`], each assembly and its overrides
/// resolved, the slot maps); a refusal writes nothing.
pub fn apply_corridor_regions(
    p: &Project,
    picked: &crate::corridor::CorridorData,
    regions: Vec<crate::corridor::Region>,
    label: &str,
) -> Result<Recorded<CorridorSlotsApplied>, String> {
    apply_corridor_regions_with(p, picked, regions, None, label)
}

/// An edge grip's drag, or an edge line removed
/// ([`crate::corridor_edge`]), as one version-history save: `edited` is the
/// corridor as [`crate::corridor_edge::drag`] or
/// [`crate::corridor_edge::remove`] left it (its regions, and its assembly
/// and slots when it has none stored), `edges` its edge lines now. The
/// corridor's file and its edge lines are both copied into the entry first,
/// so one Restore puts both back. Checked and refused as
/// [`apply_corridor_regions`] is; `picked` is the corridor as it was read.
pub fn apply_corridor_edges(
    p: &Project,
    picked: &crate::corridor::CorridorData,
    edited: &crate::corridor::CorridorData,
    edges: &crate::corridor_edge::EdgeFile,
    label: &str,
) -> Result<Recorded<CorridorSlotsApplied>, String> {
    let a = crate::alignment::Alignment::new(&p.alignment_stored(&picked.alignment)?).map_err(|e| e.to_string())?;
    apply_corridor_regions_with(p, picked, edited.effective_regions(&a), Some((edited, edges)), label)
}

fn apply_corridor_regions_with(
    p: &Project,
    picked: &crate::corridor::CorridorData,
    regions: Vec<crate::corridor::Region>,
    edges: Option<(&crate::corridor::CorridorData, &crate::corridor_edge::EdgeFile)>,
    label: &str,
) -> Result<Recorded<CorridorSlotsApplied>, String> {
    let mut data = p.corridor_stored(&picked.name)?;
    let same = serde_json::to_value(&data).map_err(|e| e.to_string())? == serde_json::to_value(picked).map_err(|e| e.to_string())?;
    if !same {
        return Err(format!("Corridor '{}' was changed since this window read it (RD_CORRIDOR or the composer); nothing was written. Close the window and open it again.", data.name));
    }
    let a = crate::alignment::Alignment::new(&p.alignment_stored(&data.alignment)?).map_err(|e| e.to_string())?;
    if let Some((k, why)) = crate::corridor::region_problems(&a, &regions, data.frequency).into_iter().next() {
        let r = &regions[k];
        return Err(format!("Region {} to {}: {why}", crate::alignment::fmt_station(r.start), crate::alignment::fmt_station(r.end)));
    }
    for r in &regions {
        p.resolve_assembly_variant(&r.assembly, &r.overrides).map_err(|e| format!("Region {} to {} ('{}'): {e}", crate::alignment::fmt_station(r.start), crate::alignment::fmt_station(r.end), r.assembly))?;
    }
    match edges {
        // The edit's own regions: none stored when it has none again.
        Some((edited, _)) => {
            data.regions = edited.regions.clone();
            data.assembly = edited.assembly.clone();
            data.slots = edited.slots.clone();
        }
        None => data.store_regions(&a, regions),
    }
    p.check_corridor_slots(&data).map_err(|e| e.to_string())?;
    let stored = data.name.clone();
    // The edge lines are in every entry of the corridor, written here or
    // not: its regions name them, so Restore must put back the pair.
    let files = corridor_files(p, &stored);
    let save = record_with(p, &files, &[], label, false, &[], &[], &[], &[], &[])?;
    let mut written = write_json(&files[0], &data);
    if let (Ok(()), Some((_, file))) = (&written, edges) {
        // No edge lines left: no file.
        written = if file.edges.is_empty() {
            match std::fs::remove_file(&files[1]) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Cannot remove {}: {e}", files[1].display())),
                _ => Ok(()),
            }
        } else {
            files[1].parent().map_or(Ok(()), |d| std::fs::create_dir_all(d).map_err(|e| format!("Cannot create {}: {e}", d.display()))).and_then(|()| write_json(&files[1], file))
        };
    }
    if written.is_ok() {
        let why = if edges.is_some() { "An edge of the corridor was dragged" } else { "Regions or overrides were edited in the Section Viewer" };
        let _ = crate::corridor_state::mark_out_of_date(&p.dir, &stored, why);
    }
    mark_finished(p, &save.id);
    written?;
    prune(p);
    Ok(Recorded { save, applied: CorridorSlotsApplied { name: stored } })
}

/// The Corridor tab's edit of a corridor (Civil 3D's Corridor Properties,
/// Parameters tab): its baseline, its design profile, its daylight surface,
/// its default frequency and its regions.
#[derive(Debug, Clone, PartialEq)]
pub struct CorridorParameters {
    pub alignment: String,
    pub profile: String,
    pub surface: Option<String>,
    pub frequency: f64,
    /// Every region, as [`crate::corridor::CorridorData::effective_regions`]
    /// lists them, with each one's assembly, frequency, slot choices and
    /// overrides.
    pub regions: Vec<crate::corridor::Region>,
}

impl CorridorParameters {
    /// What the tab starts from: corridor `c` on its alignment `a`.
    pub fn of(c: &crate::corridor::CorridorData, a: &crate::alignment::Alignment) -> Self {
        Self { alignment: c.alignment.clone(), profile: c.profile.clone(), surface: c.surface.clone(), frequency: c.frequency, regions: c.effective_regions(a) }
    }

    /// `c` with these parameters put in: the baseline, profile, surface and
    /// frequency replaced and the regions stored
    /// ([`crate::corridor::CorridorData::store_regions`]) on alignment `a`,
    /// which must be the one these parameters name. Everything else of `c`
    /// is kept.
    pub fn put_into(&self, c: &crate::corridor::CorridorData, a: &crate::alignment::Alignment) -> crate::corridor::CorridorData {
        let mut data = c.clone();
        let moved = !data.alignment.eq_ignore_ascii_case(&self.alignment);
        data.alignment = self.alignment.clone();
        data.profile = self.profile.clone();
        data.surface = self.surface.clone();
        data.frequency = self.frequency;
        if moved {
            // The stored ends were stations of the old baseline.
            (data.start, data.end) = (None, None);
        }
        data.store_regions(a, self.regions.clone());
        data
    }
}

/// What is wrong with `edit` as the parameters of corridor `name` of project
/// `p`, as [`apply_corridor_parameters`] would refuse it: the first problem,
/// in the order the tab lists things (baseline, profile, surface, frequency,
/// regions, each region's assembly with its overrides, the slot choices).
/// Reads the project, writes nothing.
pub fn corridor_parameters_problem(p: &Project, name: &str, edit: &CorridorParameters) -> Option<String> {
    checked_parameters(p, name, edit).err()
}

/// `edit` checked against the project: its alignment, built.
fn checked_parameters(p: &Project, name: &str, edit: &CorridorParameters) -> Result<crate::alignment::Alignment, String> {
    use crate::alignment::fmt_station;
    if edit.alignment.trim().is_empty() {
        return Err("No baseline alignment is chosen".to_owned());
    }
    let a = crate::alignment::Alignment::new(&p.alignment_stored(&edit.alignment)?).map_err(|e| format!("Alignment '{}': {e}", edit.alignment))?;
    if edit.profile.trim().is_empty() {
        return Err(format!("No profile of '{}' is chosen", edit.alignment));
    }
    if !p.profiles(&edit.alignment).iter().any(|pr| pr.name.eq_ignore_ascii_case(&edit.profile)) {
        return Err(format!("Alignment '{}' has no profile '{}'", edit.alignment, edit.profile));
    }
    if let Some(s) = &edit.surface {
        if !p.surfaces().iter().any(|x| x.name.eq_ignore_ascii_case(s)) {
            return Err(format!("The project has no surface '{s}'"));
        }
    }
    if !(edit.frequency.is_finite() && edit.frequency > 0.0) {
        return Err("The frequency must be a positive number".to_owned());
    }
    if edit.regions.is_empty() {
        return Err("A corridor needs at least one region".to_owned());
    }
    if let Some((k, why)) = crate::corridor::region_problems(&a, &edit.regions, edit.frequency).into_iter().next() {
        let r = &edit.regions[k];
        return Err(format!("Region {} to {}: {why}", fmt_station(r.start), fmt_station(r.end)));
    }
    let region_text = |r: &crate::corridor::Region| format!("Region {} to {} ('{}')", fmt_station(r.start), fmt_station(r.end), r.assembly);
    for r in &edit.regions {
        let (_, uses) = p.resolve_assembly_variant(&r.assembly, &r.overrides).map_err(|e| format!("{}: {e}", region_text(r)))?;
        r.slots.validate(&uses).map_err(|e| format!("{}: {e}", region_text(r)))?;
    }
    let probe = crate::corridor::CorridorData {
        name: name.to_owned(),
        alignment: edit.alignment.clone(),
        profile: edit.profile.clone(),
        assembly: edit.regions[0].assembly.clone(),
        surface: edit.surface.clone(),
        start: None,
        end: None,
        frequency: edit.frequency,
        targets: Vec::new(),
        elevation_targets: Vec::new(),
        regions: edit.regions.clone(),
        slots: Default::default(),
        curve_frequency: None,
    };
    p.check_corridor_slots(&probe).map_err(|e| e.to_string())?;
    Ok(a)
}

/// Save the Corridor tab's edit of corridor `picked.name` as a
/// version-history save: the old file is copied into the entry first, so
/// Restore puts it back, and the corridor is marked out of date so a ticked
/// one is rebuilt (the drawing is not touched by the save itself).
///
/// `picked` is the corridor as the tab read it. If the stored file says
/// anything else now (RD_CORRIDOR or the Sections window changed it while
/// the tab had it open), nothing is written and the error says to reopen.
/// `edit` is checked first ([`corridor_parameters_problem`]): the baseline
/// and its profile, the surface, the frequency, the regions as the build
/// checks them, each assembly with its overrides, the slot choices. A
/// refusal writes nothing. Everything `edit` does not carry (the name, the
/// older fixed targets) is kept as stored.
pub fn apply_corridor_parameters(
    p: &Project,
    picked: &crate::corridor::CorridorData,
    edit: &CorridorParameters,
    label: &str,
) -> Result<Recorded<CorridorSlotsApplied>, String> {
    let data = p.corridor_stored(&picked.name)?;
    let same = serde_json::to_value(&data).map_err(|e| e.to_string())? == serde_json::to_value(picked).map_err(|e| e.to_string())?;
    if !same {
        return Err(format!("Corridor '{}' was changed since this window read it (RD_CORRIDOR or another window); nothing was written. Refresh and edit it again.", data.name));
    }
    let a = checked_parameters(p, &data.name, edit)?;
    let data = edit.put_into(&data, &a);
    let stored = data.name.clone();
    let files = corridor_files(p, &stored);
    let save = record_with(p, &files, &[], label, false, &[], &[], &[], &[], &[])?;
    let written = write_json(&files[0], &data);
    if written.is_ok() {
        let _ = crate::corridor_state::mark_out_of_date(&p.dir, &stored, "Its parameters were edited in the composer");
    }
    mark_finished(p, &save.id);
    written?;
    prune(p);
    Ok(Recorded { save, applied: CorridorSlotsApplied { name: stored } })
}

/// The composer's Update of assembly copy `name` from `library`, as a
/// version-history save: the copy, the subassembly copies it uses and the
/// project's codes are copied into the entry first, so Restore puts them
/// back; then [`Project::update_assembly_copy`] rewrites them and marks the
/// corridors that use the assembly out of date. The finished entry is what
/// the plugin's watcher sees, so a drawing that is open rebuilds the marked
/// corridors set to rebuild after a save, as after an alignment save. A
/// refused update writes nothing and leaves no entry.
pub fn apply_assembly_update(p: &Project, library: &std::path::Path, name: &str) -> Result<Recorded<crate::project_assemblies::UpdateReport>, String> {
    let files = p.assembly_copy_files(name);
    let save = record_with(p, &files, &[], &format!("Update assembly {name}"), false, &[], &[], &[], &[], &[])?;
    let report = p.update_assembly_copy(library, name).map_err(|e| e.to_string());
    // Finished even on failure, as the other saves are: the entry's
    // snapshot is what Restore needs if the copy was half written.
    mark_finished(p, &save.id);
    prune(p);
    Ok(Recorded { save, applied: report? })
}

/// The composer's Rename of the project's assembly `name` to `new` (U9), as
/// a version-history save: the copy and every project file that names the
/// assembly (corridors and their regions, edge lines, intersections, the
/// RME captures) are copied into the entry first, so Restore puts the old
/// name back everywhere (the composer notes the library file's own rename
/// on the save, [`note_library_rename`], and Restore renames that back
/// too); then [`Project::rename_assembly_copy`] renames the
/// copy, lets those files follow and marks the corridors that built with
/// it out of date. The finished entry is what the plugin's watcher sees,
/// as after [`apply_assembly_update`]. A refused rename (a taken name)
/// writes nothing and leaves no entry.
pub fn apply_rename_assembly(p: &Project, name: &str, new: &str) -> Result<Recorded<crate::project_assemblies::AssemblyRenamed>, String> {
    if let Some(problem) = p.assembly_rename_problem(name, new) {
        return Err(problem);
    }
    let files = p.rename_assembly_files(name, new);
    let save = record_with(p, &files, &[], &format!("Rename assembly {name} to {new}"), false, &[], &[], &[], &[], &[])?;
    let renamed = p.rename_assembly_copy(name, new).map_err(|e| e.to_string());
    // Finished even on failure: the snapshot is what Restore needs if the
    // rename stopped half way.
    mark_finished(p, &save.id);
    prune(p);
    Ok(Recorded { save, applied: renamed? })
}

/// What [`apply_super`] did.
#[derive(Debug)]
pub struct SuperApplied {
    /// The alignment's name, as stored.
    pub name: String,
    /// The file as it is now.
    pub file: crate::superelevation::SuperFile,
}

/// Save the superelevation window's work on `name` as a version-history save:
/// `super/<name>.json` is copied into the entry first (so Restore puts it
/// back, or removes it if there was none), written, and the corridors that use
/// the alignment are marked out of date, so ticked ones rebuild like after an
/// alignment save. The watcher redraws the alignment in an open drawing.
///
/// The window works on a copy read when it was opened: `picked` is that file
/// (`None` = there was none) and `picked_alignment` the alignment it was
/// computed from. If the file or the alignment is not the same now (the
/// separate commands RD_SUPEREDIT / RD_SUPERELEV / an alignment save can
/// change them while the window is open) nothing is written and the error
/// says to reopen, so a save never loses someone else's change. Only what
/// the window owns is taken from `new`: the settings, the balance switch, the
/// balance plan and the hand overrides (the window starts from the stored
/// ones, so untouched they are written back as they were). The rest stays as stored. A plan with any
/// choice switches the balance on (choices do nothing with it off). A file
/// that cannot be read is refused.
pub fn apply_super(
    p: &Project,
    name: &str,
    picked: Option<&crate::superelevation::SuperFile>,
    picked_alignment: &AlignmentData,
    new: &crate::superelevation::SuperFile,
    label: &str,
) -> Result<Recorded<SuperApplied>, String> {
    let data = p.alignment_stored(name)?;
    let stored = data.name.clone().unwrap_or_else(|| name.to_owned());
    let same_alignment = serde_json::to_value(&data).map_err(|e| e.to_string())? == serde_json::to_value(picked_alignment).map_err(|e| e.to_string())?;
    if !same_alignment {
        return Err(format!("Alignment '{stored}' changed since the window opened it; open it again, nothing was saved"));
    }
    let current = p.read_super_file(&stored)?;
    if current.as_ref() != picked {
        return Err(format!(
            "The superelevation of '{stored}' changed since the window opened it (RD_SUPERELEV or RD_SUPEREDIT wrote it); open it again, nothing was saved"
        ));
    }
    let mut merged = current.unwrap_or_default();
    merged.settings = new.settings.clone();
    merged.balance = new.balance || new.plan.choices() > 0;
    merged.plan = new.plan.clone();
    merged.overrides = new.overrides.clone();
    merged.formula = Some(crate::superelevation::SuperFormula::Method5);
    let path = p.super_path(&stored);
    let files = vec![path.clone()];
    let save = record_with(p, &files, std::slice::from_ref(&stored), label, false, &[], &[], &[], &[], &[])?;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let written = write_json(&path, &merged);
    if written.is_ok() {
        crate::save_review::mark_users_of_alignment(p, &stored, &format!("Superelevation of '{stored}' was saved from the superelevation window"));
    }
    mark_finished(p, &save.id);
    written?;
    prune(p);
    Ok(Recorded { save, applied: SuperApplied { name: stored, file: merged } })
}

/// One thing a restore can put back: its stored name and when its file was
/// moved to the deleted folder, UTC in RFC 3339.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeletedItem {
    pub name: String,
    pub time: String,
}

/// The surfaces a restore can put back (`surface/deleted/`), newest first.
/// The labels file beside each surface is an array, not an object with a
/// name, so it is not a second entry. A copy whose file the project has
/// again is left out: restoring a delete through the version history writes
/// the surface back but keeps the deleted copy, and offering that stale copy
/// would only say the name is taken.
pub fn deleted_surfaces(p: &Project) -> Vec<DeletedItem> {
    let bin = p.dir.join("surface").join("deleted");
    deleted_items(&bin).into_iter().filter(|item| !p.surface_path(&item.name).exists()).collect()
}

/// The corridors a restore can put back (`corridor/deleted/`), newest
/// first. A copy whose file the project has again is left out, as
/// [`deleted_surfaces`] leaves out a surface.
pub fn deleted_corridors(p: &Project) -> Vec<DeletedItem> {
    let bin = p.dir.join("corridor").join("deleted");
    deleted_items(&bin).into_iter().filter(|item| !p.corridor_path(&item.name).exists()).collect()
}

/// The readable JSON files in `dir` with a stored `name`, by that name and
/// their modification time (the delete stamps it, see
/// [`Project::delete_surface`]). A damaged file is skipped: there is nothing
/// to restore from it.
fn deleted_items(dir: &Path) -> Vec<DeletedItem> {
    let mut out: Vec<(DeletedItem, SystemTime)> = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
        let Some(name) = value.get("name").and_then(|n| n.as_str()) else { continue };
        let modified = entry.metadata().ok().and_then(|m| m.modified().ok()).unwrap_or(UNIX_EPOCH);
        let secs = modified.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        out.push((DeletedItem { name: name.to_owned(), time: rfc3339(secs) }, modified));
    }
    // By the file's full time, not the printed seconds, so two deletes in
    // the same second still sort newest first.
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.name.to_lowercase().cmp(&b.0.name.to_lowercase())));
    out.into_iter().map(|(item, _)| item).collect()
}

/// What [`apply_surface_restore`] did.
#[derive(Debug)]
pub struct SurfaceRestoreApplied {
    /// The restored surface's name, as stored.
    pub name: String,
    /// The folder its files came from (`surface/deleted/`).
    pub bin: PathBuf,
}

/// Put a deleted surface back, recording the restore as a version-history
/// save first: the files it writes are copied into the entry (as absent), so
/// a Restore of the restore removes them again, and the manifest names the
/// surface so a version-history watcher draws it. Refused when the project
/// has a surface of that name now. Reading and drawing stay with the caller.
pub fn apply_surface_restore(p: &Project, name: &str, label: &str) -> Result<Recorded<SurfaceRestoreApplied>, String> {
    // The stored copies, including one a name the project has now has made
    // unusable: that case says so below with a better reason than "no such
    // deleted surface" ([`deleted_surfaces`] leaves it out of the listing).
    let deleted = deleted_items(&p.dir.join("surface").join("deleted"));
    let names: Vec<&str> = deleted.iter().map(|d| d.name.as_str()).collect();
    let Some(i) = crate::names::find_named(&names, name) else {
        return Err(format!("No deleted surface named '{name}' in project '{}'.", p.name));
    };
    let stored = deleted[i].name.clone();
    if p.surface_stored(&stored).is_ok() {
        return Err(format!("There is already a surface named '{stored}'."));
    }
    // Another name can own the file (`A/B` and `A_B` share one): restoring
    // over it would destroy that surface. A stale labels file with no
    // labels in the bin is not in the way.
    let bin = p.dir.join("surface").join("deleted");
    let stem = crate::names::file_stem(&stored);
    let live = p.surface_path(&stored);
    let labels = (bin.join(format!("{stem}.labels.json")), p.surface_labels_path(&stored));
    if live.exists() || (labels.0.exists() && labels.1.exists()) {
        let f = if live.exists() { live } else { labels.1 };
        return Err(format!("Cannot restore surface '{stored}': {} is in use by another surface.", f.display()));
    }
    let files = p.surface_files(&stored);
    let save = record_with(p, &files, &[], label, false, &[], &[], &[], std::slice::from_ref(&stored), &[])?;
    let bin = match p.restore_surface(&stored) {
        Ok(bin) => bin,
        Err(e) => {
            // The entry is finished even after a failed move, as a failed
            // save's is: the watcher can catch up.
            mark_finished(p, &save.id);
            prune(p);
            return Err(e);
        }
    };
    mark_finished(p, &save.id);
    prune(p);
    Ok(Recorded { save, applied: SurfaceRestoreApplied { name: stored, bin } })
}

/// What [`apply_corridor_restore`] did.
#[derive(Debug)]
pub struct CorridorRestoreApplied {
    /// The restored corridor's name, as stored.
    pub name: String,
    /// The folder its file came from (`corridor/deleted/`).
    pub bin: PathBuf,
}

/// Put a deleted corridor back, recording the restore as a version-history
/// save first (see [`apply_surface_restore`]): the manifest names the
/// corridor, so a watcher rebuilds and draws it. Refused when the project
/// has a corridor of that name now.
pub fn apply_corridor_restore(p: &Project, name: &str, label: &str) -> Result<Recorded<CorridorRestoreApplied>, String> {
    // See [`apply_surface_restore`] on why this reads the stored copies.
    let deleted = deleted_items(&p.dir.join("corridor").join("deleted"));
    let names: Vec<&str> = deleted.iter().map(|d| d.name.as_str()).collect();
    let Some(i) = crate::names::find_named(&names, name) else {
        return Err(format!("No deleted corridor named '{name}' in project '{}'.", p.name));
    };
    let stored = deleted[i].name.clone();
    if p.corridor_stored(&stored).is_ok() {
        return Err(format!("There is already a corridor named '{stored}'."));
    }
    if p.corridor_path(&stored).exists() {
        return Err(format!("Cannot restore corridor '{stored}': {} is in use by another corridor.", p.corridor_path(&stored).display()));
    }
    let files = corridor_files(p, &stored);
    let save = record_with(p, &files, &[], label, false, &[], &[], &[], &[], std::slice::from_ref(&stored))?;
    let bin = match p.restore_corridor(&stored) {
        Ok(bin) => bin,
        Err(e) => {
            mark_finished(p, &save.id);
            prune(p);
            return Err(e);
        }
    };
    mark_finished(p, &save.id);
    prune(p);
    Ok(Recorded { save, applied: CorridorRestoreApplied { name: stored, bin } })
}

/// What [`apply_rename_alignment`] did.
#[derive(Debug)]
pub struct RenameApplied {
    /// The name the alignment had, as stored.
    pub old: String,
    /// The name it has now.
    pub new: String,
}

/// Why `name` can't name an alignment or a profile: it becomes file names.
fn check_new_name(what: &str, name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err(format!("Type a name for the {what}."));
    }
    if name != name.trim() || name.starts_with('.') || name.contains(['/', '\\', '=']) {
        let a = if what.starts_with('a') { "an" } else { "a" };
        return Err(format!("'{name}' can't be {a} {what} name: no leading '.', no '/', '\\' or '=', no spaces at the ends."));
    }
    Ok(())
}

/// Rename alignment `name` to `new`, recording the rename as a
/// version-history save first: every file it may write or remove is copied
/// into the entry, so Restore puts the old name back, and the manifest's
/// `renamed` pair tells a watcher to move the drawing to the new name. The
/// alignment, its profiles, sample lines, views, corridors and everything
/// else that names it follow ([`Project::rename_alignment`]). A name in use
/// by another alignment is refused with nothing written. Reading and
/// drawing stay with the caller.
pub fn apply_rename_alignment(p: &Project, name: &str, new: &str, label: &str) -> Result<Recorded<RenameApplied>, String> {
    check_new_name("alignment", new)?;
    let data = p.alignment_stored(name)?;
    let stored = data.name.clone().unwrap_or_else(|| name.to_owned());
    if !stored.eq_ignore_ascii_case(new) && p.alignment_stored(new).is_ok() {
        return Err(format!("There is already an alignment named '{new}'."));
    }
    if stored == new {
        return Err(format!("The alignment is already called '{new}'."));
    }
    let files = p.rename_alignment_files(&stored, new);
    let mut alignments = vec![stored.clone(), new.to_owned()];
    // The offsets that follow it are rewritten.
    alignments.extend(
        p.alignments()
            .into_iter()
            .filter(|a| a.offset_of.as_ref().is_some_and(|l| l.parent.eq_ignore_ascii_case(&stored)))
            .filter_map(|a| a.name),
    );
    let save = record(p, &files, &alignments, label, false, &[], &[[stored.clone(), new.to_owned()]])?;
    let applied = p.rename_alignment(&data, new);
    // A failed rename may still have changed files: finish the entry
    // either way, so a watcher can catch up and Restore can undo it.
    mark_finished(p, &save.id);
    applied?;
    prune(p);
    Ok(Recorded { save, applied: RenameApplied { old: stored, new: new.to_owned() } })
}

/// What [`apply_rename_profile`] did.
#[derive(Debug)]
pub struct RenameProfileApplied {
    /// The alignment the profile belongs to, as stored.
    pub alignment: String,
    pub old: String,
    pub new: String,
}

/// Rename profile `name` of `alignment` to `new` as a version-history save
/// (see [`apply_rename_alignment`]). The alignment is listed in the
/// manifest, and the profile files are in it, so a watcher redraws the
/// alignment's profile views.
pub fn apply_rename_profile(p: &Project, alignment: &str, name: &str, new: &str, label: &str) -> Result<Recorded<RenameProfileApplied>, String> {
    check_new_name("profile", new)?;
    let al = stored_alignment_name(p, alignment).ok_or_else(|| format!("The alignment '{alignment}' is not in the project"))?;
    let old = p.profile_name(&al, name);
    if !p.profiles(&al).iter().any(|q| q.name == old) {
        return Err(format!("No profile '{name}' on '{al}'."));
    }
    if old == new {
        return Err(format!("The profile is already called '{new}'."));
    }
    if !old.eq_ignore_ascii_case(new) && p.profiles(&al).iter().any(|q| q.name.eq_ignore_ascii_case(new)) {
        return Err(format!("There is already a profile named '{new}' on '{al}'."));
    }
    let files = p.rename_profile_files(&al, &old, new);
    let mut alignments = vec![al.clone()];
    // The views of other alignments that mark it, and the profiles
    // superimposed from it, are redrawn with their alignments.
    alignments.extend(
        p.profiles(&al)
            .iter()
            .filter(|q| q.offset_of.as_ref().is_some_and(|l| l.parent.eq_ignore_ascii_case(&old)))
            .map(|q| q.alignment.clone()),
    );
    let save = record(p, &files, &alignments, label, false, &[], &[])?;
    let applied = p.rename_profile(&al, &old, new);
    mark_finished(p, &save.id);
    applied?;
    prune(p);
    Ok(Recorded { save, applied: RenameProfileApplied { alignment: al, old, new: new.to_owned() } })
}

/// What [`apply_profile_delete`] did.
#[derive(Debug)]
pub struct ProfileDeleteApplied {
    /// The deleted profile's name, as stored.
    pub name: String,
    /// Its alignment's name, as stored.
    pub alignment: String,
    /// The folder its file went to (`profile/<alignment>/deleted/`).
    pub bin: PathBuf,
    /// The offset profiles that stopped following it.
    pub unlinked: Vec<String>,
}

/// Delete profile `name` of `alignment`, recording the delete as a
/// version-history save first: every file it moves or rewrites is copied
/// into the entry, so Restore puts the profile back, and a version-history
/// watcher redraws the profile views that showed it (including the views of
/// other alignments that marked it where they cross). Offset profiles that
/// followed it keep their elevations and stop following, as an alignment's
/// offsets do. A corridor that uses it refuses the delete. Reading and
/// drawing stay with the caller; this writes the project only.
pub fn apply_profile_delete(
    p: &Project,
    alignment: &str,
    name: &str,
    label: &str,
) -> Result<Recorded<ProfileDeleteApplied>, String> {
    let Recorded { save, mut applied } = apply_profile_deletes(p, &[(alignment.to_owned(), name.to_owned())], label)?;
    Ok(Recorded { save, applied: applied.remove(0) })
}

/// [`apply_profile_delete`] for several `(alignment, profile)` pairs in one
/// version-history save, so the watcher redraws the views in one undo group
/// and one Restore puts them all back. Every profile is found and the
/// corridors that use it read before anything is recorded: one unknown or
/// used profile refuses them all, the message naming every corridor. A
/// failed write stops the run; the entry is finished either way.
pub fn apply_profile_deletes(p: &Project, items: &[(String, String)], label: &str) -> Result<Recorded<Vec<ProfileDeleteApplied>>, String> {
    // (alignment, profile) as stored, in the order given, once each.
    let mut stored: Vec<(String, String)> = Vec::new();
    for (alignment, name) in items {
        let data = p.alignment_stored(alignment)?;
        let stored_alignment = data.name.clone().unwrap_or_else(|| alignment.to_owned());
        let stored_name = p
            .profiles(&stored_alignment)
            .into_iter()
            .find(|q| q.name.eq_ignore_ascii_case(name))
            .map(|q| q.name)
            .ok_or_else(|| format!("No profile named '{name}' on '{stored_alignment}'"))?;
        if !stored.iter().any(|(a, n)| *a == stored_alignment && *n == stored_name) {
            stored.push((stored_alignment, stored_name));
        }
    }
    // A data reference refuses the lot before anything moves.
    for (a, n) in &stored {
        p.refuse_referenced(crate::datarefs::RefKind::Profile, Some(a), n).map_err(|e| format!("{e}; nothing was deleted."))?;
    }
    let list = |v: &[String]| v.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(", ");
    let deps: Vec<_> = stored.iter().map(|(a, n)| p.profile_dependents(a, n)).collect();
    let blocked: Vec<String> = stored
        .iter()
        .zip(&deps)
        .filter(|(_, d)| !d.corridors.is_empty())
        .map(|((a, n), d)| {
            if stored.len() == 1 {
                format!("'{n}' is used by corridor {}", list(&d.corridors))
            } else {
                format!("'{n}' ({a}) is used by corridor {}", list(&d.corridors))
            }
        })
        .collect();
    if !blocked.is_empty() {
        return Err(format!("{}; change or delete the corridor first.", blocked.join("; ")));
    }
    // Every file the run moves or rewrites: the profiles and the offset
    // profiles that follow them.
    let mut files = Vec::new();
    let mut alignments: Vec<String> = Vec::new();
    let mut view_alignments: Vec<String> = Vec::new();
    for ((a, n), d) in stored.iter().zip(&deps) {
        files.push(profile_path(p, a, n));
        for child in p.profiles(a).into_iter().filter(|q| q.offset_of.as_ref().is_some_and(|l| l.parent.eq_ignore_ascii_case(n))) {
            files.push(profile_path(p, a, &child.name));
        }
        if !alignments.contains(a) {
            alignments.push(a.clone());
        }
        for v in &d.view_alignments {
            if !view_alignments.contains(v) {
                view_alignments.push(v.clone());
            }
        }
    }
    let save = record_with(p, &files, &alignments, label, false, &[], &[], &view_alignments, &[], &[])?;
    let mut applied = Vec::new();
    let mut failure = None;
    for (stored_alignment, stored) in stored {
        // The offset profiles that stop following it, read as they stand
        // now: one an earlier item of the run deleted is gone.
        let children: Vec<ProfileData> = p
            .profiles(&stored_alignment)
            .into_iter()
            .filter(|q| q.offset_of.as_ref().is_some_and(|l| l.parent.eq_ignore_ascii_case(&stored)))
            .collect();
        let bin = match p.delete_profile(&stored_alignment, &stored) {
            Ok(bin) => bin,
            Err(e) => {
                failure = Some(e);
                break;
            }
        };
        let mut unlinked = Vec::new();
        for mut child in children {
            child.offset_of = None;
            match p.write_profile(&child) {
                Ok(_) => unlinked.push(child.name),
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            }
        }
        applied.push(ProfileDeleteApplied { name: stored, alignment: stored_alignment, bin, unlinked });
        if failure.is_some() {
            break;
        }
    }
    // A failed write may still have changed files, as a save's does: the
    // entry is finished either way, so the watcher can catch up.
    mark_finished(p, &save.id);
    prune(p);
    match failure {
        Some(e) => Err(e),
        None => Ok(Recorded { save, applied }),
    }
}

/// Save an alignment and, when given, a design profile in one history
/// entry, so one Restore puts both back. At least one part must be given.
///
/// Both reviews are built before anything is recorded, so a review that
/// fails writes nothing. The alignment is then written before the profile:
/// an alignment save re-samples ground profiles and rebuilds the profiles
/// that follow them, and a profile edited in the same save wins over any
/// such rebuild. If the alignment write fails, the profile is not written.
/// As with [`apply`], a failure after the entry exists keeps the entry, so
/// the half-written result can still be restored.
pub fn apply_both(
    p: &Project,
    alignment: Option<(&str, &AlignmentData)>,
    profile: Option<&ProfileData>,
    label: &str,
) -> Result<Recorded<BothApplied>, String> {
    if alignment.is_none() && profile.is_none() {
        return Err("The save has no alignment and no profile".into());
    }

    // The reviews list every write the save can make, and write nothing.
    let alignment_review = match alignment {
        Some((name, new)) => Some((SaveReview::build(p, name, new)?, stored_name(p, name))),
        None => None,
    };
    let profile_review = match profile {
        Some(pr) => {
            let review = ProfileSaveReview::build(p, pr)?;
            let alignment = stored_alignment_name(p, &pr.alignment)
                .ok_or_else(|| format!("The alignment '{}' is not in the project", pr.alignment))?;
            let name = p.profile_name(&alignment, &pr.name);
            Some((review, alignment, name))
        }
        None => None,
    };

    // Every file either review may change, and every alignment the files
    // belong to. `record` drops a file listed twice.
    let mut files = Vec::new();
    let mut alignments = Vec::new();
    if let Some((review, stored)) = &alignment_review {
        files.push(p.alignment_path(stored));
        for n in &review.offset_alignments {
            files.push(p.alignment_path(n));
        }
        // The PI tables the save keeps in step (`save_review::apply`): the
        // alignment's own and the rebuilt offsets' existing ones, so Restore
        // puts them back with the alignments.
        let pi_table = p.pi_table_path(stored);
        if pi_table.exists() {
            files.push(pi_table);
        }
        for n in &review.offset_alignments {
            let table = p.pi_table_path(n);
            if table.exists() {
                files.push(table);
            }
        }
        for q in &review.resample {
            files.push(profile_path(p, &q.alignment, &q.name));
        }
        for q in &review.offset_profiles {
            files.push(profile_path(p, &q.alignment, &q.name));
        }
        for q in &review.superimposed {
            files.push(profile_path(p, &q.alignment, &q.name));
        }
        alignments.push(stored.clone());
        alignments.extend(review.offset_alignments.iter().cloned());
        alignments.extend(review.resample.iter().map(|q| q.alignment.clone()));
        alignments.extend(review.offset_profiles.iter().map(|q| q.alignment.clone()));
        alignments.extend(review.superimposed.iter().map(|q| q.alignment.clone()));
    }
    if let Some((review, alignment, name)) = &profile_review {
        files.push(profile_path(p, alignment, name));
        for q in &review.offset_profiles {
            files.push(profile_path(p, &q.alignment, &q.name));
        }
        for q in &review.superimposed {
            files.push(profile_path(p, &q.alignment, &q.name));
        }
        alignments.push(alignment.clone());
        alignments.extend(review.offset_profiles.iter().map(|q| q.alignment.clone()));
        alignments.extend(review.superimposed.iter().map(|q| q.alignment.clone()));
    }

    let save = record(p, &files, &alignments, label, false, &[], &[])?;
    let alignment_applied = alignment.map(|(name, new)| save_review::apply(p, name, new));
    let alignment_ok = alignment_applied.as_ref().is_none_or(Result::is_ok);
    let profile_applied = match profile {
        Some(pr) if alignment_ok => Some(save_review::apply_profile(p, pr)),
        _ => None,
    };
    mark_finished(p, &save.id);
    let alignment = match alignment_applied {
        Some(applied) => Some(applied?),
        None => None,
    };
    let profile = match profile_applied {
        Some(applied) => Some(applied?),
        None => None,
    };
    prune(p);
    Ok(Recorded { save, applied: BothApplied { alignment, profile } })
}

/// Every recorded save, newest first. Entries that can't be read are left
/// out; the `.staging-` folder of a save still being written is not a save.
/// Save pipe networks `nets` (name, network) as one version-history save
/// (U4's Utilities window): the old files are copied into the entry first,
/// so Restore puts them back, and the manifest names the networks and the
/// alignments whose profile views show them (`view_alignments`), so a
/// version-history watcher redraws them in OCS. Every network is checked
/// before anything is written ([`crate::hydraulics::pipenet::PipeNetwork::check`]);
/// one refused refuses them all. The paths written.
pub fn apply_networks(p: &Project, nets: &[(String, crate::hydraulics::pipenet::PipeNetwork)], view_alignments: &[String], label: &str) -> Result<Recorded<Vec<PathBuf>>, String> {
    use crate::hydraulics::pipenet;
    if nets.is_empty() {
        return Err("Nothing to save: no network changed".into());
    }
    let mut names = Vec::new();
    for (name, net) in nets {
        let n = pipenet::check_network_name(name)?;
        net.check().map_err(|e| format!("Network '{n}': {e}; nothing was saved"))?;
        names.push(n);
    }
    let files: Vec<PathBuf> = names.iter().map(|n| pipenet::network_path(&p.dir, n)).collect();
    let save = record_full(p, &files, &[], label, false, &[], &[], view_alignments, &[], &[], &names)?;
    let mut written = Vec::new();
    for (n, (_, net)) in names.iter().zip(nets) {
        match pipenet::save_network(&p.dir, n, net) {
            Ok(path) => written.push(path),
            Err(e) => {
                mark_finished(p, &save.id);
                prune(p);
                return Err(e);
            }
        }
    }
    mark_finished(p, &save.id);
    prune(p);
    Ok(Recorded { save, applied: written })
}

/// Write project files `files` as one version-history save, for the small
/// records no other `apply_*` covers (a sample line group, the section
/// views' places): the files as they are now are copied into the entry
/// first, so Restore puts them back (or removes one the save created),
/// then `write` writes them. The save is marked `drawn`: the caller is a
/// command that redraws what it changed itself, in its own undo step, so a
/// version-history watcher only marks it seen. A `write` that fails still
/// finishes the entry (files may have changed) and returns its error.
pub fn apply_files<T>(p: &Project, files: &[PathBuf], label: &str, write: impl FnOnce() -> Result<T, String>) -> Result<Recorded<T>, String> {
    let save = record(p, files, &[], label, true, &[], &[])?;
    let written = write();
    mark_finished(p, &save.id);
    prune(p);
    Ok(Recorded { save, applied: written? })
}

pub fn saves(p: &Project) -> Vec<SaveManifest> {
    let mut all = load_all(p);
    all.reverse();
    all
}

/// The ids of the recorded saves, oldest first, without reading any manifest:
/// one directory listing. A watcher that polls often uses this and
/// [`load_one`] for the ids it has not seen, instead of [`saves`] (which parses
/// every manifest each time).
pub fn save_ids(p: &Project) -> Vec<String> {
    let mut ids: Vec<String> = std::fs::read_dir(p.dir.join(HISTORY_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|id| !id.starts_with('.'))
        .collect();
    ids.sort();
    ids
}

/// Save `id`'s manifest; `None` when it is missing or unreadable.
pub fn load_one(p: &Project, id: &str) -> Option<SaveManifest> {
    load_save(p, id).ok().map(|(_, s)| s)
}

/// Whether save `id`'s project writes have finished, successfully or not.
///
/// An entry is renamed into place before its save writes the project files,
/// so [`saves`] can list it while those writes are still running. The engine
/// writes [`DONE_FILE`] into the entry once they are over (also when a write
/// failed: files may have changed), and a watcher only reads the files back
/// for a finished entry.
pub fn finished(p: &Project, id: &str) -> bool {
    p.dir.join(HISTORY_DIR).join(id).join(DONE_FILE).is_file()
}

/// What a project file held before a save, read from the save's entry
/// ([`file_before`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileBefore {
    /// The save does not list the file: it left it as it was.
    Untouched,
    /// The file did not exist before the save.
    Absent,
    /// The file's bytes before the save.
    Was(Vec<u8>),
}

/// What project file `rel` (`points.json`) held before save `id` wrote it,
/// from the copy the save keeps. A version-history watcher reads the state
/// a Restore replaced from the Restore's own entry, to erase what was drawn
/// from it. Fails when the save or its copy is missing.
pub fn file_before(p: &Project, id: &str, rel: &str) -> Result<FileBefore, String> {
    let (dir, save) = load_save(p, id)?;
    match save.files.iter().find(|f| f.path == rel) {
        None => Ok(FileBefore::Untouched),
        Some(f) if !f.existed => Ok(FileBefore::Absent),
        Some(_) => {
            let path = snapshot_path(&dir, rel)?;
            std::fs::read(&path).map(FileBefore::Was).map_err(|e| format!("Cannot read {}: {e}", path.display()))
        }
    }
}

/// The changes [`restore`] would make for save `id`, without writing.
/// Fails when the save, its manifest or a copy it needs is missing.
pub fn preview_restore(p: &Project, id: &str) -> Result<RestorePreview, String> {
    let (dir, save) = load_save(p, id)?;
    let changes = changes(p, &dir, &save)?;
    Ok(RestorePreview { save, changes })
}

/// Put save `id` back: record Restore itself as a save of the files it is
/// about to change, then write the saved copies back (and remove the files
/// the save had created). The restore is itself a save, so restoring it
/// returns to the state before this call.
///
/// A save the project is already back to the state before changes nothing,
/// so it is refused and records no entry: restoring it again would only add
/// empty saves to the history.
pub fn restore(p: &Project, id: &str) -> Result<RestoreApplied, String> {
    let (dir, restored) = load_save(p, id)?;
    let changes = changes(p, &dir, &restored)?;
    if changes.is_empty() {
        return Err(format!(
            "Nothing to restore: the project is already as it was before the save '{}'.",
            restored.label
        ));
    }

    // Read every copy before recording or writing, so a damaged history
    // stops the restore with nothing written.
    let mut copies: Vec<(String, Vec<u8>)> = Vec::new();
    for change in changes.iter().filter(|c| c.action == RestoreAction::Write) {
        let path = snapshot_path(&dir, &change.path)?;
        let bytes = std::fs::read(&path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        copies.push((change.path.clone(), bytes));
    }

    // Restore is a save of what it changes now, so undoing it is Restore too.
    let files: Vec<PathBuf> = changes
        .iter()
        .map(|c| project_file(p, &c.path))
        .collect::<Result<_, _>>()?;
    let reversed: Vec<[String; 2]> = restored.renamed.iter().map(|[a, b]| [b.clone(), a.clone()]).collect();
    // What the restore touches, by name, from the files as they are now and
    // as they will be (a removed or created file has only one side).
    let mut things = save_review::RestoredThings::default();
    for change in &changes {
        if let Ok(now) = std::fs::read(project_file(p, &change.path)?) {
            note_restored(&change.path, &now, &mut things);
        }
        // A corridor's edge lines alone (a moved point changes no region):
        // the corridor is built from them, so it is touched too.
        things.corridors.extend(edge_file_corridor(p, &change.path));
    }
    for (rel, bytes) in &copies {
        note_restored(rel, bytes, &mut things);
    }
    // The entry names the surfaces and corridors it puts back or removes, so
    // a version-history watcher draws or erases them.
    // The pipe and water networks it puts back or removes are named too
    // (a file of `hydraulics/pipes/`), so the watcher redraws them.
    let networks: Vec<String> = changes
        .iter()
        .filter_map(|c| c.path.strip_prefix("hydraulics/pipes/")?.strip_suffix(".json").filter(|n| !n.contains('/')).map(str::to_owned))
        .collect();
    let save = record_full(p, &files, &restored.alignments, &format!("Restore of {}", restored.label), false, &[], &reversed, &[], &things.surfaces, &things.corridors, &networks)?;
    let written = write_back(p, &changes, &copies);
    // Files may have changed even when a write failed, so mark either way.
    save_review::mark_restored(p, &things, &restored.label);
    mark_finished(p, &save.id);
    written?;
    // An assembly rename took the library's file with it: its name goes
    // back too, and the Restore's own entry notes the rename the other way
    // round, so restoring the Restore renames it again.
    let library = library_rename(p, &restored.id).map(|rename| {
        let done = undo_library_rename(&rename);
        if done.problem.is_none() {
            let _ = note_library_rename(p, &save.id, &LibraryRename { folder: rename.folder, old: rename.new, new: rename.old });
        }
        done
    });
    prune(p);
    Ok(RestoreApplied { save, restored, changes, library })
}

/// The corridor whose edge lines ([`crate::corridor_edge`]) project file
/// `rel` holds. The file is named after the corridor and does not carry
/// its name, so it is found among the project's corridors.
fn edge_file_corridor(p: &Project, rel: &str) -> Option<String> {
    let stem = rel.strip_prefix("corridor-edges/")?.strip_suffix(".json")?;
    p.corridors().into_iter().map(|c| c.name).find(|n| crate::names::file_stem(n) == stem)
}

/// Add the alignment, profile, surface or corridor that project file `rel`
/// (with contents `bytes`) holds to `things`; other files add nothing.
fn note_restored(rel: &str, bytes: &[u8], things: &mut save_review::RestoredThings) {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes) else { return };
    let text = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_owned);
    if rel.starts_with("align/") && rel.ends_with(".json") {
        if let Some(n) = text("name") {
            things.alignments.push(n);
        }
    } else if rel.starts_with("profile/") {
        if let (Some(a), Some(n)) = (text("alignment"), text("name")) {
            things.profiles.push((a, n));
        }
    } else if rel.starts_with("surface/") && !rel.starts_with("surface/labels/") && rel.ends_with(".json") {
        if let Some(n) = text("name") {
            things.surfaces.push(n);
        }
    } else if rel.starts_with("corridor/") && rel.ends_with(".json") {
        if let Some(n) = text("name") {
            things.corridors.push(n);
        }
    }
}

/// Put the saved copies back and remove the files the save created; the
/// first failure stops it.
fn write_back(p: &Project, changes: &[RestoreChange], copies: &[(String, Vec<u8>)]) -> Result<(), String> {
    for (rel, bytes) in copies {
        let target = project_file(p, rel)?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
        }
        crate::project::write_atomic(&target, bytes)?;
    }
    for change in changes.iter().filter(|c| c.action == RestoreAction::Remove) {
        let target = project_file(p, &change.path)?;
        match std::fs::remove_file(&target) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Cannot remove {}: {e}", target.display())),
        }
    }
    Ok(())
}

/// The alignment's name as stored, as [`SaveReview::build`] reads it.
fn stored_name(p: &Project, name: &str) -> String {
    p.alignment(name).ok().and_then(|d| d.name).unwrap_or_else(|| name.to_string())
}

/// The alignment's name as stored, when the project has it.
fn stored_alignment_name(p: &Project, name: &str) -> Option<String> {
    p.alignment(name).ok().and_then(|d| d.name)
}

/// Where a profile is stored, as [`Project::write_profile`] writes it.
fn profile_path(p: &Project, alignment: &str, name: &str) -> PathBuf {
    p.dir
        .join("profile")
        .join(file_stem(alignment))
        .join(format!("{}.json", file_stem(name)))
}

/// The files a save writes, copied into a new history entry before the save
/// runs. A failure removes the half-built entry and leaves the project as it
/// was.
fn record(p: &Project, files: &[PathBuf], alignments: &[String], label: &str, drawn: bool, deleted: &[String], renamed: &[[String; 2]]) -> Result<SaveManifest, String> {
    record_with(p, files, alignments, label, drawn, deleted, renamed, &[], &[], &[])
}

/// [`record`], also naming the view alignments a delete changes without
/// writing a profile file of theirs, and the surfaces and corridors whose
/// drawing the save changed (a delete or a Restore's write-back).
#[allow(clippy::too_many_arguments)]
fn record_with(
    p: &Project,
    files: &[PathBuf],
    alignments: &[String],
    label: &str,
    drawn: bool,
    deleted: &[String],
    renamed: &[[String; 2]],
    view_alignments: &[String],
    surfaces: &[String],
    corridors: &[String],
) -> Result<SaveManifest, String> {
    record_full(p, files, alignments, label, drawn, deleted, renamed, view_alignments, surfaces, corridors, &[])
}

/// [`record_with`], also naming the pipe networks the save writes.
#[allow(clippy::too_many_arguments)]
fn record_full(
    p: &Project,
    files: &[PathBuf],
    alignments: &[String],
    label: &str,
    drawn: bool,
    deleted: &[String],
    renamed: &[[String; 2]],
    view_alignments: &[String],
    surfaces: &[String],
    corridors: &[String],
    networks: &[String],
) -> Result<SaveManifest, String> {
    let history = p.dir.join(HISTORY_DIR);
    let history_existed = history.exists();
    std::fs::create_dir_all(&history).map_err(|e| format!("Cannot create {}: {e}", history.display()))?;
    let id = new_id(&history);
    let staging = history.join(format!(".staging-{id}"));
    let copies = staging.join(FILES_DIR);
    if let Err(e) = std::fs::create_dir_all(&copies) {
        abandon(&staging, &history, history_existed);
        return Err(format!("Cannot create {}: {e}", copies.display()));
    }

    let mut entries: Vec<SaveFile> = Vec::new();
    for path in files {
        let rel = match project_relative(p, path) {
            Ok(rel) => rel,
            Err(e) => {
                abandon(&staging, &history, history_existed);
                return Err(e);
            }
        };
        if entries.iter().any(|f| f.path == rel) {
            continue;
        }
        let existed = path.exists();
        if existed {
            let dest = copies.join(Path::new(&rel));
            if let Some(dir) = dest.parent() {
                if let Err(e) = std::fs::create_dir_all(dir) {
                    abandon(&staging, &history, history_existed);
                    return Err(format!("Cannot create {}: {e}", dir.display()));
                }
            }
            if let Err(e) = std::fs::copy(path, &dest) {
                abandon(&staging, &history, history_existed);
                return Err(format!("Cannot copy {} into the history: {e}", path.display()));
            }
        }
        entries.push(SaveFile { path: rel, existed });
    }

    let manifest = SaveManifest {
        id: id.clone(),
        time: now_rfc3339(),
        label: if label.trim().is_empty() { "Save".into() } else { label.trim().into() },
        alignments: unique_ci(alignments),
        files: entries,
        deleted: unique_ci(deleted),
        renamed: renamed.to_vec(),
        view_alignments: unique_ci(view_alignments),
        surfaces: unique_ci(surfaces),
        corridors: unique_ci(corridors),
        networks: unique_ci(networks),
        drawn,
    };
    let manifest_path = staging.join(MANIFEST_FILE);
    if let Err(e) = write_json(&manifest_path, &manifest) {
        abandon(&staging, &history, history_existed);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&staging, history.join(&id)) {
        abandon(&staging, &history, history_existed);
        return Err(format!("Cannot move the save into {}: {e}", history.join(&id).display()));
    }
    command::note_recorded(p, &manifest);
    Ok(manifest)
}

/// Remove a half-built entry. The history folder goes too when this save
/// created it and nothing else has put an entry in it.
fn abandon(staging: &Path, history: &Path, history_existed: bool) {
    let _ = std::fs::remove_dir_all(staging);
    if !history_existed {
        let _ = std::fs::remove_dir(history);
    }
}

/// Mark save `id` as applied. A marker that can't be written is ignored: the
/// save itself succeeded, and a watcher that never sees the marker leaves the
/// drawing alone rather than reading files mid-write.
fn mark_finished(p: &Project, id: &str) {
    let _ = std::fs::write(p.dir.join(HISTORY_DIR).join(id).join(DONE_FILE), b"");
}

/// The changes restoring `save` from `dir` makes now. Every snapshot the
/// save says existed is checked, so a damaged entry is refused before
/// anything is written.
fn changes(p: &Project, dir: &Path, save: &SaveManifest) -> Result<Vec<RestoreChange>, String> {
    let mut out = Vec::new();
    for file in &save.files {
        let target = project_file(p, &file.path)?;
        if file.existed {
            let snapshot = snapshot_path(dir, &file.path)?;
            let saved = std::fs::read(&snapshot)
                .map_err(|e| format!("Cannot read {}: {e}", snapshot.display()))?;
            let same = std::fs::read(&target).is_ok_and(|now| now == saved);
            if !same {
                out.push(RestoreChange { path: file.path.clone(), action: RestoreAction::Write });
            }
        } else if target.exists() {
            out.push(RestoreChange { path: file.path.clone(), action: RestoreAction::Remove });
        }
    }
    Ok(out)
}

/// The stored copy of a project-relative file, refused when the entry has
/// lost it.
fn snapshot_path(dir: &Path, rel: &str) -> Result<PathBuf, String> {
    let path = dir.join(FILES_DIR).join(Path::new(rel));
    if !path.is_file() {
        return Err(format!("The save is missing its copy of '{rel}'"));
    }
    Ok(path)
}

/// A project-relative path inside the project folder. Absolute paths and
/// `..` are refused, so a manifest can't point outside the project.
fn project_file(p: &Project, rel: &str) -> Result<PathBuf, String> {
    let mut path = p.dir.clone();
    for part in rel.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.contains('\\') {
            return Err(format!("'{rel}' is not a project file path"));
        }
        path.push(part);
    }
    Ok(path)
}

/// `path` relative to the project folder, with `/` separators.
fn project_relative(p: &Project, path: &Path) -> Result<String, String> {
    let rel = path
        .strip_prefix(&p.dir)
        .map_err(|_| format!("{} is not in project '{}'", path.display(), p.name))?;
    let mut parts = Vec::new();
    for component in rel.components() {
        match component {
            std::path::Component::Normal(name) => parts.push(name.to_string_lossy().into_owned()),
            _ => return Err(format!("{} is not a project file path", path.display())),
        }
    }
    Ok(parts.join("/"))
}

/// The saves in `history`, oldest first; unreadable entries are left out.
fn load_all(p: &Project) -> Vec<SaveManifest> {
    let mut out = Vec::new();
    let history = p.dir.join(HISTORY_DIR);
    for entry in std::fs::read_dir(&history).into_iter().flatten().flatten() {
        let Ok(id) = entry.file_name().into_string() else { continue };
        if id.starts_with('.') {
            continue; // the staging folder of a save still being written
        }
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(dir.join(MANIFEST_FILE)) else { continue };
        let Ok(mut save) = serde_json::from_str::<SaveManifest>(&text) else { continue };
        save.id = id;
        out.push(save);
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// The save `id` and its folder, refused when it isn't a recorded save.
fn load_save(p: &Project, id: &str) -> Result<(PathBuf, SaveManifest), String> {
    if id.is_empty() || id.starts_with('.') || id.contains(['/', '\\']) {
        return Err(format!("'{id}' is not a save id"));
    }
    let dir = p.dir.join(HISTORY_DIR).join(id);
    let path = dir.join(MANIFEST_FILE);
    let text = std::fs::read_to_string(&path)
        .map_err(|_| format!("No save '{id}' in project '{}'", p.name))?;
    let mut save: SaveManifest =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    save.id = id.to_owned();
    Ok((dir, save))
}

/// Delete the saves no alignment keeps: each alignment keeps its last
/// [`KEEP`], and a save that touches several alignments stays while any of
/// them still has it. Removal failures are ignored; a save is never lost to
/// a cleanup that couldn't run.
fn prune(p: &Project) {
    let saves = load_all(p);
    if saves.len() <= KEEP {
        return;
    }
    let mut keep = vec![false; saves.len()];
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, save) in saves.iter().enumerate() {
        for alignment in &save.alignments {
            let key = alignment.to_lowercase();
            match groups.iter_mut().find(|(k, _)| *k == key) {
                Some((_, list)) => list.push(i),
                None => groups.push((key, vec![i])),
            }
        }
    }
    for (_, list) in groups {
        for &i in list.iter().rev().take(KEEP) {
            keep[i] = true;
        }
    }
    // The small records ([`apply_files`]: a sample line group, the section
    // views' places) name no alignment, so the rule above never reached
    // them and every grip drag stayed for ever. They are counted by the
    // files they hold instead: each such set of files keeps its last
    // [`KEEP`] saves, a Restore of one among them.
    let mut sets: Vec<(Vec<String>, Vec<usize>)> = Vec::new();
    for (i, save) in saves.iter().enumerate() {
        let Some(key) = file_set(save) else { continue };
        match sets.iter_mut().find(|(k, _)| *k == key) {
            Some((_, list)) => list.push(i),
            None => sets.push((key, vec![i])),
        }
    }
    let mut old_record = vec![false; saves.len()];
    for (_, list) in sets {
        for &i in list.iter().rev().skip(KEEP) {
            old_record[i] = true;
        }
    }
    let history = p.dir.join(HISTORY_DIR);
    for (i, save) in saves.iter().enumerate() {
        if (!keep[i] && !save.alignments.is_empty()) || old_record[i] {
            let _ = std::fs::remove_dir_all(history.join(&save.id));
        }
    }
}

/// The files of a save that names nothing but files (no alignment,
/// surface, corridor, network, delete or rename), sorted: the key such
/// saves are counted by in [`prune`]. `None` for every other save.
fn file_set(save: &SaveManifest) -> Option<Vec<String>> {
    let names_nothing = save.alignments.is_empty()
        && save.deleted.is_empty()
        && save.renamed.is_empty()
        && save.view_alignments.is_empty()
        && save.surfaces.is_empty()
        && save.corridors.is_empty()
        && save.networks.is_empty();
    if !names_nothing || save.files.is_empty() {
        return None;
    }
    let mut key: Vec<String> = save.files.iter().map(|f| f.path.to_lowercase()).collect();
    key.sort();
    Some(key)
}

/// A new unique entry id. Fixed-width time and counter keep the ids in the
/// order the saves were made, and against another save in the same
/// nanosecond.
fn new_id(history: &Path) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let id = format!("save-{nanos:032x}-{n:06}");
        if !history.join(&id).exists() && !history.join(format!(".staging-{id}")).exists() {
            return id;
        }
    }
}

/// Today's date, UTC, as `YYYY-MM-DD`.
pub fn today() -> String {
    now_rfc3339()[..10].to_string()
}

/// The current time, UTC in RFC 3339 (`YYYY-MM-DDTHH:MM:SSZ`).
pub fn now_utc() -> String {
    now_rfc3339()
}

/// The current time, UTC in RFC 3339.
fn now_rfc3339() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    rfc3339(secs)
}

/// Seconds since the epoch as `YYYY-MM-DDTHH:MM:SSZ`.
fn rfc3339(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let of_day = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second) = (of_day / 3600, (of_day % 3600) / 60, of_day % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// The UTC date of `days` since 1970-01-01 (Howard Hinnant's civil_from_days).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// `names` without repeated spellings, ignoring case.
fn unique_ci(names: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in names {
        if !out.iter().any(|q| q.eq_ignore_ascii_case(name)) {
            out.push(name.clone());
        }
    }
    out
}

fn write_json<T: serde::Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let text = crate::finite::json(value, true, &path.display().to_string())?;
    crate::project::write_atomic(path, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`apply_files`]: one save, restored by putting the old file back
    /// and removing the one the save created.
    #[test]
    fn apply_files_records_a_save_that_restore_takes_back() {
        let root = crate::test_support::TempDir::new("history-apply-files");
        let p = Project::new("P", root.path());
        let (old, new) = (root.path().join("sectionviews.json"), root.path().join("samplelines/Main/G.json"));
        std::fs::write(&old, "[1]").unwrap();
        let recorded = apply_files(&p, &[old.clone(), new.clone()], "Move section views", || {
            std::fs::create_dir_all(new.parent().unwrap()).map_err(|e| e.to_string())?;
            std::fs::write(&old, "[2]").map_err(|e| e.to_string())?;
            std::fs::write(&new, "{}").map_err(|e| e.to_string())
        })
        .unwrap();
        assert!(recorded.save.drawn && recorded.save.alignments.is_empty());
        assert_eq!(recorded.save.files.iter().map(|f| (f.path.as_str(), f.existed)).collect::<Vec<_>>(), [("sectionviews.json", true), ("samplelines/Main/G.json", false)]);
        assert!(finished(&p, &recorded.save.id));
        assert_eq!(saves(&p)[0].label, "Move section views");
        restore(&p, &recorded.save.id).unwrap();
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "[1]");
        assert!(!new.exists());
        // A write that fails says so; the entry is finished all the same.
        let failed = apply_files::<()>(&p, &[old.clone()], "x", || Err("disk full".into()));
        assert_eq!(failed.unwrap_err(), "disk full");
        assert!(finished(&p, &saves(&p)[0].id));
    }

    /// The small records name no alignment, so the per-alignment rule never
    /// pruned them: each set of files keeps its last [`KEEP`] saves, the
    /// newest ones, and another file's saves are not counted with them.
    #[test]
    fn the_small_records_keep_their_last_saves_per_file() {
        let root = crate::test_support::TempDir::new("history-prune-files");
        let p = Project::new("P", root.path());
        let (views, group) = (root.path().join("sectionviews.json"), root.path().join("group.json"));
        apply_files(&p, &[group.clone()], "Sample lines G", || std::fs::write(&group, "0").map_err(|e| e.to_string())).unwrap();
        for k in 0..KEEP + 7 {
            apply_files(&p, &[views.clone()], &format!("Move {k}"), || std::fs::write(&views, k.to_string()).map_err(|e| e.to_string())).unwrap();
        }
        let all = saves(&p);
        let moves: Vec<&str> = all.iter().filter(|s| s.label.starts_with("Move")).map(|s| s.label.as_str()).collect();
        assert_eq!(moves.len(), KEEP, "{moves:?}");
        assert_eq!((moves[0], moves[KEEP - 1]), (format!("Move {}", KEEP + 6).as_str(), "Move 7"), "the newest are kept");
        assert!(all.iter().any(|s| s.label == "Sample lines G"), "another file's one save stays");
        // The newest still restores, and the Restore counts with its file.
        restore(&p, &all[0].id).unwrap();
        assert_eq!(std::fs::read_to_string(&views).unwrap(), (KEEP + 5).to_string());
        assert_eq!(saves(&p).iter().filter(|s| s.files.iter().any(|f| f.path == "sectionviews.json")).count(), KEEP);
    }

    /// A save keeps what each of its files held before it: the bytes, that
    /// the file was not there, or nothing for a file it does not list.
    #[test]
    fn a_save_tells_what_a_file_held_before_it() {
        let root = crate::test_support::TempDir::new("history-file-before");
        let p = Project::new("P", root.path());
        let points = root.path().join("points.json");
        let first = apply_files(&p, &[points.clone()], "Points: Import Points", || std::fs::write(&points, "one").map_err(|e| e.to_string())).unwrap().save;
        let second = apply_files(&p, &[points.clone()], "Points: Delete Points", || std::fs::write(&points, "two").map_err(|e| e.to_string())).unwrap().save;
        assert_eq!(file_before(&p, &first.id, "points.json"), Ok(FileBefore::Absent));
        assert_eq!(file_before(&p, &second.id, "points.json"), Ok(FileBefore::Was(b"one".to_vec())));
        assert_eq!(file_before(&p, &second.id, "desckeys.json"), Ok(FileBefore::Untouched));
        assert!(file_before(&p, "no-such-save", "points.json").is_err());
        // A Restore's own entry holds what it replaced.
        let back = restore(&p, &second.id).unwrap().save;
        assert_eq!(file_before(&p, &back.id, "points.json"), Ok(FileBefore::Was(b"two".to_vec())));
    }

    #[test]
    fn times_are_utc_rfc3339() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(rfc3339(-1), "1969-12-31T23:59:59Z");
    }

    fn line(name: &str) -> AlignmentData {
        use crate::alignment::build::{self, Pi};
        use crate::Point;
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
        AlignmentData { name: Some(name.into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
    }

    /// A delete is a version-history save: the files are copied into the
    /// entry before they move, the manifest names the deleted alignment, the
    /// offsets stop following, and Restore puts both back.
    #[test]
    fn a_delete_is_recorded_moved_and_restored() {
        use crate::alignment::OffsetOf;

        let root = crate::test_support::TempDir::new("history-delete");
        let p = Project::new("P", root.path());
        p.save_alignment(&line("Main")).unwrap();
        p.save_alignment(&AlignmentData {
            offset_of: Some(OffsetOf { parent: "Main".into(), offset: 5.0, ..Default::default() }),
            ..line("Off")
        })
        .unwrap();
        std::fs::write(p.pi_table_path("Main"), "pi table").unwrap();
        std::fs::create_dir_all(p.dir.join("drainage")).unwrap();
        std::fs::write(p.drainage_path("Main"), r#"{"text9":0.002,"text10":5.0}"#).unwrap();

        let recorded = apply_delete(&p, "Main", "Editor Delete").unwrap();
        // The move keeps the files, as RD_ALIGNDELETE does.
        assert!(recorded.applied.bin.join("Main.json").exists(), "{}", recorded.applied.bin.display());
        assert!(recorded.applied.bin.join("Main.pi.csv").exists());
        assert!(recorded.applied.bin.join("Main.drainage.json").exists(), "the drainage factors move with it");
        assert!(!p.alignment_path("Main").exists());
        assert!(!p.pi_table_path("Main").exists());
        assert!(!p.drainage_path("Main").exists(), "no stale drainage file is left behind");
        assert_eq!(recorded.applied.unlinked, ["Off"]);
        assert!(p.alignment("Off").unwrap().offset_of.is_none(), "the follower is static now");

        // The entry names the deleted alignment and kept its files.
        let entry = saves(&p).into_iter().find(|s| s.id == recorded.save.id).unwrap();
        assert_eq!(entry.label, "Editor Delete");
        assert_eq!(entry.deleted, ["Main"]);
        assert!(entry.files.iter().any(|f| f.path == "align/Main.json" && f.existed));
        assert!(entry.files.iter().any(|f| f.path == "align/Off.json" && f.existed));
        assert!(finished(&p, &entry.id), "the watcher can read it");

        // Restore puts the alignment and the follow link back.
        restore(&p, &recorded.save.id).unwrap();
        assert!(p.alignment("Main").is_ok(), "the deleted alignment is back");
        assert_eq!(std::fs::read_to_string(p.pi_table_path("Main")).unwrap(), "pi table");
        assert_eq!(std::fs::read_to_string(p.drainage_path("Main")).unwrap(), r#"{"text9":0.002,"text10":5.0}"#);
        assert!(p.alignment("Off").unwrap().offset_of.is_some(), "the offset follows again");
    }

    /// A surface's file, with an empty TIN so it loads.
    fn surface_file(p: &Project, name: &str) {
        std::fs::create_dir_all(p.dir.join("surface").join("labels")).unwrap();
        std::fs::write(p.surface_path(name), format!(r#"{{"name":"{name}","definition":{{"type":"Tin"}},"tin":{{"vertices":[],"triangles":[]}}}}"#)).unwrap();
    }

    /// A surface delete is a version-history save: the surface and its
    /// labels are copied into the entry before they move to
    /// `surface/deleted/`, and Restore writes them back. The restore's own
    /// entry names the surface, so a watcher draws it again.
    #[test]
    fn a_surface_delete_is_recorded_moved_and_restored() {
        let root = crate::test_support::TempDir::new("history-surface-delete");
        let p = Project::new("P", root.path());
        surface_file(&p, "Ground");
        std::fs::write(p.surface_labels_path("Ground"), "[]").unwrap();

        let recorded = apply_surface_delete(&p, "Ground", "RD_SURFDELETE").unwrap();
        assert!(recorded.applied.bin.join("Ground.json").exists(), "{}", recorded.applied.bin.display());
        assert!(recorded.applied.bin.join("Ground.labels.json").exists());
        assert!(!p.surface_path("Ground").exists());
        assert!(p.surfaces().is_empty(), "the surface is gone");

        let entry = saves(&p).into_iter().find(|s| s.id == recorded.save.id).unwrap();
        assert_eq!(entry.surfaces, ["Ground"]);
        assert!(entry.deleted.is_empty(), "no alignment is deleted");
        assert!(entry.files.iter().any(|f| f.path == "surface/Ground.json" && f.existed));
        assert!(entry.files.iter().any(|f| f.path == "surface/labels/Ground.json" && f.existed));
        assert!(finished(&p, &entry.id), "the watcher can read it");

        restore(&p, &recorded.save.id).unwrap();
        assert!(p.surface_stored("Ground").is_ok(), "the deleted surface is back");
        let all = saves(&p);
        assert_eq!(all.last().unwrap().surfaces, ["Ground"], "the restore's entry names the surface");
    }

    /// A corridor delete is a version-history save: the file is copied into
    /// the entry before it moves to `corridor/deleted/`, and Restore writes
    /// it back. The restore's own entry names the corridor.
    #[test]
    fn a_corridor_delete_is_recorded_moved_and_restored() {
        let root = crate::test_support::TempDir::new("history-corridor-delete");
        let p = Project::new("P", root.path());
        std::fs::create_dir_all(p.dir.join("corridor")).unwrap();
        std::fs::write(p.corridor_path("C"), r#"{"name":"C","alignment":"Main","profile":"FG","assembly":"Road","frequency":10.0}"#).unwrap();

        let recorded = apply_corridor_delete(&p, "C", "RD_CORRDELETE").unwrap();
        assert!(recorded.applied.bin.join("C.json").exists(), "{}", recorded.applied.bin.display());
        assert!(!p.corridor_path("C").exists());
        assert!(p.corridors().is_empty(), "the corridor is gone");

        let entry = saves(&p).into_iter().find(|s| s.id == recorded.save.id).unwrap();
        assert_eq!(entry.corridors, ["C"]);
        assert!(entry.files.iter().any(|f| f.path == "corridor/C.json" && f.existed));
        assert!(finished(&p, &entry.id), "the watcher can read it");

        restore(&p, &recorded.save.id).unwrap();
        assert!(p.corridor_stored("C").is_ok(), "the deleted corridor is back");
        let all = saves(&p);
        assert_eq!(all.last().unwrap().corridors, ["C"], "the restore's entry names the corridor");
    }

    /// A surface or corridor that something the project rebuilds from uses
    /// is refused before anything is recorded or moved.
    #[test]
    fn a_used_surface_or_corridor_is_refused() {
        let root = crate::test_support::TempDir::new("history-delete-used");
        let p = Project::new("P", root.path());
        surface_file(&p, "Ground");
        std::fs::create_dir_all(p.dir.join("corridor")).unwrap();
        std::fs::write(
            p.corridor_path("C"),
            r#"{"name":"C","alignment":"Main","profile":"FG","assembly":"Road","surface":"Ground","frequency":10.0}"#,
        )
        .unwrap();

        let e = apply_surface_delete(&p, "Ground", "RD_SURFDELETE").unwrap_err();
        assert!(e.contains("corridor 'C'"), "{e}");
        assert!(p.surface_path("Ground").exists(), "nothing moved");
        assert!(saves(&p).is_empty(), "nothing recorded");

        // A corridor surface is built from the corridor: refused.
        std::fs::write(p.surface_path("Top"), r#"{"name":"Top","definition":{"type":"Corridor","corridor":"C"},"tin":{"vertices":[],"triangles":[]}}"#).unwrap();
        let e = apply_corridor_delete(&p, "C", "RD_CORRDELETE").unwrap_err();
        assert!(e.contains("corridor surface 'Top'"), "{e}");
        assert!(p.corridor_path("C").exists(), "nothing moved");
        assert!(saves(&p).is_empty(), "nothing recorded");
    }

    /// A deleted surface and corridor are listed with the time they went,
    /// and the restore commands put the files back: the entry names them, so
    /// a watcher draws them again, and a name the project has now is
    /// refused.
    #[test]
    fn a_deleted_surface_and_corridor_are_listed_and_restored() {
        let root = crate::test_support::TempDir::new("history-restore");
        let p = Project::new("P", root.path());
        surface_file(&p, "Ground");
        let labels = p.surface_labels_path("Ground");
        std::fs::write(&labels, "[]").unwrap();
        std::fs::create_dir_all(p.dir.join("corridor")).unwrap();
        std::fs::write(p.corridor_path("C"), r#"{"name":"C","alignment":"Main","profile":"FG","assembly":"Road","frequency":10.0}"#).unwrap();

        apply_surface_delete(&p, "Ground", "RD_SURFDELETE").unwrap();
        apply_corridor_delete(&p, "C", "RD_CORRDELETE").unwrap();

        let listed = deleted_surfaces(&p);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "Ground");
        assert!(listed[0].time.ends_with('Z'), "the time is written: {}", listed[0].time);
        let corridors: Vec<String> = deleted_corridors(&p).into_iter().map(|d| d.name).collect();
        assert_eq!(corridors, ["C"]);

        // The name is free: the files return and the entry names them.
        let restored = apply_surface_restore(&p, "ground", "RD_SURFRESTORE").unwrap();
        assert_eq!(restored.applied.name, "Ground");
        assert!(p.surface_stored("Ground").is_ok());
        assert_eq!(std::fs::read_to_string(&labels).unwrap(), "[]", "the labels return too");
        assert!(deleted_surfaces(&p).is_empty());
        let entry = saves(&p).into_iter().find(|s| s.id == restored.save.id).unwrap();
        assert_eq!(entry.surfaces, ["Ground"]);
        assert!(entry.files.iter().any(|f| f.path == "surface/Ground.json" && !f.existed), "the restore writes it");
        assert!(finished(&p, &entry.id), "the watcher can read it");

        let restored = apply_corridor_restore(&p, "C", "RD_CORRRESTORE").unwrap();
        assert_eq!(restored.applied.name, "C");
        assert!(p.corridor_stored("C").is_ok());
        let entry = saves(&p).into_iter().find(|s| s.id == restored.save.id).unwrap();
        assert_eq!(entry.corridors, ["C"]);
        assert!(entry.files.iter().any(|f| f.path == "corridor/C.json" && !f.existed));
        assert!(finished(&p, &entry.id));

        // A name the project has now is refused, and the kept copy stays.
        assert!(apply_surface_restore(&p, "Ground", "RD_SURFRESTORE").unwrap_err().contains("No deleted surface"));
        apply_surface_delete(&p, "Ground", "RD_SURFDELETE").unwrap();
        surface_file(&p, "Ground");
        let e = apply_surface_restore(&p, "Ground", "RD_SURFRESTORE").unwrap_err();
        assert!(e.contains("already a surface"), "{e}");
        let copy = p.dir.join("surface").join("deleted").join("Ground.json");
        assert!(copy.is_file(), "the deleted copy stays for later");
        assert!(deleted_surfaces(&p).is_empty(), "a name the project has is not offered as deleted");
    }

    /// A delete stamps the moved file, so the restore list shows when it
    /// went, not when the file was last saved; deletes sort newest first,
    /// by the full time rather than the printed second.
    #[test]
    fn a_delete_is_listed_by_its_own_time() {
        let root = crate::test_support::TempDir::new("history-delete-time");
        let p = Project::new("P", root.path());
        let old = SystemTime::now() - std::time::Duration::from_secs(365 * 24 * 60 * 60);
        let stamp = |path: &std::path::Path, time: SystemTime| {
            std::fs::OpenOptions::new().write(true).open(path).unwrap().set_modified(time).unwrap();
        };
        let secs_now = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;

        // A surface saved a year ago is listed with today's delete time.
        surface_file(&p, "Old");
        stamp(&p.surface_path("Old"), old);
        let before = rfc3339(secs_now());
        apply_surface_delete(&p, "Old", "RD_SURFDELETE").unwrap();
        let after = rfc3339(secs_now());
        let listed = deleted_surfaces(&p);
        assert_eq!(listed.len(), 1);
        assert!(listed[0].time >= before && listed[0].time <= after, "the delete's time: {} not in {before}..={after}", listed[0].time);

        // The same for a corridor.
        std::fs::create_dir_all(p.dir.join("corridor")).unwrap();
        std::fs::write(p.corridor_path("C"), r#"{"name":"C","alignment":"Main","profile":"FG","assembly":"Road","frequency":10.0}"#).unwrap();
        stamp(&p.corridor_path("C"), old);
        let before = rfc3339(secs_now());
        apply_corridor_delete(&p, "C", "RD_CORRDELETE").unwrap();
        let after = rfc3339(secs_now());
        let listed = deleted_corridors(&p);
        assert!(listed[0].time >= before && listed[0].time <= after, "the delete's time: {} not in {before}..={after}", listed[0].time);

        // Delete A, then B: B is listed first.
        surface_file(&p, "A");
        surface_file(&p, "B");
        apply_surface_delete(&p, "A", "RD_SURFDELETE").unwrap();
        apply_surface_delete(&p, "B", "RD_SURFDELETE").unwrap();
        let names: Vec<String> = deleted_surfaces(&p).into_iter().map(|d| d.name).collect();
        assert_eq!(names[..2], ["B", "A"], "{names:?}");

        // The full time decides, not the printed second: T is 0.8 s after U
        // and both print the same second.
        let dir = root.path().join("crafted");
        std::fs::create_dir_all(&dir).unwrap();
        for (name, nanos) in [("U", 100_000_000u32), ("T", 900_000_000u32)] {
            let path = dir.join(format!("{name}.json"));
            std::fs::write(&path, format!(r#"{{"name":"{name}"}}"#)).unwrap();
            stamp(&path, SystemTime::UNIX_EPOCH + std::time::Duration::new(1_700_000_000, nanos));
        }
        let names: Vec<String> = deleted_items(&dir).into_iter().map(|d| d.name).collect();
        assert_eq!(names, ["T", "U"]);
    }

    fn profile(alignment: &str, name: &str) -> ProfileData {
        ProfileData {
            name: name.into(),
            alignment: alignment.into(),
            pvis: vec![crate::profile::Pvi::new(0.0, 5.0), crate::profile::Pvi::new(100.0, 5.0)],
            ..Default::default()
        }
    }

    /// A rename is a version-history save: the manifest has the pair and the
    /// files; the new name carries the profiles, the offset's link and the
    /// views; Restore puts the old name back, with the pair reversed so a
    /// watcher moves the drawing back, and the new name can be used again.
    #[test]
    fn an_alignment_rename_is_recorded_carried_and_restored() {
        use crate::alignment::OffsetOf;

        let root = crate::test_support::TempDir::new("history-rename");
        let p = Project::new("P", root.path());
        p.save_alignment(&line("Main")).unwrap();
        p.save_alignment(&AlignmentData {
            offset_of: Some(OffsetOf { parent: "Main".into(), offset: 5.0, ..Default::default() }),
            ..line("Off")
        })
        .unwrap();
        p.save_profile(&profile("Main", "FG")).unwrap();
        std::fs::write(
            root.path().join("profileviews.json"),
            r#"[{"name":"PV","alignment":"Main"},{"name":"PV2","alignment":"Off","crossings":[{"alignment":"Main","profile":"FG"}]}]"#,
        )
        .unwrap();

        // A report template of the alignment follows the rename and its Restore.
        use crate::report_creator as rc;
        let mut template = rc::Template::new("Main stations", rc::sources::SourceKind::AlignmentStations);
        template.params.object = Some("main".into());
        rc::save_template(root.path(), "Main stations", &template).unwrap();
        let object = || rc::load_template(root.path(), "Main stations").unwrap().1.params.object;

        let e = apply_rename_alignment(&p, "Main", "off", "Editor Rename").unwrap_err();
        assert!(e.contains("already an alignment named 'off'"), "{e}");
        let e = apply_rename_alignment(&p, "Main", "A/B", "Editor Rename").unwrap_err();
        assert!(e.contains("can't be an alignment name"), "{e}");
        assert!(saves(&p).is_empty(), "a refusal records nothing");

        let recorded = apply_rename_alignment(&p, "Main", "Highway", "Editor Rename").unwrap();
        assert_eq!((recorded.applied.old.as_str(), recorded.applied.new.as_str()), ("Main", "Highway"));
        assert!(p.alignment("Main").is_err() && p.alignment("Highway").is_ok());
        assert_eq!(p.profiles("Highway")[0].alignment, "Highway");
        assert!(p.profiles("Main").is_empty());
        assert_eq!(p.alignment("Off").unwrap().offset_of.unwrap().parent, "Highway");
        let views = std::fs::read_to_string(root.path().join("profileviews.json")).unwrap();
        assert!(!views.contains("Main") && views.contains("Highway"), "{views}");

        assert_eq!(object().as_deref(), Some("Highway"));
        let entry = saves(&p).into_iter().find(|s| s.id == recorded.save.id).unwrap();
        assert_eq!(entry.renamed, [["Main".to_string(), "Highway".to_string()]]);
        assert!(entry.alignments.contains(&"Off".to_string()));
        assert!(entry.files.iter().any(|f| f.path == "align/Main.json" && f.existed));
        assert!(entry.files.iter().any(|f| f.path == "align/Highway.json" && !f.existed));
        assert!(entry.files.iter().any(|f| f.path == "profile/Main/FG.json" && f.existed));
        assert!(finished(&p, &entry.id));

        let restored = restore(&p, &recorded.save.id).unwrap();
        assert_eq!(restored.save.renamed, [["Highway".to_string(), "Main".to_string()]]);
        assert_eq!(object().as_deref(), Some("main"), "the template as it was");
        assert!(p.alignment("Main").is_ok() && p.alignment("Highway").is_err());
        assert_eq!(p.profiles("Main")[0].alignment, "Main");
        assert_eq!(p.alignment("Off").unwrap().offset_of.unwrap().parent, "Main");
        let views = std::fs::read_to_string(root.path().join("profileviews.json")).unwrap();
        assert!(views.contains("Main") && !views.contains("Highway"), "{views}");

        // The emptied folders the Restore left don't block the same rename.
        apply_rename_alignment(&p, "Main", "Highway", "Editor Rename").unwrap();
        assert_eq!(p.profiles("Highway").len(), 1);
    }

    #[test]
    fn a_profile_rename_is_recorded_carried_and_restored() {
        let root = crate::test_support::TempDir::new("history-rename-profile");
        let p = Project::new("P", root.path());
        p.save_alignment(&line("Main")).unwrap();
        p.save_profile(&profile("Main", "FG")).unwrap();
        p.save_profile(&profile("Main", "EG")).unwrap();
        std::fs::write(
            root.path().join("profileviews.json"),
            r#"[{"name":"PV","alignment":"Main","band":{"type":"Pair","surface":"EG","layout":"FG"}}]"#,
        )
        .unwrap();

        let e = apply_rename_profile(&p, "Main", "FG", "eg", "Editor Rename").unwrap_err();
        assert!(e.contains("already a profile named 'eg'"), "{e}");
        let e = apply_rename_profile(&p, "Main", "Nope", "X", "Editor Rename").unwrap_err();
        assert!(e.contains("No profile"), "{e}");
        assert!(saves(&p).is_empty());

        let recorded = apply_rename_profile(&p, "Main", "FG", "Finished", "Editor Rename").unwrap();
        let names: Vec<String> = p.profiles("Main").into_iter().map(|q| q.name).collect();
        assert_eq!(names, ["EG", "Finished"]);
        let views = std::fs::read_to_string(root.path().join("profileviews.json")).unwrap();
        assert!(views.contains("Finished") && !views.contains("\"FG\""), "{views}");
        let entry = saves(&p).into_iter().find(|s| s.id == recorded.save.id).unwrap();
        assert!(entry.renamed.is_empty());
        assert_eq!(entry.alignments, ["Main"]);
        assert!(entry.files.iter().any(|f| f.path == "profile/Main/FG.json" && f.existed));
        assert!(entry.files.iter().any(|f| f.path == "profile/Main/Finished.json" && !f.existed));

        restore(&p, &recorded.save.id).unwrap();
        let names: Vec<String> = p.profiles("Main").into_iter().map(|q| q.name).collect();
        assert_eq!(names, ["EG", "FG"]);
        let views = std::fs::read_to_string(root.path().join("profileviews.json")).unwrap();
        assert!(views.contains("\"FG\""), "{views}");
    }

    /// A loose file or the staging folder in the history folder is not a
    /// save, as in [`saves`] (#2282).
    #[test]
    fn save_ids_lists_only_save_folders() {
        let root = crate::test_support::TempDir::new("history-save-ids");
        let p = Project::new("P", root.path());
        p.save_alignment(&line("Main")).unwrap();
        let recorded = apply_profile_delete(&p, "Main", "Nope", "x");
        assert!(recorded.is_err());
        let hist = p.dir.join(HISTORY_DIR);
        std::fs::create_dir_all(hist.join("20240101-000000-1")).unwrap();
        std::fs::create_dir_all(hist.join(".staging")).unwrap();
        std::fs::write(hist.join("notes.txt"), b"x").unwrap();
        assert_eq!(save_ids(&p), ["20240101-000000-1"]);
    }

    /// A profile delete is a version-history save: the file is copied into
    /// the entry before it moves, offset profiles stop following, and
    /// Restore puts the profile and the follow link back.
    #[test]
    fn a_profile_delete_is_recorded_moved_and_restored() {
        use crate::profile::ProfileLink;

        let root = crate::test_support::TempDir::new("history-profile-delete");
        let p = Project::new("P", root.path());
        p.save_alignment(&line("Main")).unwrap();
        p.save_profile(&profile("Main", "FG")).unwrap();
        let mut edge = profile("Main", "Edge");
        edge.offset_of = Some(ProfileLink { parent: "FG".into(), dz: -0.5 });
        p.save_profile(&edge).unwrap();

        let recorded = apply_profile_delete(&p, "Main", "FG", "Editor Delete Profile").unwrap();
        // The move keeps the file, as an alignment delete does.
        assert!(recorded.applied.bin.join("FG.json").exists(), "{}", recorded.applied.bin.display());
        assert!(!p.profiles("Main").iter().any(|q| q.name == "FG"));
        assert_eq!(recorded.applied.unlinked, ["Edge"]);
        assert!(p.profiles("Main").into_iter().find(|q| q.name == "Edge").unwrap().offset_of.is_none(), "the follower is static now");

        // The entry kept the profile's file and the follower's.
        let entry = saves(&p).into_iter().find(|s| s.id == recorded.save.id).unwrap();
        assert_eq!(entry.label, "Editor Delete Profile");
        assert!(entry.files.iter().any(|f| f.path == "profile/Main/FG.json" && f.existed));
        assert!(entry.files.iter().any(|f| f.path == "profile/Main/Edge.json" && f.existed));
        assert!(finished(&p, &entry.id), "the watcher can read it");

        // Restore puts the profile and the follow link back.
        restore(&p, &recorded.save.id).unwrap();
        assert!(p.profiles("Main").iter().any(|q| q.name == "FG"), "the deleted profile is back");
        assert!(p.profiles("Main").into_iter().find(|q| q.name == "Edge").unwrap().offset_of.is_some(), "the offset follows again");
    }

    /// A corridor that uses the profile refuses the delete, before the
    /// history entry is written.
    #[test]
    fn a_profile_a_corridor_uses_is_refused() {
        use crate::corridor::CorridorData;

        let root = crate::test_support::TempDir::new("history-profile-delete-corridor");
        let p = Project::new("P", root.path());
        p.save_alignment(&line("Main")).unwrap();
        p.save_profile(&profile("Main", "FG")).unwrap();
        let corridor = CorridorData {
            name: "C".into(),
            alignment: "Main".into(),
            profile: "FG".into(),
            assembly: "Road".into(),
            surface: None,
            start: None,
            end: None,
            frequency: 10.0,
            targets: vec![],
            elevation_targets: vec![],
            regions: vec![],
            slots: Default::default(),
            curve_frequency: None,
        };
        std::fs::create_dir_all(p.dir.join("corridor")).unwrap();
        std::fs::write(p.dir.join("corridor").join("C.json"), serde_json::to_string(&corridor).unwrap()).unwrap();

        let e = apply_profile_delete(&p, "Main", "FG", "Editor Delete Profile").unwrap_err();
        assert!(e.contains("corridor 'C'"), "{e}");
        assert!(p.profiles("Main").iter().any(|q| q.name == "FG"), "nothing moved");
        assert!(saves(&p).is_empty(), "nothing recorded");
    }
}