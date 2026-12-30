// SPDX-License-Identifier: GPL-3.0-only
//! Renaming a project's assembly copy (U9), with everything in the project
//! that names it: the corridors and their regions, the corridors' edge
//! lines, the intersections and culs-de-sac built with it, and the RME
//! capture of each corridor's quantities.
//!
//! The composer renames the library's assembly itself (the library is not
//! a project file); this is the project's half, run through the version
//! history ([`crate::history::apply_rename_assembly`]) so Restore puts the
//! old name back. The composer notes the library's rename on that save
//! ([`crate::history::note_library_rename`]), and Restore renames the
//! library file back with the project.
//!
//! The files that name an assembly are rewritten as JSON, field by field:
//! what a file holds besides the name is written back as it was read.

use std::path::PathBuf;

use serde_json::Value;

use super::{err, find_file, json_files, safe_file_name, AssemblyUse, RecordKind};
use crate::project::Project;
use crate::Result;

/// The project folders whose JSON files may name an assembly.
const FOLDERS: [&str; 5] = ["corridor", "corridor-edges", "intersections", "culdesacs", "rme/corridors"];

/// The fields that hold an assembly's name, in either spelling a file may
/// have them (a corridor's and a region's `assembly`, an intersection's
/// curb return and lanes assemblies).
const KEYS: [&str; 5] = ["assembly", "returnAssembly", "return_assembly", "lanesAssembly", "lanes_assembly"];

/// What [`Project::rename_assembly_copy`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssemblyRenamed {
    /// The name the copy had, as stored (as asked when there was no copy).
    pub old: String,
    pub new: String,
    /// Whether the project had a copy to rename.
    pub copy: bool,
    /// The corridors that built with it, and with which regions: they
    /// follow, and are marked out of date.
    pub uses: Vec<AssemblyUse>,
    /// How many other project files named it and follow (intersections,
    /// edge lines, RME captures).
    pub others: usize,
}

/// Give every assembly field of `v` that names `old` (any case) the name
/// `new`. Whether anything changed.
fn follow(v: &mut Value, old: &str, new: &str) -> bool {
    match v {
        Value::Object(map) => {
            let mut changed = false;
            for (key, value) in map.iter_mut() {
                match value {
                    Value::String(s) if KEYS.contains(&key.as_str()) && s.eq_ignore_ascii_case(old) && s != new => {
                        *s = new.to_owned();
                        changed = true;
                    }
                    other => changed |= follow(other, old, new),
                }
            }
            changed
        }
        Value::Array(items) => items.iter_mut().fold(false, |changed, item| follow(item, old, new) | changed),
        _ => false,
    }
}

impl Project {
    /// The project's JSON files that name assembly `old`, each with its
    /// content as it follows the rename. A file that cannot be read names
    /// nothing a build could use, and is left as it is.
    fn files_naming_assembly(&self, old: &str, new: &str) -> Vec<(PathBuf, Value)> {
        let mut out = Vec::new();
        for folder in FOLDERS {
            for (_, path) in json_files(&self.dir.join(folder)) {
                let Some(mut value) = super::read_value(&path) else { continue };
                if follow(&mut value, old, new) {
                    out.push((path, value));
                }
            }
        }
        out
    }

    /// The copy `old` names: its stored name and file.
    fn assembly_copy_file(&self, old: &str) -> Option<(String, PathBuf)> {
        find_file(&self.composer_dir(RecordKind::Assembly), old)
    }

    /// Why the project's assembly `old` cannot be renamed `new`; `None`
    /// when it can. A name another copy has (any case) is taken; the copy's
    /// own name in another case is not.
    pub fn assembly_rename_problem(&self, old: &str, new: &str) -> Option<String> {
        if let Err(e) = safe_file_name(new) {
            return Some(e.to_string());
        }
        let mine = self.assembly_copy_file(old).map(|(_, path)| path);
        match self.assembly_copy_file(new) {
            Some((taken, path)) if mine.as_ref() != Some(&path) => Some(format!("The project already has an assembly called '{taken}'")),
            _ => None,
        }
    }

    /// Whether the project holds assembly `name`: a copy of that name, or a
    /// file that names it.
    pub fn names_assembly(&self, name: &str) -> bool {
        self.assembly_copy_file(name).is_some() || !self.files_naming_assembly(name, "\u{0}").is_empty()
    }

    /// The project files a rename of assembly `old` to `new` writes or
    /// removes: the copy under both names and every file that names it. For
    /// the version history's snapshot before the rename.
    pub fn rename_assembly_files(&self, old: &str, new: &str) -> Vec<PathBuf> {
        let dir = self.composer_dir(RecordKind::Assembly);
        let mut files = Vec::new();
        if let Some((_, path)) = self.assembly_copy_file(old) {
            files.push(path);
            files.push(dir.join(format!("{new}.json")));
        }
        files.extend(self.files_naming_assembly(old, new).into_iter().map(|(path, _)| path));
        files
    }

    /// Rename the project's assembly copy `old` to `new` and let everything
    /// in the project that names it follow: corridors and their regions,
    /// edge lines, intersections, culs-de-sac and the RME captures. The
    /// corridors that built with it are marked out of date. A name another
    /// copy has is refused with nothing written. The subassembly copies it
    /// uses are not touched.
    pub fn rename_assembly_copy(&self, old: &str, new: &str) -> Result<AssemblyRenamed> {
        if let Some(problem) = self.assembly_rename_problem(old, new) {
            return err(problem);
        }
        let copy = self.assembly_copy_file(old);
        let stored = copy.as_ref().map_or_else(|| old.trim().to_owned(), |(name, _)| name.clone());
        if stored == new {
            return err(format!("The assembly is already called '{new}'"));
        }
        // Read before the first write: who uses it now, under its old name.
        let uses = self.assembly_uses(&stored);
        let following = self.files_naming_assembly(&stored, new);
        let text = |value: &Value| serde_json::to_string_pretty(value).map_err(|e| crate::Error(e.to_string()));

        if let Some((_, path)) = &copy {
            let mut value = super::read_value(path).ok_or_else(|| crate::Error(format!("Cannot read {}", path.display())))?;
            match value.as_object_mut() {
                Some(map) => _ = map.insert("name".into(), Value::String(new.to_owned())),
                None => return err(format!("{} is not an assembly file", path.display())),
            }
            let to = path.with_file_name(format!("{new}.json"));
            crate::project::write_atomic(&to, text(&value)?).map_err(crate::Error)?;
            // The same file under another case (a disk that ignores case)
            // was just rewritten: it only takes the new spelling.
            let same = match (std::fs::canonicalize(path), std::fs::canonicalize(&to)) {
                (Ok(a), Ok(b)) => a == b,
                _ => false,
            };
            if same {
                crate::history::rename(path, &to).map_err(|e| crate::Error(format!("Cannot rename {}: {e}", path.display())))?;
            } else if *path != to {
                crate::history::remove_file(path).map_err(|e| crate::Error(format!("Cannot remove {}: {e}", path.display())))?;
            }
        }
        let mut others = 0;
        for (path, value) in &following {
            crate::project::write_atomic(path, text(value)?).map_err(crate::Error)?;
            if !path.parent().is_some_and(|dir| dir.ends_with("corridor")) {
                others += 1;
            }
        }
        for u in &uses {
            let _ = crate::corridor_state::mark_out_of_date(&self.dir, &u.corridor, &format!("Assembly '{stored}' was renamed '{new}'"));
        }
        Ok(AssemblyRenamed { old: stored, new: new.to_owned(), copy: copy.is_some(), uses, others })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corridor::CorridorData;
    use crate::test_support::TempDir;

    fn project(t: &TempDir) -> Project {
        let library = t.path().join("lib");
        for (path, text) in crate::starter::files().unwrap() {
            let to = library.join(path);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::write(to, text).unwrap();
        }
        let p = Project::new("job", t.path().join("job"));
        p.save_assembly_copy(&library, crate::starter::BASIC_ROAD).unwrap();
        p
    }

    fn write(p: &Project, rel: &str, v: &Value) {
        let path = p.dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, serde_json::to_string_pretty(v).unwrap()).unwrap();
    }

    fn read(p: &Project, rel: &str) -> Value {
        serde_json::from_str(&std::fs::read_to_string(p.dir.join(rel)).unwrap()).unwrap()
    }

    fn corridors(p: &Project) {
        write(
            p,
            "corridor/Main Road.json",
            &serde_json::json!({"name": "Main Road", "alignment": "A", "profile": "FG", "assembly": "Other", "frequency": 10.0, "regions": [
                {"start": 0.0, "end": 100.0, "assembly": "Basic Road"},
                {"start": 100.0, "end": 200.0, "assembly": "Other"},
                {"start": 200.0, "end": 300.0, "assembly": "basic road"},
            ]}),
        );
        write(p, "corridor/Side Road.json", &serde_json::json!({"name": "Side Road", "alignment": "A", "profile": "FG", "assembly": "Basic Road", "frequency": 10.0}));
        write(p, "corridor/Lane.json", &serde_json::json!({"name": "Lane", "alignment": "A", "profile": "FG", "assembly": "Other", "frequency": 10.0}));
    }

    #[test]
    fn a_rename_moves_the_copy_and_every_corridor_and_region_follows() {
        let t = TempDir::new("asm-rename");
        let p = project(&t);
        corridors(&p);
        write(&p, "corridor-edges/Main Road.json", &serde_json::json!({"lines": [{"name": "E1", "side": "right", "assembly": "Basic Road", "piece": 1}]}));
        write(&p, "intersections/X.json", &serde_json::json!({"name": "X", "return_assembly": "Basic Road", "lanes_assembly": "Lanes", "secondary_corridor": {"corridor": "Side Road", "assembly": "basic road"}}));
        write(&p, "rme/corridors/Main Road.json", &serde_json::json!({"version": 1, "corridor": "Main Road", "regions": [{"region": 1, "assembly": "Basic Road"}, {"region": 2, "assembly": "Other"}]}));

        let done = p.rename_assembly_copy("basic road", "Urban Road").unwrap();
        assert_eq!((done.old.as_str(), done.new.as_str(), done.copy, done.others), ("Basic Road", "Urban Road", true, 3));
        assert_eq!(super::super::used_by_text(&done.uses), "corridor Main Road, regions 1 and 3; corridor Side Road");

        // The copy: one file, under the new name, naming itself.
        assert_eq!(p.assembly_copies(), ["Urban Road"]);
        let (file, subs) = p.load_assembly_copy("Urban Road").unwrap();
        assert_eq!(file.name, "Urban Road");
        assert!(!subs.is_empty(), "its subassembly copies are where they were");
        // The corridors and regions, by the engine's own reader.
        let all: Vec<CorridorData> = p.corridors();
        let main = all.iter().find(|c| c.name == "Main Road").unwrap();
        assert_eq!(main.assembly, "Other");
        assert_eq!(main.regions.iter().map(|r| r.assembly.as_str()).collect::<Vec<_>>(), ["Urban Road", "Other", "Urban Road"]);
        assert_eq!(all.iter().find(|c| c.name == "Side Road").unwrap().assembly, "Urban Road");
        assert_eq!(p.corridors_using_assembly("Basic Road"), Vec::<String>::new());
        // The edge lines, the intersection and the RME capture.
        assert_eq!(read(&p, "corridor-edges/Main Road.json")["lines"][0]["assembly"], "Urban Road");
        let x = read(&p, "intersections/X.json");
        assert_eq!((&x["return_assembly"], &x["lanes_assembly"], &x["secondary_corridor"]["assembly"]), (&Value::from("Urban Road"), &Value::from("Lanes"), &Value::from("Urban Road")));
        let rme = read(&p, "rme/corridors/Main Road.json");
        assert_eq!((&rme["regions"][0]["assembly"], &rme["regions"][1]["assembly"]), (&Value::from("Urban Road"), &Value::from("Other")));
        // Only the corridors that built with it are out of date.
        let stale = |name: &str| crate::corridor_state::read(&p.dir, name).out_of_date;
        assert_eq!(stale("Main Road").as_deref(), Some("Assembly 'Basic Road' was renamed 'Urban Road'"));
        assert!(stale("Side Road").is_some());
        assert_eq!(stale("Lane"), None);
    }

    #[test]
    fn a_taken_name_is_refused_with_nothing_written_and_a_case_change_is_not_taken() {
        let t = TempDir::new("asm-rename-taken");
        let p = project(&t);
        corridors(&p);
        let other = p.dir.join("composer/assemblies/Other.json");
        std::fs::copy(p.dir.join("composer/assemblies/Basic Road.json"), &other).unwrap();
        let before = std::fs::read_to_string(p.dir.join("corridor/Side Road.json")).unwrap();

        let e = p.rename_assembly_copy("Basic Road", "other").unwrap_err().to_string();
        assert_eq!(e, "The project already has an assembly called 'Other'");
        assert_eq!(p.assembly_copies(), ["Basic Road", "Other"]);
        assert_eq!(std::fs::read_to_string(p.dir.join("corridor/Side Road.json")).unwrap(), before);
        assert!(p.rename_assembly_copy("Basic Road", "a/b").is_err(), "not a file name");
        assert!(p.rename_assembly_copy("Basic Road", "Basic Road").is_err(), "already its name");

        // Its own name in another case: one file, the corridors follow.
        let done = p.rename_assembly_copy("Basic Road", "BASIC ROAD").unwrap();
        assert_eq!(done.old, "Basic Road");
        assert_eq!(p.assembly_copies(), ["BASIC ROAD", "Other"]);
        assert_eq!(p.load_assembly_copy("BASIC ROAD").unwrap().0.name, "BASIC ROAD");
        assert_eq!(p.corridors().iter().find(|c| c.name == "Side Road").unwrap().assembly, "BASIC ROAD");
    }

    #[test]
    fn the_files_for_the_history_are_the_copy_under_both_names_and_what_names_it() {
        let t = TempDir::new("asm-rename-files");
        let p = project(&t);
        corridors(&p);
        let rel = |files: Vec<PathBuf>| -> Vec<String> { files.iter().map(|f| f.strip_prefix(&p.dir).unwrap().to_string_lossy().replace('\\', "/")).collect() };
        assert_eq!(rel(p.rename_assembly_files("Basic Road", "Urban Road")), ["composer/assemblies/Basic Road.json", "composer/assemblies/Urban Road.json", "corridor/Main Road.json", "corridor/Side Road.json"]);
        assert!(p.names_assembly("basic road") && p.names_assembly("Other") && !p.names_assembly("Nothing"));
        // No copy, but corridors name it: they still follow.
        let done = p.rename_assembly_copy("Other", "Rural").unwrap();
        assert!(!done.copy);
        assert_eq!(p.corridors().iter().find(|c| c.name == "Lane").unwrap().assembly, "Rural");
    }
}
