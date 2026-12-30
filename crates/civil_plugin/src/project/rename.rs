//! Renaming a profile, a surface or a corridor in the project, with every
//! reference to it by name (see `Project::rename_alignment` for the
//! alignment). Reading the drawing and redrawing stay with the commands.
//!
//! Everything new is written before the old file goes, so a failure in the
//! middle leaves the old name in place. A change of case alone rewrites the
//! file in place (and renames it, on a case-insensitive disk).

use super::*;
use civil_engine::surface::{Definition, SurfaceEdit};

/// Whether two paths are the same file (a case-insensitive disk, or equal).
fn same_file(a: &Path, b: &Path) -> bool {
    matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

/// After the new content is written at `new`: remove `old`, unless it is the
/// same file, which is renamed to the new spelling instead.
fn drop_old(old: &Path, new: &Path) -> Result<(), String> {
    if old == new || !old.exists() {
        return Ok(());
    }
    if new.exists() && same_file(old, new) {
        civil_engine::history::rename(old, new).map_err(|e| format!("Cannot rename {}: {e}", old.display()))
    } else {
        civil_engine::history::remove_file(old).map_err(|e| format!("Cannot remove {}: {e}", old.display()))
    }
}

/// Move a side file from `old` to `new` if it exists.
fn move_side(old: &Path, new: &Path) -> Result<(), String> {
    if old == new || !old.exists() {
        return Ok(());
    }
    if let Some(d) = new.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("Cannot create {}: {e}", d.display()))?;
    }
    civil_engine::history::rename(old, new).map_err(|e| format!("Cannot move {}: {e}", old.display()))
}

impl Project {
    /// Rename profile `old` of `alignment` to `new`, with what names it
    /// (see the engine's `Project::rename_profile`, which the editor window
    /// shares).
    pub fn rename_profile(&self, alignment: &str, old: &str, new: &str) -> Result<(), String> {
        self.core().rename_profile(alignment, old, new)
    }

    /// Rename surface `old` to `new`: its file and labels, and what names
    /// it: other surfaces built from it (volume surface sources, pasted
    /// surfaces), profiles sampled from it, corridors and gradings that use
    /// it as ground, mass haul views and volume tables of it, and the report
    /// templates that name it. A surface that belongs to a grading keeps its name
    /// (the grading's), and a name already in use is refused.
    pub fn rename_surface(&self, old: &str, new: &str) -> Result<(), String> {
        let mut s = self.surface_stored(old)?;
        let old = s.name.clone();
        if matches!(s.definition, Definition::Grading { .. }) {
            return Err(format!("'{old}' is the surface of the grading of the same name, and keeps its name."));
        }
        if self.surfaces().iter().any(|o| !o.name.eq_ignore_ascii_case(&old) && o.name.eq_ignore_ascii_case(new)) {
            return Err(format!("There is already a surface named '{new}'."));
        }
        let dir = self.surface_dir();
        let (po, pn) = (dir.join(format!("{}.json", file_stem(&old))), dir.join(format!("{}.json", file_stem(new))));
        if po != pn && pn.exists() && !same_file(&po, &pn) {
            return Err(format!("Cannot rename '{old}' to '{new}': {} already exists", pn.display()));
        }
        let is = |n: &str| n.eq_ignore_ascii_case(&old);

        s.name = new.to_owned();
        self.save_surface_replacing(&s, Some(&old))?;
        drop_old(&po, &pn)?;
        move_side(&self.surface_labels_path(&old), &self.surface_labels_path(new))?;
        civil_engine::surface_state::rename(&self.dir, &old, new)?;

        for mut o in self.surfaces() {
            let mut changed = false;
            if let Some(sources) = o.definition.volume_sources_mut() {
                for n in sources {
                    if is(n) {
                        *n = new.to_owned();
                        changed = true;
                    }
                }
            }
            for e in o.edits.iter_mut() {
                if let SurfaceEdit::Paste { surface } = e {
                    if is(surface) {
                        *surface = new.to_owned();
                        changed = true;
                    }
                }
            }
            if changed {
                self.save_surface(&o)?;
            }
        }
        for ad in self.alignments() {
            let Some(n) = ad.name else { continue };
            for mut q in self.profiles(&n) {
                if let civil_engine::profile::Source::Surface { surface, .. } = &mut q.source {
                    if is(surface) {
                        *surface = new.to_owned();
                        self.core().write_profile(&q)?;
                    }
                }
            }
        }
        for mut c in self.corridors() {
            if c.surface.as_deref().is_some_and(is) {
                c.surface = Some(new.to_owned());
                self.save_corridor(&c)?;
            }
            let mut slots = false;
            for m in c.slot_maps_mut() {
                slots |= m.rename_surface(&old, new);
            }
            if slots {
                self.save_corridor(&c)?;
            }
        }
        for mut g in self.gradings() {
            if is(&g.surface) {
                g.surface = new.to_owned();
                self.save_grading(&g)?;
            }
        }
        let mut sections = self.polyline_sections();
        let mut changed = false;
        for s in &mut sections {
            if is(&s.surface) {
                s.surface = new.to_owned();
                changed = true;
            }
        }
        if changed {
            self.save_polyline_sections(&sections)?;
        }
        self.rename_mass_haul_refs(|v| &mut v.surface, &old, new)?;
        self.rename_volume_table_refs(|t| &mut t.surface, &old, new)?;
        // The corridors' RME captures name their daylight surface, and the
        // exported lines repeat it (hunt 2).
        civil_engine::rme_corridor::rename_named(&self.dir, civil_engine::rme_corridor::Named::Surface, &old, new)?;
        // Intersections and cul-de-sacs graded to it, and the pipe networks
        // and river models that read it.
        civil_engine::rename_follow::follow(&self.dir, civil_engine::rename_follow::Renamed::Surface { old: &old, new })?;
        // Report templates that name it (`params.surface`).
        civil_engine::report_creator::rename_in_templates(&self.dir, civil_engine::report_creator::Named::Surface, &old, new)?;
        Ok(())
    }

    /// Rename `old` to `new` in the reference `field` picks of every mass
    /// haul view (`masshauls.json`), so it still redraws. Written only when
    /// one changed; a missing or damaged file is left alone.
    fn rename_mass_haul_refs(&self, field: fn(&mut crate::masshaul::MassHaulView) -> &mut String, old: &str, new: &str) -> Result<(), String> {
        let path = self.dir.join("masshauls.json");
        let mut all: Vec<crate::masshaul::MassHaulView> = civil_engine::damaged::read_or_default(&path);
        let mut changed = false;
        for v in &mut all {
            let f = field(v);
            if f.eq_ignore_ascii_case(old) {
                *f = new.to_owned();
                changed = true;
            }
        }
        if changed { write_json(&path, &all) } else { Ok(()) }
    }

    /// Rename `old` to `new` in the reference `field` picks of every volume
    /// table (`volumetables.json`, RD_VOLUMETABLE), so it still redraws.
    /// Written only when one changed; a missing or damaged file is left
    /// alone.
    fn rename_volume_table_refs(&self, field: fn(&mut crate::sview::VolumeTable) -> &mut String, old: &str, new: &str) -> Result<(), String> {
        let path = self.dir.join("volumetables.json");
        let mut all: Vec<crate::sview::VolumeTable> = civil_engine::damaged::read_or_default(&path);
        let mut changed = false;
        for t in &mut all {
            let f = field(t);
            if f.eq_ignore_ascii_case(old) {
                *f = new.to_owned();
                changed = true;
            }
        }
        if changed { write_json(&path, &all) } else { Ok(()) }
    }

    /// Rename corridor `old` to `new`: its file and state, the corridor
    /// surfaces that are rebuilt from it, the mass haul views and
    /// volume tables of it, and the report templates that name it. A
    /// name already in use is refused.
    pub fn rename_corridor(&self, old: &str, new: &str) -> Result<(), String> {
        let all = self.corridors();
        let names: Vec<&str> = all.iter().map(|c| c.name.as_str()).collect();
        let i = find_stored(&names, old).ok_or_else(|| format!("No corridor '{old}'"))?;
        let mut c = all[i].clone();
        let old = c.name.clone();
        if all.iter().enumerate().any(|(j, o)| j != i && o.name.eq_ignore_ascii_case(new)) {
            return Err(format!("There is already a corridor named '{new}'."));
        }
        let dir = self.dir.join("corridor");
        let (po, pn) = (dir.join(format!("{}.json", file_stem(&old))), dir.join(format!("{}.json", file_stem(new))));
        if po != pn && pn.exists() && !same_file(&po, &pn) {
            return Err(format!("Cannot rename '{old}' to '{new}': {} already exists", pn.display()));
        }
        c.name = new.to_owned();
        self.save_corridor_renamed(&c, &old)?;
        drop_old(&po, &pn)?;
        civil_engine::corridor_state::rename(&self.dir, &old, new)?;
        civil_engine::corridor_edge::rename(&self.dir, &old, new)?;
        civil_engine::rme_corridor::rename(&self.dir, &old, new);
        for mut s in self.surfaces() {
            if matches!(&s.definition, Definition::Corridor { corridor, .. } if corridor.eq_ignore_ascii_case(&old)) {
                s.definition = match &s.definition {
                    Definition::Corridor { code, boundary, overhang, .. } => Definition::Corridor {
                        corridor: new.to_owned(),
                        code: code.clone(),
                        boundary: boundary.clone(),
                        overhang: *overhang,
                    },
                    _ => unreachable!(),
                };
                self.save_surface(&s)?;
            }
        }
        // Intersections and cul-de-sacs that cut it or made it.
        civil_engine::rename_follow::follow(&self.dir, civil_engine::rename_follow::Renamed::Corridor { old: &old, new })?;
        self.rename_mass_haul_refs(|v| &mut v.corridor, &old, new)?;
        self.rename_volume_table_refs(|t| &mut t.corridor, &old, new)?;
        // Report templates that name it (`params.corridor`, and the object
        // of a corridor source).
        civil_engine::report_creator::rename_in_templates(&self.dir, civil_engine::report_creator::Named::Corridor, &old, new)?;
        Ok(())
    }
}
