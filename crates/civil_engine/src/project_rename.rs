// SPDX-License-Identifier: GPL-3.0-or-later
//! Renaming an alignment or a profile in a project folder, with everything
//! that belongs to it or names it. The plugin's `RD_ALIGNRENAME` and
//! `RD_PROFRENAME` and the editor window's Rename both do it through these,
//! so they carry the same links. Drawing, undo groups and messages stay
//! with the caller; the editor records the files first
//! ([`Project::rename_alignment_files`], [`Project::rename_profile_files`])
//! so a version-history Restore can put the old name back.
//!
//! Views and section views are rewritten as JSON, field by field, because
//! their types belong to the plugin.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::alignment::AlignmentData;
use crate::corridor::CorridorData;
use crate::names::{file_stem, find_stored};
use crate::profile::ProfileData;
use crate::project::Project;
use crate::section::SampleLines;

/// What a path in [`Project::rename_alignment`] holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// The alignment's own file (rewritten with the new name).
    Alignment,
    /// A side file, copied as it is.
    File,
    /// Folders whose JSON files name the alignment.
    Profiles,
    SampleLines,
}

/// An old path, its new path and how it gets there.
struct RenamePair {
    part: Part,
    from: PathBuf,
    to: PathBuf,
    mode: Move,
}

impl RenamePair {
    /// Where the new content is written: the new path, or the old one when
    /// it's the same file.
    fn target(&self) -> &PathBuf {
        if self.mode == Move::Copy { &self.to } else { &self.from }
    }
}

/// How a renamed file or folder gets to its new path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Move {
    /// The same path: rewrite in place.
    InPlace,
    /// The new path is the old file under another case (a case-insensitive
    /// disk): rewrite in place, then rename.
    Rename,
    /// Write the new path, then remove the old one.
    Copy,
}

impl Move {
    fn of(from: &Path, to: &Path) -> Self {
        if from == to {
            return Move::InPlace;
        }
        let ci = from.to_string_lossy().to_lowercase() == to.to_string_lossy().to_lowercase();
        if ci && to.exists() && same_file(from, to) {
            Move::Rename
        } else {
            Move::Copy
        }
    }
}

/// Whether two paths are the same file (a case-insensitive disk, or equal).
fn same_file(a: &Path, b: &Path) -> bool {
    matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

/// Files (not folders) directly in `dir`, sorted; none if it doesn't exist.
fn files_in(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    v.sort();
    v
}

/// The files in `dir`'s subfolders (a profile folder's `deleted/`, which
/// RD_PROFRESTORE reads), at any depth, as paths relative to `dir`, sorted.
fn sub_files(dir: &Path) -> Vec<PathBuf> {
    fn walk(root: &Path, d: &Path, out: &mut Vec<PathBuf>) {
        for p in std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()) {
            if p.is_dir() {
                for f in files_in(&p) {
                    out.push(f.strip_prefix(root).unwrap_or(&f).to_path_buf());
                }
                walk(root, &p, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

/// Move `from`'s subfolders' files into `to` (a file already there is
/// left where it is), then remove the folders they leave empty.
fn move_sub_files(from: &Path, to: &Path) -> Result<(), String> {
    for rel in sub_files(from) {
        let (src, dst) = (from.join(&rel), to.join(&rel));
        if dst.exists() {
            continue;
        }
        if let Some(d) = dst.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("Cannot create {}: {e}", d.display()))?;
        }
        crate::history::rename(&src, &dst).map_err(|e| format!("Cannot move {}: {e}", src.display()))?;
    }
    // Deepest first; a folder still holding something stays.
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut stack = vec![from.to_path_buf()];
    while let Some(d) = stack.pop() {
        for p in std::fs::read_dir(&d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
            stack.push(p.clone());
            dirs.push(p);
        }
    }
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    for d in dirs {
        let _ = std::fs::remove_dir(&d);
    }
    Ok(())
}

fn copy_file(from: &Path, to: &Path) -> Result<(), String> {
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("Cannot create {}: {e}", d.display()))?;
    }
    // Written whole or not at all: a half copy under the new name would be a
    // damaged record a later open or RD_* command has to report.
    let bytes = std::fs::read(from).map_err(|e| format!("Cannot read {}: {e}", from.display()))?;
    crate::project::write_atomic(to, bytes)
}

/// Move a side file from `old` to `new` if it exists.
fn move_side(old: &Path, new: &Path) -> Result<(), String> {
    if old == new || !old.exists() {
        return Ok(());
    }
    if let Some(d) = new.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("Cannot create {}: {e}", d.display()))?;
    }
    crate::history::rename(old, new).map_err(|e| format!("Cannot move {}: {e}", old.display()))
}

/// After the new content is written at `new`: remove `old`, unless it is the
/// same file, which is renamed to the new spelling instead.
fn drop_old(old: &Path, new: &Path) -> Result<(), String> {
    if old == new || !old.exists() {
        return Ok(());
    }
    if new.exists() && same_file(old, new) {
        crate::history::rename(old, new).map_err(|e| format!("Cannot rename {}: {e}", old.display()))
    } else {
        crate::history::remove_file(old).map_err(|e| format!("Cannot remove {}: {e}", old.display()))
    }
}

fn write_json<T: serde::Serialize>(path: &Path, v: &T) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    }
    let text = crate::finite::json(v, true, &path.display().to_string())?;
    crate::project::write_atomic(path, text)
}

/// Set string field `key` of JSON object `v` to `new` when it matches `is`.
fn set_field(v: &mut Value, key: &str, is: &dyn Fn(&str) -> bool, new: &str) -> bool {
    match v.get_mut(key) {
        Some(f) if f.as_str().is_some_and(is) => {
            *f = Value::String(new.to_owned());
            true
        }
        _ => false,
    }
}

/// Rewrite the array in JSON file `path` element by element; written only
/// when something changed. A missing or unreadable file is left alone.
fn rewrite_array(path: &Path, f: &dyn Fn(&mut Value) -> bool) -> Result<(), String> {
    let Ok(text) = std::fs::read_to_string(path) else { return Ok(()) };
    let Ok(mut v) = serde_json::from_str::<Value>(&text) else { return Ok(()) };
    let Some(items) = v.as_array_mut() else { return Ok(()) };
    let mut changed = false;
    for item in items {
        changed |= f(item);
    }
    if changed { write_json(path, &v) } else { Ok(()) }
}

impl Project {
    fn rename_profile_dir(&self, alignment: &str) -> PathBuf {
        self.dir.join("profile").join(file_stem(alignment))
    }

    fn rename_sample_dir(&self, alignment: &str) -> PathBuf {
        self.dir.join("samplelines").join(file_stem(alignment))
    }

    fn corridor_files(&self) -> Vec<PathBuf> {
        files_in(&self.dir.join("corridor")).into_iter().filter(|p| p.extension().is_some_and(|x| x == "json")).collect()
    }

    fn corridor_records(&self) -> Vec<(PathBuf, CorridorData)> {
        self.corridor_files().into_iter().filter_map(|p| Some((p.clone(), serde_json::from_str(&std::fs::read_to_string(&p).ok()?).ok()?))).collect()
    }

    /// Every file [`Self::rename_alignment`] may write or remove for the
    /// rename of `old` to `new`, whether or not it exists yet: what a
    /// version-history entry has to copy first so a Restore can put the old
    /// name back.
    pub fn rename_alignment_files(&self, old: &str, new: &str) -> Vec<PathBuf> {
        let mut out = self.alignment_files(old);
        out.extend(self.alignment_files(new));
        // The folders' files, and where they will be under the new name (a
        // Restore removes what the rename created, so those are listed too).
        for (from, to) in [
            (self.rename_profile_dir(old), self.rename_profile_dir(new)),
            (self.rename_sample_dir(old), self.rename_sample_dir(new)),
        ] {
            for f in files_in(&from) {
                out.push(to.join(f.file_name().unwrap_or_default()));
                out.push(f);
            }
            out.extend(files_in(&to));
            // Their subfolders (deleted profiles) move with them.
            for rel in sub_files(&from) {
                out.push(to.join(&rel));
                out.push(from.join(&rel));
            }
            out.extend(sub_files(&to).into_iter().map(|rel| to.join(rel)));
        }
        out.extend(self.corridor_files());
        out.push(self.dir.join("profileviews.json"));
        out.push(self.dir.join("sectionviews.json"));
        out.push(self.dir.join("masshauls.json"));
        out.push(self.dir.join("volumetables.json"));
        // View frame groups and the corridors' RME captures name it too.
        out.push(self.dir.join("viewframes.json"));
        out.extend(crate::rme_corridor::capture_files(&self.dir));
        // Intersections, cul-de-sacs, networks, river models and rights of way.
        out.extend(crate::rename_follow::files(&self.dir));
        // Report templates that name it are rewritten.
        out.extend(crate::report_creator::template_files(&self.dir));
        // Offsets that follow it; profiles superimposed from it.
        let is = |n: &str| n.eq_ignore_ascii_case(old);
        for ad in self.alignments() {
            let Some(n) = ad.name.as_deref() else { continue };
            if ad.offset_of.as_ref().is_some_and(|l| is(&l.parent)) {
                out.push(self.alignment_path(n));
            }
            for pr in self.profiles(n) {
                if pr.superimposed_of.as_ref().is_some_and(|l| is(&l.alignment)) {
                    out.push(self.profile_file(&pr.alignment, &pr.name));
                }
            }
        }
        out
    }

    /// Every file [`Self::rename_profile`] may write or remove for the
    /// rename of profile `old` of `alignment` to `new`.
    pub fn rename_profile_files(&self, alignment: &str, old: &str, new: &str) -> Vec<PathBuf> {
        let dir = self.rename_profile_dir(alignment);
        let mut out = vec![
            self.profile_file(alignment, old),
            self.profile_file(alignment, new),
            dir.join(format!("{}.pvi.csv", file_stem(old))),
            dir.join(format!("{}.pvi.csv", file_stem(new))),
            self.dir.join("profileviews.json"),
            self.dir.join("sectionviews.json"),
            self.dir.join("viewframes.json"),
        ];
        out.extend(self.corridor_files());
        // Intersections and cul-de-sacs name their roads' profiles.
        out.extend(crate::rename_follow::files(&self.dir));
        let is = |n: &str| n.eq_ignore_ascii_case(old);
        for ad in self.alignments() {
            let Some(n) = ad.name.as_deref() else { continue };
            for pr in self.profiles(n) {
                let follows = n.eq_ignore_ascii_case(alignment) && pr.offset_of.as_ref().is_some_and(|l| is(&l.parent));
                let superimposed = pr.superimposed_of.as_ref().is_some_and(|l| l.alignment.eq_ignore_ascii_case(alignment) && is(&l.profile));
                if follows || superimposed {
                    out.push(self.profile_file(&pr.alignment, &pr.name));
                }
            }
        }
        out
    }

    fn profile_file(&self, alignment: &str, name: &str) -> PathBuf {
        self.rename_profile_dir(alignment).join(format!("{}.json", file_stem(name)))
    }

    /// Rename an alignment in the project: its file, PI table,
    /// superelevation, drainage factors, profiles (`profile/<a>/`, with
    /// their tables) and sample line groups (`samplelines/<a>/`), and every
    /// reference to it by name: offsets that follow it, corridors (alignment,
    /// width and
    /// elevation targets), profile views and section views (and the
    /// crossings that name it), mass haul views and volume tables, and the
    /// report templates that name it (`params.alignment`, and the object of
    /// an alignment source). Reports are outputs and keep their names.
    ///
    /// Everything new is written before anything old is removed. A rename
    /// to a path that is already the old file (the same name, or a change of
    /// case on a case-insensitive disk) rewrites in place and renames, and
    /// deletes nothing. A destination that already holds something else is
    /// refused before anything is written; an empty leftover folder (what a
    /// Restore leaves) does not count.
    pub fn rename_alignment(&self, data: &AlignmentData, new_name: &str) -> Result<(), String> {
        let old = data.name.clone().unwrap_or_default();
        self.refuse_referenced(crate::datarefs::RefKind::Alignment, None, &old)?;
        let fresh = self.fresh_junctions();
        let pairs = [
            (Part::Alignment, self.alignment_path(&old), self.alignment_path(new_name)),
            (Part::File, self.pi_table_path(&old), self.pi_table_path(new_name)),
            (Part::File, self.super_path(&old), self.super_path(new_name)),
            (Part::File, self.drainage_path(&old), self.drainage_path(new_name)),
            (Part::File, self.super_table_path(&old), self.super_table_path(new_name)),
            (Part::File, self.rail_path(&old), self.rail_path(new_name)),
            (Part::File, self.tables_path(&old), self.tables_path(new_name)),
            (Part::File, self.staoff_path(&old), self.staoff_path(new_name)),
            (Part::File, self.label_overrides_path(&old), self.label_overrides_path(new_name)),
            (Part::Profiles, self.rename_profile_dir(&old), self.rename_profile_dir(new_name)),
            (Part::SampleLines, self.rename_sample_dir(&old), self.rename_sample_dir(new_name)),
        ]
        .map(|(part, from, to)| RenamePair { part, mode: Move::of(&from, &to), from, to });
        for q in &pairs {
            if q.mode == Move::Copy && q.from.exists() && q.to.exists() {
                // A folder a Restore emptied is not in the way, nor one left
                // holding only subfolders (an older rename left `deleted/`
                // behind) whose files the move doesn't clash with.
                if q.to.is_dir() && std::fs::remove_dir(&q.to).is_ok() {
                    continue;
                }
                if q.to.is_dir() && files_in(&q.to).is_empty() && !sub_files(&q.from).iter().any(|rel| q.to.join(rel).exists()) {
                    continue;
                }
                return Err(format!("Cannot rename '{old}' to '{new_name}': {} already exists", q.to.display()));
            }
        }
        let files = || pairs.iter().filter(|q| matches!(q.part, Part::Alignment | Part::File));
        let dirs = || pairs.iter().filter(|q| matches!(q.part, Part::Profiles | Part::SampleLines));
        let is = |n: &str| n.eq_ignore_ascii_case(&old);

        // 1. Write everything new (or rewrite in place).
        write_json(pairs[0].target(), &AlignmentData { name: Some(new_name.to_owned()), ..data.clone() })?;
        for q in pairs.iter().filter(|q| q.part == Part::File && q.mode == Move::Copy && q.from.exists()) {
            copy_file(&q.from, &q.to)?;
        }
        let mut copied: Vec<PathBuf> = Vec::new();
        for q in dirs() {
            for from in files_in(&q.from) {
                let to = q.target().join(from.file_name().unwrap_or_default());
                let json = from.extension().is_some_and(|x| x == "json");
                let text = std::fs::read_to_string(&from).ok();
                let rewritten = match (q.part, json, text.as_deref()) {
                    (Part::Profiles, true, Some(t)) => serde_json::from_str::<ProfileData>(t).ok().map(|mut q| {
                        q.alignment = new_name.to_owned();
                        if let Some(l) = q.superimposed_of.as_mut().filter(|l| is(&l.alignment)) {
                            l.alignment = new_name.to_owned();
                        }
                        serde_json::to_string(&q)
                    }),
                    (Part::SampleLines, true, Some(t)) => serde_json::from_str::<SampleLines>(t).ok().map(|mut g| {
                        g.alignment = new_name.to_owned();
                        serde_json::to_string(&g)
                    }),
                    _ => None,
                };
                match rewritten {
                    Some(t) => {
                        let t = t.map_err(|e| e.to_string())?;
                        if let Some(d) = to.parent() {
                            std::fs::create_dir_all(d).map_err(|e| format!("Cannot create {}: {e}", d.display()))?;
                        }
                        crate::project::write_atomic(&to, t)?;
                    }
                    None if q.mode == Move::Copy => copy_file(&from, &to)?,
                    None => {}
                }
                if q.mode == Move::Copy {
                    copied.push(from);
                }
            }
        }
        for (path, mut c) in self.corridor_records() {
            let mut changed = false;
            for n in std::iter::once(&mut c.alignment)
                .chain(c.targets.iter_mut().map(|t| &mut t.alignment))
                .chain(c.elevation_targets.iter_mut().map(|t| &mut t.alignment))
            {
                if is(n) {
                    *n = new_name.to_owned();
                    changed = true;
                }
            }
            for m in c.slot_maps_mut() {
                changed |= m.rename_alignment(&old, new_name);
            }
            if changed {
                write_json(&path, &c)?;
            }
        }
        rewrite_array(&self.dir.join("profileviews.json"), &|v| {
            let mut changed = set_field(v, "alignment", &is, new_name);
            if let Some(list) = v.get_mut("crossings").and_then(Value::as_array_mut) {
                for c in list {
                    changed |= set_field(c, "alignment", &is, new_name);
                }
            }
            changed
        })?;
        // Section views: their own alignment, and the crossing alignments
        // projected onto them (RD_SECTIONPROJECT ALIGN=).
        rewrite_array(&self.dir.join("sectionviews.json"), &|v| {
            let mut changed = set_field(v, "alignment", &is, new_name);
            if let Some(list) = v.get_mut("crossings").and_then(Value::as_array_mut) {
                for c in list {
                    changed |= set_field(c, "alignment", &is, new_name);
                }
            }
            changed
        })?;
        // Mass haul views (RD_MASSHAUL) are redrawn from their alignment.
        rewrite_array(&self.dir.join("masshauls.json"), &|v| set_field(v, "alignment", &is, new_name))?;
        // Volume tables (RD_VOLUMETABLE) likewise.
        rewrite_array(&self.dir.join("volumetables.json"), &|v| set_field(v, "alignment", &is, new_name))?;
        // View frame groups (RD_VIEWFRAMES) are laid out along it, and
        // their sheets are rebuilt from it (hunt 2: after a rename the
        // group still named the old one, and Create Sheets and Create View
        // Frames refused with `No alignment named '<old>'`).
        rewrite_array(&self.dir.join("viewframes.json"), &|v| set_field(v, "alignment", &is, new_name))?;
        // The corridors' RME captures: the exported lines say the alignment.
        crate::rme_corridor::rename_named(&self.dir, crate::rme_corridor::Named::Alignment, &old, new_name)?;
        // Intersections and cul-de-sacs on it, the networks and river models
        // laid along it, and the rights of way that follow it.
        crate::rename_follow::follow(&self.dir, crate::rename_follow::Renamed::Alignment { old: &old, new: new_name })?;
        for mut child in self.alignments() {
            if let Some(link) = child.offset_of.as_mut().filter(|l| is(&l.parent)) {
                link.parent = new_name.to_owned();
                self.save_alignment(&child)?;
            }
        }
        for ad in self.alignments() {
            let Some(n) = ad.name.as_deref().filter(|n| !is(n) && !n.eq_ignore_ascii_case(new_name)) else { continue };
            for mut pr in self.profiles(n) {
                if let Some(l) = pr.superimposed_of.as_mut().filter(|l| is(&l.alignment)) {
                    l.alignment = new_name.to_owned();
                    self.write_profile(&pr)?;
                }
            }
        }

        // Report templates that name it.
        crate::report_creator::rename_in_templates(&self.dir, crate::report_creator::Named::Alignment, &old, new_name)?;

        // 2. Move what was rewritten in place to its new name.
        for q in pairs.iter().filter(|q| q.mode == Move::Rename && q.from.exists()) {
            crate::history::rename(&q.from, &q.to).map_err(|e| format!("Cannot rename {}: {e}", q.from.display()))?;
        }
        // 3. Remove the old copies.
        for q in files().filter(|q| q.mode == Move::Copy && q.from.exists()) {
            crate::history::remove_file(&q.from).map_err(|e| format!("Cannot remove {}: {e}", q.from.display()))?;
        }
        for f in copied {
            crate::history::remove_file(&f).map_err(|e| format!("Cannot remove {}: {e}", f.display()))?;
        }
        for q in dirs() {
            if q.mode == Move::Copy {
                // Subfolders (deleted profiles) go with the rest, so a
                // restore under the new name finds them and the old name
                // is free again.
                move_sub_files(&q.from, &q.to)?;
                // Only if empty: anything left behind stays.
                let _ = std::fs::remove_dir(&q.from);
            }
        }
        // A junction's inputs are stamped with its roads' names: one that
        // was up to date still is.
        self.restamp_junctions(&fresh);
        Ok(())
    }

    /// Rename profile `old` of `alignment` to `new`: its file and PVI table,
    /// and what names it: the offset profiles that follow it, the profiles
    /// superimposed from it on other alignments, corridors using it (as
    /// theirs or as an elevation target), profile views' bands and the
    /// crossings that mark it on profile and section views. A name already used on the alignment is
    /// refused before anything is written. A change of case alone rewrites
    /// the file in place.
    pub fn rename_profile(&self, alignment: &str, old: &str, new: &str) -> Result<(), String> {
        self.refuse_referenced(crate::datarefs::RefKind::Profile, Some(alignment), old)?;
        let al = self.alignment_stored(alignment)?.name.unwrap_or_else(|| alignment.to_owned());
        let profiles = self.profiles(&al);
        let names: Vec<&str> = profiles.iter().map(|q| q.name.as_str()).collect();
        let i = find_stored(&names, old).ok_or_else(|| format!("No profile '{old}' on '{al}'"))?;
        let mut pr = profiles[i].clone();
        let old = pr.name.clone();
        if profiles.iter().enumerate().any(|(j, q)| j != i && q.name.eq_ignore_ascii_case(new)) {
            return Err(format!("There is already a profile named '{new}' on '{al}'."));
        }
        let dir = self.rename_profile_dir(&al);
        let (po, pn) = (self.profile_file(&al, &old), self.profile_file(&al, new));
        if po != pn && pn.exists() && !same_file(&po, &pn) {
            return Err(format!("Cannot rename '{old}' to '{new}': {} already exists", pn.display()));
        }
        let is = |n: &str| n.eq_ignore_ascii_case(&old);
        let fresh = self.fresh_junctions();

        pr.name = new.to_owned();
        self.write_profile_replacing(&pr, Some(&old))?;
        drop_old(&po, &pn)?;
        move_side(&dir.join(format!("{}.pvi.csv", file_stem(&old))), &dir.join(format!("{}.pvi.csv", file_stem(new))))?;

        // Profiles that follow it, and those superimposed from it.
        for ad in self.alignments() {
            let Some(n) = ad.name else { continue };
            for mut q in self.profiles(&n) {
                let mut changed = false;
                if n.eq_ignore_ascii_case(&al) && !q.name.eq_ignore_ascii_case(new) {
                    if let Some(l) = q.offset_of.as_mut().filter(|l| is(&l.parent)) {
                        l.parent = new.to_owned();
                        changed = true;
                    }
                }
                if let Some(l) = q.superimposed_of.as_mut().filter(|l| l.alignment.eq_ignore_ascii_case(&al) && is(&l.profile)) {
                    l.profile = new.to_owned();
                    changed = true;
                }
                if changed {
                    self.write_profile(&q)?;
                }
            }
        }
        for (path, mut c) in self.corridor_records() {
            let mut changed = false;
            if c.alignment.eq_ignore_ascii_case(&al) && is(&c.profile) {
                c.profile = new.to_owned();
                changed = true;
            }
            for t in c.elevation_targets.iter_mut().filter(|t| t.alignment.eq_ignore_ascii_case(&al) && is(&t.profile)) {
                t.profile = new.to_owned();
                changed = true;
            }
            for m in c.slot_maps_mut() {
                changed |= m.rename_profile(&al, &old, new);
            }
            if changed {
                write_json(&path, &c)?;
            }
        }
        let of_al = |n: &str| n.eq_ignore_ascii_case(&al);
        rewrite_array(&self.dir.join("profileviews.json"), &|v| {
            let mut changed = false;
            // `band` is `{"type": "Pair", "surface": …, "layout": …}`.
            if v.get("alignment").and_then(Value::as_str).is_some_and(of_al) {
                if let Some(band) = v.get_mut("band").filter(|b| b.get("type").and_then(Value::as_str) == Some("Pair")) {
                    changed |= set_field(band, "surface", &is, new);
                    changed |= set_field(band, "layout", &is, new);
                }
                // The profiles the view shows (`profiles`, a list of names).
                if let Some(list) = v.get_mut("profiles").and_then(Value::as_array_mut) {
                    for n in list.iter_mut().filter(|n| n.as_str().is_some_and(is)) {
                        *n = Value::String(new.to_owned());
                        changed = true;
                    }
                }
            }
            if let Some(list) = v.get_mut("crossings").and_then(Value::as_array_mut) {
                for c in list {
                    if c.get("alignment").and_then(Value::as_str).is_some_and(of_al) {
                        changed |= set_field(c, "profile", &is, new);
                    }
                }
            }
            changed
        })?;
        rewrite_array(&self.dir.join("sectionviews.json"), &|v| {
            let mut changed = false;
            if let Some(list) = v.get_mut("crossings").and_then(Value::as_array_mut) {
                for c in list {
                    if c.get("alignment").and_then(Value::as_str).is_some_and(of_al) {
                        changed |= set_field(c, "profile", &is, new);
                    }
                }
            }
            changed
        })?;
        // View frame groups on the alignment that show this profile in
        // their sheets' profile viewports (hunt 2).
        rewrite_array(&self.dir.join("viewframes.json"), &|v| v.get("alignment").and_then(Value::as_str).is_some_and(of_al) && set_field(v, "profile", &is, new))?;
        // Intersections and cul-de-sacs whose road, return or loop uses it.
        crate::rename_follow::follow(&self.dir, crate::rename_follow::Renamed::Profile { alignment: &al, old: &old, new })?;
        self.restamp_junctions(&fresh);
        Ok(())
    }
}
