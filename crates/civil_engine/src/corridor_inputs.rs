// SPDX-License-Identifier: GPL-3.0-or-later
//! Everything a corridor needs from the project, loaded once: its profile,
//! assemblies, ground surface, targets, superelevation and the lines its slot
//! maps name. The corridor commands build with it, and the composer's Corridor
//! tab previews with it, so the preview places what the rebuild will.

use crate::alignment::Alignment;
use crate::corridor::{same_overrides, CorridorData, CorridorSection, GroundAt, ParamOverride, SlotLines, SlottedAssembly, Targets};
use crate::corridor_slots::SlotLine;
use crate::names::find_named;
use crate::profile::Profile;
use crate::project::Project;
use crate::subassembly::SlotUse;
use crate::surface::SurfaceData;
use crate::superelevation::{CurveSuper, SuperelevationSettings};

/// Everything a corridor needs from the project.
pub struct CorridorInputs {
    pub profile: Profile,
    /// Every assembly the corridor uses, with the slots its points use
    /// (empty when the copy names none), once as saved and once more for
    /// each set of region parameter overrides.
    assemblies: Vec<SlottedAssembly>,
    pub surface: Option<SurfaceData>,
    targets: Vec<(String, Alignment)>,
    elevations: Vec<(String, Alignment, Profile)>,
    /// The alignment's superelevation, if it has any, and its curves.
    superelevation: Option<(Vec<CurveSuper>, SuperelevationSettings)>,
    /// The lines the corridor's slot maps name, loaded.
    slot_aligns: Vec<(String, Alignment)>,
    slot_profiles: Vec<(String, String, Profile)>,
    slot_surfaces: Vec<SurfaceData>,
    /// The corridor's edge lines (`corridor-edges/<name>.json`).
    edges: Vec<crate::corridor_edge::EdgeLine>,
}

/// The project's composer copy named `name` (case ignored, `_` as a space)
/// for corridor `c`, resolved with a region's `overrides`: the assembly it
/// places and the slots its points use. An old assembly or a missing one is
/// refused, saying what to do.
fn corridor_assembly(p: &Project, c: &CorridorData, name: &str, overrides: &[ParamOverride]) -> Result<SlottedAssembly, String> {
    let names = p.assembly_copies();
    if let Some(i) = find_named(&names, name) {
        let (assembly, uses) = p.resolve_assembly_variant(&names[i], overrides).map_err(|e| format!("Assembly '{}': {e}", names[i]))?;
        return Ok(SlottedAssembly { assembly, uses, overrides: overrides.to_vec() });
    }
    // D3: the reader stays, so the refusal names the old assembly.
    if p.assemblies().iter().any(|a| a.name.eq_ignore_ascii_case(name)) {
        return Err(format!(
            "Corridor '{}' uses old assembly '{name}'. Old assemblies are no longer built; save a composer copy (RD_COMPOSER → Assembly tab → Save to project), then run RD_CORRIDOR {} NAME={} ASSEMBLY=<copy>.",
            c.name,
            c.alignment,
            c.name.replace(' ', "_")
        ));
    }
    Err(format!("No assembly '{name}' (save it from RD_COMPOSER){}", crate::project::unreadable_note("assembly", &p.damaged_assembly_files())))
}

/// Each (assembly, overrides) pair the corridor's regions place, the saved
/// assemblies first: with the index into `c.regions` of the first region
/// that places it (0 for a corridor with no stored regions).
fn variants(c: &CorridorData) -> Vec<(String, Vec<ParamOverride>, usize)> {
    let mut out: Vec<(String, Vec<ParamOverride>, usize)> = Vec::new();
    for n in c.assembly_names() {
        let at = c.regions.iter().position(|r| r.assembly.eq_ignore_ascii_case(&n)).unwrap_or(0);
        out.push((n, Vec::new(), at));
    }
    for (k, r) in c.regions.iter().enumerate() {
        if !r.overrides.is_empty() && !out.iter().any(|(n, o, _)| n.eq_ignore_ascii_case(&r.assembly) && same_overrides(o, &r.overrides)) {
            out.push((r.assembly.clone(), r.overrides.clone(), k));
        }
    }
    out
}

impl Project {
    /// The project's side of building corridor `c`: everything loaded, or
    /// why it cannot be loaded. `surfaces` are the project's surfaces as the
    /// caller read them.
    pub fn corridor_inputs(&self, c: &CorridorData, surfaces: &[SurfaceData]) -> Result<CorridorInputs, String> {
        let profile = self
            .profiles(&c.alignment)
            .into_iter()
            .find(|q| q.name.eq_ignore_ascii_case(&c.profile))
            .ok_or_else(|| format!("'{}' has no profile '{}'", c.alignment, c.profile))?
            .profile()
            .map_err(|e| e.to_string())?;
        let mut assemblies = Vec::new();
        for (n, overrides, _) in variants(c) {
            assemblies.push(corridor_assembly(self, c, &n, &overrides)?);
        }
        // The lines the slot maps name.
        let (mut slot_aligns, mut slot_profiles, mut slot_surfaces) = (Vec::new(), Vec::new(), Vec::new());
        for m in c.slot_maps() {
            for r in &m.ranges {
                match &r.line {
                    SlotLine::Alignment { alignment } => {
                        if !slot_aligns.iter().any(|(n, _): &(String, Alignment)| n.eq_ignore_ascii_case(alignment)) {
                            let d = self.alignment_stored(alignment).map_err(|e| format!("Slot '{}': {e}", r.slot))?;
                            slot_aligns.push((alignment.clone(), Alignment::new(&d).map_err(|e| e.to_string())?));
                        }
                    }
                    SlotLine::Profile { alignment, profile } => {
                        // The builder reads an elevation target through its
                        // alignment, so it is loaded even when no offset slot
                        // names it (#1789).
                        if !slot_aligns.iter().any(|(n, _): &(String, Alignment)| n.eq_ignore_ascii_case(alignment)) {
                            let d = self.alignment_stored(alignment).map_err(|e| format!("Slot '{}': {e}", r.slot))?;
                            slot_aligns.push((alignment.clone(), Alignment::new(&d).map_err(|e| e.to_string())?));
                        }
                        if !slot_profiles.iter().any(|(a, q, _): &(String, String, _)| a.eq_ignore_ascii_case(alignment) && q.eq_ignore_ascii_case(profile)) {
                            let q = self
                                .profiles(alignment)
                                .into_iter()
                                .find(|q| q.name.eq_ignore_ascii_case(profile))
                                .ok_or_else(|| format!("Slot '{}': '{alignment}' has no profile '{profile}'", r.slot))?
                                .profile()
                                .map_err(|e| e.to_string())?;
                            slot_profiles.push((alignment.clone(), profile.clone(), q));
                        }
                    }
                    SlotLine::Surface { surface } => {
                        if !slot_surfaces.iter().any(|s: &SurfaceData| s.name.eq_ignore_ascii_case(surface)) {
                            slot_surfaces.push(surfaces.iter().find(|s| s.name.eq_ignore_ascii_case(surface)).cloned().ok_or_else(|| format!("Slot '{}': no surface '{surface}'", r.slot))?);
                        }
                    }
                    // The corridor's own: read below, all of them.
                    SlotLine::Edge { .. } => {}
                }
            }
        }
        let surface = match &c.surface {
            Some(n) => Some(surfaces.iter().find(|s| s.name.eq_ignore_ascii_case(n)).cloned().ok_or_else(|| format!("No surface '{n}'"))?),
            None => None,
        };
        let mut targets = Vec::new();
        for t in &c.targets {
            let d = self.alignment_stored(&t.alignment).map_err(|e| format!("Target of '{}': {e}", t.point))?;
            targets.push((t.point.clone(), Alignment::new(&d).map_err(|e| e.to_string())?));
        }
        let mut elevations = Vec::new();
        for t in &c.elevation_targets {
            let what = |e: String| format!("Elevation target of '{}': {e}", t.point);
            let d = self.alignment_stored(&t.alignment).map_err(what)?;
            let q = self
                .profiles(&t.alignment)
                .into_iter()
                .find(|q| q.name.eq_ignore_ascii_case(&t.profile))
                .ok_or_else(|| what(format!("'{}' has no profile '{}'", t.alignment, t.profile)))?
                .profile()
                .map_err(|e| what(e.to_string()))?;
            elevations.push((t.point.clone(), Alignment::new(&d).map_err(|e| e.to_string())?, q));
        }
        let superelevation = match self.load_super_file(&c.alignment) {
            Some(f) => {
                let a = Alignment::new(&self.alignment_stored(&c.alignment)?).map_err(|e| e.to_string())?;
                Some((crate::superelevation::calculate_file(&a, &f).0, f.settings))
            }
            None => None,
        };
        let edges = crate::corridor_edge::read(&self.dir, &c.name).edges;
        Ok(CorridorInputs { profile, assemblies, surface, targets, elevations, superelevation, slot_aligns, slot_profiles, slot_surfaces, edges })
    }
}

impl CorridorInputs {
    /// Make the inputs fit `c`, an edited copy of the corridor they were
    /// loaded for (an editor's unsaved ranges and overrides): resolve each
    /// assembly and override set its regions place that is not loaded yet,
    /// and drop the ones nothing places any more. Returns why a region's
    /// assembly cannot be placed, by index into `c.regions` (0 for a
    /// corridor with none); those regions have no section. The profile,
    /// surfaces, targets and slot lines stay as loaded.
    pub fn ensure_assemblies(&mut self, p: &Project, c: &CorridorData) -> Vec<(usize, String)> {
        let mut problems = Vec::new();
        let mut kept: Vec<SlottedAssembly> = Vec::new();
        for (n, overrides, at) in variants(c) {
            let have = self.assemblies.iter().position(|s| s.assembly.name.eq_ignore_ascii_case(&n) && same_overrides(&s.overrides, &overrides));
            match have {
                Some(i) => kept.push(self.assemblies.swap_remove(i)),
                None => match corridor_assembly(p, c, &n, &overrides) {
                    Ok(s) => kept.push(s),
                    Err(e) => problems.push((at, e)),
                },
            }
        }
        // Every region of an assembly that failed: they all lack a section.
        let failed: Vec<(String, Vec<ParamOverride>, String)> = problems
            .iter()
            .filter_map(|(at, e)| {
                let r = c.regions.get(*at)?;
                Some((r.assembly.clone(), r.overrides.clone(), e.clone()))
            })
            .collect();
        for (k, r) in c.regions.iter().enumerate() {
            if problems.iter().any(|(at, _)| *at == k) {
                continue;
            }
            if let Some((_, _, e)) = failed.iter().find(|(n, o, _)| n.eq_ignore_ascii_case(&r.assembly) && (o.is_empty() || same_overrides(o, &r.overrides))) {
                problems.push((k, e.clone()));
            }
        }
        problems.sort_by_key(|(k, _)| *k);
        self.assemblies = kept;
        problems
    }

    /// Why corridor `c`'s daylight surface does nothing, when none of the
    /// assemblies it places finds the ground (workflow review B3): "Daylight
    /// surface 'EG' not used: assembly 'Sample' has no daylight piece."
    /// `None` without a daylight surface or when a piece uses it.
    pub fn unused_surface(&self, c: &CorridorData) -> Option<String> {
        let surface = c.surface.as_ref()?;
        if self.assemblies.iter().any(|s| s.assembly.finds_ground()) {
            return None;
        }
        Some(unused_surface_text(surface, &c.assembly_names()))
    }

    /// The slots the corridor's assembly `name` uses (as saved, without
    /// overrides), if it is loaded.
    pub fn slot_uses(&self, name: &str) -> Option<&[SlotUse]> {
        self.assemblies.iter().find(|s| s.assembly.name.eq_ignore_ascii_case(name) && s.overrides.is_empty()).map(|s| s.uses.as_slice())
    }

    /// Build the corridor's sections, placing slots from the corridor's slot
    /// maps for assemblies that have them. With no slot choices this is
    /// `corridor::build`.
    pub fn build(&self, a: &Alignment, c: &CorridorData) -> Result<Vec<CorridorSection>, String> {
        let ground = self.surface.as_ref().map(ground_of);
        let ground = ground.as_ref().map(|g| g as GroundAt);
        self.with_slots(|slotted, lines| crate::corridor::build_slotted(a, &self.profile, slotted, c, ground, &self.targets(), lines).map_err(|e| e.to_string()))
    }

    /// Run `f` with the corridor's assemblies and the lines its slot maps
    /// name, as `build` and the section views place them.
    pub fn with_slots<R>(&self, f: impl FnOnce(&[SlottedAssembly], &SlotLines) -> R) -> R {
        let mut lines = SlotLines::default();
        for (n, al) in &self.slot_aligns {
            lines.alignment(n, al);
        }
        for (n, pn, pr) in &self.slot_profiles {
            lines.profile(n, pn, pr);
        }
        let grounds: Vec<_> = self.slot_surfaces.iter().map(|s| (s.name.as_str(), ground_of(s))).collect();
        for (n, g) in &grounds {
            lines.surface(n, g as GroundAt);
        }
        for e in &self.edges {
            lines.edge(e);
        }
        f(&self.assemblies, &lines)
    }

    pub fn targets(&self) -> Targets<'_> {
        Targets {
            width: self.targets.iter().map(|(p, a)| (p.clone(), a)).collect(),
            elevation: self.elevations.iter().map(|(p, a, q)| (p.clone(), a, q)).collect(),
            superelevation: self.superelevation.as_ref().map(|(c, s)| (c.as_slice(), s)),
        }
    }
}

/// The B3 warning's words for `surface` and the assemblies that don't use it.
pub fn unused_surface_text(surface: &str, assemblies: &[String]) -> String {
    let quoted: Vec<String> = assemblies.iter().map(|a| format!("'{a}'")).collect();
    match quoted.as_slice() {
        [one] => format!("Daylight surface '{surface}' not used: assembly {one} has no daylight piece."),
        [rest @ .., last] => format!("Daylight surface '{surface}' not used: assemblies {} and {last} have no daylight piece.", rest.join(", ")),
        [] => format!("Daylight surface '{surface}' not used: the corridor places no assembly."),
    }
}

/// Ground section of a surface, for the corridor builders.
pub fn ground_of(s: &SurfaceData) -> impl Fn(&crate::section::SampleLine) -> Vec<Vec<(f64, f64)>> + '_ {
    let idx = crate::surface::TinIndex::new(&s.tin);
    move |l| l.section(&idx)
}
