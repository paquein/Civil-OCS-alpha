// SPDX-License-Identifier: GPL-3.0-or-later
//! The utility parts catalog (U1): pipe materials (Manning n,
//! Hazen-Williams C, roughness ε, and per nominal size the inside and
//! outside diameters and wall) and structures (manholes, inlets,
//! cleanouts, outfalls; water valves, fittings and hydrants as U2
//! placeholders). Shipped defaults in `pipe_catalog.json` (TYPICAL values,
//! each material's note says where they come from); a project overrides
//! them in `<project>/hydraulics/pipes/catalog.json`: a material or
//! structure there with the name of a shipped one replaces it, any other
//! is added.
//!
//! A network keeps a copy of the parts its kind is offered
//! ([`Catalog::parts_for`]) in its own parts list, as H4 does, so a run
//! reads only the network; `RD_PIPENET <name> CATALOG` takes the
//! catalog's parts again. Pipes pick their part by material and nominal
//! size: the hydraulics use the inside diameter, cover, clearance and
//! drawing the outside one.
//!
//! Not from Road.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::pipenet::{pipes_dir, Material, NetKind, PartsList, StructKind, StructPart};

/// The project override's file name in `hydraulics/pipes/`.
pub const CATALOG_FILE: &str = "catalog.json";

const SHIPPED: &str = include_str!("pipe_catalog.json");

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Catalog {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    pub materials: Vec<Material>,
    pub structures: Vec<StructPart>,
}

impl Catalog {
    /// The catalog shipped with the plugin.
    pub fn shipped() -> Self {
        serde_json::from_str(SHIPPED).expect("the shipped pipe catalog is valid JSON")
    }

    /// Every value usable: names, n, C, ε and each size resolving to a
    /// pipe; structure sizes 0 or more.
    pub fn check(&self) -> Result<(), String> {
        for m in &self.materials {
            if m.name.trim().is_empty() {
                return Err("a catalog material has no name".into());
            }
            if !(m.n.is_finite() && m.n > 0.0 && m.n < 1.0) || m.hazen_c.is_some_and(|c| !(c.is_finite() && c > 0.0)) || m.roughness.is_some_and(|e| !(e.is_finite() && e >= 0.0)) {
                return Err(format!("catalog material '{}': n must be over 0 and under 1, C over 0, roughness 0 or more", m.name));
            }
            for z in &m.sizes {
                if z.resolve().is_none() {
                    return Err(format!("catalog material '{}' size {}: give two of inside, outside and wall (mm), the inside above 0", m.name, z.nominal));
                }
            }
        }
        for s in &self.structures {
            if !(s.inside.is_finite() && s.inside >= 0.0 && s.wall.is_finite() && s.wall >= 0.0) {
                return Err(format!("catalog structure '{}': inside size and wall must be 0 or more", s.name));
            }
        }
        Ok(())
    }

    /// The material named `name` or one of its aliases.
    pub fn material(&self, name: &str) -> Option<&Material> {
        self.materials.iter().find(|m| m.name.eq_ignore_ascii_case(name.trim())).or_else(|| self.materials.iter().find(|m| m.answers(name)))
    }

    /// `over` laid on this catalog: same-named entries replaced, others
    /// added.
    pub fn merged(mut self, over: Catalog) -> Self {
        for m in over.materials {
            match self.materials.iter_mut().find(|x| x.name.eq_ignore_ascii_case(&m.name)) {
                Some(x) => *x = m,
                None => self.materials.push(m),
            }
        }
        for s in over.structures {
            match self.structures.iter_mut().find(|x| x.name.eq_ignore_ascii_case(&s.name)) {
                Some(x) => *x = s,
                None => self.structures.push(s),
            }
        }
        if !over.note.is_empty() {
            self.note = over.note;
        }
        self
    }

    /// The parts list of a new `kind` network: the materials and
    /// structures offered for that kind, its standard sizes and default
    /// material, H4's structure defaults (manholes 1.2 m, inlets 0.9 m,
    /// sump 0.15 m, K 0.5; a sanitary network's sump is 0, its benched
    /// manholes having none).
    pub fn parts_for(&self, kind: NetKind) -> PartsList {
        let offered = |kinds: &[NetKind]| kinds.is_empty() || kinds.contains(&kind);
        let materials: Vec<Material> = self.materials.iter().filter(|m| offered(&m.kinds)).cloned().collect();
        let structures: Vec<StructPart> = self.structures.iter().filter(|s| offered(&s.kinds)).cloned().collect();
        let default_material = materials
            .iter()
            .find(|m| m.answers(kind.default_material()))
            .or(materials.first())
            .map_or_else(|| kind.default_material().to_owned(), |m| m.name.clone());
        let base = PartsList::default();
        PartsList {
            name: format!("Catalog ({})", kind.word().to_ascii_lowercase()),
            sizes: kind.default_sizes(),
            materials: if materials.is_empty() { base.materials.clone() } else { materials },
            default_material,
            sump: if kind == NetKind::Sanitary { 0.0 } else { base.sump },
            structures,
            ..base
        }
    }

    /// The catalog structures of `kind`.
    pub fn structures_of(&self, kind: StructKind) -> impl Iterator<Item = &StructPart> {
        self.structures.iter().filter(move |s| s.kind == kind)
    }
}

/// `<project>/hydraulics/pipes/catalog.json`.
pub fn catalog_path(project: &Path) -> PathBuf {
    pipes_dir(project).join(CATALOG_FILE)
}

/// The shipped catalog with the project's override laid on it (none: the
/// shipped one).
pub fn load_catalog(project: &Path) -> Result<Catalog, String> {
    let shipped = Catalog::shipped();
    let path = catalog_path(project);
    if !path.is_file() {
        return Ok(shipped);
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let over: Catalog = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    over.check().map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(shipped.merged(over))
}

/// Write the shipped catalog as the project's `catalog.json` to edit
/// (refused when one is there).
pub fn write_catalog_template(project: &Path) -> Result<PathBuf, String> {
    let path = catalog_path(project);
    if path.exists() {
        return Err(format!("{} is there already: edit it", path.display()));
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("Cannot create {}: {e}", d.display()))?;
    }
    crate::project::write_atomic(&path, SHIPPED.to_owned()).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    Ok(path)
}
