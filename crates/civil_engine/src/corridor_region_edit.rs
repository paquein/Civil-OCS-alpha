// SPDX-License-Identifier: GPL-3.0-or-later
//! Edits of a corridor's regions (Civil 3D's Corridor Properties, Parameters
//! tab): split one at a station, add one in a gap, delete, merge with the
//! next, move its ends, change its assembly, set a parameter override.
//!
//! Pure functions on a list of [`Region`]s in station order, as
//! [`crate::corridor::CorridorData::effective_regions`] gives them; nothing
//! here reads or writes a project. The composer's Corridor tab and the
//! Sections window's range editor both use them, and both save through
//! [`crate::history`], which checks the list again as the build does
//! ([`region_problems`], the same check `RD_CORRIDOR REGION=` ends in).

use std::fmt;

use crate::alignment::Alignment;
use crate::corridor::{region_problems, ParamOverride, Region};
use crate::corridor_slots::SlotRange;
use crate::format::format_station;
use crate::profile::Profile;
use crate::subassembly::SlotUse;

/// Why a region edit was refused. Nothing was changed.
#[derive(Debug, Clone, PartialEq)]
pub enum Refused {
    /// The station is at a region's edge: there is nothing to split.
    AtEdge(f64),
    /// No region holds the station.
    NoRegionAt(f64),
    /// The regions cover the whole alignment: there is no gap to add in.
    NoGap,
    /// A corridor keeps at least one region.
    LastRegion,
    /// The index names no region.
    NoSuchRegion,
    /// There is no region after this one to merge with.
    NoNext,
    /// The new ends are refused, with the build's own reason.
    Bounds(String),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refused::AtEdge(s) => write!(f, "{} is at the edge of a region; give a station inside one to split it", format_station(*s, 2)),
            Refused::NoRegionAt(s) => write!(f, "No region holds {}; use Add region for a gap", format_station(*s, 2)),
            Refused::NoGap => write!(f, "The regions cover the whole alignment: split one instead"),
            Refused::LastRegion => write!(f, "A corridor needs at least one region"),
            Refused::NoSuchRegion => write!(f, "No such region"),
            Refused::NoNext => write!(f, "There is no region after this one to merge with"),
            Refused::Bounds(why) => write!(f, "{why}"),
        }
    }
}

impl From<Refused> for String {
    fn from(r: Refused) -> String {
        r.to_string()
    }
}

/// The index of the region holding displayed `station`: the later one where
/// two meet, as the build places it.
pub fn region_at(regions: &[Region], a: &Alignment, station: f64) -> Option<usize> {
    let x = a.station_to_internal(station);
    let i = |s: f64| a.station_to_internal(s);
    let mut best: Option<usize> = None;
    for (k, r) in regions.iter().enumerate() {
        if i(r.start) - 1e-6 <= x && x <= i(r.end) + 1e-6 && best.is_none_or(|b| i(regions[b].start) <= i(r.start)) {
            best = Some(k);
        }
    }
    best
}

/// Split the region holding `station` into two at it, both keeping its
/// assembly, frequency, slot choices and overrides. Returns the index of the
/// second part. Refused at a region's edge or between regions.
pub fn split_at(regions: &mut Vec<Region>, a: &Alignment, station: f64) -> Result<usize, Refused> {
    if !station.is_finite() {
        return Err(Refused::NoRegionAt(station));
    }
    let x = a.station_to_internal(station);
    let i = |s: f64| a.station_to_internal(s);
    let Some(k) = regions.iter().position(|r| i(r.start) + 1e-3 < x && x < i(r.end) - 1e-3) else {
        return Err(match region_at(regions, a, station) {
            Some(_) => Refused::AtEdge(station),
            None => Refused::NoRegionAt(station),
        });
    };
    let mut second = regions[k].clone();
    second.start = station;
    regions[k].end = station;
    regions.insert(k + 1, second);
    Ok(k + 1)
}

/// The stretches of the alignment no region covers, in station order:
/// before the first region, between two, after the last.
pub fn gaps(regions: &[Region], a: &Alignment) -> Vec<(f64, f64)> {
    gaps_between(regions, a).into_iter().map(|(s, e, ..)| (s, e)).collect()
}

/// Each gap with the index of the region before and after it.
fn gaps_between(regions: &[Region], a: &Alignment) -> Vec<(f64, f64, Option<usize>, Option<usize>)> {
    let i = |s: f64| a.station_to_internal(s);
    let mut sorted: Vec<usize> = (0..regions.len()).collect();
    sorted.sort_by(|&p, &q| i(regions[p].start).total_cmp(&i(regions[q].start)));
    let mut from = a.sta_start;
    let mut before: Option<usize> = None;
    let mut out = Vec::new();
    for &k in &sorted {
        let r = &regions[k];
        if i(r.start) > i(from) + 1e-3 {
            out.push((from, r.start, before, Some(k)));
        }
        if i(r.end) > i(from) {
            from = r.end;
        }
        before = Some(k);
    }
    if i(a.built_sta_end()) > i(from) + 1e-3 {
        out.push((from, a.built_sta_end(), before, None));
    }
    out
}

/// Add a region in the first gap of the alignment the regions leave (before
/// the first, between two, after the last), with the assembly, frequency and
/// slot choices of the region before it (else after it), and no overrides.
/// Returns its index; refused when there is no gap.
pub fn add_range(regions: &mut Vec<Region>, a: &Alignment, fallback_assembly: &str) -> Result<usize, Refused> {
    let Some((start, end, before, after)) = gaps_between(regions, a).into_iter().next() else {
        return Err(Refused::NoGap);
    };
    Ok(insert_like(regions, a, start, end, before.or(after), fallback_assembly))
}

/// Whether two displayed stations are the same place on the alignment.
fn touching(a: &Alignment, p: f64, q: f64) -> bool {
    (a.station_to_internal(p) - a.station_to_internal(q)).abs() < 1e-3
}

/// The regions after `edit` (which moves region `k`'s ends), checked as the
/// build checks them (every region, the frequency aside).
fn checked(regions: &[Region], a: &Alignment, k: usize, edit: impl FnOnce(&mut Vec<Region>)) -> Result<Vec<Region>, Refused> {
    let mut edited = regions.to_vec();
    edit(&mut edited);
    if let Some((n, why)) = region_problems(a, &edited, 1.0).into_iter().find(|(_, why)| !why.contains("frequency")) {
        let r = &edited[n.min(edited.len() - 1)];
        let whose = if n == k { String::new() } else { format!(" (region {})", n + 1) };
        return Err(Refused::Bounds(format!("Region {} to {}{whose}: {why}", bound_text(r.start), bound_text(r.end))));
    }
    Ok(edited)
}

/// A typed station that is the alignment's start or end as the boxes show
/// them (two decimals) is that end exactly, so typing the shown end of the
/// alignment leaves no sliver uncovered.
fn snapped(a: &Alignment, station: f64) -> f64 {
    [a.sta_start, a.built_sta_end()].into_iter().find(|e| (a.station_to_internal(*e) - a.station_to_internal(station)).abs() < 0.006).unwrap_or(station)
}

/// Move region `k`'s end to displayed station `end`, keeping the regions
/// contiguous: the next region's start follows when the two touched (the
/// usual case). The last region's end, or one before a gap, moves alone,
/// so shortening the last region leaves the rest of the alignment
/// uncovered. Refused, changing nothing, when the end would reach the next
/// region's own end (merge them instead), or for what the build refuses.
pub fn move_end(regions: &mut Vec<Region>, a: &Alignment, k: usize, end: f64) -> Result<(), Refused> {
    if k >= regions.len() {
        return Err(Refused::NoSuchRegion);
    }
    let end = snapped(a, end);
    let follows = k + 1 < regions.len() && touching(a, regions[k].end, regions[k + 1].start);
    if follows && a.station_to_internal(end) > a.station_to_internal(regions[k + 1].end) - 1e-3 {
        return Err(Refused::Bounds(format!(
            "{} is at or past the end of the next region ({}): use Merge with next to join them",
            bound_text(end),
            bound_text(regions[k + 1].end)
        )));
    }
    *regions = checked(regions, a, k, |r| {
        r[k].end = end;
        if follows {
            r[k + 1].start = end;
        }
    })?;
    Ok(())
}

/// Move region `k`'s start to displayed station `start`; the previous
/// region's end follows when the two touched. See [`move_end`].
pub fn move_start(regions: &mut Vec<Region>, a: &Alignment, k: usize, start: f64) -> Result<(), Refused> {
    if k >= regions.len() {
        return Err(Refused::NoSuchRegion);
    }
    let start = snapped(a, start);
    let follows = k > 0 && touching(a, regions[k - 1].end, regions[k].start);
    if follows && a.station_to_internal(start) < a.station_to_internal(regions[k - 1].start) + 1e-3 {
        return Err(Refused::Bounds(format!(
            "{} is at or before the start of the previous region ({}): merge the two instead",
            bound_text(start),
            bound_text(regions[k - 1].start)
        )));
    }
    *regions = checked(regions, a, k, |r| {
        r[k].start = start;
        if follows {
            r[k - 1].end = start;
        }
    })?;
    Ok(())
}

/// What Add region will do, so the button can say it before it is pressed.
#[derive(Debug, Clone, PartialEq)]
pub enum AddPlan {
    /// Fill the uncovered stretch `start` to `end` with a region like
    /// region `like` (an index), when there is one to copy.
    Fill { start: f64, end: f64, like: Option<usize> },
    /// The regions cover the alignment: split region `region` at `at`.
    Split { region: usize, at: f64 },
}

/// What [`add_region`] will do: fill the first uncovered stretch if there is
/// one; else split region `selected` at `station` when that lies inside it,
/// else at its mid-station.
pub fn add_plan(regions: &[Region], a: &Alignment, selected: usize, station: Option<f64>) -> Result<AddPlan, Refused> {
    if let Some((start, end, before, after)) = gaps_between(regions, a).into_iter().next() {
        return Ok(AddPlan::Fill { start, end, like: before.or(after) });
    }
    let r = regions.get(selected).ok_or(Refused::NoSuchRegion)?;
    let (lo, hi) = (a.station_to_internal(r.start), a.station_to_internal(r.end));
    let inside = |s: f64| {
        let x = a.station_to_internal(s);
        s.is_finite() && !a.in_equation_gap(s) && lo + 1e-3 < x && x < hi - 1e-3
    };
    // The mid-station is rounded to the centimetre when that stays inside.
    let mid = a.internal_to_station((lo + hi) / 2.0);
    let round = (mid * 100.0).round() / 100.0;
    let mid = if inside(round) { round } else { mid };
    Ok(AddPlan::Split { region: selected, at: station.filter(|s| inside(*s)).unwrap_or(mid) })
}

/// Add a region the simple way ([`add_plan`]): with an uncovered stretch,
/// fill the first one ([`fill_gap`]); with none, split region `selected` in
/// two, the new second part a copy of it (assembly, frequency, targets and
/// overrides). Returns the new region's index and what was done.
pub fn add_region(regions: &mut Vec<Region>, a: &Alignment, selected: usize, station: Option<f64>, fallback_assembly: &str) -> Result<(usize, AddPlan), Refused> {
    let plan = add_plan(regions, a, selected, station)?;
    let k = match &plan {
        AddPlan::Fill { start, .. } => fill_gap(regions, a, *start, fallback_assembly)?,
        AddPlan::Split { at, .. } => split_at(regions, a, *at)?,
    };
    Ok((k, plan))
}

/// Fill the uncovered stretch that starts at displayed `gap_start` with a
/// new region: the assembly, frequency and slot choices of the region
/// before it (else after it), no overrides. Returns its index.
pub fn fill_gap(regions: &mut Vec<Region>, a: &Alignment, gap_start: f64, fallback_assembly: &str) -> Result<usize, Refused> {
    let Some((start, end, before, after)) = gaps_between(regions, a).into_iter().find(|(s, ..)| touching(a, *s, gap_start)) else {
        return Err(Refused::NoGap);
    };
    Ok(insert_like(regions, a, start, end, before.or(after), fallback_assembly))
}

fn insert_like(regions: &mut Vec<Region>, a: &Alignment, start: f64, end: f64, like: Option<usize>, fallback_assembly: &str) -> usize {
    let i = |s: f64| a.station_to_internal(s);
    let like = like.map(|k| regions[k].clone());
    let r = Region {
        start,
        end,
        assembly: like.as_ref().map_or_else(|| fallback_assembly.to_owned(), |r| r.assembly.clone()),
        frequency: like.as_ref().and_then(|r| r.frequency),
        slots: like.as_ref().map(|r| r.slots.clone()).unwrap_or_default(),
        overrides: Vec::new(),
    };
    regions.push(r);
    regions.sort_by(|p, q| i(p.start).total_cmp(&i(q.start)));
    regions.iter().position(|r| r.start == start && r.end == end && r.overrides.is_empty()).unwrap_or(0)
}

/// What [`add_over`] did, for the command's message.
#[derive(Debug, Clone, PartialEq)]
pub struct AddOver {
    /// The new region's index.
    pub index: usize,
    /// Regions it covered whole (now gone).
    pub covered: usize,
    /// Regions it shortened at one end.
    pub trimmed: usize,
    /// It landed inside one region, which now stands on both sides of it.
    pub split: bool,
    /// The region its assembly, frequency and slot choices came from (its
    /// index before the edit), `None` when none was under or next to it.
    pub like: Option<usize>,
    /// The end region that stretched to meet it, when it was added past
    /// the corridor's end or before its start.
    pub stretched: Option<Stretch>,
}

/// An end region stretched to meet a region added beyond the corridor, so
/// the corridor stays continuous (user, 2026-11-20).
#[derive(Debug, Clone, PartialEq)]
pub struct Stretch {
    /// The stretched region's index after the edit.
    pub region: usize,
    /// Whether its end moved (the new region is past the corridor's end);
    /// else its start (the new region is before the corridor's start).
    pub end: bool,
    /// Where that end was, and where it is now (displayed stations).
    pub from: f64,
    pub to: f64,
}

impl Stretch {
    /// `region 1 stretched to meet it: its end moved from 0+100.00 to
    /// 0+150.00`.
    pub fn text(&self) -> String {
        format!("region {} stretched to meet it: its {} moved from {} to {}", self.region + 1, if self.end { "end" } else { "start" }, format_station(self.from, 2), format_station(self.to, 2))
    }
}

/// Add a region from displayed `start` to `end` (F1 A1): the regions under
/// it are trimmed, covered whole ones removed, and one it lands inside is
/// split round it, so the corridor stays contiguous; outside the regions'
/// range it extends the corridor, and when it does not touch the corridor
/// (it starts past the corridor's end, or ends before its start) the end
/// region on that side stretches to meet it, so no gap opens (a gap is
/// only made on purpose, by deleting a range). Its assembly is `assembly`, else the one
/// of the region it lands in (A2); frequency and slot choices come from that
/// region, the slot choices only when the assembly is the same. Refused,
/// changing nothing, when it is shorter than 1 m or than one frequency step
/// (A10), when it would leave a piece of a region shorter than 1 m, or for
/// what the build refuses.
pub fn add_over(regions: &mut Vec<Region>, a: &Alignment, start: f64, end: f64, assembly: Option<&str>, corridor_frequency: f64, fallback_assembly: &str) -> Result<AddOver, Refused> {
    let i = |s: f64| a.station_to_internal(s);
    if !start.is_finite() || !end.is_finite() {
        return Err(Refused::Bounds("The stations must be numbers".into()));
    }
    // A station within a millimetre of a region's boundary is that
    // boundary: the pieces below are cut with that tolerance, and a hair
    // of the old region left beside the new one would be a region too.
    let on_boundary = |s: f64| regions.iter().flat_map(|r| [r.start, r.end]).find(|b| (i(*b) - i(s)).abs() < 1e-3).unwrap_or(s);
    let (start, end) = (on_boundary(snapped(a, start)), on_boundary(snapped(a, end)));
    let (lo, hi) = (i(start), i(end));
    if hi <= lo + 1e-9 {
        return Err(Refused::Bounds(format!("To ({}) must be past From ({})", bound_text(end), bound_text(start))));
    }
    let mid = a.internal_to_station((lo + hi) / 2.0);
    let like = region_at(regions, a, start)
        .filter(|&k| i(regions[k].end) > lo + 1e-3)
        .or_else(|| region_at(regions, a, mid))
        .or_else(|| region_at(regions, a, end))
        .or_else(|| {
            // Beside the regions: the nearest one.
            (0..regions.len()).min_by(|&p, &q| {
                let d = |r: &Region| (i(r.start) - hi).abs().min((i(r.end) - lo).abs());
                d(&regions[p]).total_cmp(&d(&regions[q]))
            })
        });
    let base = like.map(|k| regions[k].clone());
    let name = assembly.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).or_else(|| base.as_ref().map(|r| r.assembly.clone())).unwrap_or_else(|| fallback_assembly.to_owned());
    let frequency = base.as_ref().and_then(|r| r.frequency);
    let step = frequency.unwrap_or(corridor_frequency);
    if hi - lo < 1.0 || hi - lo <= step + 1e-9 {
        return Err(Refused::Bounds(format!(
            "{} to {} is {:.2} m: a region must be at least 1 m and longer than one frequency step ({step} m)",
            bound_text(start),
            bound_text(end),
            hi - lo
        )));
    }
    let new = Region {
        start,
        end,
        frequency,
        slots: base.as_ref().filter(|r| r.assembly == name).map(|r| r.slots.clone()).unwrap_or_default(),
        assembly: name,
        overrides: Vec::new(),
    };
    let mut out: Vec<Region> = Vec::with_capacity(regions.len() + 2);
    let (mut covered, mut trimmed, mut split) = (0, 0, false);
    // Beyond the corridor: the end region on that side comes to meet it.
    // (region before the edit, its end moved, from, to)
    let last = (0..regions.len()).max_by(|&p, &q| i(regions[p].end).total_cmp(&i(regions[q].end)));
    let first = (0..regions.len()).min_by(|&p, &q| i(regions[p].start).total_cmp(&i(regions[q].start)));
    let stretch = match (first, last) {
        (_, Some(k)) if lo > i(regions[k].end) + 1e-3 => Some((k, true, regions[k].end, start)),
        (Some(k), _) if hi < i(regions[k].start) - 1e-3 => Some((k, false, regions[k].start, end)),
        _ => None,
    };
    let sliver = |r: &Region, from: f64, to: f64| -> Result<(), Refused> {
        let len = i(to) - i(from);
        if len > 1e-3 && len < 1.0 {
            return Err(Refused::Bounds(format!(
                "That leaves {len:.2} m of the region {} to {} ({} to {}): start or end the new region at its edge, or at least 1 m inside it",
                bound_text(r.start),
                bound_text(r.end),
                bound_text(from),
                bound_text(to)
            )));
        }
        Ok(())
    };
    for (k, r) in regions.iter().enumerate() {
        let (rs, re) = (i(r.start), i(r.end));
        if let Some((_, at_end, _, to)) = stretch.filter(|s| s.0 == k) {
            let mut r = r.clone();
            if at_end {
                r.end = to;
            } else {
                r.start = to;
            }
            out.push(r);
        } else if re <= lo + 1e-3 || rs >= hi - 1e-3 {
            out.push(r.clone());
        } else if rs >= lo - 1e-3 && re <= hi + 1e-3 {
            covered += 1;
        } else if rs < lo && re > hi {
            sliver(r, r.start, start)?;
            sliver(r, end, r.end)?;
            let mut left = r.clone();
            left.end = start;
            let mut right = r.clone();
            right.start = end;
            out.push(left);
            out.push(right);
            split = true;
        } else if rs < lo {
            sliver(r, r.start, start)?;
            let mut left = r.clone();
            left.end = start;
            out.push(left);
            trimmed += 1;
        } else {
            sliver(r, end, r.end)?;
            let mut right = r.clone();
            right.start = end;
            out.push(right);
            trimmed += 1;
        }
    }
    out.push(new);
    out.sort_by(|p, q| i(p.start).total_cmp(&i(q.start)));
    let index = out.iter().position(|r| touching(a, r.start, start) && touching(a, r.end, end)).unwrap_or(0);
    let checked = checked(&out, a, index, |_| {})?;
    *regions = checked;
    // The stretched region is the new one's neighbour on that side.
    let stretched = stretch.map(|(_, at_end, from, to)| Stretch { region: if at_end { index.saturating_sub(1) } else { index + 1 }, end: at_end, from, to });
    Ok(AddOver { index, covered, trimmed, split, like, stretched })
}

/// Delete region `k` and give its stretch to the region before it (Civil
/// 3D's way), so no gap appears; the first region's stretch goes to the one
/// after it. The heir keeps its own assembly, targets and overrides.
/// Returns the heir's index. A corridor keeps at least one region.
pub fn delete_region(regions: &mut Vec<Region>, k: usize) -> Result<usize, Refused> {
    if k >= regions.len() {
        return Err(Refused::NoSuchRegion);
    }
    if regions.len() <= 1 {
        return Err(Refused::LastRegion);
    }
    let gone = regions.remove(k);
    if k > 0 {
        regions[k - 1].end = gone.end;
        Ok(k - 1)
    } else {
        regions[0].start = gone.start;
        Ok(0)
    }
}

/// The section preview's station for region `k`: `wanted` kept inside the
/// region (clamped to its ends), the region's start when none is wanted.
pub fn preview_station(regions: &[Region], k: usize, wanted: Option<f64>) -> f64 {
    let Some(r) = regions.get(k) else { return wanted.unwrap_or(0.0) };
    match wanted {
        Some(s) if s.is_finite() && r.end >= r.start => s.clamp(r.start, r.end),
        _ => r.start,
    }
}

/// What puts a region's first section where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstBy {
    /// The region's own start: the profile has a grade there.
    RegionStart,
    /// The profile starts (or picks up again after a gap) inside the region.
    ProfileStart,
}

/// The first displayed station of region `r` where `profile` has a grade,
/// so the corridor has a section there: the region's start, or, when the
/// profile starts later (a design profile rarely starts on the alignment's
/// first metre), the profile's first station inside the region. A station
/// moved on is rounded up to the millimetre, so it reads as it is shown.
/// `None` when the profile covers none of the region.
pub fn first_station_in(a: &Alignment, profile: &Profile, r: &Region) -> Option<(f64, FirstBy)> {
    let (x0, x1) = (a.station_to_internal(r.start), a.station_to_internal(r.end));
    if !(x1 >= x0) {
        return None;
    }
    if profile.elevation_at(x0).is_some() {
        return Some((r.start, FirstBy::RegionStart));
    }
    // Where the profile is next defined: its start, or the end of the gap
    // the region starts in.
    let starts = profile.elements.first().map(|e| e.range().0).into_iter().chain(profile.gaps.iter().map(|g| g[1]));
    let x = starts.filter(|&p| p > x0).fold(f64::INFINITY, f64::min);
    if !(x <= x1 + 1e-6) {
        return None;
    }
    let exact = a.internal_to_station(x);
    let rounded = (exact * 1000.0 - 1e-6).ceil() / 1000.0;
    let ok = |s: f64| {
        let xi = a.station_to_internal(s);
        xi <= x1 + 1e-6 && profile.elevation_at(xi).is_some()
    };
    [rounded, exact].into_iter().find(|&s| ok(s)).map(|s| (s, FirstBy::ProfileStart))
}

/// The first displayed station where a corridor with `regions` (in station
/// order) on `profile` has a section: what the Section Viewer and Edit
/// Corridor open on, so the first look at a corridor shows the road.
pub fn first_section_station(a: &Alignment, profile: &Profile, regions: &[Region]) -> Option<(f64, FirstBy)> {
    regions.iter().find_map(|r| first_station_in(a, profile, r))
}

/// Delete region `k`, leaving a gap where it was; a corridor keeps at least
/// one.
pub fn delete_range(regions: &mut Vec<Region>, k: usize) -> Result<(), Refused> {
    if k >= regions.len() {
        return Err(Refused::NoSuchRegion);
    }
    if regions.len() <= 1 {
        return Err(Refused::LastRegion);
    }
    regions.remove(k);
    Ok(())
}

/// What [`merge_with_next`] could not carry over from the second region.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MergeDropped {
    pub slots: Vec<SlotRange>,
    pub overrides: Vec<ParamOverride>,
    /// The second region's own frequency, when it differed.
    pub frequency: Option<f64>,
}

impl MergeDropped {
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty() && self.overrides.is_empty() && self.frequency.is_none()
    }

    /// What the merge lost, for a note; `None` when nothing was.
    pub fn note(&self) -> Option<String> {
        let mut parts = dropped_parts(&self.slots, &self.overrides);
        if let Some(f) = self.frequency {
            parts.push(format!("its own frequency of {f} m"));
        }
        (!parts.is_empty()).then(|| format!("Not carried over from the second region: {}.", parts.join("; ")))
    }
}

/// Dropped slot choices and overrides, one phrase each.
fn dropped_parts(slots: &[SlotRange], overrides: &[ParamOverride]) -> Vec<String> {
    let mut parts: Vec<String> = slots
        .iter()
        .map(|s| format!("slot '{}' of piece {}{} ({} to {})", s.slot, s.piece, if s.mirrored { " mirrored" } else { "" }, format_station(s.start, 2), format_station(s.end, 2)))
        .collect();
    parts.extend(overrides.iter().map(|o| format!("override {} = {} of piece {}", o.name, o.value, o.piece)));
    parts
}

/// Merge region `k` with the one after it (the list is in station order):
/// one region from `k`'s start to the next one's end, any gap between them
/// included. It keeps `k`'s assembly, frequency and overrides. When both
/// have the same assembly the next one's slot choices are kept too (a
/// choice that carries on the same line where `k`'s ended is joined to it);
/// with another assembly they belong to its slots and are dropped. What was
/// dropped is returned for a note.
pub fn merge_with_next(regions: &mut Vec<Region>, k: usize) -> Result<MergeDropped, Refused> {
    if k >= regions.len() {
        return Err(Refused::NoSuchRegion);
    }
    if k + 1 >= regions.len() {
        return Err(Refused::NoNext);
    }
    let next = regions.remove(k + 1);
    let r = &mut regions[k];
    let mut dropped = MergeDropped::default();
    r.end = next.end;
    if next.frequency.is_some() && next.frequency != r.frequency {
        dropped.frequency = next.frequency;
    }
    if next.assembly.eq_ignore_ascii_case(&r.assembly) {
        for s in next.slots.ranges {
            let same_slot = |x: &SlotRange| x.piece == s.piece && x.slot == s.slot && x.mirrored == s.mirrored;
            if r.slots.ranges.iter().any(|x| same_slot(x) && x.start == s.start && x.end == s.end && x.line == s.line) {
                // The split's copy of the same choice.
                continue;
            }
            if let Some(joined) = r.slots.ranges.iter_mut().find(|x| same_slot(x) && x.line == s.line && (x.end - s.start).abs() < 1e-6) {
                joined.end = s.end;
            } else if r.slots.ranges.iter().any(|x| same_slot(x) && x.start < s.end && s.start < x.end) {
                // It would overlap a choice of the first region, which wins.
                dropped.slots.push(s);
            } else {
                r.slots.ranges.push(s);
            }
        }
        dropped.overrides = next.overrides.into_iter().filter(|o| !r.overrides.iter().any(|x| x.piece == o.piece && x.name == o.name && x.value == o.value)).collect();
    } else {
        dropped.slots = next.slots.ranges;
        dropped.overrides = next.overrides;
    }
    Ok(dropped)
}

/// Move region `k`'s ends to `start` and `end` (displayed stations). Refused,
/// with the build's own reason, when the end is not after the start, an end
/// is off the alignment or in a station equation's gap, or the region would
/// overlap another (they may touch). The list is sorted by start again;
/// returns the region's new index.
pub fn set_bounds(regions: &mut Vec<Region>, a: &Alignment, k: usize, start: f64, end: f64) -> Result<usize, Refused> {
    if k >= regions.len() {
        return Err(Refused::NoSuchRegion);
    }
    let mut edited = regions.clone();
    (edited[k].start, edited[k].end) = (start, end);
    // The frequency is not this edit's to judge: any positive one will do.
    if let Some((_, why)) = region_problems(a, &edited, 1.0).into_iter().find(|(n, why)| *n == k && !why.contains("frequency")) {
        return Err(Refused::Bounds(format!("Region {} to {}: {why}", bound_text(start), bound_text(end))));
    }
    let i = |s: f64| a.station_to_internal(s);
    let mut order: Vec<usize> = (0..edited.len()).collect();
    order.sort_by(|&p, &q| i(edited[p].start).total_cmp(&i(edited[q].start)));
    let at = order.iter().position(|&n| n == k).unwrap_or(k);
    *regions = order.into_iter().map(|n| edited[n].clone()).collect();
    Ok(at)
}

fn bound_text(s: f64) -> String {
    crate::alignment::fmt_station(s)
}

/// Give `region` assembly `name`, whose points use `uses`: the slot choices
/// that still fit (the same piece, slot and side, of the same kind) are
/// kept, the rest returned (dropped). Overrides belong to the old
/// assembly's pieces, so they are dropped too and named in the second list.
pub fn set_assembly(region: &mut Region, name: &str, uses: &[SlotUse]) -> (Vec<SlotRange>, Vec<ParamOverride>) {
    if region.assembly == name {
        return (Vec::new(), Vec::new());
    }
    let (kept, dropped) = region.slots.kept_for(uses);
    region.slots = kept;
    region.assembly = name.to_owned();
    (dropped, std::mem::take(&mut region.overrides))
}

/// Set (`Some`) or clear (`None`) the region's override of `name` of piece
/// `piece`. Overrides stay sorted by piece, then name.
pub fn set_override(region: &mut Region, piece: usize, name: &str, value: Option<crate::subassembly::ParameterValue>) {
    region.overrides.retain(|o| !(o.piece == piece && o.name == name));
    if let Some(value) = value {
        region.overrides.push(ParamOverride { piece, name: name.to_owned(), value });
        region.overrides.sort_by(|a, b| a.piece.cmp(&b.piece).then_with(|| a.name.cmp(&b.name)));
    }
}

/// The region's override of `name` of piece `piece`.
pub fn override_of(region: &Region, piece: usize, name: &str) -> Option<crate::subassembly::ParameterValue> {
    region.overrides.iter().find(|o| o.piece == piece && o.name == name).map(|o| o.value.clone())
}

/// What dropping `slots` and `overrides` lost, for a note; `None` when
/// nothing was.
pub fn dropped_note(slots: &[SlotRange], overrides: &[ParamOverride]) -> Option<String> {
    let parts = dropped_parts(slots, overrides);
    (!parts.is_empty()).then(|| format!("The new assembly does not use: {}. Dropped.", parts.join("; ")))
}

/// What a picked station snapped to (A5).
#[derive(Debug, Clone, PartialEq)]
pub enum Snap {
    /// An alignment geometry point: `BEG`, `END`, `PC`, `PT`, `TS`, `SC`,
    /// `CS`, `ST`, `PCC`, `SS` or `PI`.
    Geometry(&'static str),
    /// Another region's boundary.
    Boundary,
    /// Nothing near: rounded to 0.01 m.
    Rounded,
}

impl Snap {
    /// The short name the pick's label shows (empty when rounded).
    pub fn label(&self) -> &'static str {
        match self {
            Snap::Geometry(g) => g,
            Snap::Boundary => "RB",
            Snap::Rounded => "",
        }
    }
}

/// How close a pick has to come to a geometry point or a boundary to snap
/// to it, in metres along the alignment (A5).
pub const SNAP_DISTANCE: f64 = 1.0;

/// The alignment's geometry points: its start and end and every element
/// change, named by the elements on each side.
pub fn geometry_stations(a: &Alignment) -> Vec<(f64, &'static str)> {
    let mut out = vec![(a.sta_start, "BEG")];
    for w in a.elements.windows(2) {
        let name = match (w[0].type_name(), w[1].type_name()) {
            ("Line", "Curve") => "PC",
            ("Curve", "Line") => "PT",
            ("Line", "Spiral") => "TS",
            ("Spiral", "Curve") => "SC",
            ("Curve", "Spiral") => "CS",
            ("Spiral", "Line") => "ST",
            ("Curve", "Curve") => "PCC",
            ("Spiral", "Spiral") => "SS",
            _ => "PI",
        };
        out.push((w[1].sta_start(), name));
    }
    out.push((a.sta_end(), "END"));
    out
}

/// A raw picked station snapped (A5): to the nearest geometry point or
/// region boundary within [`SNAP_DISTANCE`] (a geometry point wins a tie),
/// otherwise rounded to 0.01 m; always within the alignment.
pub fn snap_station(a: &Alignment, raw: f64, boundaries: &[f64]) -> (f64, Snap) {
    let at = a.station_to_internal(raw);
    let mut best: Option<(f64, f64, Snap)> = None;
    let candidates = geometry_stations(a).into_iter().map(|(s, g)| (s, Snap::Geometry(g))).chain(boundaries.iter().map(|&s| (s, Snap::Boundary)));
    for (s, snap) in candidates {
        let d = (a.station_to_internal(s) - at).abs();
        if d <= SNAP_DISTANCE + 1e-9 && best.as_ref().is_none_or(|(bd, _, _)| d < *bd - 1e-9) {
            best = Some((d, s, snap));
        }
    }
    if let Some((_, s, snap)) = best {
        return (s, snap);
    }
    let lo = a.station_to_internal(a.sta_start);
    let hi = a.station_to_internal(a.sta_end());
    let rounded = a.internal_to_station(at.clamp(lo, hi));
    ((rounded * 100.0).round() / 100.0, Snap::Rounded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alignment::build::{from_pis, Pi};
    use crate::alignment::AlignmentData;
    use crate::corridor_slots::{SlotLine, SlotMap};
    use crate::subassembly::TargetKind;
    use crate::Point;

    /// A straight alignment, stations 0 to 400.
    fn road() -> Alignment {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 400.0), None)];
        Alignment::new(&AlignmentData { name: Some("Main".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
    }

    fn short_road() -> Alignment {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
        Alignment::new(&AlignmentData { name: Some("Short".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
    }

    fn region(start: f64, end: f64, assembly: &str) -> Region {
        Region { start, end, assembly: assembly.into(), frequency: None, slots: SlotMap::default(), overrides: Vec::new() }
    }

    fn slot(piece: usize, name: &str, start: f64, end: f64) -> SlotRange {
        SlotRange { piece, slot: name.into(), mirrored: false, start, end, line: SlotLine::Alignment { alignment: "Edge".into() } }
    }

    fn uses(piece: usize, name: &str, kind: TargetKind) -> SlotUse {
        SlotUse { piece, slot: name.into(), mirrored: false, kind, point: "P".into(), elevation: false }
    }

    fn spans(regions: &[Region]) -> Vec<(f64, f64, &str)> {
        regions.iter().map(|r| (r.start, r.end, r.assembly.as_str())).collect()
    }

    /// User, 2026-11-20: a region added past the corridor's end (or before
    /// its start) leaves no gap: the end region on that side stretches to
    /// meet it, keeping its own assembly, and the edit says what moved.
    #[test]
    fn add_over_beyond_the_corridor_stretches_the_end_region_to_meet_it() {
        let a = road();
        // Past the end: 0-100, then a region added at 150-200.
        let mut regions = vec![region(0.0, 60.0, "A"), region(60.0, 100.0, "B")];
        let done = add_over(&mut regions, &a, 150.0, 200.0, Some("N"), 10.0, "X").unwrap();
        assert_eq!(spans(&regions), [(0.0, 60.0, "A"), (60.0, 150.0, "B"), (150.0, 200.0, "N")]);
        assert_eq!(done.index, 2);
        assert_eq!(done.stretched, Some(Stretch { region: 1, end: true, from: 100.0, to: 150.0 }));
        assert_eq!(done.stretched.unwrap().text(), "region 2 stretched to meet it: its end moved from 0+100.00 to 0+150.00");
        assert_eq!((done.covered, done.trimmed, done.split), (0, 0, false));
        assert!(gaps(&regions, &a).iter().all(|(s, _)| *s >= 200.0), "no gap inside the corridor: {:?}", gaps(&regions, &a));

        // Before the start: 200-400, then a region added at 50-120.
        let mut regions = vec![region(200.0, 300.0, "A"), region(300.0, 400.0, "B")];
        let done = add_over(&mut regions, &a, 50.0, 120.0, Some("N"), 10.0, "X").unwrap();
        assert_eq!(spans(&regions), [(50.0, 120.0, "N"), (120.0, 300.0, "A"), (300.0, 400.0, "B")]);
        assert_eq!(done.index, 0);
        assert_eq!(done.stretched.as_ref().map(Stretch::text).as_deref(), Some("region 2 stretched to meet it: its start moved from 0+200.00 to 0+120.00"));

        // A gap made on purpose inside the corridor is not closed by a
        // region added in the middle of it.
        let mut regions = vec![region(0.0, 100.0, "A"), region(300.0, 400.0, "B")];
        let done = add_over(&mut regions, &a, 150.0, 200.0, Some("N"), 10.0, "X").unwrap();
        assert_eq!(spans(&regions), [(0.0, 100.0, "A"), (150.0, 200.0, "N"), (300.0, 400.0, "B")]);
        assert_eq!(done.stretched, None);

        // A refused range (under 1 m) stretches nothing.
        let mut regions = vec![region(0.0, 100.0, "A")];
        assert!(add_over(&mut regions, &a, 150.0, 150.5, None, 10.0, "X").is_err());
        assert_eq!(spans(&regions), [(0.0, 100.0, "A")]);
    }

    /// A bend with a 100 m curve: line, curve, line.
    fn bend() -> Alignment {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(300.0, 0.0), Some(100.0)), Pi::new(Point::new(300.0, 300.0), None)];
        Alignment::new(&AlignmentData { name: Some("Bend".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
    }

    #[test]
    fn geometry_points_are_named_by_the_elements_on_each_side() {
        let a = bend();
        let names: Vec<&str> = geometry_stations(&a).iter().map(|(_, n)| *n).collect();
        assert_eq!(names, ["BEG", "PC", "PT", "END"]);
        let g = geometry_stations(&a);
        assert!((g[1].0 - 200.0).abs() < 1e-6, "the PC of a 90° curve of R 100 is 100 m before the PI: {g:?}");
    }

    #[test]
    fn a_pick_snaps_to_a_geometry_point_or_a_boundary_within_a_metre_else_to_a_centimetre() {
        let a = bend();
        let pc = geometry_stations(&a)[1].0;
        assert_eq!(snap_station(&a, pc + 0.8, &[]), (pc, Snap::Geometry("PC")));
        assert_eq!(snap_station(&a, 120.4, &[120.0]), (120.0, Snap::Boundary));
        assert_eq!(snap_station(&a, 121.237, &[120.0]), (121.24, Snap::Rounded), "1.24 m away: no snap");
        // Both near: the nearer wins; a tie goes to the geometry point.
        assert_eq!(snap_station(&a, pc - 0.2, &[pc - 0.5]), (pc, Snap::Geometry("PC")));
        assert_eq!(snap_station(&a, pc - 0.25, &[pc - 0.5]), (pc, Snap::Geometry("PC")), "a tie");
        assert_eq!(snap_station(&a, pc - 0.45, &[pc - 0.5]), (pc - 0.5, Snap::Boundary));
        assert_eq!(snap_station(&a, 0.6, &[]), (0.0, Snap::Geometry("BEG")));
        assert_eq!(snap_station(&a, -30.0, &[]).0, 0.0, "before the start: the start");
        assert_eq!(Snap::Boundary.label(), "RB");
        assert_eq!(Snap::Rounded.label(), "");
    }

    #[test]
    fn a_split_makes_two_regions_with_the_same_assembly_slots_and_overrides() {
        let a = road();
        let mut whole = region(0.0, 400.0, "Road");
        whole.frequency = Some(5.0);
        whole.slots = SlotMap { ranges: vec![slot(1, "Edge", 0.0, 400.0)] };
        whole.overrides = vec![ParamOverride { piece: 1, name: "W".into(), value: 4.0.into() }];
        let mut regions = vec![whole.clone()];
        assert_eq!(split_at(&mut regions, &a, 150.0), Ok(1));
        assert_eq!(spans(&regions), [(0.0, 150.0, "Road"), (150.0, 400.0, "Road")]);
        for r in &regions {
            assert_eq!((r.frequency, &r.slots, &r.overrides), (whole.frequency, &whole.slots, &whole.overrides));
        }
        assert!(region_problems(&a, &regions, 10.0).is_empty(), "the halves touch, they do not overlap");
        // At an edge, between regions and off the alignment there is nothing to split.
        assert_eq!(split_at(&mut regions, &a, 150.0), Err(Refused::AtEdge(150.0)));
        assert_eq!(split_at(&mut regions, &a, 0.0), Err(Refused::AtEdge(0.0)));
        assert_eq!(split_at(&mut regions, &a, 900.0), Err(Refused::NoRegionAt(900.0)));
        assert!(split_at(&mut regions, &a, f64::NAN).is_err());
        assert_eq!(regions.len(), 2, "a refusal changes nothing");
        assert!(Refused::AtEdge(150.0).to_string().contains("0+150.00"), "{}", Refused::AtEdge(150.0));
    }

    #[test]
    fn a_delete_leaves_a_gap_and_add_fills_the_first_gap() {
        let a = road();
        let mut regions = vec![region(0.0, 100.0, "A"), region(100.0, 250.0, "B"), region(250.0, 400.0, "C")];
        regions[0].frequency = Some(2.0);
        regions[0].slots = SlotMap { ranges: vec![slot(1, "Edge", 0.0, 100.0)] };
        regions[0].overrides = vec![ParamOverride { piece: 1, name: "W".into(), value: 4.0.into() }];
        assert!(gaps(&regions, &a).is_empty());
        assert_eq!(add_range(&mut regions, &a, "X"), Err(Refused::NoGap));
        delete_range(&mut regions, 1).unwrap();
        assert_eq!(spans(&regions), [(0.0, 100.0, "A"), (250.0, 400.0, "C")]);
        assert_eq!(gaps(&regions, &a), [(100.0, 250.0)]);
        assert_eq!(region_at(&regions, &a, 180.0), None, "no region in the gap");
        // The new region takes after the one before it, without its overrides.
        assert_eq!(add_range(&mut regions, &a, "X"), Ok(1));
        assert_eq!(spans(&regions), [(0.0, 100.0, "A"), (100.0, 250.0, "A"), (250.0, 400.0, "C")]);
        assert_eq!(regions[1].frequency, Some(2.0));
        assert_eq!(regions[1].slots, regions[0].slots);
        assert!(regions[1].overrides.is_empty());
        // Gaps at the two ends; the first is filled first, after the region behind it.
        let mut ends = vec![region(50.0, 300.0, "B")];
        assert_eq!(gaps(&ends, &a), [(0.0, 50.0), (300.0, 400.0)]);
        assert_eq!(add_range(&mut ends, &a, "X"), Ok(0));
        assert_eq!(spans(&ends), [(0.0, 50.0, "B"), (50.0, 300.0, "B")]);
        // The last region stays.
        let mut one = vec![region(0.0, 400.0, "A")];
        assert_eq!(delete_range(&mut one, 0), Err(Refused::LastRegion));
        assert_eq!(delete_range(&mut one, 3), Err(Refused::NoSuchRegion));
        // With no region at all the fallback assembly is used.
        let mut none = Vec::new();
        assert_eq!(add_range(&mut none, &a, "X"), Ok(0));
        assert_eq!(spans(&none), [(0.0, 400.0, "X")]);
    }

    #[test]
    fn a_merge_spans_both_regions_and_keeps_what_fits() {
        // The two halves of a split merge back into what was split.
        let a = road();
        let mut whole = region(0.0, 400.0, "Road");
        whole.slots = SlotMap { ranges: vec![slot(1, "Edge", 0.0, 400.0)] };
        whole.overrides = vec![ParamOverride { piece: 1, name: "W".into(), value: 4.0.into() }];
        let mut regions = vec![whole.clone()];
        split_at(&mut regions, &a, 150.0).unwrap();
        assert!(merge_with_next(&mut regions, 0).unwrap().is_empty());
        assert_eq!(regions, [whole]);

        // The same assembly: the next one's choices carry on, joined where
        // they follow the same line; its other override and frequency go.
        let mut first = region(0.0, 100.0, "Road");
        first.slots = SlotMap { ranges: vec![slot(1, "Edge", 0.0, 100.0)] };
        let mut second = region(120.0, 300.0, "road");
        second.frequency = Some(5.0);
        second.slots = SlotMap { ranges: vec![slot(1, "Edge", 100.0, 250.0), slot(2, "Edge", 120.0, 300.0)] };
        second.overrides = vec![ParamOverride { piece: 1, name: "W".into(), value: 4.0.into() }];
        let mut regions = vec![first, second, region(300.0, 400.0, "C")];
        let dropped = merge_with_next(&mut regions, 0).unwrap();
        assert_eq!(spans(&regions), [(0.0, 300.0, "Road"), (300.0, 400.0, "C")], "the gap between them is covered");
        assert_eq!(regions[0].slots.ranges, [slot(1, "Edge", 0.0, 250.0), slot(2, "Edge", 120.0, 300.0)]);
        assert_eq!(dropped.overrides.len(), 1);
        assert_eq!(dropped.frequency, Some(5.0));
        assert!(dropped.slots.is_empty());
        let note = dropped.note().unwrap();
        assert!(note.contains("override W = 4 of piece 1") && note.contains("frequency of 5 m"), "{note}");
        assert_eq!(MergeDropped::default().note(), None);

        // Another assembly: the first one's wins, the next one's slots and overrides are dropped.
        let mut other = region(300.0, 400.0, "C");
        other.slots = SlotMap { ranges: vec![slot(1, "Ditch", 300.0, 400.0)] };
        regions[1] = other;
        let dropped = merge_with_next(&mut regions, 0).unwrap();
        assert_eq!(spans(&regions), [(0.0, 400.0, "Road")]);
        assert_eq!(dropped.slots, [slot(1, "Ditch", 300.0, 400.0)]);
        assert_eq!(regions[0].slots.ranges.len(), 2);
        assert_eq!(merge_with_next(&mut regions, 0), Err(Refused::NoNext));
        assert_eq!(merge_with_next(&mut regions, 4), Err(Refused::NoSuchRegion));
    }

    #[test]
    fn moved_ends_must_stay_in_order_on_the_alignment_and_clear_of_the_others() {
        let a = road();
        let start = vec![region(0.0, 100.0, "A"), region(100.0, 250.0, "B"), region(300.0, 400.0, "C")];
        let mut regions = start.clone();
        // Into the gap, up to the next region: they may touch.
        assert_eq!(set_bounds(&mut regions, &a, 1, 100.0, 300.0), Ok(1));
        assert_eq!(spans(&regions)[1], (100.0, 300.0, "B"));
        // An overlap is refused and names the other region.
        let e = set_bounds(&mut regions, &a, 1, 80.0, 300.0).unwrap_err().to_string();
        assert!(e.contains("Region 0+080.00 to 0+300.00: it overlaps the region 0+000.00 to 0+100.00"), "{e}");
        // The end before the start, an end off the alignment, a station that is no number.
        let e = set_bounds(&mut regions, &a, 1, 200.0, 150.0).unwrap_err().to_string();
        assert!(e.contains("the end must be after the start"), "{e}");
        let e = set_bounds(&mut regions, &a, 2, 300.0, 450.0).unwrap_err().to_string();
        assert!(e.contains("past the end of the alignment"), "{e}");
        let e = set_bounds(&mut regions, &a, 0, -10.0, 100.0).unwrap_err().to_string();
        assert!(e.contains("before the alignment's start"), "{e}");
        let e = set_bounds(&mut regions, &a, 0, f64::NAN, 100.0).unwrap_err().to_string();
        assert!(e.contains("must be numbers"), "{e}");
        assert_eq!(set_bounds(&mut regions, &a, 7, 0.0, 10.0), Err(Refused::NoSuchRegion));
        assert_eq!(spans(&regions), [(0.0, 100.0, "A"), (100.0, 300.0, "B"), (300.0, 400.0, "C")], "a refusal changes nothing");
        // A region moved past another keeps the list in station order.
        let mut regions = vec![region(0.0, 100.0, "A"), region(100.0, 250.0, "B")];
        assert_eq!(set_bounds(&mut regions, &a, 0, 300.0, 400.0), Ok(1));
        assert_eq!(spans(&regions), [(100.0, 250.0, "B"), (300.0, 400.0, "A")]);
        // A region whose own frequency is bad can still be moved: that is Save's to refuse.
        let mut regions = start;
        regions[0].frequency = Some(0.0);
        assert_eq!(set_bounds(&mut regions, &a, 0, 0.0, 50.0), Ok(0));
    }

    #[test]
    fn an_assembly_change_keeps_the_slots_that_fit_and_names_the_rest() {
        let mut r = region(0.0, 100.0, "Old");
        r.slots = SlotMap { ranges: vec![slot(1, "Edge", 0.0, 100.0), slot(2, "Edge", 0.0, 100.0), slot(1, "Ditch", 0.0, 100.0)] };
        r.overrides = vec![ParamOverride { piece: 1, name: "W".into(), value: 4.0.into() }];
        // Piece 1's Edge fits; piece 2 has none; Ditch is a surface slot now.
        let (dropped, overrides) = set_assembly(&mut r, "New", &[uses(1, "Edge", TargetKind::Offset), uses(1, "Ditch", TargetKind::Surface)]);
        assert_eq!(r.assembly, "New");
        assert_eq!(r.slots.ranges, vec![slot(1, "Edge", 0.0, 100.0)]);
        assert_eq!(dropped, vec![slot(2, "Edge", 0.0, 100.0), slot(1, "Ditch", 0.0, 100.0)]);
        assert!(r.overrides.is_empty());
        let note = dropped_note(&dropped, &overrides).unwrap();
        assert!(note.contains("slot 'Edge' of piece 2") && note.contains("slot 'Ditch' of piece 1") && note.contains("override W = 4"), "{note}");
        // The same assembly again changes nothing.
        assert_eq!(set_assembly(&mut r, "New", &[]), (Vec::new(), Vec::new()));
        assert_eq!(r.slots.ranges.len(), 1);
        assert_eq!(dropped_note(&[], &[]), None);
    }

    #[test]
    fn overrides_are_set_cleared_and_kept_sorted() {
        let mut r = region(0.0, 100.0, "A");
        set_override(&mut r, 2, "B", Some(1.0.into()));
        set_override(&mut r, 1, "Z", Some(2.0.into()));
        set_override(&mut r, 1, "A", Some(3.0.into()));
        set_override(&mut r, 1, "Z", Some(5.0.into()));
        let keys: Vec<(usize, &str, f64)> = r.overrides.iter().map(|o| (o.piece, o.name.as_str(), o.value.as_number().unwrap())).collect();
        assert_eq!(keys, [(1, "A", 3.0), (1, "Z", 5.0), (2, "B", 1.0)]);
        assert_eq!(override_of(&r, 1, "Z"), Some(5.0.into()));
        set_override(&mut r, 1, "Z", None);
        assert_eq!(override_of(&r, 1, "Z"), None);
        assert_eq!(r.overrides.len(), 2);
    }

    #[test]
    fn a_moved_end_takes_the_next_regions_start_with_it() {
        let a = short_road();
        let mut regions = vec![region(0.0, 40.0, "A"), region(40.0, 70.0, "B"), region(70.0, 100.0, "C")];
        move_end(&mut regions, &a, 0, 55.0).unwrap();
        assert_eq!(spans(&regions), [(0.0, 55.0, "A"), (55.0, 70.0, "B"), (70.0, 100.0, "C")]);
        move_start(&mut regions, &a, 2, 60.0).unwrap();
        assert_eq!(spans(&regions), [(0.0, 55.0, "A"), (55.0, 60.0, "B"), (60.0, 100.0, "C")]);
        assert!(gaps(&regions, &a).is_empty(), "no gap from a typed station");
        // An end may not swallow the neighbour, leave the alignment or turn round.
        let before = regions.clone();
        let why = move_end(&mut regions, &a, 0, 60.0).unwrap_err().to_string();
        assert!(why.contains("Merge with next"), "{why}");
        assert!(move_start(&mut regions, &a, 1, 0.0).unwrap_err().to_string().contains("previous region"));
        assert!(move_end(&mut regions, &a, 2, 150.0).is_err());
        assert!(move_end(&mut regions, &a, 1, 50.0).is_err(), "before its own start");
        assert!(move_end(&mut regions, &a, 9, 50.0) == Err(Refused::NoSuchRegion));
        assert_eq!(regions, before, "a refusal changes nothing");
    }

    #[test]
    fn the_last_end_and_the_first_start_move_alone_and_leave_the_rest_uncovered() {
        let a = short_road();
        let mut regions = vec![region(0.0, 40.0, "A"), region(40.0, 100.0, "B")];
        move_end(&mut regions, &a, 1, 80.0).unwrap();
        move_start(&mut regions, &a, 0, 10.0).unwrap();
        assert_eq!(spans(&regions), [(10.0, 40.0, "A"), (40.0, 80.0, "B")]);
        assert_eq!(gaps(&regions, &a), [(0.0, 10.0), (80.0, 100.0)]);
        // The alignment's end typed as the box shows it is that end.
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.004), None)];
        let odd = Alignment::new(&AlignmentData { name: Some("Odd".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let mut one = vec![region(0.0, 80.0, "A")];
        move_end(&mut one, &odd, 0, 100.0).unwrap();
        assert_eq!(one[0].end, odd.built_sta_end());
        assert!(gaps(&one, &odd).is_empty(), "no sliver left uncovered");
        // Regions that do not touch are moved alone too.
        let mut apart = vec![region(0.0, 30.0, "A"), region(50.0, 100.0, "B")];
        move_end(&mut apart, &a, 0, 35.0).unwrap();
        assert_eq!(spans(&apart), [(0.0, 35.0, "A"), (50.0, 100.0, "B")]);
        assert!(move_end(&mut apart, &a, 0, 60.0).is_err(), "it may not overlap the next");
    }

    #[test]
    fn add_region_splits_the_selected_region_when_nothing_is_uncovered() {
        let a = short_road();
        let mut regions = vec![region(0.0, 40.0, "A"), region(40.0, 100.0, "B")];
        regions[1].frequency = Some(5.0);
        regions[1].slots.ranges.push(slot(1, "Edge", 40.0, 100.0));
        set_override(&mut regions[1], 1, "Width", Some(4.0.into()));
        // At its mid-station with no station given, or one not inside it.
        assert_eq!(add_plan(&regions, &a, 1, None).unwrap(), AddPlan::Split { region: 1, at: 70.0 });
        assert_eq!(add_plan(&regions, &a, 1, Some(20.0)).unwrap(), AddPlan::Split { region: 1, at: 70.0 });
        assert_eq!(add_plan(&regions, &a, 1, Some(40.0)).unwrap(), AddPlan::Split { region: 1, at: 70.0 });
        // At the preview's station when that is inside it.
        let (k, plan) = add_region(&mut regions, &a, 1, Some(90.0), "X").unwrap();
        assert_eq!((k, plan), (2, AddPlan::Split { region: 1, at: 90.0 }));
        assert_eq!(spans(&regions), [(0.0, 40.0, "A"), (40.0, 90.0, "B"), (90.0, 100.0, "B")]);
        assert_eq!(regions[2].frequency, Some(5.0));
        assert_eq!(regions[2].slots, regions[1].slots);
        assert_eq!(regions[2].overrides, regions[1].overrides, "the copy keeps the overrides");
        assert!(gaps(&regions, &a).is_empty());
        assert_eq!(add_plan(&regions, &a, 7, None), Err(Refused::NoSuchRegion));
    }

    #[test]
    fn add_region_fills_an_uncovered_stretch_like_the_region_before_it() {
        let a = short_road();
        let mut regions = vec![region(0.0, 40.0, "A"), region(40.0, 80.0, "B")];
        regions[1].frequency = Some(2.0);
        assert_eq!(add_plan(&regions, &a, 0, Some(20.0)).unwrap(), AddPlan::Fill { start: 80.0, end: 100.0, like: Some(1) });
        let (k, _) = add_region(&mut regions, &a, 0, Some(20.0), "X").unwrap();
        assert_eq!(k, 2);
        assert_eq!(spans(&regions), [(0.0, 40.0, "A"), (40.0, 80.0, "B"), (80.0, 100.0, "B")]);
        assert_eq!(regions[2].frequency, Some(2.0));
        // A named stretch: the one at the start, like the region after it.
        let mut regions = vec![region(10.0, 40.0, "A"), region(40.0, 80.0, "B")];
        assert_eq!(fill_gap(&mut regions, &a, 80.0, "X"), Ok(2));
        assert_eq!(fill_gap(&mut regions, &a, 0.0, "X"), Ok(0));
        assert_eq!(spans(&regions), [(0.0, 10.0, "A"), (10.0, 40.0, "A"), (40.0, 80.0, "B"), (80.0, 100.0, "B")]);
        assert_eq!(fill_gap(&mut regions, &a, 50.0, "X"), Err(Refused::NoGap));
    }

    #[test]
    fn a_deleted_regions_stretch_goes_to_the_region_before_it() {
        let a = short_road();
        let mut regions = vec![region(0.0, 40.0, "A"), region(40.0, 70.0, "B"), region(70.0, 100.0, "C")];
        assert_eq!(delete_region(&mut regions, 1), Ok(0));
        assert_eq!(spans(&regions), [(0.0, 70.0, "A"), (70.0, 100.0, "C")]);
        // The first one's goes to the next; the last one's to the previous.
        assert_eq!(delete_region(&mut regions, 0), Ok(0));
        assert_eq!(spans(&regions), [(0.0, 100.0, "C")]);
        assert_eq!(delete_region(&mut regions, 0), Err(Refused::LastRegion));
        let mut regions = vec![region(0.0, 40.0, "A"), region(40.0, 100.0, "B")];
        assert_eq!(delete_region(&mut regions, 1), Ok(0));
        assert_eq!(spans(&regions), [(0.0, 100.0, "A")]);
        assert!(gaps(&regions, &a).is_empty());
        assert_eq!(delete_region(&mut regions, 4), Err(Refused::NoSuchRegion));
    }

    #[test]
    fn the_preview_station_is_kept_inside_the_selected_region() {
        let regions = vec![region(0.0, 40.0, "A"), region(40.0, 100.0, "B")];
        assert_eq!(preview_station(&regions, 0, Some(75.0)), 40.0);
        assert_eq!(preview_station(&regions, 1, Some(10.0)), 40.0);
        assert_eq!(preview_station(&regions, 1, Some(75.0)), 75.0);
        assert_eq!(preview_station(&regions, 1, None), 40.0);
        assert_eq!(preview_station(&regions, 1, Some(f64::NAN)), 40.0);
        assert_eq!(preview_station(&regions, 5, Some(12.0)), 12.0);
    }

    /// 2026-11-29 (workflow pass, B4): the windows open where the corridor
    /// has a section. `Cad_Test`'s profile starts at 1+001.23 on an
    /// alignment that starts at 1+000.
    #[test]
    fn the_first_section_station_is_the_region_start_moved_inside_the_profile() {
        use crate::profile::{Profile, Pvi};
        let a = road();
        let flat = |s0: f64, s1: f64| Profile::new(&[Pvi::new(s0, 10.0), Pvi::new(s1, 12.0)]).unwrap();
        let regions = vec![region(0.0, 40.0, "A"), region(40.0, 400.0, "B")];
        // The profile covers the start: the region's own start.
        assert_eq!(first_section_station(&a, &flat(0.0, 400.0), &regions), Some((0.0, FirstBy::RegionStart)));
        // It starts a little later: its first station, to the millimetre above.
        let (s, by) = first_section_station(&a, &flat(1.2304, 400.0), &regions).unwrap();
        assert_eq!(by, FirstBy::ProfileStart);
        assert!((s - 1.231).abs() < 1e-9, "{s}");
        assert!(flat(1.2304, 400.0).elevation_at(a.station_to_internal(s)).is_some());
        // A whole millimetre stays as it is.
        let (s, _) = first_section_station(&a, &flat(1.23, 400.0), &regions).unwrap();
        assert!((s - 1.23).abs() < 1e-9, "{s}");
        // It starts where the first region ends: that station, by the profile.
        assert_eq!(first_section_station(&a, &flat(40.0, 400.0), &regions), Some((40.0, FirstBy::ProfileStart)));
        let (s, by) = first_section_station(&a, &flat(55.5, 400.0), &regions).unwrap();
        assert_eq!((s, by), (55.5, FirstBy::ProfileStart));
        // Each region by itself: the second starts on its own start.
        assert_eq!(first_station_in(&a, &flat(1.23, 400.0), &regions[1]), Some((40.0, FirstBy::RegionStart)));
        assert_eq!(first_station_in(&a, &flat(55.5, 400.0), &regions[0]), None, "the profile covers none of region 1");
        // A gap in the profile at the region's start: where it picks up.
        let mut gapped = flat(0.0, 400.0);
        gapped.gaps.push([30.0, 60.0]);
        assert_eq!(first_station_in(&a, &gapped, &regions[1]), Some((60.0, FirstBy::ProfileStart)));
        // The profile ends before the regions, or there are none.
        assert_eq!(first_section_station(&a, &flat(0.0, 20.0), &regions[1..]), None);
        assert_eq!(first_section_station(&a, &flat(0.0, 400.0), &[]), None);
    }

    #[test]
    fn add_over_inside_one_region_splits_it_round_the_new_one() {
        let a = road();
        let mut whole = region(0.0, 400.0, "Road");
        whole.overrides = vec![ParamOverride { piece: 1, name: "W".into(), value: 4.0.into() }];
        let mut regions = vec![whole];
        let done = add_over(&mut regions, &a, 120.0, 340.0, Some("Wide"), 10.0, "X").unwrap();
        assert_eq!(spans(&regions), [(0.0, 120.0, "Road"), (120.0, 340.0, "Wide"), (340.0, 400.0, "Road")]);
        assert_eq!(done, AddOver { index: 1, covered: 0, trimmed: 0, split: true, like: Some(0), stretched: None });
        assert_eq!(regions[2].overrides.len(), 1, "both parts keep the overrides");
        assert!(regions[1].overrides.is_empty(), "the new one starts clean");
        // No assembly given: the one it lands in (A2).
        let mut regions = vec![region(0.0, 400.0, "Road")];
        add_over(&mut regions, &a, 100.0, 200.0, None, 10.0, "X").unwrap();
        assert_eq!(regions[1].assembly, "Road");
    }

    #[test]
    fn add_over_several_regions_trims_and_removes() {
        let a = road();
        let mut regions = vec![region(0.0, 100.0, "A"), region(100.0, 200.0, "B"), region(200.0, 300.0, "C"), region(300.0, 400.0, "D")];
        let done = add_over(&mut regions, &a, 50.0, 320.0, Some("N"), 10.0, "X").unwrap();
        assert_eq!(spans(&regions), [(0.0, 50.0, "A"), (50.0, 320.0, "N"), (320.0, 400.0, "D")]);
        assert_eq!((done.covered, done.trimmed, done.split, done.index), (2, 2, false, 1));
        // Exactly over one region: it is replaced.
        let mut regions = vec![region(0.0, 100.0, "A"), region(100.0, 200.0, "B")];
        let done = add_over(&mut regions, &a, 100.0, 200.0, Some("N"), 10.0, "X").unwrap();
        assert_eq!(spans(&regions), [(0.0, 100.0, "A"), (100.0, 200.0, "N")]);
        assert_eq!(done.covered, 1);
    }

    #[test]
    fn add_over_outside_extends_the_corridor_and_an_empty_list_takes_it() {
        let a = road();
        let mut regions = vec![region(0.0, 200.0, "A")];
        let done = add_over(&mut regions, &a, 200.0, 400.0, None, 10.0, "X").unwrap();
        assert_eq!(spans(&regions), [(0.0, 200.0, "A"), (200.0, 400.0, "A")]);
        assert_eq!(done.like, Some(0), "beside it: the nearest region's assembly");
        assert_eq!(done.stretched, None, "it touches the corridor: nothing to stretch");
        let mut none: Vec<Region> = Vec::new();
        add_over(&mut none, &a, 0.0, 150.0, None, 10.0, "Basic").unwrap();
        assert_eq!(spans(&none), [(0.0, 150.0, "Basic")]);
    }

    #[test]
    fn add_over_refuses_short_slivers_and_off_alignment_and_changes_nothing() {
        let a = road();
        let start = vec![region(0.0, 400.0, "Road")];
        let mut regions = start.clone();
        for (from, to, why) in [
            (100.0, 100.5, "at least 1 m"),
            (100.0, 105.0, "frequency step"),
            (200.0, 100.0, "past From"),
            (0.4, 100.0, "leaves 0.40 m"),
            (100.0, 399.5, "leaves 0.50 m"),
            (300.0, 450.0, "past the end of the alignment"),
            (f64::NAN, 100.0, "numbers"),
        ] {
            let e = add_over(&mut regions, &a, from, to, None, 10.0, "X").unwrap_err().to_string();
            assert!(e.contains(why), "{from}..{to}: {e}");
            assert_eq!(regions, start);
        }
        // A region's own frequency counts, not the corridor's.
        let mut fine = vec![Region { frequency: Some(2.0), ..region(0.0, 400.0, "Road") }];
        assert!(add_over(&mut fine, &a, 100.0, 105.0, None, 10.0, "X").is_ok());
        assert_eq!(fine[1].frequency, Some(2.0));
    }

    /// Review F1: a station typed a hair off a boundary (100.0004 for 100)
    /// is that boundary. It used to leave a 0.4 mm region standing beside
    /// the new one (too short for the 1 m rule to see, long enough for the
    /// build to place two sections on top of each other).
    #[test]
    fn add_over_a_hair_off_a_boundary_takes_the_boundary() {
        let a = road();
        let mut regions = vec![region(0.0, 100.0, "A"), region(100.0, 400.0, "B")];
        add_over(&mut regions, &a, 100.0004, 300.0006, Some("N"), 10.0, "X").unwrap();
        assert_eq!(spans(&regions), [(0.0, 100.0, "A"), (100.0, 300.0006, "N"), (300.0006, 400.0, "B")]);
        let mut regions = vec![region(0.0, 100.0, "A"), region(100.0, 400.0, "B")];
        add_over(&mut regions, &a, 50.0, 99.9996, Some("N"), 10.0, "X").unwrap();
        assert_eq!(spans(&regions), [(0.0, 50.0, "A"), (50.0, 100.0, "N"), (100.0, 400.0, "B")]);
        for r in &regions {
            assert!(r.end - r.start >= 1.0, "{r:?}");
        }
    }

    #[test]
    fn add_over_keeps_slots_only_for_the_same_assembly() {
        let a = road();
        let mut whole = region(0.0, 400.0, "Road");
        whole.slots = SlotMap { ranges: vec![slot(1, "Edge", 0.0, 400.0)] };
        let mut same = vec![whole.clone()];
        add_over(&mut same, &a, 100.0, 200.0, Some("Road"), 10.0, "X").unwrap();
        assert_eq!(same[1].slots, whole.slots);
        let mut other = vec![whole];
        add_over(&mut other, &a, 100.0, 200.0, Some("Wide"), 10.0, "X").unwrap();
        assert!(other[1].slots.ranges.is_empty());
    }

}
