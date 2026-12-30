// SPDX-License-Identifier: GPL-3.0-or-later
//! What the composer's Corridor tab shows and saves: a corridor's regions
//! with the generic slots of each region's assembly, and the project lines a
//! slot can follow (composer plan phase 6d).
//!
//! The tab edits [`SlotMap`]s only. Saving goes through
//! [`crate::history::apply_corridor_slots`], which calls
//! [`Project::check_corridor_slots`] first, so a map the build would refuse
//! is refused with its reason before anything is written.

use crate::corridor::{CorridorData, Side};
use crate::corridor_slots::{SlotLine, SlotMap};
use crate::project::Project;
use crate::subassembly::SlotUse;
use crate::{err, Result};

/// One region of a corridor, as the tab lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct SlotRegion {
    /// Its place in the corridor's stored `regions`; `None` for the whole
    /// corridor of a corridor that has none.
    pub index: Option<usize>,
    /// Displayed stations; `None` is the alignment's own end.
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub assembly: String,
    /// The slots the assembly's points use; empty for an assembly that has
    /// none (an old assembly, or a copy the project cannot read: see `note`).
    pub uses: Vec<SlotUse>,
    /// The subassembly of each piece, counted from 1.
    pub pieces: Vec<String>,
    /// The side each piece sits on before any mirroring.
    pub piece_sides: Vec<Side>,
    pub slots: SlotMap,
    /// Why the region has no slots to edit.
    pub note: Option<String>,
}

/// The lines a slot can follow, from the project.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectLines {
    pub alignments: Vec<String>,
    /// (alignment, profile)
    pub profiles: Vec<(String, String)>,
    pub surfaces: Vec<String>,
}

impl Project {
    /// The lines in the project, names sorted.
    pub fn slot_lines(&self) -> ProjectLines {
        let mut out = ProjectLines::default();
        for a in self.alignments() {
            let Some(name) = a.name else { continue };
            for pr in self.profiles(&name) {
                out.profiles.push((name.clone(), pr.name));
            }
            out.alignments.push(name);
        }
        out.surfaces = self.surfaces().into_iter().map(|s| s.name).collect();
        out
    }

    /// The regions of corridor `name` with their slots.
    pub fn corridor_slot_regions(&self, name: &str) -> Result<Vec<SlotRegion>> {
        let c = self.corridor_stored(name).map_err(crate::Error)?;
        if c.regions.is_empty() {
            return Ok(vec![self.slot_region(None, c.start, c.end, &c.assembly, &c.slots)]);
        }
        Ok(c.regions.iter().enumerate().map(|(i, r)| self.slot_region(Some(i), Some(r.start), Some(r.end), &r.assembly, &r.slots)).collect())
    }

    /// One region as the tab lists it: `assembly` from `start` to `end` with
    /// the slots its points use, its pieces and their sides, read from the
    /// project's copy of the assembly. An assembly the project cannot read
    /// gives a region with no slots and the reason in `note`.
    pub fn slot_region(&self, index: Option<usize>, start: Option<f64>, end: Option<f64>, assembly: &str, slots: &SlotMap) -> SlotRegion {
        let mut r = SlotRegion {
            index,
            start,
            end,
            assembly: assembly.to_owned(),
            uses: Vec::new(),
            pieces: Vec::new(),
            piece_sides: Vec::new(),
            slots: slots.clone(),
            note: None,
        };
        match self.load_assembly_copy(assembly) {
            Err(_) if !self.assembly_copies().iter().any(|n| n.eq_ignore_ascii_case(assembly)) => {
                r.note = Some(format!("Assembly '{assembly}' is not a composer assembly, so it has no slots to set"));
            }
            Err(e) => r.note = Some(e.to_string()),
            Ok((file, subs)) => {
                r.pieces = file.pieces.iter().map(|p| p.subassembly.clone()).collect();
                r.piece_sides = file
                    .pieces
                    .iter()
                    .map(|p| p.side.or_else(|| subs.iter().find(|s| s.name.eq_ignore_ascii_case(&p.subassembly)).map(|s| s.side)).unwrap_or(Side::Right))
                    .collect();
                match self.resolve_assembly_copy(assembly) {
                    Ok((_, uses)) => {
                        if uses.is_empty() {
                            r.note = Some(format!("Assembly '{assembly}' has no target slots"));
                        }
                        r.uses = uses;
                    }
                    Err(e) => r.note = Some(e.to_string()),
                }
            }
        }
        r
    }

    /// Check every slot map of `c` against its assembly's slots and the
    /// project's lines, naming the first thing wrong.
    pub fn check_corridor_slots(&self, c: &CorridorData) -> Result<()> {
        let pairs: Vec<(&str, &SlotMap)> = if c.regions.is_empty() {
            vec![(c.assembly.as_str(), &c.slots)]
        } else {
            c.regions.iter().map(|r| (r.assembly.as_str(), &r.slots)).collect()
        };
        let lines = self.slot_lines();
        let has = |list: &[String], n: &str| list.iter().any(|x| x.eq_ignore_ascii_case(n));
        for (assembly, map) in pairs {
            if map.is_empty() {
                continue;
            }
            let (_, uses) = match self.resolve_assembly_copy(assembly) {
                Ok(r) => r,
                Err(e) => return err(format!("Corridor '{}': {e}", c.name)),
            };
            map.validate(&uses)?;
            for r in &map.ranges {
                let missing = match &r.line {
                    SlotLine::Alignment { alignment } if !has(&lines.alignments, alignment) => Some(format!("alignment '{alignment}'")),
                    SlotLine::Profile { alignment, profile }
                        if !lines.profiles.iter().any(|(a, p)| a.eq_ignore_ascii_case(alignment) && p.eq_ignore_ascii_case(profile)) =>
                    {
                        Some(format!("profile '{profile}' of '{alignment}'"))
                    }
                    SlotLine::Surface { surface } if !has(&lines.surfaces, surface) => Some(format!("surface '{surface}'")),
                    _ => None,
                };
                if let Some(what) = missing {
                    return err(format!("Slot '{}' of piece {} follows {what}, which the project does not have", r.slot, r.piece));
                }
            }
        }
        Ok(())
    }
}

impl Project {
    /// The corridor `c` (its slot maps as given, saved or not) placed at
    /// `station`, for the Corridor tab's preview. Reads the project's files
    /// and writes nothing. The `Err` says why there is no section: a station
    /// outside the regions, no grade there, a line the maps name that is
    /// missing, an assembly that is not a composer assembly.
    ///
    /// Loads the project through [`Project::corridor_inputs`], as the
    /// corridor's rebuild does, so the preview places what the rebuild will.
    pub fn corridor_preview(&self, c: &CorridorData, station: f64) -> std::result::Result<crate::corridor::CorridorSection, String> {
        use crate::alignment::Alignment;
        use crate::corridor::GroundAt;
        let a = Alignment::new(&self.alignment(&c.alignment)?).map_err(|e| e.to_string())?;
        let surfaces = self.surfaces();
        let inputs = self.corridor_inputs(c, &surfaces)?;
        let ground = inputs.surface.as_ref().map(crate::corridor_inputs::ground_of);
        let ground = ground.as_ref().map(|g| g as GroundAt);
        let targets = inputs.targets();
        let section = inputs.with_slots(|slotted, lines| {
            crate::corridor::section_slotted(&a, &inputs.profile, slotted, c, station, ground, &targets, lines).map_err(|e| e.to_string())
        })?;
        match section {
            Some(s) => Ok(s),
            None => {
                let regions = c.effective_regions(&a);
                let x = a.station_to_internal(station);
                if !regions.iter().any(|r| a.station_to_internal(r.start) - 1e-6 <= x && x <= a.station_to_internal(r.end) + 1e-6) {
                    Err(format!("Station {} is outside the corridor's regions", crate::alignment::fmt_station(station)))
                } else if inputs.profile.elevation_at(x).is_none() {
                    Err(format!("The profile '{}' has no grade at station {}", c.profile, crate::alignment::fmt_station(station)))
                } else {
                    Err(format!("No section at station {}", crate::alignment::fmt_station(station)))
                }
            }
        }
    }
}
