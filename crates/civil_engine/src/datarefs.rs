// SPDX-License-Identifier: GPL-3.0-or-later
//! Data references (Civil 3D's data shortcuts): another project's
//! alignment, profile or surface used in this project by reference.
//!
//! ```text
//! <project>/references.json   [DataRef]
//! ```
//!
//! A reference names the source project folder (relative to the projects
//! root when it is inside it, else absolute), the object's name there, the
//! name it goes by here and the hash and modified time of the source file
//! when it was last synced. The project's loaders ([`Project::alignments`],
//! [`Project::profiles`], [`Project::surfaces`] and everything built on them)
//! read a referenced object from its source each time, under its local
//! name, so every command, corridor and view sees it like a local one. It is
//! read-only here: a save, rename or delete of it is refused
//! ([`Project::refuse_referenced`]). When the source file changed since the
//! last sync the reference is out of date ([`Project::ref_status`]): what was
//! built from it (corridors) has not followed yet. [`Project::sync_reference`]
//! takes the new hash and marks those corridors out of date, and
//! [`Project::promote_reference`] makes a local copy that no longer follows
//! the source. A reference to a source that is gone stays listed as broken
//! and can still be removed.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::alignment::AlignmentData;
use crate::names::find_named;
use crate::profile::ProfileData;
use crate::project::Project;
use crate::surface::SurfaceData;

/// What a reference points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RefKind {
    Alignment,
    Profile,
    Surface,
}

impl RefKind {
    pub const ALL: [RefKind; 3] = [RefKind::Alignment, RefKind::Profile, RefKind::Surface];

    /// `alignment`, `profile` or `surface` (any case).
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "alignment" | "align" => Ok(Self::Alignment),
            "profile" => Ok(Self::Profile),
            "surface" => Ok(Self::Surface),
            _ => Err(format!("KIND={s}: write alignment, profile or surface")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Alignment => "alignment",
            Self::Profile => "profile",
            Self::Surface => "surface",
        }
    }

    /// `Alignment`, `Profile`, `Surface`.
    pub fn title(self) -> &'static str {
        match self {
            Self::Alignment => "Alignment",
            Self::Profile => "Profile",
            Self::Surface => "Surface",
        }
    }
}

/// One reference (`references.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DataRef {
    pub kind: RefKind,
    /// The source project folder: relative to the projects root when it is
    /// inside it, else absolute.
    pub from: String,
    /// The object's name in the source project.
    pub name: String,
    /// A profile's alignment in the source project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
    /// The name it goes by here.
    pub local: String,
    /// A profile's alignment here (a referenced alignment, as a rule).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    /// FNV-1a 64 of the source file at the last sync, in hex.
    #[serde(default)]
    pub hash: String,
    /// The source file's modified time at the last sync (ms since 1970).
    #[serde(default)]
    pub mtime: u64,
}

impl DataRef {
    /// `alignment Main`, `profile FG (Main)`.
    pub fn label(&self) -> String {
        match (&self.kind, &self.on) {
            (RefKind::Profile, Some(on)) => format!("profile {} ({on})", self.local),
            _ => format!("{} {}", self.kind.as_str(), self.local),
        }
    }

    fn is(&self, kind: RefKind, alignment: Option<&str>, local: &str) -> bool {
        self.kind == kind
            && self.local.eq_ignore_ascii_case(local)
            && (kind != RefKind::Profile || alignment.is_none_or(|a| self.on.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(a))))
    }
}

/// Where a reference stands against its source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefStatus {
    /// The source file is as it was at the last sync.
    Current,
    /// The source file changed since the last sync.
    OutOfDate,
    /// The source project or file is gone (why, naming the path).
    Missing(String),
}

impl RefStatus {
    /// `current`, `out of date`, `broken: …`.
    pub fn text(&self) -> String {
        match self {
            Self::Current => "current".into(),
            Self::OutOfDate => "out of date".into(),
            Self::Missing(why) => format!("broken: {why}"),
        }
    }
}

/// FNV-1a 64 of `bytes`, in hex: stable across builds and machines.
pub fn file_hash(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

fn mtime_ms(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64)
}

/// What [`Project::sync_reference`] did for one reference.
#[derive(Debug, Clone, PartialEq)]
pub struct Synced {
    pub reference: DataRef,
    /// Whether the source had changed since the last sync.
    pub changed: bool,
    /// Corridors marked out of date (they are built from it).
    pub corridors: Vec<String>,
    /// Profile views of its alignment (or of the profile's), to redraw.
    pub view_alignments: Vec<String>,
}

impl Project {
    /// Where the references are stored.
    pub fn references_path(&self) -> PathBuf {
        self.dir.join("references.json")
    }

    /// The project's references, as stored.
    pub fn references(&self) -> Vec<DataRef> {
        let path = self.references_path();
        if !path.is_file() {
            return Vec::new();
        }
        crate::damaged::read_or_default(&path)
    }

    fn save_references(&self, refs: &[DataRef]) -> Result<(), String> {
        let path = self.references_path();
        if refs.is_empty() {
            return match crate::history::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(format!("Cannot remove {}: {e}", path.display())),
            };
        }
        crate::project::write_json(&path, &refs)
    }

    /// The folder projects sit in (this project's parent folder).
    pub fn projects_root(&self) -> PathBuf {
        self.dir.parent().map(Path::to_path_buf).unwrap_or_else(|| self.dir.clone())
    }

    /// The source project folder of `r`.
    pub fn ref_source_dir(&self, r: &DataRef) -> PathBuf {
        let p = Path::new(&r.from);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            self.projects_root().join(p)
        }
    }

    /// The source project's name: its folder name.
    pub fn ref_source_name(&self, r: &DataRef) -> String {
        let d = self.ref_source_dir(r);
        d.file_name().map_or_else(|| d.display().to_string(), |n| n.to_string_lossy().into_owned())
    }

    fn source_project(&self, r: &DataRef) -> Project {
        Project::new(self.ref_source_name(r), self.ref_source_dir(r))
    }

    /// The source file `r` reads.
    pub fn ref_source_file(&self, r: &DataRef) -> PathBuf {
        let src = self.source_project(r);
        match r.kind {
            RefKind::Alignment => src.alignment_path(&r.name),
            RefKind::Profile => src.profile_path(r.align.as_deref().unwrap_or_default(), &r.name),
            RefKind::Surface => src.surface_path(&r.name),
        }
    }

    /// The source file's bytes, or why there are none (naming the path).
    fn ref_bytes(&self, r: &DataRef) -> Result<Vec<u8>, String> {
        let dir = self.ref_source_dir(r);
        if !dir.join("project.json").is_file() {
            return Err(format!("source project folder {} is missing", dir.display()));
        }
        let file = self.ref_source_file(r);
        std::fs::read(&file).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                format!("{} '{}' is gone from project '{}' ({} is missing)", r.kind.as_str(), r.name, self.ref_source_name(r), file.display())
            } else {
                format!("cannot read {}: {e}", file.display())
            }
        })
    }

    /// Whether `r`'s source changed since its last sync, or is gone.
    /// The hash decides: a modified time can repeat within its tick, and a
    /// copy or a checkout changes it with nothing changed. (The time is
    /// kept for the record.)
    pub fn ref_status(&self, r: &DataRef) -> RefStatus {
        match self.ref_bytes(r) {
            Err(why) => RefStatus::Missing(why),
            Ok(b) if file_hash(&b) == r.hash => RefStatus::Current,
            Ok(_) => RefStatus::OutOfDate,
        }
    }

    fn ref_parse<T: serde::de::DeserializeOwned>(&self, r: &DataRef) -> Result<T, String> {
        let b = self.ref_bytes(r)?;
        serde_json::from_slice(&b).map_err(|e| format!("{} cannot be read: {e}", self.ref_source_file(r).display()))
    }

    /// A referenced alignment, read from its source, under its local name.
    pub fn ref_alignment(&self, r: &DataRef) -> Result<AlignmentData, String> {
        let mut a: AlignmentData = self.ref_parse(r)?;
        a.name = Some(r.local.clone());
        Ok(a)
    }

    /// A referenced profile, read from its source, under its local name and
    /// on its local alignment.
    pub fn ref_profile(&self, r: &DataRef) -> Result<ProfileData, String> {
        let mut p: ProfileData = self.ref_parse(r)?;
        p.name = r.local.clone();
        p.alignment = r.on.clone().unwrap_or_else(|| p.alignment.clone());
        Ok(p)
    }

    /// A referenced surface, read from its source, under its local name.
    pub fn ref_surface(&self, r: &DataRef) -> Result<SurfaceData, String> {
        let mut s: SurfaceData = self.ref_parse(r)?;
        s.name = r.local.clone();
        Ok(s)
    }

    /// The referenced alignments that read, as [`Project::alignments`] adds them.
    pub(crate) fn referenced_alignments(&self) -> Vec<AlignmentData> {
        self.references().iter().filter(|r| r.kind == RefKind::Alignment).filter_map(|r| self.ref_alignment(r).ok()).collect()
    }

    pub(crate) fn referenced_profiles(&self, alignment: &str) -> Vec<ProfileData> {
        self.references()
            .iter()
            .filter(|r| r.kind == RefKind::Profile && r.on.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(alignment)))
            .filter_map(|r| self.ref_profile(r).ok())
            .collect()
    }

    pub(crate) fn referenced_surfaces(&self) -> Vec<SurfaceData> {
        self.references().iter().filter(|r| r.kind == RefKind::Surface).filter_map(|r| self.ref_surface(r).ok()).collect()
    }

    /// The reference behind the local object, if it is one. `alignment` is a
    /// profile's alignment (`None`: any).
    pub fn reference_of(&self, kind: RefKind, alignment: Option<&str>, local: &str) -> Option<DataRef> {
        self.references().into_iter().find(|r| r.is(kind, alignment, local))
    }

    /// The refusal of an edit (save, rename, delete) of a referenced object:
    /// `Alignment 'Main' is referenced from project 'A'; edit it there or
    /// PROMOTE it …`. Ok for a local object.
    pub fn refuse_referenced(&self, kind: RefKind, alignment: Option<&str>, name: &str) -> Result<(), String> {
        match self.reference_of(kind, alignment, name) {
            Some(r) => Err(format!(
                "{} '{}' is referenced from project '{}'; edit it there or PROMOTE it (RD_DATAREF PROMOTE NAME={}), or RD_DATAREF REMOVE NAME={} to drop the reference",
                kind.title(),
                r.local,
                self.ref_source_name(&r),
                r.local.replace(' ', "_"),
                r.local.replace(' ', "_")
            )),
            None => Ok(()),
        }
    }

    /// Why a referenced object of that name does not load (its source is
    /// gone or unreadable), for a "No … named" refusal.
    pub fn broken_reference_note(&self, kind: RefKind, alignment: Option<&str>, name: &str) -> Option<String> {
        let r = self.reference_of(kind, alignment, name)?;
        let why = match kind {
            RefKind::Alignment => self.ref_alignment(&r).err(),
            RefKind::Profile => self.ref_profile(&r).err(),
            RefKind::Surface => self.ref_surface(&r).err(),
        }?;
        Some(format!("{} '{}' is referenced from project '{}', but {why}", kind.title(), r.local, self.ref_source_name(&r)))
    }

    /// Whether profile `p` is a reference here (read-only).
    pub fn is_referenced_profile(&self, p: &ProfileData) -> bool {
        self.reference_of(RefKind::Profile, Some(&p.alignment), &p.name).is_some()
    }

    /// The source project folder a typed `FROM=` names: a folder under the
    /// projects root (exactly, `_` as a space, or ignoring case), or a path.
    pub fn resolve_source(&self, typed: &str) -> Result<PathBuf, String> {
        let typed = typed.trim();
        if typed.is_empty() {
            return Err("FROM= needs a project".into());
        }
        let root = self.projects_root();
        let p = Path::new(typed);
        let dir = if p.is_absolute() || typed.contains(['/', '\\']) {
            if p.is_absolute() { p.to_path_buf() } else { root.join(p) }
        } else {
            let names: Vec<String> = std::fs::read_dir(&root)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.path().join("project.json").is_file())
                .filter_map(|e| e.file_name().to_str().map(String::from))
                .collect();
            match find_named(&names, typed) {
                Some(i) => root.join(&names[i]),
                None => root.join(typed),
            }
        };
        if !dir.join("project.json").is_file() {
            return Err(format!("FROM={typed}: no project at {}", dir.display()));
        }
        let same = match (dir.canonicalize(), self.dir.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => dir == self.dir,
        };
        if same {
            return Err(format!("FROM={typed} is this project: a reference comes from another one"));
        }
        Ok(dir)
    }

    /// `dir` as a reference stores it: relative to the projects root when it
    /// is inside it, else absolute.
    fn stored_from(&self, dir: &Path) -> String {
        let root = self.projects_root();
        let rel: Option<PathBuf> = dir.strip_prefix(&root).ok().map(Path::to_path_buf).or_else(|| {
            let (d, r) = (dir.canonicalize().ok()?, root.canonicalize().ok()?);
            d.strip_prefix(&r).ok().map(Path::to_path_buf)
        });
        match rel {
            Some(r) if !r.as_os_str().is_empty() => crate::paths::portable_relative(&r),
            _ => crate::paths::plain(&dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf())).display().to_string(),
        }
    }

    fn stamp(&self, r: &mut DataRef) -> Result<(), String> {
        let b = self.ref_bytes(r)?;
        r.hash = file_hash(&b);
        r.mtime = mtime_ms(&self.ref_source_file(r));
        Ok(())
    }

    fn refuse_local_clash(&self, kind: RefKind, on: Option<&str>, local: &str) -> Result<(), String> {
        let clash = match kind {
            RefKind::Alignment => self.local_alignments().iter().any(|a| a.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(local))),
            RefKind::Profile => self.local_profiles(on.unwrap_or_default()).iter().any(|p| p.name.eq_ignore_ascii_case(local)),
            RefKind::Surface => self.local_surfaces().iter().any(|s| s.name.eq_ignore_ascii_case(local)),
        };
        if clash {
            let what = match on {
                Some(a) => format!("{} '{local}' on '{a}'", kind.as_str()),
                None => format!("{} '{local}'", kind.as_str()),
            };
            return Err(format!("This project already has its own {what}: give the reference another name with AS=<name>"));
        }
        if let Some(r) = self.reference_of(kind, on, local) {
            return Err(format!("'{local}' is already a reference here (from project '{}', {}): give it another name with AS=<name>", self.ref_source_name(&r), r.label()));
        }
        Ok(())
    }

    /// Add a reference to `name` (a profile's on source alignment `align`)
    /// in the project folder `from`, here named `local` (default: its own
    /// name). A profile's alignment is referenced with it when it is not yet.
    /// Returns the references added, the alignment's first.
    pub fn add_reference(&self, kind: RefKind, from: &Path, name: &str, align: Option<&str>, local: Option<&str>) -> Result<Vec<DataRef>, String> {
        let src = Project::new(from.file_name().map_or_else(|| from.display().to_string(), |n| n.to_string_lossy().into_owned()), from);
        let pname = src.name.clone();
        let pick = |names: Vec<String>, what: &str| -> Result<String, String> {
            let what = what.to_string();
            match find_named(&names, name) {
                Some(i) => Ok(names[i].clone()),
                None => {
                    let theirs = src.references().into_iter().find(|r| r.kind == kind && r.local.eq_ignore_ascii_case(name));
                    Err(match theirs {
                        Some(r) => format!("{what} '{name}' is itself a reference in project '{pname}' (from '{}'): reference it from there", src.ref_source_name(&r)),
                        None if names.is_empty() => format!("Project '{pname}' has no {what} '{name}' (it has none)"),
                        None => format!("Project '{pname}' has no {what} '{name}' ({})", names.join(", ")),
                    })
                }
            }
        };
        let mut added = Vec::new();
        let from_s = self.stored_from(from);
        let (stored, src_align, on) = match kind {
            RefKind::Alignment => (pick(src.local_alignments().into_iter().filter_map(|a| a.name).collect(), "alignment")?, None, None),
            RefKind::Surface => (pick(src.local_surfaces().into_iter().map(|s| s.name).collect(), "surface")?, None, None),
            RefKind::Profile => {
                let a = align.ok_or("A profile reference needs its alignment: ALIGN=<alignment in the source project>")?;
                let anames: Vec<String> = src.local_alignments().into_iter().filter_map(|x| x.name).collect();
                let ai = find_named(&anames, a).ok_or_else(|| format!("Project '{pname}' has no alignment '{a}'"))?;
                let a = anames[ai].clone();
                let stored = pick(src.local_profiles(&a).into_iter().map(|p| p.name).collect(), &format!("profile on '{a}'"))?;
                // Its alignment here: a reference to that same alignment, or
                // one added now under its own name.
                let src_dir = from.canonicalize().unwrap_or_else(|_| from.to_path_buf());
                let same_src = |r: &DataRef| self.ref_source_dir(r).canonicalize().unwrap_or_else(|_| self.ref_source_dir(r)) == src_dir;
                let on = match self.references().into_iter().find(|r| r.kind == RefKind::Alignment && r.name.eq_ignore_ascii_case(&a) && same_src(r)) {
                    Some(r) => r.local,
                    None => {
                        self.refuse_local_clash(RefKind::Alignment, None, &a).map_err(|e| {
                            format!("The profile's alignment '{a}' must be referenced too, but: {e}. Reference it first: RD_DATAREF ADD KIND=alignment FROM={} NAME={} AS=<name>", pname.replace(' ', "_"), a.replace(' ', "_"))
                        })?;
                        let mut ar = DataRef { kind: RefKind::Alignment, from: from_s.clone(), name: a.clone(), align: None, local: a.clone(), on: None, hash: String::new(), mtime: 0 };
                        self.stamp(&mut ar)?;
                        added.push(ar);
                        a.clone()
                    }
                };
                (stored, Some(a), Some(on))
            }
        };
        let local = local.map(str::trim).filter(|l| !l.is_empty()).unwrap_or(&stored).to_string();
        if local.contains(['/', '\\']) {
            return Err(format!("AS={local}: a name can't hold / or \\"));
        }
        self.refuse_local_clash(kind, on.as_deref(), &local)?;
        let mut r = DataRef { kind, from: from_s, name: stored, align: src_align, local, on, hash: String::new(), mtime: 0 };
        self.stamp(&mut r)?;
        added.push(r);
        let mut refs = self.references();
        refs.extend(added.iter().cloned());
        self.save_references(&refs)?;
        Ok(added)
    }

    /// The references a typed `NAME=` (and optional kind and profile
    /// alignment) names: one, or a refusal naming the choices.
    pub fn find_reference(&self, name: &str, kind: Option<RefKind>, alignment: Option<&str>) -> Result<DataRef, String> {
        let refs = self.references();
        if refs.is_empty() {
            return Err("This project has no data references (RD_DATAREF ADD makes one)".into());
        }
        let hit: Vec<&DataRef> = refs
            .iter()
            .filter(|r| kind.is_none_or(|k| r.kind == k))
            .filter(|r| alignment.is_none_or(|a| r.kind != RefKind::Profile || r.on.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(a))))
            .filter(|r| find_named(&[r.local.as_str()], name).is_some())
            .collect();
        match hit.as_slice() {
            [one] => Ok((*one).clone()),
            [] => Err(format!("No data reference named '{name}' (references: {})", refs.iter().map(DataRef::label).collect::<Vec<_>>().join(", "))),
            many => Err(format!(
                "'{name}' names {} references ({}): add KIND=alignment|profile|surface (and ALIGN= for a profile)",
                many.len(),
                many.iter().map(|r| r.label()).collect::<Vec<_>>().join(", ")
            )),
        }
    }

    fn replace_reference(&self, old: &DataRef, new: Option<&DataRef>) -> Result<(), String> {
        let mut refs = self.references();
        match refs.iter().position(|r| r == old) {
            Some(i) => match new {
                Some(n) => refs[i] = n.clone(),
                None => {
                    refs.remove(i);
                }
            },
            None => return Err(format!("The reference {} is no longer in {}", old.label(), self.references_path().display())),
        }
        self.save_references(&refs)
    }

    /// Take the source's current state for `r`: its hash and time are
    /// stored, and when it changed, the corridors built from it are marked
    /// out of date (with offsets and superimposed profiles that follow it
    /// rebuilt). A missing source is refused, naming the path.
    pub fn sync_reference(&self, r: &DataRef) -> Result<Synced, String> {
        let status = self.ref_status(r);
        if let RefStatus::Missing(why) = &status {
            return Err(format!("{}: {why}", r.label()));
        }
        let mut n = r.clone();
        self.stamp(&mut n)?;
        let changed = status == RefStatus::OutOfDate || n.hash != r.hash;
        self.replace_reference(r, Some(&n))?;
        let mut out = Synced { reference: n.clone(), changed, corridors: Vec::new(), view_alignments: Vec::new() };
        if !changed {
            return Ok(out);
        }
        let reason = format!("Referenced {} '{}' changed in project '{}'", n.kind.as_str(), n.local, self.ref_source_name(&n));
        match n.kind {
            RefKind::Alignment => {
                out.corridors = self.alignment_dependents(&n.local).corridors;
                let _ = self.rebuild_offsets(&n.local);
                let is = |s: &str| s.eq_ignore_ascii_case(&n.local);
                let _ = self.resuperimpose(&|c| is(&c.alignment) || c.superimposed_of.as_ref().is_some_and(|l| is(&l.alignment)), 0);
                out.view_alignments.push(n.local.clone());
            }
            RefKind::Profile => {
                let on = n.on.clone().unwrap_or_default();
                let d = self.profile_dependents(&on, &n.local);
                out.corridors = d.corridors;
                if let Ok(p) = self.ref_profile(&n) {
                    let _ = self.follow(&p, 0);
                }
                out.view_alignments = std::iter::once(on).chain(d.view_alignments).collect();
            }
            RefKind::Surface => {
                out.corridors = self.surface_dependents(&n.local).corridors;
                out.view_alignments = self.alignments().into_iter().filter_map(|a| a.name).collect();
            }
        }
        for c in &out.corridors {
            let _ = crate::corridor_state::mark_out_of_date(&self.dir, c, &reason);
        }
        Ok(out)
    }

    /// Drop reference `r` (a referenced alignment takes the profile
    /// references on it with it). Works with the source gone. Returns the
    /// references removed.
    pub fn remove_reference(&self, r: &DataRef) -> Result<Vec<DataRef>, String> {
        let mut refs = self.references();
        let gone = |x: &DataRef| {
            x == r || (r.kind == RefKind::Alignment && x.kind == RefKind::Profile && x.on.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(&r.local)))
        };
        let removed: Vec<DataRef> = refs.iter().filter(|x| gone(x)).cloned().collect();
        if !removed.iter().any(|x| x == r) {
            return Err(format!("The reference {} is no longer in {}", r.label(), self.references_path().display()));
        }
        refs.retain(|x| !gone(x));
        self.save_references(&refs)?;
        Ok(removed)
    }

    /// Civil 3D's Promote: a local copy of `r`'s object under its local name
    /// that no longer follows the source; the reference goes. A missing
    /// source is refused (there is nothing to copy). Returns the file written.
    pub fn promote_reference(&self, r: &DataRef) -> Result<PathBuf, String> {
        enum Data {
            A(AlignmentData),
            P(ProfileData),
            S(SurfaceData),
        }
        let data = match r.kind {
            RefKind::Alignment => Data::A(self.ref_alignment(r)?),
            RefKind::Profile => Data::P(self.ref_profile(r)?),
            RefKind::Surface => Data::S(self.ref_surface(r)?),
        };
        self.replace_reference(r, None)?;
        let written = match data {
            Data::A(a) => self.save_alignment(&a).map(|_| self.alignment_path(&r.local)),
            Data::P(p) => self.write_profile(&p).map(|_| self.profile_path(&p.alignment, &p.name)),
            Data::S(s) => {
                let path = self.surface_path(&s.name);
                crate::finite::json(&s, false, &format!("surface '{}' ({})", s.name, path.display()))
                    .and_then(|t| {
                        if let Some(d) = path.parent() {
                            std::fs::create_dir_all(d).map_err(|e| format!("Cannot create {}: {e}", d.display()))?;
                        }
                        crate::project::write_atomic(&path, t)
                    })
                    .map(|_| path)
            }
        };
        if written.is_err() {
            // Put the reference back: nothing was promoted.
            let mut refs = self.references();
            refs.push(r.clone());
            let _ = self.save_references(&refs);
        }
        written
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_is_fnv1a() {
        assert_eq!(file_hash(b""), "cbf29ce484222325");
        assert_eq!(file_hash(b"a"), "af63dc4c8601ec8c");
    }

    #[test]
    fn kind_parses() {
        assert_eq!(RefKind::parse("Surface").unwrap(), RefKind::Surface);
        assert!(RefKind::parse("corridor").is_err());
    }
}
