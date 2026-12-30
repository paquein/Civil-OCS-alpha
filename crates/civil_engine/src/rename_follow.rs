// SPDX-License-Identifier: GPL-3.0-or-later
//! The records that name an alignment, a profile, a surface or a corridor
//! and are not that object's own: intersections, cul-de-sacs, pipe and water
//! networks, river models and the parcels of a right of way. A rename of
//! the object follows them here, so each still finds what it was built
//! from (hunt 2: only view frames and the RME captures did).
//!
//! The files are rewritten as JSON values, field by field, so whatever else
//! a record holds stays as it was. A file that does not read is left alone:
//! its own reader reports it.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// What was renamed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Renamed<'a> {
    Alignment { old: &'a str, new: &'a str },
    /// Profile `old` of `alignment`.
    Profile { alignment: &'a str, old: &'a str, new: &'a str },
    Surface { old: &'a str, new: &'a str },
    Corridor { old: &'a str, new: &'a str },
}

fn json_files(dir: &Path) -> Vec<PathBuf> {
    crate::names::sorted_paths(dir).into_iter().filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "json")).collect()
}

/// Every file [`follow`] may rewrite: what a version-history entry copies
/// first, so a Restore of the rename puts the old name back in them too.
pub fn files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for sub in ["intersections", "culdesacs"] {
        out.extend(json_files(&dir.join(sub)));
    }
    out.extend(site_files(dir));
    out.extend(json_files(&crate::hydraulics::pipenet::pipes_dir(dir)));
    out.extend(json_files(&crate::hydraulics::river::rivers_dir(dir)));
    out
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// String field `key` of object `v`, when it has one.
fn text<'v>(v: &'v Value, key: &str) -> Option<&'v str> {
    v.get(key).and_then(Value::as_str)
}

/// Set string field `key` of object `v` to `new` when it is `old`.
fn set(v: &mut Value, key: &str, old: &str, new: &str) -> bool {
    match v.get_mut(key) {
        Some(Value::String(s)) if same(s, old) => {
            *s = new.to_owned();
            true
        }
        _ => false,
    }
}

/// Field `key` of `v` is alignment `name`.
fn on(v: &Value, key: &str, name: &str) -> bool {
    text(v, key).is_some_and(|a| same(a, name))
}

/// An intersection (`intersections/<name>.json`): its two roads and their
/// profiles, the tied profile, the curb returns (alignment, profile, corner
/// edge, corridor), the edge offsets, the surface, and the roads' corridors
/// as they were before the cut.
fn intersection(v: &mut Value, r: Renamed) -> bool {
    let mut hit = false;
    let (primary, secondary) = (text(v, "primary").unwrap_or_default().to_owned(), text(v, "secondary").unwrap_or_default().to_owned());
    let returns = |v: &mut Value, f: &mut dyn FnMut(&mut Value) -> bool| -> bool {
        let mut any = false;
        if let Some(list) = v.get_mut("returns").and_then(Value::as_array_mut) {
            for part in list {
                any |= f(part);
            }
        }
        any
    };
    match r {
        Renamed::Alignment { old, new } => {
            hit |= set(v, "primary", old, new) | set(v, "secondary", old, new);
            hit |= returns(v, &mut |part| set(part, "alignment", old, new) | set(part, "edge", old, new));
            if let Some(list) = v.get_mut("offsets").and_then(Value::as_array_mut) {
                for o in list {
                    if o.as_str().is_some_and(|n| same(n, old)) {
                        *o = Value::String(new.to_owned());
                        hit = true;
                    }
                }
            }
        }
        Renamed::Profile { alignment, old, new } => {
            if same(&primary, alignment) {
                hit |= set(v, "primary_profile", old, new);
                hit |= v.get_mut("primary_corridor").is_some_and(|c| set(c, "profile", old, new));
            }
            if same(&secondary, alignment) {
                hit |= set(v, "secondary_profile", old, new) | set(v, "tie_profile", old, new);
                hit |= v.get_mut("secondary_corridor").is_some_and(|c| set(c, "profile", old, new));
            }
            hit |= returns(v, &mut |part| on(part, "alignment", alignment) && set(part, "profile", old, new));
        }
        Renamed::Surface { old, new } => hit |= set(v, "surface", old, new),
        Renamed::Corridor { old, new } => {
            for key in ["primary_corridor", "secondary_corridor"] {
                hit |= v.get_mut(key).is_some_and(|c| set(c, "corridor", old, new));
            }
            hit |= returns(v, &mut |part| set(part, "corridor", old, new));
        }
    }
    hit
}

/// A cul-de-sac (`culdesacs/<name>.json`): its road and loop (alignment,
/// profile, corridor), the surface, and the road's corridor before the cut.
fn culdesac(v: &mut Value, r: Renamed) -> bool {
    match r {
        Renamed::Alignment { old, new } => set(v, "alignment", old, new) | set(v, "loop_alignment", old, new),
        Renamed::Profile { alignment, old, new } => {
            let mut hit = false;
            if on(v, "alignment", alignment) {
                hit |= set(v, "profile", old, new);
                hit |= v.get_mut("road_corridor").is_some_and(|c| set(c, "profile", old, new));
            }
            if on(v, "loop_alignment", alignment) {
                hit |= set(v, "loop_profile", old, new);
            }
            hit
        }
        Renamed::Surface { old, new } => set(v, "surface", old, new),
        Renamed::Corridor { old, new } => set(v, "loop_corridor", old, new) | v.get_mut("road_corridor").is_some_and(|c| set(c, "corridor", old, new)),
    }
}

/// A pipe or water network, a river model, or the results of either
/// (`hydraulics/pipes/`, `hydraulics/rivers/`): the surface it reads and
/// the alignment it is drawn or laid along.
fn network(v: &mut Value, r: Renamed) -> bool {
    match r {
        Renamed::Alignment { old, new } => set(v, "alignment", old, new),
        Renamed::Surface { old, new } => set(v, "surface", old, new),
        Renamed::Profile { .. } | Renamed::Corridor { .. } => false,
    }
}

/// Every site's file: `parcels/<site>/site.json`, a folder a site (hunt 5:
/// this read `parcels/<site>.json`, which no site is, so a right of way
/// kept the alignment's old name and its frontage found no alignment).
/// The deleted sites are left as they were.
fn site_files(dir: &Path) -> Vec<PathBuf> {
    crate::names::sorted_paths(&crate::parcel::root(dir))
        .into_iter()
        .filter(|d| d.is_dir() && d.file_name().is_some_and(|n| n != "deleted"))
        .map(|d| d.join("site.json"))
        .filter(|f| f.is_file())
        .collect()
}

/// A site (`parcels/<site>/site.json`): the alignment each right of way
/// follows.
fn site(v: &mut Value, r: Renamed) -> bool {
    let Renamed::Alignment { old, new } = r else { return false };
    let mut hit = false;
    if let Some(list) = v.get_mut("parcels").and_then(Value::as_array_mut) {
        for p in list {
            hit |= set(p, "alignment", old, new);
        }
    }
    hit
}

fn rewrite(path: &Path, r: Renamed, f: fn(&mut Value, Renamed) -> bool) -> Result<(), String> {
    let Ok(text) = std::fs::read_to_string(path) else { return Ok(()) };
    let Ok(mut v) = serde_json::from_str::<Value>(&text) else { return Ok(()) };
    if !v.is_object() || !f(&mut v, r) {
        return Ok(());
    }
    let text = crate::finite::json(&v, true, &path.display().to_string())?;
    crate::project::write_atomic(path, text)
}

/// Follow the rename `r` in every record of [`files`] that names the
/// renamed object. Written only where something changed.
pub fn follow(dir: &Path, r: Renamed) -> Result<(), String> {
    for p in json_files(&dir.join("intersections")) {
        rewrite(&p, r, intersection)?;
    }
    for p in json_files(&dir.join("culdesacs")) {
        rewrite(&p, r, culdesac)?;
    }
    for p in site_files(dir) {
        rewrite(&p, r, site)?;
    }
    for p in json_files(&crate::hydraulics::pipenet::pipes_dir(dir)).into_iter().chain(json_files(&crate::hydraulics::river::rivers_dir(dir))) {
        rewrite(&p, r, network)?;
    }
    // The working alignment (`working.json`, B10b): the one the dialogs
    // open on. It is not history's (a Restore leaves it), so it is not one
    // of `files`.
    rewrite(&dir.join("working.json"), r, working)?;
    Ok(())
}

/// `working.json`: the alignment the user last worked on (hunt 5: after a
/// rename it kept the old name, which the project no longer has, so the
/// dialogs opened on the first alignment instead of the renamed one).
fn working(v: &mut Value, r: Renamed) -> bool {
    let Renamed::Alignment { old, new } = r else { return false };
    set(v, "alignment", old, new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parcel::{self, Kind, Parcel, Site};
    use crate::test_support::TempDir;

    /// The working alignment follows its rename; another alignment's
    /// rename, or a profile's, leaves the file as it was.
    #[test]
    fn the_working_alignment_follows_its_rename() {
        let t = TempDir::new("rename-follow-working");
        let file = t.path().join("working.json");
        std::fs::write(&file, r#"{"alignment":"Main"}"#).unwrap();
        let read = || serde_json::from_str::<Value>(&std::fs::read_to_string(&file).unwrap()).unwrap()["alignment"].as_str().unwrap().to_owned();
        follow(t.path(), Renamed::Alignment { old: "Side", new: "Lane" }).unwrap();
        follow(t.path(), Renamed::Profile { alignment: "Main", old: "Main", new: "FG" }).unwrap();
        assert_eq!(read(), "Main");
        follow(t.path(), Renamed::Alignment { old: "main", new: "Avenue" }).unwrap();
        assert_eq!(read(), "Avenue");
        assert!(!files(t.path()).contains(&file), "the working alignment is not a history file");
    }

    fn row(alignment: &str) -> Parcel {
        Parcel { kind: Kind::Row, alignment: Some(alignment.into()), ..Parcel::new(1, [0.0, 0.0]) }
    }

    /// A right of way made along an alignment names it; renaming the
    /// alignment follows in the site's file, where sites are kept
    /// (`parcels/<site>/site.json`), and that file is one a version-history
    /// entry of the rename copies. A deleted site is left alone.
    #[test]
    fn a_right_of_way_follows_its_alignments_rename() {
        let t = TempDir::new("rename-follow-parcels");
        let dir = t.path();
        let mut s = Site::new("RW");
        s.parcels.push(row("Main Road"));
        s.parcels.push(Parcel::new(2, [5.0, 5.0]));
        parcel::save(dir, &s).unwrap();
        let mut gone = Site::new("Old");
        gone.parcels.push(row("Main Road"));
        parcel::save(dir, &gone).unwrap();
        parcel::delete_site(dir, "Old").unwrap();

        assert_eq!(files(dir), [parcel::path(dir, "RW")], "the site's file is in the rename's history entry");
        follow(dir, Renamed::Alignment { old: "main road", new: "High St" }).unwrap();
        let after = parcel::find_site(dir, "RW").unwrap();
        assert_eq!(after.parcels[0].alignment.as_deref(), Some("High St"));
        assert_eq!(after.parcels[1].alignment, None);
        let kept = std::fs::read_to_string(parcel::root(dir).join("deleted").join("Old").join("site.json")).unwrap();
        assert!(kept.contains("Main Road"), "a deleted site is as it was");
        // Another kind of rename leaves it alone.
        follow(dir, Renamed::Surface { old: "High St", new: "X" }).unwrap();
        assert_eq!(parcel::find_site(dir, "RW").unwrap().parcels[0].alignment.as_deref(), Some("High St"));
    }
}
