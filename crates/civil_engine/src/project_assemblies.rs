// SPDX-License-Identifier: LGPL-2.1-or-later
//! Project copies of composer assemblies (composer plan, phase 5b).
//!
//! The library is the only place assemblies and subassemblies are edited;
//! a project holds read-only copies (answer 3, #1474), so Update never
//! overwrites local work. Saving an assembly to the project copies its file
//! and every subassembly it uses, one record per name:
//!
//! ```text
//! <library>/assemblies/<name>.json      <project>/composer/assemblies/<name>.json
//! <library>/<name>.json                 <project>/composer/subassemblies/<name>.json
//! ```
//!
//! A copy compares with the library by parsed content, not by date or
//! spacing. A library file that is gone does not break the project copy.
//! Names are matched ignoring case; two names differing only in case are a
//! clash and are refused.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::project::Project;
use crate::corridor::{Assembly, ParamOverride};
use crate::subassembly::{find_subassembly, AssemblyFile, PCodeLibrary, Parameter, ParameterValue, SlotUse, Subassembly};
use crate::{Error, Result};

fn err<T>(m: impl Into<String>) -> Result<T> {
    Err(Error(m.into()))
}

/// One Subassembly Parameter of an assembly's piece, with the value the
/// assembly places ([`Project::assembly_parameters`]).
#[derive(Debug, Clone, PartialEq)]
pub struct PieceParameter {
    /// Counted from 1.
    pub piece: usize,
    pub subassembly: String,
    /// The piece also places a mirrored copy, which takes the same value.
    pub mirrored: bool,
    pub name: String,
    /// The value as a number (a Yes/No 1 or 0, a Choice its position).
    pub value: f64,
    /// The subassembly's definition: its type, unit and choices.
    pub definition: Parameter,
    /// The piece's value as written (`true`, `Mountable`, `Width*2`).
    pub written: ParameterValue,
}

impl PieceParameter {
    /// The value as the tables show it, by its type (`Yes`, `Mountable`, `3.5`).
    pub fn shown(&self) -> String {
        if self.definition.kind.numeric() {
            format!("{}", self.value)
        } else {
            self.definition.shown(&self.written)
        }
    }
}

/// Which kind of record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordKind {
    Assembly,
    Subassembly,
}

/// How a project copy stands against the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyState {
    /// Same content as the library file.
    Current,
    /// The library file differs: it has been edited since the copy.
    Newer,
    /// The library file no longer exists. The copy still works.
    Gone,
    /// The library file exists but cannot be read or parsed (a parse error,
    /// a version this build does not read, an unknown field). It cannot
    /// update the copy; the copy keeps working.
    Unreadable,
}

/// One record's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyStatus {
    pub kind: RecordKind,
    pub name: String,
    pub state: CopyState,
}

/// What an update did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateReport {
    /// Records rewritten from the library (changed or newly needed).
    pub updated: Vec<CopyStatus>,
    /// Records whose library file is gone; left as they are.
    pub gone: Vec<CopyStatus>,
    /// Corridors that use the assembly, by name.
    pub corridors: Vec<String>,
}

fn safe_file_name(name: &str) -> Result<()> {
    // Spaces at the ends are refused too: the copy is looked up by its
    // trimmed name (commands trim what is typed), so `' Road '` could never
    // be named again.
    if name.trim() != name {
        return err(format!("'{name}' has spaces at its ends, so it cannot name a project copy"));
    }
    let bad = name.is_empty()
        || crate::names::windows_name_problem(name).is_some()
        || name == "."
        || name == ".."
        || name.starts_with('.');
    if bad {
        return err(format!("'{name}' cannot be a file name"));
    }
    Ok(())
}

fn read_value(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Whether the library's record at `path` loads as the thing Update would
/// copy (the same call the copy makes).
fn loads(kind: RecordKind, path: &Path) -> bool {
    match kind {
        RecordKind::Assembly => AssemblyFile::load(path).is_ok(),
        RecordKind::Subassembly => Subassembly::load(path).is_ok(),
    }
}

/// The `.json` files in `dir` as (name without extension, path), sorted.
fn json_files(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = crate::names::sorted_paths(dir)
        .into_iter()
        // The composer lists `.JSON` files too; a piece saved with that
        // spelling is still a piece here.
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("json")))
        .filter_map(|p| Some((p.file_stem()?.to_str()?.to_string(), p)))
        .collect();
    out.sort_by_key(|(n, _)| n.to_lowercase());
    out
}

/// The file in `dir` called `name`: exact spelling first, then ignoring case.
fn find_file(dir: &Path, name: &str) -> Option<(String, PathBuf)> {
    let files = json_files(dir);
    let name = name.trim();
    files
        .iter()
        .find(|(n, _)| n == name)
        .or_else(|| files.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)))
        .cloned()
}

fn copy_file(from: &Path, to: &Path) -> Result<()> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|e| Error(format!("Cannot create {}: {e}", dir.display())))?;
    }
    // Copy into the project the way the project writes its own files: a
    // failure (disk full, read-only copy) leaves the copy that was there, so
    // Save to project and Update never truncate a working assembly.
    let bytes = std::fs::read(from).map_err(|e| Error(format!("Cannot read {}: {e}", from.display())))?;
    crate::project::write_atomic(to, bytes).map_err(Error)
}

/// The library's folders for assemblies and subassemblies.
fn lib_assemblies(library: &Path) -> PathBuf {
    library.join("assemblies")
}

impl Project {
    fn composer_dir(&self, kind: RecordKind) -> PathBuf {
        self.dir.join("composer").join(match kind {
            RecordKind::Assembly => "assemblies",
            RecordKind::Subassembly => "subassemblies",
        })
    }

    /// Save an assembly made in the project (an intersection's lanes or
    /// roadside cut, [`crate::intersection::split_assembly`]) as a project
    /// copy, beside the subassembly copies it uses.
    pub fn save_derived_assembly(&self, file: &AssemblyFile) -> Result<()> {
        let dir = self.composer_dir(RecordKind::Assembly);
        let path = find_file(&dir, &file.name).map_or_else(|| dir.join(format!("{}.json", file.name)), |(_, p)| p);
        file.save(&path)
    }

    /// Names of the assemblies saved in this project, sorted.
    pub fn assembly_copies(&self) -> Vec<String> {
        json_files(&self.composer_dir(RecordKind::Assembly)).into_iter().map(|(n, _)| n).collect()
    }

    /// Names of the subassemblies saved in this project, sorted.
    pub fn subassembly_copies(&self) -> Vec<String> {
        json_files(&self.composer_dir(RecordKind::Subassembly)).into_iter().map(|(n, _)| n).collect()
    }

    fn project_codes_path(&self) -> PathBuf {
        self.dir.join("composer").join(PCodeLibrary::FILE_NAME)
    }

    fn project_codes_file(&self) -> Result<Option<PCodeLibrary>> {
        let p = self.project_codes_path();
        if p.is_file() { PCodeLibrary::load(&p).map(Some) } else { Ok(None) }
    }

    /// The P-codes the project's copies resolve with: `composer/codes.json`
    /// (merged from the library on Save and Update), else the starter codes.
    /// An unreadable file is an error.
    pub fn project_codes(&self) -> Result<PCodeLibrary> {
        Ok(self.project_codes_file()?.unwrap_or_default())
    }

    /// Project copy `name` resolved with the project's codes: the assembly
    /// it places and the slots its points use.
    pub fn resolve_assembly_copy(&self, name: &str) -> Result<(Assembly, Vec<SlotUse>)> {
        let (file, subs) = self.load_assembly_copy(name)?;
        let codes = self.project_codes()?;
        file.resolve_slots(&subs, &codes)
    }

    /// Project copy `name` resolved as a corridor region with `overrides`
    /// places it ([`AssemblyFile::with_overrides`]): the assembly and the
    /// slots its points use. No overrides is [`Self::resolve_assembly_copy`].
    pub fn resolve_assembly_variant(&self, name: &str, overrides: &[ParamOverride]) -> Result<(Assembly, Vec<SlotUse>)> {
        if overrides.is_empty() {
            return self.resolve_assembly_copy(name);
        }
        let (file, subs) = self.load_assembly_copy(name)?;
        let codes = self.project_codes()?;
        file.with_overrides(overrides)?.resolve_slots(&subs, &codes).map_err(|e| Error(format!("With the region's overrides: {e}")))
    }

    /// Every Subassembly Parameter of project copy `name`, piece by piece in
    /// the file's order, with the value the assembly places (the piece's own
    /// value, else the subassembly's): what a corridor region may override.
    pub fn assembly_parameters(&self, name: &str) -> Result<Vec<PieceParameter>> {
        let (file, subs) = self.load_assembly_copy(name)?;
        let mut out = Vec::new();
        for (i, piece) in file.pieces.iter().enumerate() {
            let sub = find_subassembly(&subs, &piece.subassembly)?;
            let values = sub.parameter_values(&piece.values).map_err(|e| Error(format!("Piece {} ('{}'): {e}", i + 1, sub.name)))?;
            for (name, value) in values {
                let Some(definition) = sub.parameters.iter().find(|p| p.name == name).cloned() else { continue };
                let written = piece.values.iter().find(|v| v.name == name).map_or_else(|| definition.value.clone(), |v| v.value.clone());
                out.push(PieceParameter { piece: i + 1, subassembly: sub.name.clone(), mirrored: piece.mirror, name, value, definition, written });
            }
        }
        Ok(out)
    }

    /// Load a project copy and the subassembly copies it uses, ready for
    /// [`AssemblyFile::resolve`]. Reads the project only: the library is not
    /// needed.
    pub fn load_assembly_copy(&self, name: &str) -> Result<(AssemblyFile, Vec<Subassembly>)> {
        let Some((_, path)) = find_file(&self.composer_dir(RecordKind::Assembly), name) else {
            return err(format!("The project has no assembly named '{name}'"));
        };
        let file = AssemblyFile::load(&path)?;
        let mut subs = Vec::new();
        for piece in &file.pieces {
            let Some((_, p)) = find_file(&self.composer_dir(RecordKind::Subassembly), &piece.subassembly) else {
                return err(format!(
                    "The project copy of assembly '{}' is missing its subassembly '{}'",
                    file.name, piece.subassembly
                ));
            };
            if !subs.iter().any(|s: &Subassembly| s.name.eq_ignore_ascii_case(&piece.subassembly)) {
                subs.push(Subassembly::load(&p)?);
            }
        }
        Ok((file, subs))
    }

    /// Copy library assembly `name` and every subassembly it uses into the
    /// project, replacing earlier copies of the same names. `updated` lists
    /// every record written; `corridors` names the corridors affected by a
    /// record whose content actually changed (see [`Project::update_assembly_copy`]).
    /// Refuses, writing nothing, when a name differs from one already in the
    /// project (or in the same plan) only in case, or the library lacks a
    /// subassembly the assembly uses.
    pub fn save_assembly_copy(&self, library: &Path, name: &str) -> Result<UpdateReport> {
        self.write_copy(library, name, false, true)
    }

    /// Copy assembly `name` into the project from the library folder
    /// `library` ([`Self::save_assembly_copy`]) or, when the folder has no
    /// such assembly, from the built-in starters ([`crate::starter`]), so a
    /// library made before a starter existed still offers it and is not
    /// changed. Returns the copy's name and one line per record written.
    ///
    /// A starter's subassembly the project already has a copy of (by name,
    /// ignoring case) is kept as it is, so the corridors that use it do not
    /// change; the codes the starters use are added to the project's
    /// `codes.json` when it has one without them.
    pub fn copy_library_assembly(&self, library: &Path, name: &str) -> Result<(String, Vec<String>)> {
        let name = name.trim();
        if find_file(&lib_assemblies(library), name).is_some() {
            let report = self.save_assembly_copy(library, name)?;
            let copied = report
                .updated
                .iter()
                .find(|r| r.kind == RecordKind::Assembly)
                .map(|r| r.name.clone())
                .unwrap_or_else(|| name.to_owned());
            let word = |k: RecordKind| if k == RecordKind::Assembly { "assembly" } else { "subassembly" };
            let lines = report.updated.iter().map(|r| format!("{} '{}' copied from the library", word(r.kind), r.name)).collect();
            return Ok((copied, lines));
        }
        let Some((file, subs)) = crate::starter::assembly(name) else {
            return err(format!("The library has no assembly named '{name}'"));
        };
        if let Some((have, _)) = find_file(&self.composer_dir(RecordKind::Assembly), &file.name) {
            return Ok((have, Vec::new()));
        }
        // Refuse a resolve failure before writing anything.
        file.resolve_with(&subs, &PCodeLibrary::default())?;
        let write = |kind: RecordKind, n: &str, text: String| -> Result<()> {
            let to = self.composer_dir(kind).join(format!("{n}.json"));
            if let Some(dir) = to.parent() {
                std::fs::create_dir_all(dir).map_err(|e| Error(format!("Cannot create {}: {e}", dir.display())))?;
            }
            crate::project::write_atomic(&to, text.into_bytes()).map_err(Error)
        };
        if let Some(mut codes) = self.project_codes_file()? {
            let starter = PCodeLibrary::default();
            let mut changed = false;
            for c in &starter.points {
                if codes.find_point(&c.name).is_none() {
                    codes.points.push(c.clone());
                    changed = true;
                }
            }
            for l in &starter.links {
                if codes.find_link(l).is_none() {
                    codes.links.push(l.clone());
                    changed = true;
                }
            }
            if changed {
                codes.save(&self.project_codes_path())?;
            }
        }
        let mut lines = Vec::new();
        for sub in &subs {
            if find_file(&self.composer_dir(RecordKind::Subassembly), &sub.name).is_some() {
                lines.push(format!("subassembly '{}' kept: the project already has it", sub.name));
                continue;
            }
            write(RecordKind::Subassembly, &sub.name, to_json(sub)?)?;
            lines.push(format!("subassembly '{}' copied from the starter library", sub.name));
        }
        write(RecordKind::Assembly, &file.name, to_json(&file)?)?;
        lines.push(format!("assembly '{}' copied from the starter library", file.name));
        Ok((file.name, lines))
    }

    /// Plan and write the copy. `lenient`: a subassembly missing from the
    /// library is skipped (and listed in `gone`) when the project already has
    /// its copy. `all`: report every written record, not just changed ones.
    fn write_copy(&self, library: &Path, name: &str, lenient: bool, all: bool) -> Result<UpdateReport> {
        let Some((_, asm_path)) = find_file(&lib_assemblies(library), name) else {
            return err(format!("The library has no assembly named '{name}'"));
        };
        let file = AssemblyFile::load(&asm_path)?;
        safe_file_name(&file.name)?;
        let mut report = UpdateReport::default();
        // Plan every copy before writing any.
        let mut plan: Vec<(RecordKind, String, PathBuf)> = vec![(RecordKind::Assembly, file.name.clone(), asm_path)];
        for piece in &file.pieces {
            let found = lib_subassembly(library, &piece.subassembly)?;
            let Some((lib_name, path)) = found else {
                let have = find_file(&self.composer_dir(RecordKind::Subassembly), &piece.subassembly);
                match have {
                    Some((n, _)) if lenient => {
                        if !report.gone.iter().any(|g| g.name == n) {
                            report.gone.push(CopyStatus { kind: RecordKind::Subassembly, name: n, state: CopyState::Gone });
                        }
                        continue;
                    }
                    _ => {
                        return err(format!(
                            "Assembly '{}' uses subassembly '{}', which the library does not have",
                            file.name, piece.subassembly
                        ))
                    }
                }
            };
            safe_file_name(&lib_name)?;
            if !plan.iter().any(|(k, n, _)| *k == RecordKind::Subassembly && *n == lib_name) {
                plan.push((RecordKind::Subassembly, lib_name, path));
            }
        }
        for (i, (kind, n, _)) in plan.iter().enumerate() {
            if let Some((_, other, _)) = plan[i + 1..].iter().find(|(k, o, _)| k == kind && o.eq_ignore_ascii_case(n)) {
                return err(format!(
                    "Assembly '{}' uses {} '{n}' and '{other}', which differ only in case. Rename one in the library.",
                    file.name,
                    kind_word(*kind)
                ));
            }
            let existing = json_files(&self.composer_dir(*kind));
            if let Some((other, _)) = existing.iter().find(|(o, _)| o != n && o.eq_ignore_ascii_case(n)) {
                return err(format!(
                    "The project already has {} '{other}'; '{n}' differs only in case. Rename one in the library.",
                    kind_word(*kind)
                ));
            }
        }
        // Refuse before writing anything if a library file will not load, so a
        // good project copy is never replaced by an unreadable one.
        for (kind, n, path) in &plan {
            let ok = match kind {
                RecordKind::Assembly => AssemblyFile::load(path).map(|_| ()),
                RecordKind::Subassembly => Subassembly::load(path).map(|_| ()),
            };
            if let Err(e) = ok {
                return err(format!(
                    "The library's {} '{n}' cannot be read, so nothing was copied: {e}",
                    kind_word(*kind)
                ));
            }
        }
        // The library's codes travel with the copies, so a corridor resolves
        // the same side settings the composer showed. The project's own file
        // is read first even when the library has none: a damaged one would
        // leave every copy unable to resolve, so say so before writing.
        let ours = self.project_codes_file()?;
        let lib_codes = PCodeLibrary::path(library);
        let merged = if lib_codes.is_file() {
            let theirs = PCodeLibrary::load(&lib_codes).map_err(|e| Error(format!("The library's codes.json cannot be read, so nothing was copied: {e}")))?;
            let mut merged = ours.unwrap_or_else(|| theirs.clone());
            for c in &theirs.points {
                match merged.points.iter_mut().find(|o| o.name.eq_ignore_ascii_case(&c.name)) {
                    Some(o) => *o = c.clone(),
                    None => merged.points.push(c.clone()),
                }
            }
            for l in &theirs.links {
                if merged.find_link(l).is_none() {
                    merged.links.push(l.clone());
                }
            }
            Some(merged)
        } else {
            None
        };
        if let Some(m) = &merged {
            m.save(&self.project_codes_path())?;
        }
        let mut changed: Vec<CopyStatus> = Vec::new();
        for (kind, n, path) in plan {
            let to = self.composer_dir(kind).join(format!("{n}.json"));
            let same = match (read_value(&to), read_value(&path)) {
                (Some(a), Some(b)) => a == b,
                _ => false,
            };
            copy_file(&path, &to)?;
            let st = CopyStatus { kind, name: n, state: CopyState::Current };
            if !same {
                changed.push(st.clone());
            }
            if all {
                report.updated.push(st);
            }
        }
        if !all {
            report.updated = changed.clone();
        }
        report.corridors = self.corridors_affected(&changed);
        Ok(report)
    }

    /// Corridors using a changed assembly record, or an assembly whose
    /// project copy uses a changed subassembly record (subassemblies are
    /// shared between assemblies). A corridor uses every assembly its
    /// regions name, not only its own: a copy that changes there needs a
    /// rebuild too. Names sorted.
    fn corridors_affected(&self, changed: &[CopyStatus]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for c in self.corridors() {
            let names = c.assembly_names();
            let hit = changed.iter().any(|r| {
                names.iter().any(|name| match r.kind {
                    RecordKind::Assembly => name.eq_ignore_ascii_case(&r.name),
                    RecordKind::Subassembly => find_file(&self.composer_dir(RecordKind::Assembly), name)
                        .and_then(|(_, p)| AssemblyFile::load(&p).ok())
                        .is_some_and(|f| f.pieces.iter().any(|pc| pc.subassembly.eq_ignore_ascii_case(&r.name))),
                })
            });
            if hit && !out.contains(&c.name) {
                out.push(c.name);
            }
        }
        out
    }

    /// How each project copy stands against the library: the assembly
    /// copies, then the subassembly copies, each by content.
    pub fn assembly_copy_status(&self, library: &Path) -> Vec<CopyStatus> {
        let mut out = Vec::new();
        for kind in [RecordKind::Assembly, RecordKind::Subassembly] {
            let lib_dir = match kind {
                RecordKind::Assembly => lib_assemblies(library),
                RecordKind::Subassembly => library.to_path_buf(),
            };
            for (name, path) in json_files(&self.composer_dir(kind)) {
                let state = match find_file(&lib_dir, &name).filter(|(n, _)| kind == RecordKind::Assembly || n != "codes") {
                    None => CopyState::Gone,
                    // The loader, not just the JSON, says whether Update
                    // could use the file: a version this build does not read
                    // or an unknown field is as unusable as a parse error.
                    Some((_, lib_path)) => {
                        if !loads(kind, &lib_path) {
                            CopyState::Unreadable
                        } else {
                            match (read_value(&path), read_value(&lib_path)) {
                                (Some(a), Some(b)) if a == b => CopyState::Current,
                                _ => CopyState::Newer,
                            }
                        }
                    }
                };
                out.push(CopyStatus { kind, name, state });
            }
        }
        out
    }

    /// Update assembly copy `name` from the library: rewrite every record of
    /// it that differs, and copy any subassembly the library's assembly now
    /// uses. A record whose library file is gone is kept as it is and listed
    /// in `gone` (this assembly's records only); the rest still updates. With
    /// the library assembly gone, nothing is written. `corridors` names those
    /// affected by a rewritten record, shared subassemblies included, so the
    /// caller can say what to rebuild.
    ///
    /// A project copy that cannot be read is repaired, not refused: the
    /// library is the copy's source of truth, and Update is how the window
    /// replaces a copy. Its own pieces are unknown then, so the library's
    /// assembly says which records this update covers.
    pub fn update_assembly_copy(&self, library: &Path, name: &str) -> Result<UpdateReport> {
        // Update replaces a copy; it never creates one (that is Save to
        // project's job). A damaged copy still counts as one.
        if !self.assembly_copies().iter().any(|c| c.eq_ignore_ascii_case(name)) {
            return err(format!("The project has no assembly named '{name}'"));
        }
        let lib_asm = find_file(&lib_assemblies(library), name);
        // The subassembly names the project copy uses; from the copy when it
        // loads, else from the library assembly it is about to become.
        let mine_subs: Vec<String> = match self.load_assembly_copy(name) {
            Ok((_, subs)) => subs.into_iter().map(|s| s.name).collect(),
            Err(_) => lib_asm
                .as_ref()
                .and_then(|(_, path)| AssemblyFile::load(path).ok())
                .map(|file| file.pieces.into_iter().map(|p| p.subassembly).collect())
                .unwrap_or_default(),
        };
        let mut report = if lib_asm.is_some() {
            self.write_copy(library, name, true, false)?
        } else {
            UpdateReport::default()
        };
        // Gone records of this assembly: its own file and every sub it uses.
        let status = self.assembly_copy_status(library);
        let mine = |s: &CopyStatus| match s.kind {
            RecordKind::Assembly => s.name.eq_ignore_ascii_case(name),
            RecordKind::Subassembly => mine_subs.iter().any(|b| b.eq_ignore_ascii_case(&s.name)),
        };
        for s in status.into_iter().filter(|s| s.state == CopyState::Gone && mine(s)) {
            if !report.gone.iter().any(|g| g.kind == s.kind && g.name.eq_ignore_ascii_case(&s.name)) {
                report.gone.push(s);
            }
        }
        // The one update model: a corridor whose assembly changed is out of
        // date until it is rebuilt (the plugin rebuilds the ones set to
        // rebuild after a save, like after an alignment save).
        for c in &report.corridors {
            let _ = crate::corridor_state::mark_out_of_date(&self.dir, c, &format!("Assembly '{name}' was updated from the library"));
        }
        Ok(report)
    }

    /// The project files an update of assembly copy `name` may rewrite: the
    /// copy itself, the subassembly copies it uses, and the project's
    /// `codes.json`. For the version history's snapshot before an update.
    pub fn assembly_copy_files(&self, name: &str) -> Vec<PathBuf> {
        let mut files = vec![self.composer_dir(RecordKind::Assembly).join(format!("{name}.json"))];
        if let Some((stored, path)) = find_file(&self.composer_dir(RecordKind::Assembly), name) {
            files[0] = path;
            if let Ok((_, subs)) = self.load_assembly_copy(&stored) {
                for s in subs {
                    files.push(self.composer_dir(RecordKind::Subassembly).join(format!("{}.json", s.name)));
                }
            }
        }
        files.push(self.project_codes_path());
        files
    }

    /// Corridors whose assembly is `assembly`, ignoring case.
    pub fn corridors_using_assembly(&self, assembly: &str) -> Vec<String> {
        self.corridors().into_iter().filter(|c| c.assembly.eq_ignore_ascii_case(assembly)).map(|c| c.name).collect()
    }
}

/// The library's subassembly file `name` (not `codes.json`): exact spelling
/// first, then ignoring case. Two files differing only in case with no exact
/// match are ambiguous and refused.
fn lib_subassembly(library: &Path, name: &str) -> Result<Option<(String, PathBuf)>> {
    let files: Vec<(String, PathBuf)> = json_files(library).into_iter().filter(|(n, _)| n != "codes").collect();
    let name = name.trim();
    if let Some(f) = files.iter().find(|(n, _)| n == name) {
        return Ok(Some(f.clone()));
    }
    let hits: Vec<_> = files.iter().filter(|(n, _)| n.eq_ignore_ascii_case(name)).collect();
    match hits.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some((*one).clone())),
        many => err(format!(
            "The library has {} for '{name}'; rename one",
            many.iter().map(|(n, _)| format!("'{n}'")).collect::<Vec<_>>().join(" and ")
        )),
    }
}

/// Pretty JSON, as the composer's Save writes it.
fn to_json<T: serde::Serialize>(value: &T) -> Result<String> {
    serde_json::to_string_pretty(value).map_err(|e| Error(e.to_string()))
}

fn kind_word(k: RecordKind) -> &'static str {
    match k {
        RecordKind::Assembly => "an assembly",
        RecordKind::Subassembly => "a subassembly",
    }
}

#[path = "assembly_tie.rs"]
mod tie;
pub use tie::{used_by_text, AssemblyUse, PieceSwap};

#[path = "assembly_rename.rs"]
mod rename;
pub use rename::AssemblyRenamed;
