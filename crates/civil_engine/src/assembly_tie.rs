// SPDX-License-Identifier: GPL-3.0-only
//! Assemblies and the corridors that build with them (SPEC F4.7): who uses
//! an assembly (the composer's **Used by** line), and **Swap a piece for
//! this region** (D4), which makes a new project assembly from a region's
//! own with one piece swapped.

use std::path::Path;

use super::{copy_file, err, find_file, lib_assemblies, lib_subassembly, safe_file_name, RecordKind};
use crate::project::Project;
use crate::subassembly::{AssemblyFile, PCodeLibrary, Subassembly, Unmatched};
use crate::Result;

/// One corridor that builds with an assembly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssemblyUse {
    pub corridor: String,
    /// Its regions that use the assembly, counted from 1 in station order
    /// (the composer's and the drawing's region numbers). Empty for a
    /// corridor with no regions: the whole corridor uses it.
    pub regions: Vec<usize>,
}

/// `1`, `1 and 3`, `1, 2 and 5`.
fn number_list(numbers: &[usize]) -> String {
    let words: Vec<String> = numbers.iter().map(usize::to_string).collect();
    match words.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// The **Used by** line: `corridor Main Road, regions 1 and 3`; several
/// corridors are joined with `; `. A corridor with no regions is named
/// alone. Empty when nothing uses it.
pub fn used_by_text(uses: &[AssemblyUse]) -> String {
    uses.iter()
        .map(|u| match u.regions.as_slice() {
            [] => format!("corridor {}", u.corridor),
            [one] => format!("corridor {}, region {one}", u.corridor),
            many => format!("corridor {}, regions {}", u.corridor, number_list(many)),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// What [`Project::swap_piece_for_region`] made.
#[derive(Debug, Clone, PartialEq)]
pub struct PieceSwap {
    /// The new project assembly, named `<assembly> – <piece>` (numbered
    /// when that was taken).
    pub file: AssemblyFile,
    /// The subassembly swapped out and the one swapped in.
    pub old: String,
    pub new: String,
    /// Attachments the swap could only guess (D2).
    pub unmatched: Vec<Unmatched>,
    /// Whether the new subassembly was copied in from the library (the
    /// project had no copy of it).
    pub copied: bool,
    /// Whether `file` is an assembly the project already had: the same
    /// swap made before (or the same assembly built by hand). Nothing was
    /// written then.
    pub reused: bool,
}

impl Project {
    /// The corridors that build with assembly `assembly` (any case), and
    /// with which regions. A corridor with regions is built from them
    /// alone, so its own `assembly` does not count then.
    pub fn assembly_uses(&self, assembly: &str) -> Vec<AssemblyUse> {
        let mut out = Vec::new();
        for c in self.corridors() {
            if c.regions.is_empty() {
                if c.assembly.eq_ignore_ascii_case(assembly) {
                    out.push(AssemblyUse { corridor: c.name, regions: Vec::new() });
                }
                continue;
            }
            let mut order: Vec<&crate::corridor::Region> = c.regions.iter().collect();
            order.sort_by(|a, b| a.start.total_cmp(&b.start));
            let regions: Vec<usize> = order.iter().enumerate().filter(|(_, r)| r.assembly.eq_ignore_ascii_case(assembly)).map(|(i, _)| i + 1).collect();
            if !regions.is_empty() {
                out.push(AssemblyUse { corridor: c.name, regions });
            }
        }
        out
    }

    /// A free name for an assembly derived from `base`: `base` itself,
    /// else `base 2`, `base 3`… Free means no project copy and no library
    /// assembly has it (any case), so the new one never stands in for
    /// another.
    fn free_assembly_name(&self, library: &Path, base: &str) -> String {
        let taken = |n: &str| find_file(&self.composer_dir(RecordKind::Assembly), n).is_some() || find_file(&lib_assemblies(library), n).is_some();
        if !taken(base) {
            return base.to_owned();
        }
        (2..).map(|k| format!("{base} {k}")).find(|n| !taken(n)).expect("a free name")
    }

    /// The project assembly that is `file` in all but its name: the same
    /// pieces in the same order, each with the same subassembly, side,
    /// attach point and values. Only one that still loads with its
    /// subassemblies counts. The first by name.
    fn same_assembly(&self, file: &AssemblyFile) -> Option<AssemblyFile> {
        // As a saved file reads back, so a value is compared as stored.
        let want: AssemblyFile = serde_json::from_str(&serde_json::to_string(file).ok()?).ok()?;
        self.assembly_copies().into_iter().filter(|n| !n.eq_ignore_ascii_case(&file.name)).find_map(|n| {
            let (have, _) = self.load_assembly_copy(&n).ok()?;
            (have.version == want.version && have.pieces == want.pieces).then_some(have)
        })
    }

    /// **Swap a piece for this region** (F4 D4): project assembly
    /// `assembly` with piece `piece` (from 0) swapped for subassembly
    /// `with`, saved as a new project assembly `<assembly> – <with>`
    /// (numbered if taken). When the project already has an assembly
    /// identical to the result (the same swap made for another region),
    /// that one is returned instead and nothing is written (user,
    /// 2026-11-20). The swap is the composer's own (D1 values, D2
    /// attachments). The caller assigns the new assembly to its region;
    /// `assembly` and everything else using it are untouched.
    ///
    /// `with` is the project's copy when it has one (so nothing else in
    /// the project changes), else the library's, which is then copied in
    /// with any codes of the library the project lacks. Refuses, writing
    /// nothing, when the swapped assembly would not place.
    pub fn swap_piece_for_region(&self, library: &Path, assembly: &str, piece: usize, with: &str) -> Result<PieceSwap> {
        let (file, subs) = self.load_assembly_copy(assembly)?;
        let Some(old) = file.pieces.get(piece).map(|p| p.subassembly.clone()) else {
            return err(format!("Assembly '{}' has no piece {}", file.name, piece + 1));
        };
        if old.eq_ignore_ascii_case(with.trim()) {
            return err(format!("Piece {} is already '{old}'", piece + 1));
        }
        let sub_dir = self.composer_dir(RecordKind::Subassembly);
        let (new, from_library) = match find_file(&sub_dir, with) {
            Some((_, path)) => (Subassembly::load(&path)?, None),
            None => match lib_subassembly(library, with)? {
                Some((_, path)) => (Subassembly::load(&path)?, Some(path)),
                None => return err(format!("Neither the project nor the library has a subassembly named '{}'", with.trim())),
            },
        };
        // The codes the new assembly resolves with: the project's, plus any
        // of the library's it lacks when the piece comes from there. Codes
        // the project has are never changed: other corridors read them.
        let ours = self.project_codes_file()?;
        let mut codes = ours.clone().unwrap_or_default();
        let mut added = false;
        let lib_codes = PCodeLibrary::path(library);
        if from_library.is_some() && lib_codes.is_file() {
            let theirs = PCodeLibrary::load(&lib_codes)?;
            for c in &theirs.points {
                if codes.find_point(&c.name).is_none() {
                    codes.points.push(c.clone());
                    added = true;
                }
            }
            for l in &theirs.links {
                if codes.find_link(l).is_none() {
                    codes.links.push(l.clone());
                    added = true;
                }
            }
        }
        let edit = file.swap(piece, &new, &subs, &codes)?;
        if let Some(problem) = &edit.problem {
            return err(format!("'{}' with piece {} swapped for '{}' would not place: {problem}", file.name, piece + 1, new.name));
        }
        // The same swap again: the assembly it made the first time.
        if let Some(have) = self.same_assembly(&edit.file) {
            return Ok(PieceSwap { file: have, old, new: new.name, unmatched: edit.unmatched, copied: false, reused: true });
        }
        let name = self.free_assembly_name(library, &format!("{} \u{2013} {}", file.name, new.name));
        safe_file_name(&name)?;
        safe_file_name(&new.name)?;
        let made = edit.file.copied(&name);
        made.validate()?;
        if let Some(path) = &from_library {
            copy_file(path, &sub_dir.join(format!("{}.json", new.name)))?;
            if added {
                codes.save(&self.project_codes_path())?;
            }
        }
        self.save_derived_assembly(&made)?;
        Ok(PieceSwap { file: made, old, new: new.name, unmatched: edit.unmatched, copied: from_library.is_some(), reused: false })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corridor::CorridorData;
    use crate::test_support::TempDir;

    /// A project holding the starter Basic Road (Lane, Shoulder, Daylight),
    /// and the starter library beside it.
    fn project(t: &TempDir) -> (Project, std::path::PathBuf) {
        let library = t.path().join("lib");
        for (path, text) in crate::starter::files().unwrap() {
            let to = library.join(path);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::write(to, text).unwrap();
        }
        let p = Project::new("job", t.path().join("job"));
        p.save_assembly_copy(&library, crate::starter::BASIC_ROAD).unwrap();
        (p, library)
    }

    fn corridor(p: &Project, v: serde_json::Value) {
        let c: CorridorData = serde_json::from_value(v).unwrap();
        std::fs::create_dir_all(p.dir.join("corridor")).unwrap();
        std::fs::write(p.corridor_path(&c.name), serde_json::to_string_pretty(&c).unwrap()).unwrap();
    }

    #[test]
    fn used_by_names_each_corridor_and_its_regions_in_station_order() {
        let t = TempDir::new("asm-uses");
        let (p, _) = project(&t);
        // Stored out of station order: the numbers are the stations'.
        corridor(
            &p,
            serde_json::json!({"name": "Main Road", "alignment": "A", "profile": "FG", "assembly": "Other", "frequency": 10.0, "regions": [
                {"start": 200.0, "end": 300.0, "assembly": "basic road"},
                {"start": 0.0, "end": 100.0, "assembly": "Basic Road"},
                {"start": 100.0, "end": 200.0, "assembly": "Other"},
            ]}),
        );
        corridor(&p, serde_json::json!({"name": "Side Road", "alignment": "A", "profile": "FG", "assembly": "Basic Road", "frequency": 10.0}));
        let uses = p.assembly_uses("Basic Road");
        assert_eq!(uses, vec![AssemblyUse { corridor: "Main Road".into(), regions: vec![1, 3] }, AssemblyUse { corridor: "Side Road".into(), regions: vec![] }]);
        assert_eq!(used_by_text(&uses), "corridor Main Road, regions 1 and 3; corridor Side Road");
        // A corridor with regions is built from them alone.
        assert_eq!(used_by_text(&p.assembly_uses("Other")), "corridor Main Road, region 2");
        assert_eq!(used_by_text(&p.assembly_uses("Nothing")), "");
        assert_eq!(number_list(&[1, 2, 5]), "1, 2 and 5");
    }

    /// D4: the new assembly is `<assembly> – <piece>`, numbered when
    /// taken; the original copy is untouched; the new piece's subassembly
    /// is copied in from the library; the outer piece re-attaches (D2).
    #[test]
    fn a_region_swap_makes_a_numbered_new_assembly_and_leaves_the_original() {
        let t = TempDir::new("asm-region-swap");
        let (p, library) = project(&t);
        let original = std::fs::read(p.dir.join("composer/assemblies/Basic Road.json")).unwrap();
        assert!(!p.subassembly_copies().contains(&"Curb".to_owned()));
        let made = p.swap_piece_for_region(&library, "basic road", 1, "Curb").unwrap();
        assert_eq!(made.file.name, "Basic Road \u{2013} Curb");
        assert_eq!((made.old.as_str(), made.new.as_str(), made.copied), ("Shoulder", "Curb", true));
        assert_eq!(made.file.pieces.iter().map(|x| x.subassembly.as_str()).collect::<Vec<_>>(), ["Lane", "Curb", "Daylight"]);
        assert!(p.assembly_copies().contains(&made.file.name));
        assert!(p.subassembly_copies().contains(&"Curb".to_owned()));
        assert_eq!(std::fs::read(p.dir.join("composer/assemblies/Basic Road.json")).unwrap(), original, "the original copy is as it was");
        // The new copy places: the daylight hangs off the curb now.
        let (resolved, _) = p.resolve_assembly_copy(&made.file.name).unwrap();
        let flat = |_: f64| Some(-1.0);
        assert!(resolved.place(Some(&flat)).is_ok());
        let attach = made.file.pieces[2].attach.clone().unwrap();
        assert_ne!(attach, "ShoulderEdge_R", "re-attached to a point of the curb");
        assert!(!made.reused);
        // The same swap again: the assembly it made the first time is
        // reused, and nothing new is written.
        let copies = p.assembly_copies();
        let again = p.swap_piece_for_region(&library, "Basic Road", 1, "curb").unwrap();
        assert_eq!((again.file.name.as_str(), again.copied, again.reused), ("Basic Road \u{2013} Curb", false, true));
        assert_eq!(again.file, made.file);
        assert_eq!(p.assembly_copies(), copies);
        // Once that assembly has been changed by hand (an attach point
        // here) it is no longer the swap's result: a new one is made, and
        // the name is taken, so it is numbered. The piece is the project's
        // own copy this time.
        let mut edited = made.file.clone();
        edited.pieces[2].attach = Some("Nowhere".into());
        p.save_derived_assembly(&edited).unwrap();
        let other = p.swap_piece_for_region(&library, "Basic Road", 1, "Curb").unwrap();
        assert_eq!((other.file.name.as_str(), other.copied, other.reused), ("Basic Road \u{2013} Curb 2", false, false));
        // And now that one is the one reused.
        assert_eq!(p.swap_piece_for_region(&library, "Basic Road", 1, "Curb").unwrap().file.name, "Basic Road \u{2013} Curb 2");
        // A library assembly of that name counts as taken too.
        std::fs::remove_file(p.dir.join("composer/assemblies/Basic Road \u{2013} Curb 2.json")).unwrap();
        made.file.copied("Basic Road \u{2013} Curb 2").save(&library.join("assemblies").join("Basic Road \u{2013} Curb 2.json")).unwrap();
        assert_eq!(p.swap_piece_for_region(&library, "Basic Road", 1, "Curb").unwrap().file.name, "Basic Road \u{2013} Curb 3");
    }

    #[test]
    fn a_region_swap_that_cannot_be_made_writes_nothing_and_says_why() {
        let t = TempDir::new("asm-region-swap-refused");
        let (p, library) = project(&t);
        let before = p.assembly_copies();
        let e = p.swap_piece_for_region(&library, "Basic Road", 9, "Curb").unwrap_err().to_string();
        assert!(e.contains("no piece 10"), "{e}");
        let e = p.swap_piece_for_region(&library, "Basic Road", 0, "lane").unwrap_err().to_string();
        assert!(e.contains("already 'Lane'"), "{e}");
        let e = p.swap_piece_for_region(&library, "Basic Road", 0, "Kerb").unwrap_err().to_string();
        assert!(e.contains("Neither the project nor the library"), "{e}");
        let e = p.swap_piece_for_region(&library, "No Road", 0, "Curb").unwrap_err().to_string();
        assert!(e.contains("no assembly named 'No Road'"), "{e}");
        assert_eq!(p.assembly_copies(), before);
        assert!(!p.subassembly_copies().contains(&"Curb".to_owned()));
    }
}
