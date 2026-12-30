// SPDX-License-Identifier: GPL-3.0-or-later
//! Edge lines: where the outer edge of a corridor was dragged to (Civil
//! 3D's offset target, drawn by hand).
//!
//! A corridor's edge grips sit at the outer end of its links at every
//! station. Dragging one is "set a new target at this station": the dragged
//! stations become an **edge line**, a polyline stored by station and
//! offset on the corridor's own alignment, in `corridor-edges/<name>.json`
//! under the project folder (beside the corridor's file, as its state is).
//! It goes through every dragged point and meets the edge as it was at the
//! neighbouring grips; between its points the offset is interpolated along
//! the stations.
//!
//! An edge line reaches the build in one of two ways:
//!
//! - **By slot.** The outermost piece on that side with an offset slot gets
//!   the edge line as that slot's line ([`SlotLine::Edge`]) in the regions
//!   the edge line covers. The regions are split where it starts and ends,
//!   so the rest of the corridor is unchanged.
//! - **By width.** A side with no offset slot gets a parameter override
//!   instead: the piece's width, constant per region, so the stretch is
//!   split into one region per station whose width changed.
//!
//! What each region had before (its ranges of that slot, its override of
//! that parameter) and where the regions were split is kept in the edge
//! line, so removing it puts the targets back and merges the split regions
//! that are otherwise the same again.
//!
//! Everything here works on the corridor's regions in memory; saving is
//! [`crate::history::apply_corridor_edges`] (one version-history save for
//! the corridor's file and its edge lines). Every other save of the
//! corridor keeps a copy of its edge lines too, so Restore always puts back
//! regions and edge lines that agree. The file follows the corridor: it is
//! renamed with it ([`rename`]), leaves with it when it is deleted
//! ([`discard`], to `corridor-edges/deleted/`) and comes back with it
//! ([`restore_discarded`]).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::alignment::Alignment;
use crate::corridor::{same_overrides, CorridorData, Region, Side};
use crate::corridor_region_edit as edit;
use crate::corridor_slots::{SlotLine, SlotRange};
use crate::names::file_stem;
use crate::subassembly::ParameterValue;

/// Two stations closer than this (metres along the alignment) are one.
const SAME: f64 = 0.006;

/// One point of an edge line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EdgePoint {
    /// Displayed station on the corridor's alignment.
    pub station: f64,
    /// Offset from the alignment, right positive: of the slot's point for
    /// an edge line by slot, of the corridor's edge for one by width.
    pub offset: f64,
    /// By width: the parameter's value that puts the edge there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
}

/// What one region had before the edge line took it over.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EdgePrevious {
    /// The region's start station when the edge line was put on it.
    pub start: f64,
    /// Its ranges of the slot (by slot).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ranges: Vec<SlotRange>,
    /// Its override of the parameter, if it had one (by width).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<ParameterValue>,
}

/// One edge line of a corridor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EdgeLine {
    /// `E1`, `E2`…: unique in the corridor.
    pub name: String,
    pub side: Side,
    /// The assembly whose piece follows it; regions of another assembly are
    /// left alone.
    pub assembly: String,
    /// The piece, counted from 1.
    pub piece: usize,
    /// The piece's mirrored copy.
    #[serde(default)]
    pub mirrored: bool,
    /// By slot: the offset slot's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    /// By width: the parameter's name, and its value as designed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameter: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<f64>,
    /// In station order.
    pub points: Vec<EdgePoint>,
    /// What the regions it is on had before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previous: Vec<EdgePrevious>,
    /// The stations where it split a region.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub splits: Vec<f64>,
}

/// A corridor's edge lines, as stored.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct EdgeFile {
    /// The corridor had no stored regions (one over its whole length)
    /// before its first edge line: removing the last one puts that back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub whole: bool,
    #[serde(default)]
    pub edges: Vec<EdgeLine>,
}

/// Where corridor `name`'s edge lines are stored.
pub fn path(dir: &Path, name: &str) -> PathBuf {
    dir.join("corridor-edges").join(format!("{}.json", file_stem(name)))
}

/// Corridor `name`'s edge lines; none when it has no file or the file
/// can't be read.
pub fn read(dir: &Path, name: &str) -> EdgeFile {
    crate::damaged::read_or_default(&path(dir, name))
}

/// Move corridor `old`'s edge lines to the name `new`.
pub fn rename(dir: &Path, old: &str, new: &str) -> Result<(), String> {
    let (from, to) = (path(dir, old), path(dir, new));
    if from == to {
        return Ok(());
    }
    if !from.exists() {
        // The new name was free, so a file there is no corridor's: `old`
        // has no edge lines and must not take those.
        return match crate::history::remove_file(&to) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Cannot remove {}: {e}", to.display())),
            _ => Ok(()),
        };
    }
    crate::history::rename(&from, &to).map_err(|e| format!("Cannot move {}: {e}", from.display()))
}

/// Where a deleted corridor's edge lines are kept (beside
/// `corridor/deleted/`, which keeps its file).
fn discarded_path(dir: &Path, name: &str) -> PathBuf {
    dir.join("corridor-edges").join("deleted").join(format!("{}.json", file_stem(name)))
}

/// Corridor `name` was deleted: its edge lines leave with it, so a new
/// corridor of that name does not start with them. They are kept for
/// [`restore_discarded`]. No file is fine.
pub fn discard(dir: &Path, name: &str) -> Result<(), String> {
    let (from, to) = (path(dir, name), discarded_path(dir, name));
    if !from.exists() {
        // An older delete's copy is not this corridor's.
        let _ = crate::history::remove_file(&to);
        return Ok(());
    }
    if let Some(bin) = to.parent() {
        std::fs::create_dir_all(bin).map_err(|e| format!("Cannot create {}: {e}", bin.display()))?;
    }
    crate::history::rename(&from, &to).map_err(|e| format!("Cannot move {}: {e}", from.display()))
}

/// Put back the edge lines [`discard`] took away, when the deleted corridor
/// `name` is restored. None kept is fine.
pub fn restore_discarded(dir: &Path, name: &str) -> Result<(), String> {
    let (from, to) = (discarded_path(dir, name), path(dir, name));
    if !from.exists() {
        return Ok(());
    }
    crate::history::rename(&from, &to).map_err(|e| format!("Cannot move {}: {e}", from.display()))
}

fn near(a: &Alignment, s: f64, t: f64) -> bool {
    (a.station_to_internal(s) - a.station_to_internal(t)).abs() < SAME
}

impl EdgeLine {
    /// Whether the edge line is a parameter override (no offset slot).
    pub fn by_width(&self) -> bool {
        self.slot.is_none()
    }

    /// Its first and last station.
    pub fn span(&self) -> Option<(f64, f64)> {
        Some((self.points.first()?.station, self.points.last()?.station))
    }

    fn interpolate(&self, a: &Alignment, station: f64, of: impl Fn(&EdgePoint) -> Option<f64>) -> Option<f64> {
        let i = |s: f64| a.station_to_internal(s);
        let x = i(station);
        if let Some(p) = self.points.iter().find(|p| (i(p.station) - x).abs() < 1e-6) {
            return of(p);
        }
        let w = self.points.windows(2).find(|w| i(w[0].station) <= x && x <= i(w[1].station))?;
        let (x0, x1) = (i(w[0].station), i(w[1].station));
        let (v0, v1) = (of(&w[0])?, of(&w[1])?);
        Some(if x1 - x0 < 1e-9 { v1 } else { v0 + (v1 - v0) * (x - x0) / (x1 - x0) })
    }

    /// The edge line's offset at `station`: through its points,
    /// interpolated along the stations between them; `None` outside it.
    pub fn offset_at(&self, a: &Alignment, station: f64) -> Option<f64> {
        self.interpolate(a, station, |p| Some(p.offset))
    }

    /// As [`Self::offset_at`], the parameter's value (by width).
    pub fn value_at(&self, a: &Alignment, station: f64) -> Option<f64> {
        self.interpolate(a, station, |p| p.value)
    }

    /// Put `pt` on the line: in place of its point at that station, or as a
    /// new one.
    pub fn set_point(&mut self, a: &Alignment, pt: EdgePoint) {
        match self.points.iter_mut().find(|p| near(a, p.station, pt.station)) {
            Some(p) => *p = pt,
            None => {
                self.points.push(pt);
                self.points.sort_by(|x, y| a.station_to_internal(x.station).total_cmp(&a.station_to_internal(y.station)));
            }
        }
    }

    /// What it sets: `slot 'Edge' of piece 2` or `'Width' of piece 2`.
    pub fn what(&self) -> String {
        let copy = if self.mirrored { " (mirrored copy)" } else { "" };
        match (&self.slot, &self.parameter) {
            (Some(s), _) => format!("slot '{s}' of piece {}{copy}", self.piece),
            (None, Some(p)) => format!("'{p}' of piece {}", self.piece),
            (None, None) => format!("piece {}", self.piece),
        }
    }

    /// One line for a list: `E1 · left · 0+020.00 → 0+040.00 · 3 points ·
    /// slot 'Edge' of piece 1`.
    pub fn text(&self) -> String {
        let side = if self.side == Side::Left { "left" } else { "right" };
        let span = match self.span() {
            Some((s, e)) => format!("{} \u{2192} {}", crate::format::format_station(s, 2), crate::format::format_station(e, 2)),
            None => "no points".to_owned(),
        };
        format!("{} \u{b7} {side} \u{b7} {span} \u{b7} {} \u{b7} {}", self.name, crate::format::plural(self.points.len(), "point"), self.what())
    }

    /// [`Self::text`] for a list of corridor `c`'s edge lines: one that
    /// nothing follows any more says so (user-choices A4). It stays in the
    /// project until it is removed by hand.
    pub fn listed(&self, c: &CorridorData) -> String {
        if followed_in(c, self) {
            self.text()
        } else {
            format!("{} \u{b7} {NOT_FOLLOWED}", self.text())
        }
    }

    fn follows(&self, other: &Drag) -> bool {
        // By width the piece's two copies (it and its mirror) share the
        // one parameter: a drag on either side is the same edge line.
        (self.by_width() || (self.side == other.side && self.mirrored == other.mirrored))
            && self.piece == other.piece
            && self.slot == other.slot
            && self.parameter == other.parameter
            && self.assembly.eq_ignore_ascii_case(&other.assembly)
    }
}

fn same_ranges(a: &[SlotRange], b: &[SlotRange]) -> bool {
    a.len() == b.len() && a.iter().all(|x| b.contains(x))
}

/// Regions that differ in nothing but their stations.
fn alike(a: &Region, b: &Region) -> bool {
    a.assembly == b.assembly && a.frequency == b.frequency && same_ranges(&a.slots.ranges, &b.slots.ranges) && same_overrides(&a.overrides, &b.overrides)
}

/// Split at `station` if it is inside a region; true when it was.
fn cut(regions: &mut Vec<Region>, a: &Alignment, station: f64) -> bool {
    edit::split_at(regions, a, station).is_ok()
}

/// Put `edge` on the regions it covers: split them where it starts and
/// ends (by width: at each station whose value changes too; `stations` are
/// the corridor's), and set the slot's line or the parameter's override in
/// the regions between that place `edge.assembly`. What they had is kept in
/// the edge line. Returns how many regions it is on now.
pub fn attach(regions: &mut Vec<Region>, a: &Alignment, edge: &mut EdgeLine, stations: &[f64]) -> usize {
    edge.previous.clear();
    edge.splits.clear();
    let Some((s0, s1)) = edge.span() else { return 0 };
    let i = |s: f64| a.station_to_internal(s);
    if i(s1) - i(s0) < SAME {
        return 0;
    }
    let differs = |v: Option<f64>, w: Option<f64>| match (v, w) {
        (Some(v), Some(w)) => (v - w).abs() > 1e-9,
        (None, None) => false,
        _ => true,
    };
    let mut cuts: Vec<f64> = Vec::new();
    if edge.by_width() {
        let mut inside: Vec<f64> = stations.iter().copied().filter(|s| i(*s) > i(s0) + SAME && i(*s) < i(s1) - SAME).collect();
        inside.insert(0, s0);
        inside.sort_by(|x, y| i(*x).total_cmp(&i(*y)));
        inside.dedup_by(|x, y| near(a, *x, *y));
        let mut last = edge.base;
        for s in inside {
            let v = edge.value_at(a, s);
            if differs(v, last) {
                cuts.push(s);
            }
            last = v;
        }
        if differs(last, edge.base) {
            cuts.push(s1);
        }
    } else {
        cuts.extend([s0, s1]);
    }
    for s in cuts {
        // A region that places another assembly does not follow the edge
        // line: it is left whole.
        let follows = edit::region_at(regions, a, s).is_some_and(|k| regions[k].assembly.eq_ignore_ascii_case(&edge.assembly));
        if follows && cut(regions, a, s) {
            edge.splits.push(s);
        }
    }
    let mut on = 0;
    for r in regions.iter_mut() {
        if i(r.start) < i(s0) - SAME || i(r.end) > i(s1) + SAME || !r.assembly.eq_ignore_ascii_case(&edge.assembly) {
            continue;
        }
        match (&edge.slot, &edge.parameter) {
            (Some(slot), _) => {
                let mine = |q: &SlotRange| q.piece == edge.piece && &q.slot == slot && q.mirrored == edge.mirrored;
                let ranges: Vec<SlotRange> = r.slots.ranges.iter().filter(|q| mine(q)).cloned().collect();
                r.slots.ranges.retain(|q| !mine(q));
                r.slots.ranges.push(SlotRange {
                    piece: edge.piece,
                    slot: slot.clone(),
                    mirrored: edge.mirrored,
                    start: r.start.min(r.end),
                    end: r.start.max(r.end),
                    line: SlotLine::Edge { edge: edge.name.clone() },
                });
                edge.previous.push(EdgePrevious { start: r.start, ranges, value: None });
            }
            (None, Some(parameter)) => {
                let v = edge.value_at(a, r.start);
                if !differs(v, edge.base) {
                    continue;
                }
                let Some(v) = v else { continue };
                edge.previous.push(EdgePrevious { start: r.start, ranges: Vec::new(), value: edit::override_of(r, edge.piece, parameter) });
                edit::set_override(r, edge.piece, parameter, Some(ParameterValue::Number(v)));
            }
            (None, None) => continue,
        }
        on += 1;
    }
    on
}

/// Take `edge` off the regions: each gets back what it had, and the regions
/// the edge line split are merged again where they are otherwise the same.
/// Returns the stations where it split a region that are still a boundary
/// (the regions each side differ: another edge line ends there too, or the
/// user changed one of them).
pub fn detach(regions: &mut Vec<Region>, a: &Alignment, edge: &mut EdgeLine) -> Vec<f64> {
    let i = |s: f64| a.station_to_internal(s);
    for r in regions.iter_mut() {
        let before = edge.previous.iter().find(|p| near(a, p.start, r.start));
        match (&edge.slot, &edge.parameter) {
            (Some(_), _) => {
                let mine = |q: &SlotRange| matches!(&q.line, SlotLine::Edge { edge: e } if e.eq_ignore_ascii_case(&edge.name));
                if !r.slots.ranges.iter().any(mine) {
                    continue;
                }
                r.slots.ranges.retain(|q| !mine(q));
                // A region split, or its start moved, while the edge line
                // was on it starts where nothing was kept: it was part of
                // the region kept just before it (the first kept one for a
                // start moved back). A region the edge line does not reach
                // only named it (a line of that name that is gone): it
                // gets nothing of this one's.
                let reached = edge.span().is_some_and(|(s0, s1)| i(r.start) < i(s1) && i(r.end) > i(s0));
                let before = before.or_else(|| {
                    let kept = || edge.previous.iter().filter(|_| reached);
                    kept().filter(|p| i(p.start) <= i(r.start)).max_by(|x, y| i(x.start).total_cmp(&i(y.start))).or_else(|| kept().min_by(|x, y| i(x.start).total_cmp(&i(y.start))))
                });
                if let Some(p) = before {
                    r.slots.ranges.extend(p.ranges.iter().cloned());
                }
            }
            (None, Some(parameter)) => {
                if let Some(p) = before {
                    edit::set_override(r, edge.piece, parameter, p.value.clone());
                }
            }
            (None, None) => {}
        }
    }
    let mut left = Vec::new();
    for s in std::mem::take(&mut edge.splits) {
        let Some(k) = regions.iter().position(|r| near(a, r.end, s)) else { continue };
        let Some(n) = regions.iter().position(|r| near(a, r.start, s)) else { continue };
        if k == n {
            continue;
        }
        if alike(&regions[k], &regions[n]) {
            regions[k].end = regions[n].end;
            regions.remove(n);
        } else {
            left.push(s);
        }
    }
    edge.previous.clear();
    left
}

/// Whether a region boundary is at `station`.
fn boundary_at(regions: &[Region], a: &Alignment, station: f64) -> bool {
    regions.iter().any(|r| near(a, r.end, station)) && regions.iter().any(|r| near(a, r.start, station))
}

/// `edge` answers for the split at `station` too (it made it, or took it
/// over from an edge line that did).
fn own_split(edge: &mut EdgeLine, a: &Alignment, station: f64) {
    if !edge.splits.iter().any(|s| near(a, *s, station)) {
        edge.splits.push(station);
    }
}

/// Whether a region still follows `edge`. A line by slot that none follows
/// (its slot was given another line, its region deleted or given another
/// assembly) is dead; one by width cannot be told and counts as followed.
fn followed(regions: &[Region], edge: &EdgeLine) -> bool {
    edge.by_width() || regions.iter().flat_map(|r| &r.slots.ranges).any(|q| matches!(&q.line, SlotLine::Edge { edge: e } if e.eq_ignore_ascii_case(&edge.name)))
}

/// What a list says of an edge line no region follows.
pub const NOT_FOLLOWED: &str = "not followed";

/// Whether corridor `c` still follows `edge` (see [`followed`]), from its
/// stored regions (or, with none stored, its own slots).
pub fn followed_in(c: &CorridorData, edge: &EdgeLine) -> bool {
    let names = |m: &crate::corridor_slots::SlotMap| m.ranges.iter().any(|q| matches!(&q.line, SlotLine::Edge { edge: e } if e.eq_ignore_ascii_case(&edge.name)));
    edge.by_width() || if c.regions.is_empty() { names(&c.slots) } else { c.regions.iter().any(|r| names(&r.slots)) }
}

/// Why an edge with no offset target can't be dragged at the last station
/// of a corridor (or of a stretch before a gap): a width is one value per
/// region, and that station is built by the region that ends there.
pub fn no_width_at_the_end(assembly: &str) -> String {
    format!(
        "this side of '{assembly}' has no offset target, so its edge is moved by a width that holds from one station to the next, and the corridor stops here: drag the grip one station back (it sets the width to the end). To widen only near the end, split the region there first (RD_CORRSPLIT; the split is a station with a grip of its own) and drag that grip. Or give the piece an offset target in the composer (RD_CORREDIT), and every station can be dragged"
    )
}

/// One settled drag of an edge grip.
#[derive(Debug, Clone, PartialEq)]
pub struct Drag {
    pub side: Side,
    pub assembly: String,
    pub piece: usize,
    pub mirrored: bool,
    /// The offset slot (by slot), or the parameter and its value as
    /// designed (by width).
    pub slot: Option<String>,
    pub parameter: Option<String>,
    pub base: Option<f64>,
    /// The dragged station, with its new offset (and value).
    pub at: EdgePoint,
    /// The neighbouring grips' stations with the edge as it is there; where
    /// the edge line starts and ends when they are outside it. `None` at
    /// the corridor's end.
    pub prev: Option<EdgePoint>,
    pub next: Option<EdgePoint>,
}

/// What [`drag`] did.
#[derive(Debug, Clone, PartialEq)]
pub struct Dragged {
    /// The edge line's name.
    pub name: String,
    /// The station was on an edge line already: its point moved.
    pub moved: bool,
    /// How many regions the edge line is on.
    pub regions: usize,
}

/// The first of `E1`, `E2`… that no edge line has and no region names (a
/// region may still name a line whose file was lost: a new line must not
/// take its place there).
fn next_name(file: &EdgeFile, regions: &[Region]) -> String {
    let named = |n: &str| regions.iter().flat_map(|r| &r.slots.ranges).any(|q| matches!(&q.line, SlotLine::Edge { edge } if edge.eq_ignore_ascii_case(n)));
    (1..).map(|n| format!("E{n}")).find(|n| !file.edges.iter().any(|e| e.name.eq_ignore_ascii_case(n)) && !named(n)).expect("a free name")
}

/// Apply `d` to corridor `c` and its edge lines `file`: the station moves
/// on the edge line it is on (or one that the neighbours touch, which grows
/// to take it), else a new edge line is made from the neighbour before to
/// the neighbour after. `stations` are the corridor's stations. Nothing is
/// written; an `Err` may leave `c` and `file` half changed (work on copies).
pub fn drag(c: &mut CorridorData, a: &Alignment, file: &mut EdgeFile, d: &Drag, stations: &[f64]) -> Result<Dragged, String> {
    let i = |s: f64| a.station_to_internal(s);
    if !d.at.offset.is_finite() || d.at.value.is_some_and(|v| !v.is_finite()) {
        return Err("the offset is not a number".into());
    }
    // One width per region, and the section at a region's last station is
    // the region's own only where nothing follows it: there the dragged
    // value would be stored and never built.
    if d.slot.is_none() && d.next.is_none() {
        return Err(no_width_at_the_end(&d.assembly));
    }
    if file.edges.is_empty() {
        file.whole = c.regions.is_empty();
    }
    let mut regions = c.effective_regions(a);
    let lo = d.prev.as_ref().map_or(d.at.station, |p| p.station);
    let hi = d.next.as_ref().map_or(d.at.station, |p| p.station);
    let hits: Vec<usize> = file
        .edges
        .iter()
        .enumerate()
        // An edge line nothing follows any more is left as it is (the
        // list marks it, Remove Edge takes it off): joined by this drag,
        // it would bring its old points back.
        .filter(|(_, e)| followed(&regions, e))
        .filter(|(_, e)| e.follows(d) && e.span().is_some_and(|(s, t)| i(s) <= i(hi) + SAME && i(lo) <= i(t) + SAME))
        .map(|(k, _)| k)
        .collect();
    let moved = hits.iter().any(|&k| file.edges[k].span().is_some_and(|(s, t)| i(s) - SAME <= i(d.at.station) && i(d.at.station) <= i(t) + SAME));
    let place = hits.first().copied().unwrap_or(file.edges.len());
    let mut taken: Vec<EdgeLine> = Vec::new();
    // Splits of the lines taken up that another edge line holds open: the
    // new line answers for them as they did.
    let mut held: Vec<f64> = Vec::new();
    for &k in hits.iter().rev() {
        let mut e = file.edges.remove(k);
        held.extend(detach(&mut regions, a, &mut e));
        taken.insert(0, e);
    }
    let joined = !taken.is_empty();
    let mut edge = match taken.is_empty() {
        true => EdgeLine {
            name: next_name(file, &regions),
            side: d.side,
            assembly: d.assembly.clone(),
            piece: d.piece,
            mirrored: d.mirrored,
            slot: d.slot.clone(),
            parameter: d.parameter.clone(),
            base: d.base,
            points: Vec::new(),
            previous: Vec::new(),
            splits: Vec::new(),
        },
        false => {
            let mut first = taken.remove(0);
            // Edge lines the drag joins become one.
            for other in taken {
                for p in other.points {
                    if first.offset_at(a, p.station).is_none() {
                        first.set_point(a, p);
                    }
                }
            }
            first
        }
    };
    let span = edge.span();
    if let Some(p) = &d.prev {
        if span.is_none_or(|(s, _)| i(p.station) < i(s) - SAME) {
            edge.set_point(a, p.clone());
        }
    }
    if let Some(p) = &d.next {
        if span.is_none_or(|(_, t)| i(p.station) > i(t) + SAME) {
            edge.set_point(a, p.clone());
        }
    }
    edge.set_point(a, d.at.clone());
    if edge.base.is_none() {
        edge.base = d.base;
    }
    let on = attach(&mut regions, a, &mut edge, stations);
    for s in held {
        if boundary_at(&regions, a, s) {
            own_split(&mut edge, a, s);
        }
    }
    let name = edge.name.clone();
    if on == 0 {
        if !(edge.by_width() && joined) {
            return Err(format!("no region of assembly '{}' lies between the neighbouring stations", d.assembly));
        }
        // A width dragged back to what the assembly gives everywhere: the
        // edge line changes nothing any more and goes (the regions were
        // put back when it was taken off them).
        finish(c, a, file, regions);
        return Ok(Dragged { name, moved, regions: 0 });
    }
    file.edges.insert(place.min(file.edges.len()), edge);
    c.store_regions(a, regions);
    Ok(Dragged { name, moved, regions: on })
}

/// Store `regions` in `c` after an edge line left `file`: with none left
/// on a corridor that had no stored regions before its first, and one
/// region over its whole length again, it has none stored again.
fn finish(c: &mut CorridorData, a: &Alignment, file: &mut EdgeFile, regions: Vec<Region>) {
    if file.edges.is_empty() && file.whole && regions.len() == 1 {
        let r = &regions[0];
        let bare = CorridorData { regions: Vec::new(), ..c.clone() };
        let whole = &bare.effective_regions(a)[0];
        if near(a, r.start, whole.start) && near(a, r.end, whole.end) && r.frequency.is_none() && r.overrides.is_empty() {
            c.assembly = r.assembly.clone();
            c.slots = r.slots.clone();
            c.regions.clear();
            file.whole = false;
            return;
        }
    }
    if file.edges.is_empty() {
        file.whole = false;
    }
    c.store_regions(a, regions);
}

/// Remove edge line `index` of `file` from corridor `c`: the regions get
/// their previous targets back and the split regions are merged again where
/// nothing else tells them apart. Returns the removed edge line and how
/// many regions the corridor has fewer.
pub fn remove(c: &mut CorridorData, a: &Alignment, file: &mut EdgeFile, index: usize) -> Result<(EdgeLine, usize), String> {
    if index >= file.edges.len() {
        return Err(format!("corridor '{}' has {}", c.name, crate::format::plural(file.edges.len(), "edge line")));
    }
    let mut regions = c.effective_regions(a);
    let before = regions.len();
    let mut edge = file.edges.remove(index);
    // A split it made that another edge line holds open (it ends there
    // too) is that line's to merge when it goes.
    for s in detach(&mut regions, a, &mut edge) {
        let i = |s: f64| a.station_to_internal(s);
        for other in file.edges.iter_mut().filter(|e| e.span().is_some_and(|(from, to)| i(from) - SAME <= i(s) && i(s) <= i(to) + SAME)) {
            own_split(other, a, s);
        }
    }
    let merged = before - regions.len();
    finish(c, a, file, regions);
    Ok((edge, merged))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alignment::build::{from_pis, Pi};
    use crate::alignment::data::AlignmentData;
    use crate::corridor_slots::SlotMap;
    use crate::Point;

    fn line() -> Alignment {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)];
        Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
    }

    fn corridor() -> CorridorData {
        CorridorData {
            name: "C".into(),
            alignment: "A".into(),
            profile: "FG".into(),
            assembly: "Road".into(),
            surface: None,
            start: None,
            end: None,
            frequency: 10.0,
            targets: Vec::new(),
            elevation_targets: Vec::new(),
            regions: Vec::new(),
            slots: SlotMap::default(),
            curve_frequency: None,
        }
    }

    fn pt(station: f64, offset: f64) -> EdgePoint {
        EdgePoint { station, offset, value: None }
    }

    fn by_slot(at: f64, offset: f64) -> Drag {
        Drag {
            side: Side::Right,
            assembly: "Road".into(),
            piece: 1,
            mirrored: true,
            slot: Some("Edge".into()),
            parameter: None,
            base: None,
            at: pt(at, offset),
            prev: (at >= 10.0).then(|| pt(at - 10.0, 3.5)),
            next: (at <= 90.0).then(|| pt(at + 10.0, 3.5)),
        }
    }

    fn stations() -> Vec<f64> {
        (0..=10).map(|k| f64::from(k) * 10.0).collect()
    }

    fn spans(c: &CorridorData) -> Vec<(f64, f64)> {
        c.regions.iter().map(|r| (r.start, r.end)).collect()
    }

    #[test]
    fn a_drag_makes_an_edge_line_and_splits_the_region_at_its_ends() {
        let (a, mut c, mut file) = (line(), corridor(), EdgeFile::default());
        let done = drag(&mut c, &a, &mut file, &by_slot(50.0, 6.0), &stations()).unwrap();
        assert_eq!((done.name.as_str(), done.moved, done.regions), ("E1", false, 1));
        assert_eq!(spans(&c), [(0.0, 40.0), (40.0, 60.0), (60.0, 100.0)]);
        assert!(c.regions[0].slots.is_empty() && c.regions[2].slots.is_empty(), "the rest is unchanged");
        let r = &c.regions[1].slots.ranges;
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].piece, r[0].slot.as_str(), r[0].mirrored, r[0].start, r[0].end), (1, "Edge", true, 40.0, 60.0));
        assert_eq!(r[0].line, SlotLine::Edge { edge: "E1".into() });
        let e = &file.edges[0];
        assert!(file.whole);
        assert_eq!(e.offset_at(&a, 50.0), Some(6.0));
        assert_eq!(e.offset_at(&a, 45.0), Some(4.75), "interpolated between the grips");
        assert_eq!(e.offset_at(&a, 40.0), Some(3.5), "the edge as it was at the neighbours");
        assert_eq!(e.offset_at(&a, 39.0), None);
        assert_eq!(e.splits, [40.0, 60.0]);
    }

    #[test]
    fn a_second_drag_moves_the_point_or_grows_the_line() {
        let (a, mut c, mut file) = (line(), corridor(), EdgeFile::default());
        drag(&mut c, &a, &mut file, &by_slot(50.0, 6.0), &stations()).unwrap();
        // The same station again: its point moves, nothing else changes.
        let done = drag(&mut c, &a, &mut file, &by_slot(50.0, 7.0), &stations()).unwrap();
        assert!(done.moved);
        assert_eq!(file.edges.len(), 1);
        assert_eq!(file.edges[0].points.len(), 3);
        assert_eq!(file.edges[0].offset_at(&a, 50.0), Some(7.0));
        assert_eq!(spans(&c), [(0.0, 40.0), (40.0, 60.0), (60.0, 100.0)]);
        // Its end station: the line grows by one station, the old end keeps
        // its place as a point of it.
        let done = drag(&mut c, &a, &mut file, &Drag { at: pt(60.0, 5.0), prev: Some(pt(50.0, 9.9)), ..by_slot(60.0, 5.0) }, &stations()).unwrap();
        assert!(done.moved);
        assert_eq!(file.edges.len(), 1);
        let e = &file.edges[0];
        assert_eq!(e.points.iter().map(|p| (p.station, p.offset)).collect::<Vec<_>>(), [(40.0, 3.5), (50.0, 7.0), (60.0, 5.0), (70.0, 3.5)]);
        assert_eq!(spans(&c), [(0.0, 40.0), (40.0, 70.0), (70.0, 100.0)]);
        // A drag two stations on touches it at 70: one line still.
        drag(&mut c, &a, &mut file, &by_slot(80.0, 4.0), &stations()).unwrap();
        assert_eq!(file.edges.len(), 1);
        assert_eq!(spans(&c), [(0.0, 40.0), (40.0, 90.0), (90.0, 100.0)]);
        // The other side is another line.
        drag(&mut c, &a, &mut file, &Drag { side: Side::Left, mirrored: false, ..by_slot(50.0, -6.0) }, &stations()).unwrap();
        assert_eq!(file.edges.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["E1", "E2"]);
    }

    #[test]
    fn removing_puts_the_previous_target_back_and_merges_the_regions() {
        let (a, mut c, mut file) = (line(), corridor(), EdgeFile::default());
        let before = SlotRange { piece: 1, slot: "Edge".into(), mirrored: true, start: 0.0, end: 100.0, line: SlotLine::Alignment { alignment: "Kerb".into() } };
        c.slots.ranges.push(before.clone());
        let start = c.clone();
        drag(&mut c, &a, &mut file, &by_slot(50.0, 6.0), &stations()).unwrap();
        assert_eq!(c.regions[0].slots.ranges, [before.clone()], "outside the edge line the alignment is still followed");
        assert_eq!(c.regions[1].slots.ranges.len(), 1, "inside, the edge line replaced it");
        assert_eq!(file.edges[0].previous[0].ranges, [before]);
        let (gone, merged) = remove(&mut c, &a, &mut file, 0).unwrap();
        assert_eq!((gone.name.as_str(), merged), ("E1", 2));
        assert_eq!(c, start, "the corridor is as it was, with no stored regions");
        assert!(file.edges.is_empty() && !file.whole);
        assert!(remove(&mut c, &a, &mut file, 0).is_err());
    }

    #[test]
    fn regions_that_differ_stay_split_and_stored_regions_stay_stored() {
        let (a, mut c, mut file) = (line(), corridor(), EdgeFile::default());
        c.set_region(&a, 0.0, 50.0, Some("Road"), None).unwrap();
        c.regions[1].frequency = Some(5.0);
        let start = c.clone();
        // 50 is a boundary already: the edge line splits at 40 and 60 only.
        drag(&mut c, &a, &mut file, &by_slot(50.0, 6.0), &stations()).unwrap();
        assert!(!file.whole);
        assert_eq!(spans(&c), [(0.0, 40.0), (40.0, 50.0), (50.0, 60.0), (60.0, 100.0)]);
        assert_eq!(file.edges[0].splits, [40.0, 60.0]);
        assert_eq!(file.edges[0].previous.len(), 2);
        remove(&mut c, &a, &mut file, 0).unwrap();
        assert_eq!(c, start, "the boundary at 50 was not the edge line's to merge");
    }

    #[test]
    fn a_piece_with_no_slot_gets_a_width_override_per_station() {
        let (a, mut c, mut file) = (line(), corridor(), EdgeFile::default());
        let by_width = |at: f64, offset: f64, value: f64| Drag {
            slot: None,
            parameter: Some("Width".into()),
            base: Some(3.5),
            mirrored: false,
            at: EdgePoint { station: at, offset, value: Some(value) },
            prev: Some(EdgePoint { station: at - 10.0, offset: 3.5, value: Some(3.5) }),
            next: Some(EdgePoint { station: at + 10.0, offset: 3.5, value: Some(3.5) }),
            ..by_slot(at, offset)
        };
        let start = c.clone();
        drag(&mut c, &a, &mut file, &by_width(50.0, 6.0, 6.0), &stations()).unwrap();
        // The section at 50 is the region's that starts there; 60 is the
        // next region's, as designed.
        assert_eq!(spans(&c), [(0.0, 50.0), (50.0, 60.0), (60.0, 100.0)]);
        assert_eq!(edit::override_of(&c.regions[1], 1, "Width"), Some(ParameterValue::Number(6.0)));
        assert!(c.regions[0].overrides.is_empty() && c.regions[2].overrides.is_empty());
        // The next station too: one region per station.
        drag(&mut c, &a, &mut file, &Drag { prev: Some(EdgePoint { station: 50.0, offset: 0.0, value: Some(0.0) }), ..by_width(60.0, 5.0, 5.0) }, &stations()).unwrap();
        assert_eq!(file.edges.len(), 1);
        assert_eq!(spans(&c), [(0.0, 50.0), (50.0, 60.0), (60.0, 70.0), (70.0, 100.0)]);
        assert_eq!(edit::override_of(&c.regions[1], 1, "Width"), Some(ParameterValue::Number(6.0)));
        assert_eq!(edit::override_of(&c.regions[2], 1, "Width"), Some(ParameterValue::Number(5.0)));
        remove(&mut c, &a, &mut file, 0).unwrap();
        assert_eq!(c, start);
    }

    #[test]
    fn the_file_round_trips_and_follows_a_rename() {
        let dir = crate::test_support::TempDir::new("corridor-edge-file");
        let (a, mut c, mut file) = (line(), corridor(), EdgeFile::default());
        drag(&mut c, &a, &mut file, &by_slot(50.0, 6.0), &stations()).unwrap();
        assert_eq!(read(dir.path(), "C"), EdgeFile::default());
        let p = path(dir.path(), "C");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, serde_json::to_string_pretty(&file).unwrap()).unwrap();
        assert_eq!(read(dir.path(), "C"), file);
        rename(dir.path(), "C", "D").unwrap();
        assert_eq!(read(dir.path(), "D"), file);
        assert_eq!(read(dir.path(), "C"), EdgeFile::default());
        assert!(file.edges[0].text().starts_with("E1 \u{b7} right \u{b7} 0+040.00 \u{2192} 0+060.00 \u{b7} 3 points \u{b7} slot 'Edge' of piece 1"), "{}", file.edges[0].text());
    }

    /// Review 2026-11-21: a region the user split (or whose boundary they
    /// moved) while the edge line was on it starts at a station the edge
    /// line kept nothing for; removing the edge line must still give it
    /// back the line the slot followed before, not leave it with none.
    #[test]
    fn a_region_split_under_an_edge_line_gets_its_previous_target_back() {
        let (a, mut c, mut file) = (line(), corridor(), EdgeFile::default());
        let kerb = SlotRange { piece: 1, slot: "Edge".into(), mirrored: true, start: 0.0, end: 100.0, line: SlotLine::Alignment { alignment: "Kerb".into() } };
        c.slots.ranges.push(kerb.clone());
        drag(&mut c, &a, &mut file, &by_slot(50.0, 6.0), &stations()).unwrap();
        drag(&mut c, &a, &mut file, &by_slot(60.0, 6.0), &stations()).unwrap();
        assert_eq!(spans(&c), [(0.0, 40.0), (40.0, 70.0), (70.0, 100.0)]);
        // The user splits the region the edge line is on (RD_CORRSPLIT).
        let mut regions = c.effective_regions(&a);
        edit::split_at(&mut regions, &a, 55.0).unwrap();
        c.store_regions(&a, regions);
        assert_eq!(spans(&c), [(0.0, 40.0), (40.0, 55.0), (55.0, 70.0), (70.0, 100.0)]);
        remove(&mut c, &a, &mut file, 0).unwrap();
        assert_eq!(spans(&c), [(0.0, 55.0), (55.0, 100.0)], "the user's split stays, the edge line's are merged");
        for r in &c.regions {
            assert_eq!(r.slots.ranges, [kerb.clone()], "region {} to {} follows the kerb again", r.start, r.end);
        }
    }

    /// Review 2026-11-21: a left and a right edge line over the same
    /// stations share their region boundaries, which only the first one
    /// made. Whatever the order they are dragged again and removed in, the
    /// last one to go merges the regions back.
    #[test]
    fn edge_lines_sharing_their_ends_leave_no_split_behind() {
        let left = |at: f64, o: f64| Drag { side: Side::Left, mirrored: false, ..by_slot(at, o) };
        for order in [[0usize, 0], [1, 0]] {
            let (a, mut c, mut file) = (line(), corridor(), EdgeFile::default());
            let start = c.clone();
            drag(&mut c, &a, &mut file, &by_slot(50.0, 6.0), &stations()).unwrap();
            drag(&mut c, &a, &mut file, &left(50.0, -6.0), &stations()).unwrap();
            // The first one again: its point moves.
            drag(&mut c, &a, &mut file, &by_slot(50.0, 7.0), &stations()).unwrap();
            assert_eq!(spans(&c), [(0.0, 40.0), (40.0, 60.0), (60.0, 100.0)]);
            for k in order {
                remove(&mut c, &a, &mut file, k).unwrap();
            }
            assert_eq!(c, start, "removed in the order {order:?}: as before the first drag");
            assert!(file.edges.is_empty() && !file.whole);
        }
    }

    /// Review 2026-11-21: an edge line whose slot was given another line
    /// (the composer's slot editor) or whose region was deleted is followed
    /// by nothing. A later drag beside it must not join it and bring its
    /// old points back.
    #[test]
    fn an_edge_line_nothing_follows_is_not_joined_by_a_later_drag() {
        let (a, mut c, mut file) = (line(), corridor(), EdgeFile::default());
        drag(&mut c, &a, &mut file, &by_slot(50.0, 6.0), &stations()).unwrap();
        // The slot goes back to nothing in the composer.
        for r in &mut c.regions {
            r.slots.ranges.clear();
        }
        let done = drag(&mut c, &a, &mut file, &by_slot(70.0, 5.0), &stations()).unwrap();
        assert!(!done.moved);
        // User-choices A4: the old line is kept, marked in the list, and
        // goes only when it is removed by hand.
        let listed: Vec<String> = file.edges.iter().map(|e| e.listed(&c)).collect();
        assert_eq!(listed.len(), 2, "{listed:?}");
        assert!(listed[0].ends_with("not followed") && !listed[1].contains("not followed"), "{listed:?}");
        assert_eq!(file.edges[0].points.iter().map(|p| p.station).collect::<Vec<_>>(), [40.0, 50.0, 60.0], "untouched");
        let e = &file.edges[1];
        assert_eq!(e.points.iter().map(|p| p.station).collect::<Vec<_>>(), [60.0, 70.0, 80.0]);
        assert_eq!(e.offset_at(&a, 50.0), None, "the old point at 50 is not back");
        let with: Vec<(f64, f64)> = c.regions.iter().filter(|r| !r.slots.is_empty()).map(|r| (r.start, r.end)).collect();
        assert_eq!(with, [(60.0, 80.0)]);
        // Removing the dead line changes no region's slots and leaves the
        // live one alone.
        let (gone, _) = remove(&mut c, &a, &mut file, 0).unwrap();
        assert_eq!(gone.name, "E1");
        assert_eq!(file.edges.len(), 1);
        let with: Vec<(f64, f64)> = c.regions.iter().filter(|r| !r.slots.is_empty()).map(|r| (r.start, r.end)).collect();
        assert_eq!(with, [(60.0, 80.0)]);
    }

    /// Review 2026-11-21: a width override is one value per region, and the
    /// last station of a corridor (or of a stretch before a gap) is built
    /// by the region that ends there. A drag by width there changed
    /// nothing and still saved an edge line: it is refused, with what to do.
    #[test]
    fn a_width_drag_at_the_last_station_is_refused_not_saved_as_nothing() {
        let (a, mut c, mut file) = (line(), corridor(), EdgeFile::default());
        let start = c.clone();
        let d = Drag {
            slot: None,
            parameter: Some("Width".into()),
            base: Some(3.5),
            mirrored: false,
            at: EdgePoint { station: 100.0, offset: 6.0, value: Some(6.0) },
            prev: Some(EdgePoint { station: 90.0, offset: 3.5, value: Some(3.5) }),
            next: None,
            ..by_slot(100.0, 6.0)
        };
        let (mut edited, mut edges) = (c.clone(), file.clone());
        let e = drag(&mut edited, &a, &mut edges, &d, &stations()).unwrap_err();
        assert!(e.contains("one station back"), "{e}");
        // By slot the same drag is fine: the line is interpolated to the end.
        drag(&mut c, &a, &mut file, &by_slot(100.0, 6.0), &stations()).unwrap();
        assert_eq!(file.edges[0].offset_at(&a, 100.0), Some(6.0));
        assert_ne!(c, start);
    }

    /// Review 2026-11-21: dragging a width back to what the assembly gives
    /// left an edge line that changed nothing in the list for good. It is
    /// the way to take a drag back: the line goes, the regions merge.
    #[test]
    fn a_width_dragged_back_to_the_design_removes_its_edge_line() {
        let (a, mut c, mut file) = (line(), corridor(), EdgeFile::default());
        let by_width = |value: f64| Drag {
            slot: None,
            parameter: Some("Width".into()),
            base: Some(3.5),
            mirrored: false,
            at: EdgePoint { station: 50.0, offset: value, value: Some(value) },
            prev: Some(EdgePoint { station: 40.0, offset: 3.5, value: Some(3.5) }),
            next: Some(EdgePoint { station: 60.0, offset: 3.5, value: Some(3.5) }),
            ..by_slot(50.0, value)
        };
        let start = c.clone();
        drag(&mut c, &a, &mut file, &by_width(6.0), &stations()).unwrap();
        assert_eq!(file.edges.len(), 1);
        let done = drag(&mut c, &a, &mut file, &by_width(3.5), &stations()).unwrap();
        assert_eq!((done.moved, done.regions), (true, 0));
        assert!(file.edges.is_empty() && !file.whole, "{:?}", file);
        assert_eq!(c, start, "as before the first drag");
    }

    /// Review 2026-11-21: a mirrored piece has one `Width` for both its
    /// copies. A drag by width on the left and one on the right made two
    /// edge lines writing the same override; removing the first took the
    /// second one's width away, and removing the second put the first
    /// one's back for good. They are one edge line.
    #[test]
    fn width_drags_on_both_sides_of_a_mirrored_piece_are_one_edge_line() {
        let (a, mut c, mut file) = (line(), corridor(), EdgeFile::default());
        let by_width = |side: Side, value: f64| Drag {
            side,
            slot: None,
            parameter: Some("Width".into()),
            base: Some(3.5),
            mirrored: side == Side::Right,
            at: EdgePoint { station: 50.0, offset: value, value: Some(value) },
            prev: Some(EdgePoint { station: 40.0, offset: 3.5, value: Some(3.5) }),
            next: Some(EdgePoint { station: 60.0, offset: 3.5, value: Some(3.5) }),
            ..by_slot(50.0, value)
        };
        let start = c.clone();
        drag(&mut c, &a, &mut file, &by_width(Side::Right, 4.5), &stations()).unwrap();
        let done = drag(&mut c, &a, &mut file, &by_width(Side::Left, 5.5), &stations()).unwrap();
        assert!(done.moved, "the same width at the same station");
        assert_eq!(file.edges.len(), 1, "{:?}", file.edges.iter().map(EdgeLine::text).collect::<Vec<_>>());
        assert_eq!(edit::override_of(&c.regions[1], 1, "Width"), Some(ParameterValue::Number(5.5)));
        remove(&mut c, &a, &mut file, 0).unwrap();
        assert_eq!(c, start, "no width left behind");
    }

    /// Review 2026-11-21: a drag at the first station of a region reaches
    /// back to the grip before it, in the neighbouring region. When that
    /// region places another assembly it does not follow the edge line, so
    /// it must not be split for it.
    #[test]
    fn a_neighbouring_region_of_another_assembly_is_not_split() {
        let (a, mut c, mut file) = (line(), corridor(), EdgeFile::default());
        c.set_region(&a, 0.0, 50.0, Some("Other"), None).unwrap();
        let start = c.clone();
        assert_eq!(spans(&c), [(0.0, 50.0), (50.0, 100.0)]);
        let done = drag(&mut c, &a, &mut file, &by_slot(50.0, 6.0), &stations()).unwrap();
        assert_eq!(done.regions, 1);
        assert_eq!(spans(&c), [(0.0, 50.0), (50.0, 60.0), (60.0, 100.0)], "the region of 'Other' is whole");
        assert_eq!(file.edges[0].splits, [60.0]);
        remove(&mut c, &a, &mut file, 0).unwrap();
        assert_eq!(c, start);
    }

    /// Review 2026-11-21: a file that is not JSON reads as no edge lines and
    /// is kept beside itself; one that parses but makes no sense (a piece
    /// 0, no points, one point, points out of order, neither a slot nor a
    /// parameter) is survived by everything that reads it.
    #[test]
    fn damaged_and_odd_edge_files_are_survived() {
        let dir = crate::test_support::TempDir::new("corridor-edge-damaged");
        let p = path(dir.path(), "A:B* C");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "{ \"edges\": [ { \"name\": ").unwrap();
        assert_eq!(read(dir.path(), "A:B* C"), EdgeFile::default());
        assert!(crate::damaged::damaged_copy(&p).exists(), "the damaged file is kept");
        let _ = crate::damaged::take_warnings();
        std::fs::write(&p, r#"{"edges":[{"name":"E1","side":"Right","assembly":"Road","piece":0,"points":[]}]}"#).unwrap();
        assert_eq!(read(dir.path(), "A:B* C").edges.len(), 1, "odd, but it parses");

        let a = line();
        let odd = |piece: usize, slot: Option<&str>, parameter: Option<&str>, points: Vec<EdgePoint>| EdgeLine {
            name: "E1".into(),
            side: Side::Right,
            assembly: "Road".into(),
            piece,
            mirrored: false,
            slot: slot.map(str::to_owned),
            parameter: parameter.map(str::to_owned),
            base: None,
            points,
            previous: vec![EdgePrevious { start: 1e9, ranges: Vec::new(), value: None }],
            splits: vec![-5.0, 50.0, 1e12],
        };
        let lines = [
            odd(0, Some("Edge"), None, Vec::new()),
            odd(0, None, None, vec![pt(50.0, 3.0)]),
            odd(9, None, Some("Width"), vec![pt(80.0, 3.0), pt(20.0, 4.0), pt(50.0, 9.0)]),
            odd(1, Some("Edge"), None, vec![pt(-500.0, 3.0), pt(5000.0, 4.0)]),
            odd(1, None, Some("Width"), vec![pt(50.0, 3.0), pt(50.0, 4.0)]),
        ];
        for e in lines {
            let _ = (e.text(), e.what(), e.span(), e.offset_at(&a, 50.0), e.value_at(&a, 50.0));
            let mut c = corridor();
            c.set_region(&a, 0.0, 50.0, Some("Road"), None).unwrap();
            let mut regions = c.effective_regions(&a);
            let mut attached = e.clone();
            attach(&mut regions, &a, &mut attached, &stations());
            detach(&mut regions, &a, &mut attached);
            let mut file = EdgeFile { whole: true, edges: vec![e.clone()] };
            let _ = drag(&mut c.clone(), &a, &mut file, &by_slot(50.0, 6.0), &stations());
            let mut file = EdgeFile { whole: true, edges: vec![e] };
            remove(&mut c, &a, &mut file, 0).unwrap();
        }
    }

    /// Review 2026-11-21: with the edge lines' file lost or damaged, the
    /// regions still name `E1`. A new edge line must not take that name:
    /// removing it would take the old regions' slot away with it.
    #[test]
    fn a_new_edge_line_never_takes_a_name_a_region_still_follows() {
        let (a, mut c, mut file) = (line(), corridor(), EdgeFile::default());
        drag(&mut c, &a, &mut file, &by_slot(20.0, 6.0), &stations()).unwrap();
        // The file is lost (damaged JSON reads as no edge lines).
        let mut file = EdgeFile::default();
        let done = drag(&mut c, &a, &mut file, &by_slot(70.0, 5.0), &stations()).unwrap();
        assert_eq!(done.name, "E2");
        remove(&mut c, &a, &mut file, 0).unwrap();
        let names: Vec<&SlotLine> = c.regions.iter().flat_map(|r| &r.slots.ranges).map(|q| &q.line).collect();
        assert_eq!(names, [&SlotLine::Edge { edge: "E1".into() }], "the region from 10 to 30 keeps its slot's line");
    }

    /// Review 2026-11-21: the edge lines go with a deleted corridor and
    /// come back with it, and a renamed corridor never takes a file left at
    /// its new name.
    #[test]
    fn the_file_goes_with_a_deleted_corridor_and_a_rename_takes_no_stale_one() {
        let dir = crate::test_support::TempDir::new("corridor-edge-delete");
        let (a, mut c, mut file) = (line(), corridor(), EdgeFile::default());
        drag(&mut c, &a, &mut file, &by_slot(50.0, 6.0), &stations()).unwrap();
        let write = |name: &str| {
            let p = path(dir.path(), name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, serde_json::to_string_pretty(&file).unwrap()).unwrap();
        };
        write("C");
        discard(dir.path(), "C").unwrap();
        assert_eq!(read(dir.path(), "C"), EdgeFile::default(), "a new corridor named C starts with none");
        restore_discarded(dir.path(), "C").unwrap();
        assert_eq!(read(dir.path(), "C"), file);
        // A file left at the new name by an older version: not D's.
        std::fs::remove_file(path(dir.path(), "C")).unwrap();
        write("D");
        rename(dir.path(), "C", "D").unwrap();
        assert_eq!(read(dir.path(), "D"), EdgeFile::default());
    }
}
