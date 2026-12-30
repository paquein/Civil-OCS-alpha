// SPDX-License-Identifier: LGPL-2.1-or-later
//! A project folder's alignments and profiles, and the rules for saving an
//! edit to them.
//!
//! The plugin commands and the alignment/profile editor window save through
//! these functions, so both apply the same rules: validation and refusals,
//! unlinking an edited offset, rebuilding the offset profiles that follow a
//! profile, and updating the superimposed profiles. Drawing, undo groups and
//! user messages stay with the caller.
//!
//! ```text
//! <project>/align/<name>.json       AlignmentData
//! <project>/align/<name>.pi.csv     the PI table
//! <project>/profile/<alignment>/<profile>.json
//! <project>/drainage/<name>.json    DrainageSettings
//! ```

use std::path::{Path, PathBuf};

use crate::alignment::build::{self, Pi};
use crate::alignment::{Alignment, AlignmentData, Element};
use crate::names::{find_named, find_stored};
use crate::profile::{ProfileData, ProfileLink, SuperimposeLink};

/// The fragment that names unreadable files in a "No … named" refusal, as a
/// surface refusal names its damaged surface files: `. Unreadable alignment
/// file(s): align/x.json (why); …`, or nothing when no file of that kind is
/// damaged. `damaged` comes from the `damaged_*_files` reader for the same
/// kind.
pub fn unreadable_note(what: &str, damaged: &[(String, String)]) -> String {
    if damaged.is_empty() {
        return String::new();
    }
    format!(
        ". Unreadable {what} {}: {}",
        crate::format::one_or(damaged.len(), "file", "files"),
        damaged.iter().map(|(f, why)| format!("{f} ({why})")).collect::<Vec<_>>().join("; ")
    )
}

/// A project folder's alignments and profiles.
pub struct Project {
    pub name: String,
    pub dir: PathBuf,
}

impl Project {
    pub fn new(name: impl Into<String>, dir: impl Into<PathBuf>) -> Self {
        Self { name: name.into(), dir: dir.into() }
    }

    fn align_dir(&self) -> PathBuf {
        self.dir.join("align")
    }

    /// Where an alignment is stored.
    pub fn alignment_path(&self, name: &str) -> PathBuf {
        self.align_dir().join(format!("{}.json", crate::names::file_stem(name)))
    }

    /// Where the PI table of an alignment is written for editing.
    pub fn pi_table_path(&self, name: &str) -> PathBuf {
        self.align_dir().join(format!("{}.pi.csv", crate::names::file_stem(name)))
    }

    /// Where an alignment's superelevation is stored.
    pub fn super_path(&self, name: &str) -> PathBuf {
        self.dir.join("super").join(format!("{}.json", crate::names::file_stem(name)))
    }

    /// Where an alignment's drainage factors are stored.
    pub fn drainage_path(&self, name: &str) -> PathBuf {
        self.dir.join("drainage").join(format!("{}.json", crate::names::file_stem(name)))
    }

    /// Where an alignment's superelevation table is written for editing
    /// (`RD_SUPEREDIT`).
    pub fn super_table_path(&self, name: &str) -> PathBuf {
        self.dir.join("super").join(format!("{}.csv", crate::names::file_stem(name)))
    }

    /// Where the superelevation window exports an alignment's events table.
    pub fn super_events_path(&self, name: &str) -> PathBuf {
        self.dir.join("super").join(format!("{}-events.csv", crate::names::file_stem(name)))
    }

    /// Where the superelevation window exports an alignment's drainage
    /// reaches (`reports/<alignment>_Drainage.csv`).
    pub fn drainage_report_path(&self, name: &str) -> PathBuf {
        self.dir.join("reports").join(format!("{}_Drainage.csv", crate::names::file_stem(name)))
    }

    /// An alignment's superelevation file (`super/<alignment>.json`), if it
    /// has a readable one.
    pub fn load_super_file(&self, name: &str) -> Option<crate::superelevation::SuperFile> {
        crate::damaged::read(&self.super_path(name))
    }

    /// The same file, but an unreadable one is told apart from no file:
    /// `Ok(None)` when it does not exist and an error naming it when it
    /// exists but cannot be read or parsed (so a damaged file is never
    /// mistaken for no superelevation and overwritten with defaults).
    pub fn read_super_file(&self, name: &str) -> Result<Option<crate::superelevation::SuperFile>, String> {
        let file = self.super_path(name);
        match std::fs::read_to_string(&file) {
            Ok(text) => serde_json::from_str(&text).map(Some).map_err(|e| format!("Cannot read {}: {e}", file.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("Cannot read {}: {e}", file.display())),
        }
    }

    /// Where an alignment's rail cant settings are stored.
    pub fn rail_path(&self, name: &str) -> PathBuf {
        self.dir.join("rail").join(format!("{}.json", crate::names::file_stem(name)))
    }

    /// An alignment's rail cant settings (`rail/<alignment>.json`), if it has
    /// a readable file.
    pub fn load_rail(&self, name: &str) -> Option<crate::rail_cant::RailSettings> {
        crate::damaged::read(&self.rail_path(name))
    }

    /// Where an alignment's geometry tables are stored.
    pub fn tables_path(&self, name: &str) -> PathBuf {
        self.dir.join("tables").join(format!("{}.json", crate::names::file_stem(name)))
    }

    /// Where an alignment's station/offset labels are stored.
    pub fn staoff_path(&self, name: &str) -> PathBuf {
        self.dir.join("labels").join(format!("{}.staoff.json", crate::names::file_stem(name)))
    }

    /// Where an alignment's own label options are stored.
    pub fn label_overrides_path(&self, name: &str) -> PathBuf {
        self.dir.join("labels").join(format!("{}.labels.json", crate::names::file_stem(name)))
    }

    /// The files [`Self::delete_alignment`] moves.
    pub fn alignment_files(&self, name: &str) -> Vec<PathBuf> {
        vec![
            self.alignment_path(name),
            self.pi_table_path(name),
            self.super_path(name),
            self.drainage_path(name),
            self.super_table_path(name),
            self.rail_path(name),
            self.tables_path(name),
            self.staoff_path(name),
            self.label_overrides_path(name),
        ]
    }

    /// Move an alignment, its PI table, its superelevation and its drainage
    /// factors to `align/deleted/` (the superelevation as
    /// `<name>.super.json`, the drainage as `<name>.drainage.json`, the
    /// others by their own file names); returns that folder. Reading and
    /// unlinking the offsets that followed it stays with the caller, which
    /// records the delete first when it is a version-history save.
    pub fn delete_alignment(&self, name: &str) -> Result<PathBuf, String> {
        self.refuse_referenced(crate::datarefs::RefKind::Alignment, None, name)?;
        let bin = self.align_dir().join("deleted");
        std::fs::create_dir_all(&bin).map_err(|e| format!("Cannot create {}: {e}", bin.display()))?;
        let stem = crate::names::file_stem(name);
        for (path, to) in [
            (self.alignment_path(name), bin.join(format!("{stem}.json"))),
            (self.pi_table_path(name), bin.join(format!("{stem}.pi.csv"))),
            (self.super_path(name), bin.join(format!("{stem}.super.json"))),
            (self.drainage_path(name), bin.join(format!("{stem}.drainage.json"))),
            (self.super_table_path(name), bin.join(format!("{stem}.super.csv"))),
            (self.rail_path(name), bin.join(format!("{stem}.rail.json"))),
            (self.tables_path(name), bin.join(format!("{stem}.tables.json"))),
            (self.staoff_path(name), bin.join(format!("{stem}.staoff.json"))),
            (self.label_overrides_path(name), bin.join(format!("{stem}.labels.json"))),
        ] {
            if path.exists() {
                crate::history::rename(&path, &to).map_err(|e| format!("Cannot move {}: {e}", path.display()))?;
            }
        }
        Ok(bin)
    }

    /// All alignments, sorted by name: the stored ones and the referenced
    /// ones ([`crate::datarefs`]), read from their source under their local
    /// name.
    pub fn alignments(&self) -> Vec<AlignmentData> {
        let mut out = self.local_alignments();
        out.extend(self.referenced_alignments());
        out.sort_by_key(|a| a.name.clone().unwrap_or_default().to_lowercase());
        out
    }

    /// The alignments stored in this project's folder (no references).
    pub fn local_alignments(&self) -> Vec<AlignmentData> {
        let mut out: Vec<AlignmentData> = crate::names::sorted_paths(&self.align_dir())
            .into_iter()
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .filter_map(|p| serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok())
            .collect();
        out.sort_by_key(|a| a.name.clone().unwrap_or_default().to_lowercase());
        out
    }

    /// Alignment by name. Spaces may be typed as `_`, and a real underscore
    /// in the name is still found (see [`find_named`]).
    pub fn alignment(&self, name: &str) -> Result<AlignmentData, String> {
        let mut all = self.alignments();
        let names: Vec<&str> = all.iter().map(|a| a.name.as_deref().unwrap_or_default()).collect();
        match find_named(&names, name) {
            Some(i) => Ok(all.swap_remove(i)),
            None => Err(self.broken_reference_note(crate::datarefs::RefKind::Alignment, None, name).unwrap_or_else(|| {
                format!("No alignment named '{name}' in project '{}'{}", self.name, unreadable_note("alignment", &self.damaged_alignment_files()))
            })),
        }
    }

    /// Alignment by a stored name ([`find_stored`]): exact, then ignoring
    /// case; `_` is not read as a space. For the references the project
    /// writes down itself (offset and superimposed links, corridors,
    /// crossings), so one whose target has gone doesn't take a later
    /// alignment with the same name spelled with `_`.
    pub fn alignment_stored(&self, name: &str) -> Result<AlignmentData, String> {
        let mut all = self.alignments();
        let names: Vec<&str> = all.iter().map(|a| a.name.as_deref().unwrap_or_default()).collect();
        match find_stored(&names, name) {
            Some(i) => Ok(all.swap_remove(i)),
            None => Err(self.broken_reference_note(crate::datarefs::RefKind::Alignment, None, name).unwrap_or_else(|| {
                format!("No alignment named '{name}' in project '{}'{}", self.name, unreadable_note("alignment", &self.damaged_alignment_files()))
            })),
        }
    }

    /// Write an alignment; returns true if it replaced an existing file.
    /// Superimposed profiles from it or on it follow its new geometry.
    pub fn save_alignment(&self, a: &AlignmentData) -> Result<bool, String> {
        let name = a.name.as_deref().unwrap_or("Alignment");
        self.refuse_referenced(crate::datarefs::RefKind::Alignment, None, name)?;
        let path = self.alignment_path(name);
        let existed = path.exists();
        // Two names can share one file (`A/B` and `A_B`): never overwrite
        // another alignment's file.
        if let Some(other) = crate::damaged::before_overwrite::<AlignmentData>(&path).and_then(|d| d.name) {
            if !other.eq_ignore_ascii_case(name) {
                return Err(format!("Cannot save alignment '{name}': '{other}' already uses the file {}", path.display()));
            }
        }
        write_json(&path, a)?;
        // Superimposed profiles from it or on it follow its new geometry.
        let is = |n: &str| n.eq_ignore_ascii_case(name);
        self.resuperimpose(&|c| is(&c.alignment) || c.superimposed_of.as_ref().is_some_and(|l| is(&l.alignment)), 0)?;
        // Intersections and cul-de-sacs on it follow (best effort: one that
        // no longer fits keeps its pieces; RD_INTERSECTION REBUILD says why).
        let _ = self.rebuild_intersections_for(name, None);
        Ok(existed)
    }

    fn surface_dir(&self) -> PathBuf {
        self.dir.join("surface")
    }

    /// Where a surface is stored (`surface/<name>.json`).
    pub fn surface_path(&self, name: &str) -> PathBuf {
        self.surface_dir().join(format!("{}.json", crate::names::file_stem(name)))
    }

    /// Where a surface's labels are stored (`surface/labels/<name>.json`).
    pub fn surface_labels_path(&self, name: &str) -> PathBuf {
        self.surface_dir().join("labels").join(format!("{}.json", crate::names::file_stem(name)))
    }

    /// The files [`Self::delete_surface`] moves.
    pub fn surface_files(&self, name: &str) -> Vec<PathBuf> {
        vec![self.surface_path(name), self.surface_labels_path(name)]
    }

    /// Move a surface and its labels to `surface/deleted/` (the surface as
    /// `<name>.json`, the labels as `<name>.labels.json`); returns that
    /// folder. Reading and drawing stay with the caller, which records the
    /// delete first when it is a version-history save.
    pub fn delete_surface(&self, name: &str) -> Result<PathBuf, String> {
        self.refuse_referenced(crate::datarefs::RefKind::Surface, None, name)?;
        let bin = self.surface_dir().join("deleted");
        std::fs::create_dir_all(&bin).map_err(|e| format!("Cannot create {}: {e}", bin.display()))?;
        let stem = crate::names::file_stem(name);
        for (path, to) in [
            (self.surface_path(name), bin.join(format!("{stem}.json"))),
            (self.surface_labels_path(name), bin.join(format!("{stem}.labels.json"))),
        ] {
            if path.exists() {
                crate::history::rename(&path, &to).map_err(|e| format!("Cannot move {}: {e}", path.display()))?;
                stamp_deleted(&to);
            }
        }
        Ok(bin)
    }

    /// Move a surface and its labels back from `surface/deleted/` (where
    /// [`Self::delete_surface`] put them); returns that folder. The caller
    /// checks that the name is free and records the restore when it is a
    /// version-history save.
    pub fn restore_surface(&self, name: &str) -> Result<PathBuf, String> {
        let bin = self.surface_dir().join("deleted");
        let stem = crate::names::file_stem(name);
        let pairs = [
            (bin.join(format!("{stem}.json")), self.surface_path(name)),
            (bin.join(format!("{stem}.labels.json")), self.surface_labels_path(name)),
        ];
        // Check both before moving either: no half-restored surface.
        if let Some((_, to)) = pairs.iter().find(|(from, to)| from.exists() && to.exists()) {
            return Err(format!("Cannot restore '{name}': {} already exists", to.display()));
        }
        for (from, to) in &pairs {
            if from.exists() {
                if let Some(dir) = to.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
                }
                crate::history::rename(from, to).map_err(|e| format!("Cannot move {}: {e}", from.display()))?;
            }
        }
        Ok(bin)
    }

    /// A surface by a stored name ([`find_stored`]): exact, then ignoring
    /// case.
    pub fn surface_stored(&self, name: &str) -> Result<crate::surface::SurfaceData, String> {
        let mut all = self.surfaces();
        let names: Vec<&str> = all.iter().map(|s| s.name.as_str()).collect();
        match find_stored(&names, name) {
            Some(i) => Ok(all.swap_remove(i)),
            None => Err(self
                .broken_reference_note(crate::datarefs::RefKind::Surface, None, name)
                .unwrap_or_else(|| format!("No surface named '{name}' in project '{}'", self.name))),
        }
    }

    /// Surface files that cannot be read, as (file name, why). They are left
    /// out of [`Self::surfaces`], so a command would otherwise only say the
    /// surface does not exist.
    pub fn damaged_surface_files(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = std::fs::read_dir(self.surface_dir())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| {
                let why = match std::fs::read_to_string(e.path()) {
                    Err(err) => err.to_string(),
                    Ok(t) => serde_json::from_str::<crate::surface::SurfaceData>(&t).err()?.to_string(),
                };
                Some((e.file_name().to_string_lossy().into_owned(), why))
            })
            .collect();
        out.sort();
        out
    }

    /// Alignment files that cannot be read, as (path in the project, why).
    /// They are left out of [`Self::alignments`], so a command would
    /// otherwise only say the alignment does not exist.
    pub fn damaged_alignment_files(&self) -> Vec<(String, String)> {
        self.damaged_json_files::<AlignmentData>(&self.align_dir(), "align/")
    }

    /// Profile files of every alignment that cannot be read, as (path in the
    /// project, why). They are left out of [`Self::profiles`].
    pub fn damaged_profile_files(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(self.dir.join("profile")).into_iter().flatten().flatten() {
            if !entry.path().is_dir() {
                continue;
            }
            let alignment = entry.file_name().to_string_lossy().into_owned();
            out.extend(self.damaged_json_files::<ProfileData>(&entry.path(), &format!("profile/{alignment}/")));
        }
        out.sort();
        out
    }

    /// Old assembly files (`assembly/`) that cannot be read, as (path in the
    /// project, why). They are left out of [`Self::assemblies`].
    pub fn damaged_assembly_files(&self) -> Vec<(String, String)> {
        self.damaged_json_files::<crate::corridor::Assembly>(&self.dir.join("assembly"), "assembly/")
    }

    /// Corridor files that cannot be read, as (path in the project, why).
    /// They are left out of [`Self::corridors`].
    pub fn damaged_corridor_files(&self) -> Vec<(String, String)> {
        self.damaged_json_files::<crate::corridor::CorridorData>(&self.corridor_dir(), "corridor/")
    }

    /// The `<dir>/*.json` files that cannot be read or parsed as `T`, named
    /// from the project folder with `prefix`.
    fn damaged_json_files<T: serde::de::DeserializeOwned>(&self, dir: &Path, prefix: &str) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| {
                let why = match std::fs::read_to_string(e.path()) {
                    Err(err) => err.to_string(),
                    Ok(t) => serde_json::from_str::<T>(&t).err()?.to_string(),
                };
                Some((format!("{prefix}{}", e.file_name().to_string_lossy()), why))
            })
            .collect();
        out.sort();
        out
    }

    /// All surfaces, sorted by name: the stored ones and the referenced
    /// ones ([`crate::datarefs`]).
    pub fn surfaces(&self) -> Vec<crate::surface::SurfaceData> {
        let mut out = self.local_surfaces();
        out.extend(self.referenced_surfaces());
        out.sort_by_key(|s| s.name.to_lowercase());
        out
    }

    /// The surfaces stored in this project's folder (`surface/<name>.json`).
    pub fn local_surfaces(&self) -> Vec<crate::surface::SurfaceData> {
        let mut out: Vec<crate::surface::SurfaceData> = crate::names::sorted_paths(&self.surface_dir())
            .into_iter()
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .filter_map(|p| serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok())
            .collect();
        out.sort_by_key(|s| s.name.to_lowercase());
        out
    }

    fn corridor_dir(&self) -> PathBuf {
        self.dir.join("corridor")
    }

    /// Old assemblies (`assembly/<name>.json`), sorted by name. Only read so
    /// a corridor that names one can be refused by name: the composer copies
    /// (`composer/assemblies/`) are the only assemblies built.
    pub fn assemblies(&self) -> Vec<crate::corridor::Assembly> {
        let mut out: Vec<crate::corridor::Assembly> = crate::names::sorted_paths(&self.dir.join("assembly"))
            .into_iter()
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .filter_map(|p| serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok())
            .collect();
        out.sort_by_key(|a| a.name.to_lowercase());
        out
    }

    /// The folder of an alignment's sample line groups
    /// (`samplelines/<alignment>/`).
    pub fn sample_dir(&self, alignment: &str) -> PathBuf {
        self.dir.join("samplelines").join(crate::names::file_stem(alignment))
    }

    /// Where a sample line group is stored
    /// (`samplelines/<alignment>/<group>.json`).
    pub fn sample_group_path(&self, alignment: &str, group: &str) -> PathBuf {
        self.sample_dir(alignment).join(format!("{}.json", crate::names::file_stem(group)))
    }

    /// Sample line groups of an alignment, sorted by name. A file that does
    /// not parse is skipped, as every listing here does.
    pub fn sample_groups(&self, alignment: &str) -> Vec<crate::section::SampleLines> {
        let mut out: Vec<crate::section::SampleLines> = crate::names::sorted_paths(&self.sample_dir(alignment))
            .into_iter()
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .filter_map(|p| serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok())
            .collect();
        out.sort_by_key(|g| g.name.to_lowercase());
        out
    }

    /// Write sample line group `g` to its file. A file another group already
    /// uses (two names with one file stem) is refused; a file that does not
    /// parse is kept as `<file>.damaged` first ([`crate::damaged`]).
    pub fn save_sample_group(&self, g: &crate::section::SampleLines) -> Result<(), String> {
        let path = self.sample_group_path(&g.alignment, &g.name);
        let other = crate::damaged::before_overwrite::<crate::section::SampleLines>(&path).map(|d| d.name);
        if let Some(o) = other.filter(|o| !o.eq_ignore_ascii_case(&g.name)) {
            return Err(format!("Cannot save '{}': '{o}' already uses the file {}", g.name, path.display()));
        }
        write_json(&path, g)
    }

    /// Where a corridor is stored (`corridor/<name>.json`).
    pub fn corridor_path(&self, name: &str) -> PathBuf {
        self.corridor_dir().join(format!("{}.json", crate::names::file_stem(name)))
    }

    /// All stored corridors (`corridor/<name>.json`), sorted by name.
    pub fn corridors(&self) -> Vec<crate::corridor::CorridorData> {
        let mut out: Vec<crate::corridor::CorridorData> = crate::names::sorted_paths(&self.corridor_dir())
            .into_iter()
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .filter_map(|p| serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok())
            .collect();
        out.sort_by_key(|c| c.name.to_lowercase());
        out
    }

    /// A corridor by a stored name ([`find_stored`]): exact, then ignoring
    /// case.
    pub fn corridor_stored(&self, name: &str) -> Result<crate::corridor::CorridorData, String> {
        let mut all = self.corridors();
        let names: Vec<&str> = all.iter().map(|c| c.name.as_str()).collect();
        match find_stored(&names, name) {
            Some(i) => Ok(all.swap_remove(i)),
            None => Err(format!(
                "No corridor named '{name}' in project '{}'{}",
                self.name,
                unreadable_note("corridor", &self.damaged_corridor_files())
            )),
        }
    }

    /// Move a corridor's file to `corridor/deleted/` (by its own file name);
    /// returns that folder. Reading and drawing stay with the caller, which
    /// records the delete first when it is a version-history save.
    pub fn delete_corridor(&self, name: &str) -> Result<PathBuf, String> {
        let bin = self.corridor_dir().join("deleted");
        std::fs::create_dir_all(&bin).map_err(|e| format!("Cannot create {}: {e}", bin.display()))?;
        let path = self.corridor_path(name);
        if path.exists() {
            let to = bin.join(format!("{}.json", crate::names::file_stem(name)));
            crate::history::rename(&path, &to).map_err(|e| format!("Cannot move {}: {e}", path.display()))?;
            stamp_deleted(&to);
        }
        // Its RME quantities go with it (Export to RME reads the captures).
        crate::rme_corridor::remove(&self.dir, name);
        // And its edge lines: a new corridor of this name is not theirs.
        crate::corridor_edge::discard(&self.dir, name)?;
        Ok(bin)
    }

    /// Move a corridor's file back from `corridor/deleted/` (where
    /// [`Self::delete_corridor`] put it); returns that folder. The caller
    /// checks that the name is free and records the restore when it is a
    /// version-history save.
    pub fn restore_corridor(&self, name: &str) -> Result<PathBuf, String> {
        let bin = self.corridor_dir().join("deleted");
        let stem = crate::names::file_stem(name);
        let from = bin.join(format!("{stem}.json"));
        let to = self.corridor_path(name);
        if from.exists() {
            if to.exists() {
                return Err(format!("Cannot restore '{name}': {} already exists", to.display()));
            }
            if let Some(dir) = to.parent() {
                std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
            }
            crate::history::rename(&from, &to).map_err(|e| format!("Cannot move {}: {e}", from.display()))?;
            crate::corridor_edge::restore_discarded(&self.dir, name)?;
        }
        Ok(bin)
    }

    /// Where the project's survey-figure code set is kept (`figure_codes.txt`,
    /// see [`crate::figures::parse_code_set`]).
    pub fn figure_codes_path(&self) -> PathBuf {
        self.dir.join("figure_codes.txt")
    }

    /// The survey-figure code set: the defaults when the project has no
    /// `figure_codes.txt`, else its lines (bad lines are named in the second
    /// result and ignored). An unreadable file is an error.
    pub fn figure_code_set(&self) -> Result<(crate::figures::CodeSet, Vec<String>), String> {
        let path = self.figure_codes_path();
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let (set, bad) = crate::figures::parse_code_set(&text);
                Ok((set, bad.into_iter().map(|b| format!("{}: {b}", path.display())).collect()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((Default::default(), Vec::new())),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// The project's points (`points.json`), or none. Every project has the
    /// built-in All Points group, so a project saved before it existed gets
    /// one on load.
    pub fn points(&self) -> Result<crate::points::PointStore, String> {
        let path = self.dir.join("points.json");
        let mut store: crate::points::PointStore = match std::fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str(&s).map_err(|e| format!("{}: {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
            // Unreadable is not the same as none: a default here would be
            // saved over the real points.
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        // A point without finite coordinates is refused rather than drawn,
        // snapped to or projected. Strict JSON can't write NaN, but this
        // keeps the store's invariant however the file was made.
        if let Some(p) = store.points.iter().find(|p| !(p.northing.is_finite() && p.easting.is_finite() && p.elevation.is_none_or(f64::is_finite))) {
            return Err(format!("{}: point {} has a coordinate that is not a finite number", path.display(), p.number));
        }
        store.ensure_all_points();
        // Locks name points, so drop any a hand-edited file left behind.
        store.locked.sort_unstable();
        store.locked.dedup();
        let present: std::collections::BTreeSet<u32> = store.points.iter().map(|p| p.number).collect();
        store.locked.retain(|n| present.contains(n));
        Ok(store)
    }

    /// The description key set (`desckeys.json`), in order; none if
    /// missing or damaged.
    pub fn desc_keys(&self) -> Vec<crate::points::DescKey> {
        crate::damaged::read_or_default(&self.dir.join("desckeys.json"))
    }

    fn profile_dir(&self, alignment: &str) -> PathBuf {
        self.dir.join("profile").join(crate::names::file_stem(alignment))
    }

    /// Profiles of an alignment, sorted by name: the stored ones and the
    /// referenced ones on it ([`crate::datarefs`]).
    pub fn profiles(&self, alignment: &str) -> Vec<ProfileData> {
        let mut out = self.local_profiles(alignment);
        out.extend(self.referenced_profiles(alignment));
        out.sort_by_key(|p| p.name.to_lowercase());
        out
    }

    /// The profiles of an alignment stored in this project's folder.
    pub fn local_profiles(&self, alignment: &str) -> Vec<ProfileData> {
        let mut out: Vec<ProfileData> = crate::names::sorted_paths(&self.profile_dir(alignment))
            .into_iter()
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .filter_map(|p| serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok())
            .collect();
        out.sort_by_key(|p| p.name.to_lowercase());
        out
    }

    /// `name` as it is stored on `alignment` when a profile there has it in
    /// another case, else `name` itself. Names are matched as stored (see
    /// [`find_stored`]), so a command given `kerb` for the stored `Kerb`
    /// reuses `Kerb`, while `Kerb_Line` is a name of its own beside
    /// `Kerb Line`.
    pub fn profile_name(&self, alignment: &str, name: &str) -> String {
        let all = self.profiles(alignment);
        let names: Vec<&str> = all.iter().map(|q| q.name.as_str()).collect();
        find_stored(&names, name).map_or_else(|| name.to_string(), |i| all[i].name.clone())
    }

    /// Write a profile; returns true if it replaced an existing one. A
    /// profile already stored under the name in another case is replaced
    /// and keeps its stored spelling (rather than a second file being
    /// written beside it on a case-sensitive disk). The offset and
    /// superimposed profiles that follow it are rebuilt and written too.
    pub fn save_profile(&self, p: &ProfileData) -> Result<bool, String> {
        let stored = self.profiles(&p.alignment).into_iter().find(|q| q.name.eq_ignore_ascii_case(&p.name)).map(|q| q.name);
        let renamed;
        let p = match stored.as_deref() {
            Some(n) if n != p.name => {
                renamed = ProfileData { name: n.to_string(), ..p.clone() };
                &renamed
            }
            _ => p,
        };
        let existed = self.write_profile(p)? || stored.is_some();
        self.follow(p, 0)?;
        let _ = self.rebuild_intersections_for(&p.alignment, Some(&p.name));
        Ok(existed)
    }

    /// Rebuild the offset profiles of `parent` (and theirs) from it.
    pub(crate) fn follow(&self, parent: &ProfileData, depth: usize) -> Result<(), String> {
        if depth > 16 {
            return Ok(()); // a loop of offset profiles; nothing more to follow
        }
        // A referenced profile follows its source, not this project.
        for mut c in self.local_profiles(&parent.alignment) {
            let Some(dz) = c.offset_of.as_ref().filter(|l| l.parent.eq_ignore_ascii_case(&parent.name)).map(|l| l.dz) else { continue };
            if c.name.eq_ignore_ascii_case(&parent.name) {
                continue;
            }
            c.pvis = crate::profile_edit::offset_pvis(&parent.pvis, dz);
            c.gaps = parent.gaps.clone();
            self.write_profile(&c)?;
            self.follow(&c, depth + 1)?;
        }
        // Profiles superimposed from it, on other alignments.
        let from = |l: &SuperimposeLink| l.alignment.eq_ignore_ascii_case(&parent.alignment) && l.profile.eq_ignore_ascii_case(&parent.name);
        self.resuperimpose(&|c| c.superimposed_of.as_ref().is_some_and(from), depth)
    }

    /// Rebuild the superimposed profiles that `pick` picks (and what follows
    /// them). One that can't be rebuilt (its source gone, or no longer
    /// alongside) keeps its last elevations.
    pub(crate) fn resuperimpose(&self, pick: &dyn Fn(&ProfileData) -> bool, depth: usize) -> Result<(), String> {
        if depth > 16 {
            return Ok(()); // a loop of linked profiles
        }
        for ad in self.alignments() {
            let Some(name) = ad.name.as_deref() else { continue };
            for c in self.local_profiles(name).into_iter().filter(|c| c.superimposed_of.is_some() && pick(c)) {
                if let Ok(n) = self.superimposed(&c) {
                    self.write_profile(&n)?;
                    self.follow(&n, depth + 1)?;
                }
            }
        }
        Ok(())
    }

    /// A superimposed profile rebuilt from its link (Civil 3D's Superimpose
    /// Profile): the source profile's elevations carried square across to
    /// `pr.alignment`. `pr` keeps its name, description and link.
    pub fn superimposed(&self, pr: &ProfileData) -> Result<ProfileData, String> {
        let link = pr.superimposed_of.as_ref().ok_or_else(|| format!("'{}' isn't a superimposed profile", pr.name))?;
        let sa = Alignment::new(&self.alignment_stored(&link.alignment)?).map_err(|e| e.to_string())?;
        let ta = Alignment::new(&self.alignment_stored(&pr.alignment)?).map_err(|e| e.to_string())?;
        let src = self
            .profiles(&link.alignment)
            .into_iter()
            .find(|q| q.name.eq_ignore_ascii_case(&link.profile))
            .ok_or_else(|| format!("'{}' has no profile '{}'", link.alignment, link.profile))?;
        let runs = crate::superimpose::superimpose(&sa, &src.profile().map_err(|e| e.to_string())?, &ta, crate::superimpose::STEP)
            .map_err(|e| e.to_string())?;
        let mut n = ProfileData::from_runs(&pr.name, &pr.alignment, Default::default(), &runs).map_err(|e| e.to_string())?;
        n.desc = pr.desc.clone();
        n.superimposed_of = Some(link.clone());
        Ok(n)
    }

    /// Where a profile is stored (`profile/<alignment>/<profile>.json`).
    pub fn profile_path(&self, alignment: &str, name: &str) -> PathBuf {
        self.profile_dir(alignment).join(format!("{}.json", crate::names::file_stem(name)))
    }

    /// Move a profile's file to `profile/<alignment>/deleted/` (by its own
    /// file name); returns that folder. Reading and unlinking the offset
    /// profiles that followed it stays with the caller, which records the
    /// delete first when it is a version-history save.
    pub fn delete_profile(&self, alignment: &str, name: &str) -> Result<PathBuf, String> {
        self.refuse_referenced(crate::datarefs::RefKind::Profile, Some(alignment), name)?;
        let bin = self.profile_dir(alignment).join("deleted");
        std::fs::create_dir_all(&bin).map_err(|e| format!("Cannot create {}: {e}", bin.display()))?;
        let path = self.profile_path(alignment, name);
        if path.exists() {
            let to = bin.join(format!("{}.json", crate::names::file_stem(name)));
            crate::history::rename(&path, &to).map_err(|e| format!("Cannot move {}: {e}", path.display()))?;
        }
        Ok(bin)
    }

    /// Write a profile as it is: no offset or superimposed profile is
    /// rebuilt (see [`Self::save_profile`] for that).
    pub fn write_profile(&self, p: &ProfileData) -> Result<bool, String> {
        self.write_profile_replacing(p, None)
    }

    /// [`Self::write_profile`] for a rename: the file may hold the profile's
    /// old name `replacing` (`A/B` renamed to `A_B` keeps one file).
    pub fn write_profile_replacing(&self, p: &ProfileData, replacing: Option<&str>) -> Result<bool, String> {
        self.refuse_referenced(crate::datarefs::RefKind::Profile, Some(&p.alignment), &p.name)?;
        let path = self.profile_path(&p.alignment, &p.name);
        let existed = path.exists();
        // `A/B` and `A_B` share one file: never overwrite another profile.
        if let Some(other) = crate::damaged::before_overwrite::<ProfileData>(&path) {
            if !other.name.eq_ignore_ascii_case(&p.name) && !replacing.is_some_and(|r| other.name.eq_ignore_ascii_case(r)) {
                return Err(format!("Cannot save profile '{}': '{}' already uses the file {}", p.name, other.name, path.display()));
            }
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        }
        let text = crate::finite::json(p, false, &format!("profile '{}' ({})", p.name, path.display()))?;
        write_atomic(&path, text)?;
        Ok(existed)
    }

    /// The PI table of `name` when the stored table differs from the
    /// alignment (edited outside), else `None`: the table [`Self::apply_pi_table`]
    /// would apply. An alignment with no PI table form can't have been edited.
    pub fn changed_pi_table(&self, name: &str, data: &AlignmentData) -> Result<Option<Vec<Pi>>, String> {
        let path = self.pi_table_path(name);
        if !path.exists() {
            return Ok(None);
        }
        let table = crate::pi_table::read(&path)?;
        let a = Alignment::new(data).map_err(|e| e.to_string())?;
        Ok(match crate::pi_table::unchanged(&a, &table) {
            Some(false) => Some(table),
            _ => None,
        })
    }

    /// Apply the PI `table` to `name`, as RD_ALIGNREDRAW does: rebuild and
    /// check the geometry, unlink an edited offset, save, and rewrite the
    /// table with the new numbering and stations. A table that builds no
    /// alignment is refused before anything is written.
    pub fn apply_pi_table(&self, name: &str, data: &AlignmentData, table: &[Pi]) -> Result<PiTableApplied, String> {
        let applied = self.pi_table_rebuild(data, table)?;
        self.save_alignment(&applied.data)?;
        // Rewrite the table as stored, with numbering and stations updated.
        crate::pi_table::write(&self.pi_table_path(name), &applied.table)?;
        Ok(applied)
    }

    /// The alignment `table` builds, checked, without saving it or the table.
    ///
    /// [`apply_pi_table`](Self::apply_pi_table) writes both; a caller that
    /// saves the alignment through the version history (so its
    /// existing-ground profiles are re-sampled and its corridors marked out
    /// of date) builds it here first and writes the table afterwards.
    pub fn pi_table_rebuild(&self, data: &AlignmentData, table: &[Pi]) -> Result<PiTableApplied, String> {
        let geom = build::from_pis(table).map_err(|e| format!("{e}. Fix the table and click Redraw again."))?;
        let unlinked_from = data.offset_of.as_ref().map(|l| l.parent.clone());
        // A detached offset stays an Offset alignment (Civil 3D keeps the type).
        let new = AlignmentData { length: None, coord_geom: geom, offset_of: None, kind: Some(data.kind()), ..data.clone() };
        let b = Alignment::new(&new).map_err(|e| e.to_string())?;
        let table = build::to_pi_table_with_stations(&b).map_err(|e| e.to_string())?;
        let curves = b.elements.iter().filter(|e| matches!(e, Element::Curve(_))).count();
        Ok(PiTableApplied { data: new, table, curves, unlinked_from })
    }
}

/// The alignment [`Project::apply_pi_table`] saved.
#[derive(Debug)]
pub struct PiTableApplied {
    /// The alignment as stored.
    pub data: AlignmentData,
    /// The PI table as rewritten (each PI with its displayed station).
    pub table: Vec<(Pi, f64)>,
    /// How many of its elements are curves.
    pub curves: usize,
    /// The parent it stopped following, when it was an offset (report it).
    pub unlinked_from: Option<String>,
}

/// `data` rebuilt from `pis` for editing: the geometry built and checked,
/// the stored data with its length cleared and its offset link dropped
/// ([`AlignmentData::kind`] kept), and the alignment.
pub fn rebuilt_from_pis(data: &AlignmentData, pis: &[Pi]) -> Result<(AlignmentData, Alignment), String> {
    let geom = build::from_pis(pis).map_err(|e| e.to_string())?;
    // The stored `Start` is informational (the geometry is the truth), but a
    // file that carries one must keep it on the rebuilt chain's first point:
    // a start drag moves that point, and LandXML export writes this field.
    let start = data.start.and_then(|_| geom.first().map(crate::alignment::ElementData::start));
    let new = AlignmentData { length: None, start, coord_geom: geom, offset_of: None, kind: Some(data.kind()), ..data.clone() };
    let a = Alignment::new(&new).map_err(|e| e.to_string())?;
    Ok((new, a))
}

/// The PI table a PI edit of `data` writes: `pis` checked to build an
/// alignment, each with its station once applied (0 when a PI builds no
/// element, as only what was typed is numbered).
pub fn checked_pi_table(data: &AlignmentData, pis: &[Pi]) -> Result<Vec<(Pi, f64)>, String> {
    let (_, b) = rebuilt_from_pis(data, pis)?;
    let with_sta = build::to_pi_table_with_stations(&b).map_err(|e| e.to_string())?;
    let stations = (with_sta.len() == pis.len()).then(|| with_sta.iter().map(|(_, s)| *s).collect::<Vec<_>>());
    Ok(pis.iter().enumerate().map(|(i, p)| (*p, stations.as_ref().map_or(0.0, |s| s[i]))).collect())
}

/// An offset alignment rebuilt from its parent, and its own rebuilt offsets.
#[derive(Debug)]
pub struct OffsetRebuild {
    pub name: String,
    /// The new alignment (saved), or why it was left as it was.
    pub result: Result<AlignmentData, String>,
    /// Offsets rebuilt from this one, in the same form.
    pub children: Vec<OffsetRebuild>,
}

impl Project {
    /// Rebuild and save the offset alignments that follow `parent` (and
    /// theirs in turn), after `parent` was saved. An offset that no longer
    /// fits keeps its old geometry and reports the reason; the rest are
    /// still rebuilt. Returns them in the order they were rebuilt.
    pub fn rebuild_offsets(&self, parent: &str) -> Vec<OffsetRebuild> {
        self.rebuild_offsets_at(parent, 0)
    }

    fn rebuild_offsets_at(&self, parent: &str, depth: usize) -> Vec<OffsetRebuild> {
        // A chain this deep is a loop (A follows B follows A); stop.
        if depth > 8 {
            return Vec::new();
        }
        let all = self.alignments();
        let Some(pdata) = all.iter().find(|a| a.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(parent))) else {
            return Vec::new();
        };
        let Ok(pa) = Alignment::new(pdata) else { return Vec::new() };
        let mut out = Vec::new();
        for child in &all {
            // A referenced offset follows its source, not this project.
            if child.name.as_deref().is_some_and(|n| self.reference_of(crate::datarefs::RefKind::Alignment, None, n).is_some()) {
                continue;
            }
            let Some(link) = child.offset_of.as_ref().filter(|l| l.parent.eq_ignore_ascii_case(parent)) else { continue };
            let cname = child.name.clone().unwrap_or_default();
            let rebuilt = build::offset_of(&pa, link).map_err(|e| e.to_string()).and_then(|geom| {
                let new = AlignmentData { length: None, sta_start: Some(link.start.unwrap_or(pa.sta_start)), coord_geom: geom, ..child.clone() };
                Alignment::new(&new).map_err(|e| e.to_string())?;
                self.save_alignment(&new)?;
                Ok(new)
            });
            let children = if rebuilt.is_ok() { self.rebuild_offsets_at(&cname, depth + 1) } else { Vec::new() };
            out.push(OffsetRebuild { name: cname, result: rebuilt, children });
        }
        out
    }
}

/// The links [`detach`] dropped from a profile.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ProfileDetached {
    pub offset_of: Option<ProfileLink>,
    pub superimposed_of: Option<SuperimposeLink>,
}

/// `pr` without its links: editing an offset or superimposed profile's own
/// PVIs makes it a profile of its own. Returns the profile to save and the
/// links dropped, for the caller to report.
pub fn detach(pr: &ProfileData) -> (ProfileData, ProfileDetached) {
    let mut pr = pr.clone();
    let detached = ProfileDetached { offset_of: pr.offset_of.take(), superimposed_of: pr.superimposed_of.take() };
    (pr, detached)
}

/// A profile saved by [`Project::save_profile_edit`].
#[derive(Debug)]
pub struct ProfileSaved {
    /// The profile after detaching, as saved.
    pub profile: ProfileData,
    /// The links the edit dropped (report them).
    pub detached: ProfileDetached,
    /// Whether it replaced a stored profile.
    pub replaced: bool,
}

impl Project {
    /// Save a profile edited in the layout tools: [`detach`] it, then
    /// [`Self::save_profile`] (which rebuilds the profiles that follow it).
    pub fn save_profile_edit(&self, pr: &ProfileData) -> Result<ProfileSaved, String> {
        let (profile, detached) = detach(pr);
        let replaced = self.save_profile(&profile)?;
        Ok(ProfileSaved { profile, detached, replaced })
    }
}

/// Stamp a moved file as modified now. A rename keeps the file's own time,
/// but the restore list shows when a surface or corridor was deleted, so
/// the delete marks it. Best effort: the files have moved, and a missing
/// stamp only misdates the list.
fn stamp_deleted(path: &std::path::Path) {
    if let Ok(file) = std::fs::OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(std::time::SystemTime::now());
    }
}

/// Numbers the temporary files of this process, so each call gets its own
/// name even when two threads (a worker and a command) write the same path.
static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Write `bytes` to `path` so a failure or a crash (disk full, read-only
/// folder, power cut) leaves the old file as it was: written and synced
/// beside it, then renamed over it. The old file's permissions are kept.
///
/// The temp name carries the process id and a per-call number, so two
/// writers to one path (the plugin and the editor window, a worker and a
/// command) never share it: each renames its own whole file, and the last
/// writer wins. A temp left by a crash is never reused; it is ignored.
pub fn write_atomic(path: &std::path::Path, bytes: impl AsRef<[u8]>) -> Result<(), String> {
    use std::io::Write;
    // The file as it is now is kept for the running command's save.
    crate::history::about_to_write(path)?;
    let mut tmp = path.as_os_str().to_owned();
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    tmp.push(format!(".{}.{seq}.tmp", std::process::id()));
    let tmp = std::path::PathBuf::from(tmp);
    let fail = |e: std::io::Error| format!("Cannot write {}: {e}", path.display());
    // A rename would replace a read-only file; a plain write refused it, so keep refusing.
    if std::fs::metadata(path).is_ok_and(|m| m.permissions().readonly()) {
        return Err(fail(std::io::Error::from(std::io::ErrorKind::PermissionDenied)));
    }
    let written = std::fs::File::create(&tmp).and_then(|mut f| {
        f.write_all(bytes.as_ref())?;
        f.sync_all()?;
        if let Ok(old) = std::fs::metadata(path) {
            let _ = f.set_permissions(old.permissions());
        }
        Ok(())
    });
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(fail(e));
    }
    replace_file(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        let locked = cfg!(windows) && e.kind() == std::io::ErrorKind::PermissionDenied;
        let mut msg = fail(e);
        if locked {
            msg.push_str(" (is it open in another program, such as Excel? Close it and try again)");
        }
        msg
    })
}

/// Rename `from` over `to`, replacing it, on Linux and Windows. Rust's
/// rename replaces an existing file on both, but on Windows it fails with
/// "access denied" while another process has `to` open (the editor window
/// reading it, an antivirus or search indexer scan): that is retried for
/// about half a second before it counts.
pub fn replace_file(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    retry_transient(|| std::fs::rename(from, to), cfg!(windows), 25, std::time::Duration::from_millis(20))
}

/// Run `op` until it succeeds, fails with something other than a
/// permission error, or `tries` more attempts have failed; only when
/// `retry` (Windows) is set. Split out so the loop is tested on Linux.
fn retry_transient(
    mut op: impl FnMut() -> std::io::Result<()>,
    retry: bool,
    tries: u32,
    pause: std::time::Duration,
) -> std::io::Result<()> {
    let mut left = tries;
    loop {
        match op() {
            Err(e) if retry && left > 0 && e.kind() == std::io::ErrorKind::PermissionDenied => {
                left -= 1;
                std::thread::sleep(pause);
            }
            r => return r,
        }
    }
}

#[cfg(test)]
mod replace_tests {
    use super::{replace_file, retry_transient, write_atomic};
    use std::io::{Error, ErrorKind};
    use std::time::Duration;

    #[test]
    fn replace_file_replaces_an_existing_file() {
        let dir = crate::test_support::TempDir::new("replace-file");
        let (a, b) = (dir.join("a.tmp"), dir.join("b.json"));
        std::fs::write(&b, "old").unwrap();
        std::fs::write(&a, "new").unwrap();
        replace_file(&a, &b).unwrap();
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "new");
        assert!(!a.exists());
        // And to a path with no file yet.
        std::fs::write(&a, "first").unwrap();
        replace_file(&a, &dir.join("c.json")).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("c.json")).unwrap(), "first");
    }

    #[test]
    fn write_atomic_replaces_whole_and_leaves_no_temp() {
        let dir = crate::test_support::TempDir::new("write-atomic");
        let f = dir.join("x.csv");
        write_atomic(&f, "a\r\nb\r\n").unwrap();
        write_atomic(&f, "c\n").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "c\n");
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, [std::ffi::OsString::from("x.csv")]);
    }

    #[test]
    fn a_locked_file_is_retried_then_given_up_on() {
        // Locked twice, then free: the third try wins.
        let mut calls = 0;
        let r = retry_transient(
            || {
                calls += 1;
                if calls < 3 { Err(Error::from(ErrorKind::PermissionDenied)) } else { Ok(()) }
            },
            true,
            25,
            Duration::ZERO,
        );
        assert!(r.is_ok());
        assert_eq!(calls, 3);
        // Locked for good: 1 + 5 tries, then the error.
        let mut calls = 0;
        let r = retry_transient(|| { calls += 1; Err(Error::from(ErrorKind::PermissionDenied)) }, true, 5, Duration::ZERO);
        assert_eq!(r.unwrap_err().kind(), ErrorKind::PermissionDenied);
        assert_eq!(calls, 6);
        // Another error, or no retry (Linux): one try only.
        let mut calls = 0;
        let r = retry_transient(|| { calls += 1; Err(Error::from(ErrorKind::NotFound)) }, true, 5, Duration::ZERO);
        assert_eq!((r.unwrap_err().kind(), calls), (ErrorKind::NotFound, 1));
        let mut calls = 0;
        let _ = retry_transient(|| { calls += 1; Err(Error::from(ErrorKind::PermissionDenied)) }, false, 5, Duration::ZERO);
        assert_eq!(calls, 1);
    }
}

pub(crate) fn write_json<T: serde::Serialize>(path: &std::path::Path, v: &T) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    }
    let text = crate::finite::json(v, true, &path.display().to_string())?;
    write_atomic(path, text)
}
