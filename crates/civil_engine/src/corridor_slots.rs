// SPDX-License-Identifier: GPL-3.0-or-later
//! Which actual line a generic target slot follows, per station range.
//!
//! A new-system assembly's pieces declare target slots ("Edge", "Grade")
//! with a kind and no line (`subassembly.rs`). A corridor chooses the line
//! for each slot, and may choose a different one for each station range
//! (composer plan phase 6, Q4). [`SlotMap`] is that choice; [`SlotMap::resolve`]
//! turns it at one station into the width and elevation targets placement
//! already takes (`corridor::Target`, `corridor::ElevationTarget`).
//!
//! Rules:
//! - A slot is named by its piece (counted from 1) and its name, as two
//!   pieces may declare the same name. A mirrored copy has its own slot (the
//!   two sides of a road follow different lines), named by the `mirrored`
//!   flag; an unmapped side stays as designed.
//! - An offset slot takes an alignment or one of the corridor's own edge
//!   lines (`corridor_edge`), an elevation slot a profile of an alignment,
//!   a surface slot a surface. Anything else is refused.
//! - Ranges of one slot may touch but not overlap. A station on a shared
//!   edge takes the later range, as corridor regions do. A station in no
//!   range leaves the slot unset: its points stay as designed.
//! - A corridor with no map places as before.

use serde::{Deserialize, Serialize};

use crate::corridor::{ElevationTarget, Target};
use crate::subassembly::{SlotUse, TargetKind};
use crate::{err, Result};

/// The line a slot follows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SlotLine {
    Alignment { alignment: String },
    Profile { alignment: String, profile: String },
    Surface { surface: String },
    /// An edge line of the corridor itself ([`crate::corridor_edge`]): the
    /// offsets an edge grip was dragged to, by name (`E1`).
    Edge { edge: String },
}

impl SlotLine {
    fn name(&self) -> &'static str {
        match self {
            SlotLine::Alignment { .. } => "an alignment",
            SlotLine::Profile { .. } => "a profile",
            SlotLine::Surface { .. } => "a surface",
            SlotLine::Edge { .. } => "an edge line",
        }
    }

    fn fits(&self, kind: TargetKind) -> bool {
        matches!(
            (kind, self),
            (TargetKind::Offset, SlotLine::Alignment { .. })
                | (TargetKind::Offset, SlotLine::Edge { .. })
                | (TargetKind::Elevation, SlotLine::Profile { .. })
                | (TargetKind::Surface, SlotLine::Surface { .. })
        )
    }
}

/// One slot's line over a station range (displayed stations).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SlotRange {
    pub piece: usize,
    pub slot: String,
    /// The slot of the piece's mirrored copy.
    #[serde(default)]
    pub mirrored: bool,
    pub start: f64,
    pub end: f64,
    pub line: SlotLine,
}

/// A corridor's slot choices. Empty by default and when absent from an
/// older file.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SlotMap {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ranges: Vec<SlotRange>,
}

/// What the slots give at one station.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SlotTargets {
    pub width: Vec<Target>,
    pub elevation: Vec<ElevationTarget>,
    /// (point, surface) for points that find the ground on a surface slot.
    pub surfaces: Vec<(String, String)>,
    /// (point, edge line) for points whose offset follows an edge line of
    /// the corridor.
    pub edges: Vec<(String, String)>,
}

impl SlotMap {
    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    /// Whether any range follows alignment `name` (case-insensitive). A
    /// profile counts too: it is a profile of an alignment.
    pub fn names_alignment(&self, name: &str) -> bool {
        self.ranges.iter().any(|r| match &r.line {
            SlotLine::Alignment { alignment } | SlotLine::Profile { alignment, .. } => alignment.eq_ignore_ascii_case(name),
            SlotLine::Surface { .. } | SlotLine::Edge { .. } => false,
        })
    }

    /// Whether any range follows `profile` of `alignment`.
    pub fn names_profile(&self, alignment: &str, profile: &str) -> bool {
        self.ranges.iter().any(|r| {
            matches!(&r.line, SlotLine::Profile { alignment: a, profile: p } if a.eq_ignore_ascii_case(alignment) && p.eq_ignore_ascii_case(profile))
        })
    }

    /// Whether any range follows surface `name`.
    pub fn names_surface(&self, name: &str) -> bool {
        self.ranges.iter().any(|r| matches!(&r.line, SlotLine::Surface { surface } if surface.eq_ignore_ascii_case(name)))
    }

    /// Rename alignment `old` to `new` in every range that names it, as the
    /// alignment of an offset slot or of a profile slot. True if any changed.
    pub fn rename_alignment(&mut self, old: &str, new: &str) -> bool {
        let mut changed = false;
        for r in &mut self.ranges {
            if let SlotLine::Alignment { alignment } | SlotLine::Profile { alignment, .. } = &mut r.line {
                if alignment.eq_ignore_ascii_case(old) {
                    *alignment = new.to_owned();
                    changed = true;
                }
            }
        }
        changed
    }

    /// Rename `old` of `alignment` to `new` in every profile slot that
    /// follows it. A profile of another alignment is left alone.
    pub fn rename_profile(&mut self, alignment: &str, old: &str, new: &str) -> bool {
        let mut changed = false;
        for r in &mut self.ranges {
            if let SlotLine::Profile { alignment: a, profile } = &mut r.line {
                if a.eq_ignore_ascii_case(alignment) && profile.eq_ignore_ascii_case(old) {
                    *profile = new.to_owned();
                    changed = true;
                }
            }
        }
        changed
    }

    /// Rename surface `old` to `new` in every surface slot that follows it.
    pub fn rename_surface(&mut self, old: &str, new: &str) -> bool {
        let mut changed = false;
        for r in &mut self.ranges {
            if let SlotLine::Surface { surface } = &mut r.line {
                if surface.eq_ignore_ascii_case(old) {
                    *surface = new.to_owned();
                    changed = true;
                }
            }
        }
        changed
    }

    /// Check the map against the slots the assembly's points use
    /// ([`crate::subassembly::AssemblyFile::resolve_slots`]).
    pub fn validate(&self, uses: &[SlotUse]) -> Result<()> {
        for r in &self.ranges {
            let label = format!("Slot '{}' of piece {}{}", r.slot, r.piece, if r.mirrored { " (mirrored copy)" } else { "" });
            let Some(u) = uses.iter().find(|u| u.piece == r.piece && u.slot == r.slot && u.mirrored == r.mirrored) else {
                return err(format!("{label} is not used by the assembly"));
            };
            if !r.start.is_finite() || !r.end.is_finite() || r.start >= r.end {
                return err(format!("{label} has the range {} to {}; the start must be below the end", r.start, r.end));
            }
            if !r.line.fits(u.kind) {
                let want = match u.kind {
                    TargetKind::Offset => "an alignment",
                    TargetKind::Elevation => "a profile",
                    TargetKind::Surface => "a surface",
                };
                return err(format!("{label} follows {want}, not {}", r.line.name()));
            }
        }
        for (i, a) in self.ranges.iter().enumerate() {
            for b in &self.ranges[i + 1..] {
                if a.piece == b.piece && a.slot == b.slot && a.mirrored == b.mirrored && a.start < b.end && b.start < a.end {
                    return err(format!(
                        "Slot '{}' of piece {}{} has overlapping ranges {} to {} and {} to {}",
                        a.slot, a.piece, if a.mirrored { " (mirrored copy)" } else { "" }, a.start, a.end, b.start, b.end
                    ));
                }
            }
        }
        Ok(())
    }

    /// The choices that still fit an assembly using `uses` (its piece, slot
    /// and side are used with the same kind), and the ones dropped: a
    /// region whose assembly changes keeps what it can.
    pub fn kept_for(&self, uses: &[SlotUse]) -> (SlotMap, Vec<SlotRange>) {
        let (mut kept, mut dropped) = (Vec::new(), Vec::new());
        for r in &self.ranges {
            let fits = uses.iter().any(|u| u.piece == r.piece && u.slot == r.slot && u.mirrored == r.mirrored && r.line.fits(u.kind));
            if fits { kept.push(r.clone()) } else { dropped.push(r.clone()) }
        }
        (SlotMap { ranges: kept }, dropped)
    }

    /// The targets at `station`. Validates first; a slot with no range here
    /// gives nothing.
    pub fn resolve(&self, uses: &[SlotUse], station: f64) -> Result<SlotTargets> {
        self.validate(uses)?;
        let mut out = SlotTargets::default();
        for u in uses {
            // Contains the station; the later start wins on a shared edge.
            let hit = self
                .ranges
                .iter()
                .filter(|r| r.piece == u.piece && r.slot == u.slot && r.mirrored == u.mirrored && r.start <= station && station <= r.end)
                .max_by(|a, b| a.start.total_cmp(&b.start));
            let Some(r) = hit else { continue };
            match (&r.line, u.kind) {
                (SlotLine::Alignment { alignment }, TargetKind::Offset) => {
                    out.width.push(Target { point: u.point.clone(), alignment: alignment.clone() })
                }
                (SlotLine::Profile { alignment, profile }, TargetKind::Elevation) => out.elevation.push(ElevationTarget {
                    point: u.point.clone(),
                    alignment: alignment.clone(),
                    profile: profile.clone(),
                }),
                (SlotLine::Surface { surface }, TargetKind::Surface) => out.surfaces.push((u.point.clone(), surface.clone())),
                (SlotLine::Edge { edge }, TargetKind::Offset) => out.edges.push((u.point.clone(), edge.clone())),
                _ => unreachable!("validate checked the kind"),
            }
        }
        Ok(out)
    }
}
