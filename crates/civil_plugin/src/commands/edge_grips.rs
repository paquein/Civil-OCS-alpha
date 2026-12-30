// SPDX-License-Identifier: GPL-3.0-or-later
//! Edge grips: a triangle at the outer end of the outermost links of every
//! **selected** drawn corridor, at each corridor station, on each side (user,
//! 2026-11-20: "dragging a grip would be the equivalent to set a new target
//! on that station"). Declared in the same batch as the other plugin grips
//! ([`super::grip_pis`]), under the same switch as the region grips
//! (`RD_CORRGRIPS`; `RD_CORRGRIPS EDGE OFF` hides only these). Only the
//! selected corridors have them (grips everywhere were the clutter the
//! user complained of): the batch is declared again when the selection
//! changes, a drag keeps its corridor's grips whatever the selection does
//! meanwhile, and after the rebuild the corridor is selected again.
//!
//! The shape is the triangle of `docs/ux-interaction.md`: one value, set by
//! sliding. The value is the edge's offset at that station and the grip
//! slides along the section line (the host holds it to that axis), so a
//! drag can never change the station.
//!
//! Where the grips are comes from the corridor built from the project's
//! files, as a rebuild builds it (kept until a file of the project
//! changes). The grip sits on the outermost link end that is not found on
//! the ground: a daylight's catch point follows the ground and is not
//! dragged.
//!
//! Settling a drag makes or changes an **edge line**
//! (`civil_engine::corridor_edge`): through the dragged point, meeting the
//! edge as it is at the neighbouring grips. The outermost piece with an
//! offset slot on that side follows it; with no such slot the piece's
//! width parameter is overridden instead. The regions are split where the
//! edge line starts and ends. One version-history save (the corridor and
//! its edge lines; `RD_RESTORE LAST` takes it back), then the corridor
//! rebuilds and redraws in one undo step, or is only marked out of date
//! while auto rebuild is paused.
//!
//! `RD_CORREDGE [<corridor>] LIST | REMOVE <n>|ALL` lists and removes edge
//! lines; bare, it opens a dialog on the selected corridor (Civil
//! Properties' **Remove Edge** button).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use civil_engine::corridor::{CorridorData, CorridorSection, Rule, Side as RoadSide, DITCH_IN, DITCH_OUT};
use civil_engine::corridor_edge::{self as edge, Drag, EdgePoint};
use civil_engine::corridor_region_edit as edit;
use civil_engine::format::format_station;
use civil_engine::subassembly::TargetKind;
use civil_engine::update;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::{PluginGrip, PluginGripShape};

use super::*;
use crate::station_pick;

/// Never more edge grips than this, and never more plugin grips in all
/// than the host takes (4096 per plugin).
pub(super) const MAX_EDGE_GRIPS: usize = 2000;
pub(super) const MAX_PLUGIN_GRIPS: usize = 4096;
/// The edge stays this far from the alignment, on its own side.
const MIN_OFFSET: f64 = 0.05;
/// How far a width parameter is moved to see what it does to the edge.
const PROBE: f64 = 0.5;

/// At most this many selected entities are read to find the selected
/// corridors.
pub(super) const MAX_SELECTION: usize = 500;

/// The corridors that get edge grips, as (name, one drawn entity) in name
/// order: those with a drawn entity in `selection` (a selected corridor's
/// selection is its region tints, tagged `CORR`), and `keep`, the corridor
/// of a drag in progress. `tagged`: every drawn corridor's entities, by
/// lowercased name.
pub(super) fn chosen(tagged: &HashMap<String, Vec<Handle>>, selection: &[Handle], keep: Option<&str>) -> Vec<(String, Handle)> {
    if !grips_on() {
        return Vec::new();
    }
    let picked: HashSet<&Handle> = selection.iter().take(MAX_SELECTION).collect();
    let mut out: Vec<(String, Handle)> = tagged
        .iter()
        .filter(|(name, handles)| keep.is_some_and(|k| k.eq_ignore_ascii_case(name)) || handles.iter().any(|h| picked.contains(h)))
        .filter_map(|(name, handles)| Some((name.clone(), *handles.first()?)))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Select corridor `name` again after its redraw, unless it is selected:
/// its region tints (what a selected corridor's selection is), or its
/// region boundary lines when the style draws no tint.
pub(super) fn reselect(host: &mut dyn HostApi, name: &str) {
    let mine = |host: &dyn HostApi, h: Handle| Tag::read(host, h).is_some_and(|t| t.kind == "CORR" && t.name.eq_ignore_ascii_case(name));
    if host.selection().into_iter().take(MAX_SELECTION).any(|h| mine(host, h)) {
        return;
    }
    // One query of the region layer: a record read per entity on it was a
    // host request each (every corridor's boundaries, bars and tints).
    let handles: Vec<Handle> = draw::tagged_on_layers(host, &[crate::corrstyle::LAYER_CORR_RGN])
        .into_iter()
        .filter(|(_, t)| t.kind == "CORR" && t.name.eq_ignore_ascii_case(name))
        .map(|(h, _)| h)
        .collect();
    let Ok(list) = host.entities_batch(&handles) else { return };
    let tints: Vec<Handle> = handles.iter().zip(&list).filter(|(_, e)| e.as_ref().is_some_and(crate::objsel::is_region_tint)).map(|(h, _)| *h).collect();
    let pick = if tints.is_empty() { handles } else { tints };
    if !pick.is_empty() {
        let _ = host.set_selection(&pick);
    }
}

/// `RD_CORRGRIPS EDGE ON|OFF`: on by default, for the session.
#[cfg(not(test))]
static ON: AtomicBool = AtomicBool::new(true);

// Each test thread has its own switch (see `region_grips.rs`).
#[cfg(test)]
thread_local! {
    static ON: AtomicBool = const { AtomicBool::new(true) };
}

/// The session's switch (a test thread's own).
fn switch<T>(f: impl FnOnce(&AtomicBool) -> T) -> T {
    #[cfg(not(test))]
    return f(&ON);
    #[cfg(test)]
    return ON.with(|on| f(on));
}

pub fn grips_on() -> bool {
    switch(|on| on.load(Ordering::Relaxed)) && super::region_grips::grips_on()
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn side_index(side: RoadSide) -> usize {
    usize::from(side == RoadSide::Right)
}

fn side_word(side: RoadSide) -> &'static str {
    if side == RoadSide::Left { "left" } else { "right" }
}

/// The outer link end of one side of a section: its place in the section's
/// points and its offset (right positive).
#[derive(Clone, Debug, PartialEq)]
struct EdgeAt {
    point: usize,
    x: f64,
}

/// A corridor as built from the project, with its edge at each section.
pub(super) struct Built {
    c: CorridorData,
    a: Alignment,
    sections: Vec<CorridorSection>,
    /// Per section: the left and the right edge.
    edges: Vec<[Option<EdgeAt>; 2]>,
    /// The corridor's file, its edge lines and where its edges are.
    fingerprint: u64,
}

/// The edges of one section: on each side the outermost link end that is
/// not one of `found` (points found on the ground).
fn edges_of(s: &CorridorSection, found: &HashSet<String>) -> [Option<EdgeAt>; 2] {
    let mut out: [Option<EdgeAt>; 2] = [None, None];
    let on_ground = |name: &str| found.contains(name) || [DITCH_IN, DITCH_OUT].iter().any(|suffix| name.strip_suffix(suffix).is_some_and(|base| found.contains(base)));
    for &(i, j) in &s.placed.links {
        for k in [i, j] {
            let Some((name, x, _)) = s.placed.points.get(k) else { continue };
            if !x.is_finite() || x.abs() < 1e-6 || on_ground(name) {
                continue;
            }
            let slot = &mut out[usize::from(*x > 0.0)];
            if slot.as_ref().is_none_or(|e| x.abs() > e.x.abs()) {
                *slot = Some(EdgeAt { point: k, x: *x });
            }
        }
    }
    out
}

fn build(p: &Project, c: CorridorData, file: &edge::EdgeFile) -> Option<Built> {
    let a = Alignment::new(&p.alignment(&c.alignment).ok()?).ok()?;
    let sections = super::corridor_sections(p, &c).ok()?;
    let core = p.core();
    let mut found = HashSet::new();
    for n in c.assembly_names() {
        let (asm, _) = core.resolve_assembly_variant(&n, &[]).ok()?;
        for pt in asm.components.iter().flat_map(|k| &k.points) {
            if matches!(pt.rule, Rule::SlopeToSurface { .. } | Rule::SideSlope { .. } | Rule::DeltaXOnSurface { .. }) {
                found.insert(pt.name.clone());
            }
        }
    }
    let edges: Vec<[Option<EdgeAt>; 2]> = sections.iter().map(|s| edges_of(s, &found)).collect();
    let mm = |v: f64| (v * 1000.0).round() as i64;
    let places: Vec<(i64, Option<i64>, Option<i64>)> = sections.iter().zip(&edges).map(|(s, e)| (mm(s.station), e[0].as_ref().map(|e| mm(e.x)), e[1].as_ref().map(|e| mm(e.x)))).collect();
    let fingerprint = fnv(format!("{}\0{}\0{places:?}", serde_json::to_string(&c).ok()?, serde_json::to_string(file).ok()?).as_bytes());
    Some(Built { c, a, sections, edges, fingerprint })
}

type Kept = HashMap<String, (u64, Option<Arc<Built>>)>;

/// The last build of each corridor, by project folder and name, with the
/// stamp of the project's files it was built from.
static CACHE: Mutex<Option<Kept>> = Mutex::new(None);

/// Forget every kept build (after a save of ours: the next declaration
/// builds again whatever the files' times say).
pub(super) fn forget() {
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Corridor `name` built from the project (kept until a file of the
/// project changes); `None` when it or one of its inputs cannot be built.
fn built(p: &Project, name: &str, project_stamp: u64) -> Option<Arc<Built>> {
    let c = p.corridors().into_iter().find(|c| c.name.eq_ignore_ascii_case(name))?;
    let file = edge::read(&p.dir, &c.name);
    let stamp = project_stamp ^ fnv(format!("{}\0{}", serde_json::to_string(&c).ok()?, serde_json::to_string(&file).ok()?).as_bytes());
    let key = format!("{}\0{}", p.dir.display(), c.name.to_lowercase());
    if let Some((s, b)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Kept::new).get(&key) {
        if *s == stamp {
            return b.clone();
        }
    }
    let b = build(p, c, &file).map(Arc::new);
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Kept::new).insert(key, (stamp, b.clone()));
    b
}

/// What a declared edge grip means.
#[derive(Clone, Debug)]
pub(super) struct EdgeDeclared {
    pub corridor: String,
    pub side: RoadSide,
    /// The section's displayed station.
    pub station: f64,
    pub anchor: Handle,
    pub fingerprint: u64,
    /// Every how many stations a grip was declared (1: at each).
    pub step: usize,
}

fn grip_id(name: &str, side: RoadSide, station: f64) -> u64 {
    fnv(format!("EDGE\0{}\0{}\0{station:.3}", name.to_lowercase(), side_index(side)).as_bytes())
}

/// The sections that get grips when only every `step`-th does: the first,
/// every `step`-th after it, and the last.
pub(super) fn kept(len: usize, step: usize) -> Vec<usize> {
    let mut v: Vec<usize> = (0..len).step_by(step.max(1)).collect();
    if len > 0 && v.last() != Some(&(len - 1)) {
        v.push(len - 1);
    }
    v
}

/// The edge grips of the drawn corridors `anchors` (name, one drawn
/// entity), at most `budget` of them: with more stations than that, every
/// second, third… station gets grips, on all corridors alike.
pub(super) fn grips_for(p: &Project, anchors: impl IntoIterator<Item = (String, Handle)>, budget: usize) -> (Vec<PluginGrip>, HashMap<u64, EdgeDeclared>) {
    let mut grips = Vec::new();
    let mut declared = HashMap::new();
    let budget = budget.min(MAX_EDGE_GRIPS);
    if !grips_on() || budget == 0 {
        return (grips, declared);
    }
    let stamp = crate::region_live_watch::project_stamp(&p.dir);
    let builts: Vec<(Arc<Built>, Handle)> = anchors.into_iter().filter_map(|(name, anchor)| Some((built(p, &name, stamp)?, anchor))).collect();
    let count = |step: usize| -> usize { builts.iter().map(|(b, _)| kept(b.sections.len(), step).iter().map(|&k| b.edges[k].iter().flatten().count()).sum::<usize>()).sum() };
    let longest = builts.iter().map(|(b, _)| b.sections.len()).max().unwrap_or(0);
    let mut step = count(1).div_ceil(budget).max(1);
    while count(step) > budget && step < longest {
        step += 1;
    }
    'all: for (b, anchor) in &builts {
        for k in kept(b.sections.len(), step) {
            let s = &b.sections[k];
            let Ok((_, left)) = b.a.orthogonal_at_station(s.station, civil_engine::alignment::Side::Left) else { continue };
            for side in [RoadSide::Left, RoadSide::Right] {
                let Some(e) = &b.edges[k][side_index(side)] else { continue };
                let Some((at, _)) = s.world.get(e.point) else { continue };
                if grips.len() >= budget {
                    break 'all;
                }
                let id = grip_id(&b.c.name, side, s.station);
                grips.push(PluginGrip {
                    grip_id: id,
                    anchor: Some(*anchor),
                    point: [at.e, at.n, 0.0],
                    // Along the section line: the station cannot change.
                    axis: Some([-left.e, -left.n, 0.0]),
                    shape: PluginGripShape::Triangle,
                    xy_plane: false,
                });
                declared.insert(id, EdgeDeclared { corridor: b.c.name.clone(), side, station: s.station, anchor: *anchor, fingerprint: b.fingerprint, step });
            }
        }
    }
    (grips, declared)
}

/// What a drag changes.
#[derive(Debug, Clone, PartialEq)]
enum Mode {
    /// An offset slot: its placed point, and that point's offset here.
    Slot { piece: usize, slot: String, mirrored: bool, point: String, x: f64 },
    /// A width parameter: its value here, and how far the edge moves per
    /// unit of it.
    Width { piece: usize, mirrored: bool, parameter: String, value: f64, gain: f64 },
}

/// An edge grip's drag in progress.
pub(super) struct EdgeDrag {
    pub declared: EdgeDeclared,
    built: Arc<Built>,
    /// The dragged section, and the sections of the neighbouring grips.
    k: usize,
    prev: Option<usize>,
    next: Option<usize>,
    /// By width: where the dragged width stops holding.
    hold: Option<Hold>,
    at: EdgeAt,
    /// The section line in the drawing: its point on the alignment and the
    /// unit vector to the right.
    center: [f64; 2],
    right: [f64; 2],
    assembly: String,
    mode: Mode,
    text_height: f64,
    noted: bool,
}

/// By width, the corridor station after the dragged one: its section line
/// in the drawing (the point on the alignment, the unit vector to the
/// right) and how far along it is from the dragged station to the next
/// grip (0 to 1). The dragged width holds up to it (user-choices A5).
struct Hold {
    center: [f64; 2],
    right: [f64; 2],
    along: f64,
}

/// (piece counted from 1, mirrored copy) of each component of the assembly
/// `file` resolves to, in order.
fn component_pieces(file: &civil_engine::subassembly::AssemblyFile) -> Vec<(usize, bool)> {
    let mut out = Vec::new();
    for (i, piece) in file.pieces.iter().enumerate() {
        out.push((i + 1, false));
        if piece.mirror {
            out.push((i + 1, true));
        }
    }
    out
}

/// Check the declaration against the drawing and the project and start the
/// drag; every refusal says what is out of date or why the edge can't move.
pub(super) fn begin(host: &mut dyn HostApi, decl: &EdgeDeclared) -> Result<EdgeDrag, String> {
    let name = &decl.corridor;
    match Tag::read(host, decl.anchor) {
        Some(tag) if tag.kind == "CORR" && tag.name.eq_ignore_ascii_case(name) => {}
        _ => return Err(format!("{} RD_REBUILD {name} draws a corridor that is not drawn.", super::grip_pis::stale_grip(&format!("the drawing of corridor '{name}'")))),
    }
    let p = project::current(host).map_err(|e| format!("the grip cannot read the project: {e}"))?;
    let stale = || super::grip_pis::stale_grip(&format!("corridor '{name}'"));
    let built = built(&p, name, crate::region_live_watch::project_stamp(&p.dir)).ok_or_else(stale)?;
    if built.fingerprint != decl.fingerprint {
        return Err(stale());
    }
    let (a, sections) = (&built.a, &built.sections);
    let i = |s: f64| a.station_to_internal(s);
    let k = sections.iter().position(|s| (i(s.station) - i(decl.station)).abs() < 1e-6).ok_or_else(stale)?;
    let side = side_index(decl.side);
    let at = built.edges[k][side].clone().ok_or_else(stale)?;
    // The neighbouring grips, when no gap between regions lies between.
    let grips = kept(sections.len(), decl.step);
    let j = grips.iter().position(|&g| g == k).ok_or_else(stale)?;
    let prev = grips[..j].iter().rev().copied().find(|&g| built.edges[g][side].is_some()).filter(|&g| !sections[g + 1..=k].iter().any(|s| s.gap_before));
    let next = grips[j + 1..].iter().copied().find(|&g| built.edges[g][side].is_some()).filter(|&g| !sections[k + 1..=g].iter().any(|s| s.gap_before));
    let (on, left) = a.orthogonal_at_station(decl.station, civil_engine::alignment::Side::Left).map_err(|e| e.to_string())?;
    let regions = built.c.effective_regions(a);
    let r = edit::region_at(&regions, a, decl.station).ok_or_else(stale)?;
    let region = &regions[r];
    let core = p.core();
    let (asm, uses) = core.resolve_assembly_variant(&region.assembly, &region.overrides).map_err(|e| e.to_string())?;
    let placed = &sections[k].placed;
    let same_side = |x: f64| x.abs() > 1e-6 && (x > 0.0) == (at.x > 0.0);
    // The outermost offset slot on this side takes the edge.
    let slot = uses
        .iter()
        .filter(|u| u.kind == TargetKind::Offset && !u.elevation)
        .filter_map(|u| Some((u, placed.get(&u.point)?.0)))
        .filter(|(_, x)| same_side(*x) && x.abs() <= at.x.abs() + 1e-6)
        .max_by(|x, y| x.1.abs().total_cmp(&y.1.abs()));
    let mode = match slot {
        Some((u, x)) => Mode::Slot { piece: u.piece, slot: u.slot.clone(), mirrored: u.mirrored, point: u.point.clone(), x },
        None => {
            // No slot: the width parameter of the piece the edge belongs to.
            let point = &placed.points[at.point].0;
            let (file, subs) = core.load_assembly_copy(&region.assembly).map_err(|e| e.to_string())?;
            let component = asm.components.iter().position(|c| c.points.iter().any(|q| &q.name == point)).ok_or("the edge's point is not a point of the assembly")?;
            let (piece, mirrored) = *component_pieces(&file).get(component).ok_or("the edge's piece is not in the assembly file")?;
            let def = &file.pieces[piece - 1];
            let sub = civil_engine::subassembly::find_subassembly(&subs, &def.subassembly).map_err(|e| e.to_string())?;
            let mut candidates: Vec<(String, f64)> = sub
                .parameters
                .iter()
                .filter(|q| q.kind.is_number())
                .filter_map(|q| {
                    let value = edit::override_of(region, piece, &q.name).or_else(|| def.values.iter().find(|v| v.name == q.name).map(|v| v.value.clone())).unwrap_or_else(|| q.value.clone());
                    Some((q.name.clone(), value.as_number()?))
                })
                .collect();
            candidates.sort_by_key(|(n, _)| !n.to_lowercase().contains("width"));
            let mut picked = None;
            for (parameter, value) in candidates.into_iter().take(8) {
                let mut probe = CorridorData { regions: regions.clone(), ..built.c.clone() };
                edit::set_override(&mut probe.regions[r], piece, &parameter, Some((value + PROBE).into()));
                let Ok(section) = core.corridor_preview(&probe, decl.station) else { continue };
                let Some((x, _)) = section.placed.get(point) else { continue };
                let gain = (x - at.x) / PROBE;
                if gain.is_finite() && gain.abs() > 1e-3 {
                    picked = Some(Mode::Width { piece, mirrored, parameter, value, gain });
                    break;
                }
            }
            picked.ok_or_else(|| format!("this side of '{}' has no offset target and no width parameter that moves its edge: change the assembly in the composer (RD_CORREDIT)", region.assembly))?
        }
    };
    // Refused before the drag, not at the drop.
    if matches!(mode, Mode::Width { .. }) && next.is_none() {
        return Err(edge::no_width_at_the_end(&region.assembly));
    }
    // By width: the section line of the next corridor station, where the
    // dragged width stops holding (the preview's step).
    let hold = match (&mode, next) {
        (Mode::Width { .. }, Some(g)) => sections.get(k + 1).and_then(|s| {
            let (c, l) = a.orthogonal_at_station(s.station, civil_engine::alignment::Side::Left).ok()?;
            let (x0, x1, x) = (i(sections[k].station), i(sections[g].station), i(s.station));
            Some(Hold { center: [c.e, c.n], right: [-l.e, -l.n], along: if x1 - x0 > 1e-9 { (x - x0) / (x1 - x0) } else { 1.0 } })
        }),
        _ => None,
    };
    Ok(EdgeDrag {
        declared: decl.clone(),
        k,
        prev,
        next,
        hold,
        at,
        center: [on.e, on.n],
        right: [-left.e, -left.n],
        assembly: region.assembly.clone(),
        mode,
        text_height: p.label_set_for(&built.c.alignment).text_height,
        noted: false,
        built: Arc::clone(&built),
    })
}

impl EdgeDrag {
    /// The offset of a drawing point along the section line, right positive.
    fn offset_at(&self, pt: [f64; 3]) -> f64 {
        (pt[0] - self.center[0]) * self.right[0] + (pt[1] - self.center[1]) * self.right[1]
    }

    fn on_line(&self, o: f64) -> [f64; 3] {
        [self.center[0] + self.right[0] * o, self.center[1] + self.right[1] * o, 0.0]
    }

    /// The drawing point of the edge at section `g`.
    fn edge_point(&self, g: usize) -> Option<[f64; 3]> {
        let e = self.built.edges[g][side_index(self.declared.side)].as_ref()?;
        let (at, _) = self.built.sections[g].world.get(e.point)?;
        Some([at.e, at.n, 0.0])
    }

    /// Why the edge can't go to offset `o`.
    fn refusal(&self, o: f64) -> Option<String> {
        let sign = if self.declared.side == RoadSide::Left { -1.0 } else { 1.0 };
        let crosses = match &self.mode {
            Mode::Slot { x, .. } => (x + (o - self.at.x)) * sign < MIN_OFFSET,
            Mode::Width { value, gain, .. } => value + (o - self.at.x) / gain <= 1e-6,
        };
        (!o.is_finite() || o * sign < MIN_OFFSET || crosses).then(|| format!("the {} edge stays on its side of the alignment", side_word(self.declared.side)))
    }

    /// The preview at the cursor: the new edge from the neighbouring grips'
    /// edge points through the cursor, and the offset there (red where the
    /// drop would be refused, with the reason once). By width a grey step
    /// besides: the plan's edge is that straight run (the corridor is built
    /// at its stations), but the width itself holds whole up to the next
    /// station and ends there, which a section cut between the two shows.
    pub(super) fn moving(&mut self, pt: [f64; 3]) -> (Vec<PreviewWire>, Option<String>) {
        let o = self.offset_at(pt);
        let here = self.on_line(o);
        let mut line: Vec<[f64; 3]> = Vec::new();
        line.extend(self.prev.and_then(|g| self.edge_point(g)));
        line.push(here);
        let next = self.next.and_then(|g| self.edge_point(g));
        line.extend(next);
        let mut wires = Vec::new();
        if line.len() > 1 {
            wires.push(PreviewWire::Polyline { points: line, color: Some(station_pick::TICK) });
        }
        if let (Some(hold), Some(next)) = (&self.hold, next) {
            // Out to the next station at the dragged offset, then back to
            // the drawn edge there.
            let held = [hold.center[0] + hold.right[0] * o, hold.center[1] + hold.right[1] * o, 0.0];
            let back = [here[0] + (next[0] - here[0]) * hold.along, here[1] + (next[1] - here[1]) * hold.along, 0.0];
            wires.push(PreviewWire::Polyline { points: vec![here, held, back], color: Some(station_pick::CONTEXT) });
        }
        // The section line, from the alignment to the new edge.
        wires.push(PreviewWire::Polyline { points: vec![self.on_line(0.0), here], color: Some(station_pick::CONTEXT) });
        let moved = o.abs() - self.at.x.abs();
        let text = format!("{:.3} {} {}{:.3}", o.abs(), if self.declared.side == RoadSide::Left { "L" } else { "R" }, if moved < 0.0 { "-" } else { "+" }, moved.abs());
        let h = self.text_height;
        wires.extend(station_pick::stroke_text(&text, [here[0] + 0.5 * h, here[1] + 0.5 * h], h, station_pick::TICK));
        match self.refusal(o) {
            None => (wires, None),
            Some(why) if !self.noted => {
                self.noted = true;
                (station_pick::refused(wires), Some(why))
            }
            Some(_) => (station_pick::refused(wires), None),
        }
    }

    /// The engine's drag for a settle at `pt`; `Ok(None)` when the edge did
    /// not move.
    fn drag_to(&self, pt: [f64; 3]) -> Result<Option<Drag>, String> {
        let o = self.offset_at(pt);
        if let Some(why) = self.refusal(o) {
            return Err(why);
        }
        if (o - self.at.x).abs() < 0.001 {
            return Ok(None);
        }
        let side = side_index(self.declared.side);
        let sections = &self.built.sections;
        let (slot, parameter, base, piece, mirrored) = match &self.mode {
            Mode::Slot { piece, slot, mirrored, .. } => (Some(slot.clone()), None, None, *piece, *mirrored),
            Mode::Width { piece, mirrored, parameter, value, .. } => (None, Some(parameter.clone()), Some(*value), *piece, *mirrored),
        };
        // The edge as it is at a neighbouring grip.
        let as_built = |g: usize| -> Option<EdgePoint> {
            let station = sections[g].station;
            match &self.mode {
                Mode::Slot { point, .. } => Some(EdgePoint { station, offset: sections[g].placed.get(point)?.0, value: None }),
                Mode::Width { value, .. } => Some(EdgePoint { station, offset: self.built.edges[g][side].as_ref()?.x, value: Some(*value) }),
            }
        };
        let station = sections[self.k].station;
        let at = match &self.mode {
            Mode::Slot { x, .. } => EdgePoint { station, offset: x + (o - self.at.x), value: None },
            Mode::Width { value, gain, .. } => EdgePoint { station, offset: o, value: Some(value + (o - self.at.x) / gain) },
        };
        Ok(Some(Drag {
            side: self.declared.side,
            assembly: self.assembly.clone(),
            piece,
            mirrored,
            slot,
            parameter,
            base,
            at,
            prev: self.prev.and_then(as_built),
            next: self.next.and_then(as_built),
        }))
    }
}

/// After a save of corridor `name`: rebuild and redraw it in one undo step,
/// or only mark it while auto rebuild is paused (F2).
fn after_save(host: &mut dyn HostApi, p: &Project, name: &str, undo: &str) -> Result<(), String> {
    forget();
    if !update::corridor_rebuilds(&p.dir, name) {
        let why = if update::auto_rebuild_on(&p.dir) { "its own rebuild after save is off" } else { "auto rebuild is paused" };
        host.push_output(&say_the_buttons(&format!("  Not rebuilt: {why}; RD_REBUILD rebuilds it.")));
        crate::stale_cue::sync_undo(host, p, Some(undo));
        return Ok(());
    }
    let fresh = p.corridors().into_iter().find(|x| x.name.eq_ignore_ascii_case(name)).ok_or("The corridor was saved but can't be read back")?;
    host.push_undo(&undo);
    let mut sum = update::Summary::default();
    super::rebuild::rebuild_corridors_into(host, p, &[fresh], &mut sum);
    host.bump_geometry();
    host.set_dirty();
    super::rebuild::push_summary(host, &sum);
    Ok(())
}

/// Settle `drag` at `pt`: the edge line is made or changed, saved through
/// the version history with the corridor, and the corridor rebuilds.
pub(super) fn settle(host: &mut dyn HostApi, drag: &EdgeDrag, pt: [f64; 3]) -> Result<(), String> {
    let Some(d) = drag.drag_to(pt)? else { return Ok(()) };
    let p = project::current(host)?;
    let core = p.core();
    let stored = core.corridor_stored(&drag.declared.corridor)?;
    if serde_json::to_value(&stored).ok() != serde_json::to_value(&drag.built.c).ok() {
        return Err(super::grip_pis::stale_grip(&format!("corridor '{}'", stored.name)));
    }
    let mut edited = stored.clone();
    let mut file = edge::read(&p.dir, &stored.name);
    let stations: Vec<f64> = drag.built.sections.iter().map(|s| s.station).collect();
    let done = edge::drag(&mut edited, &drag.built.a, &mut file, &d, &stations)?;
    civil_engine::history::apply_corridor_edges(&core, &stored, &edited, &file, "Edge grip")?;
    let o = drag.offset_at(pt);
    let station = format_station(d.at.station, 2);
    let how = match (done.regions, done.moved) {
        // A width dragged back to what the assembly gives.
        (0, _) => format!("as designed again: edge line {} is removed", done.name),
        (_, true) => format!("edge line {} follows", done.name),
        (_, false) => format!("new edge line {}", done.name),
    };
    host.push_info(&say_the_buttons(&format!(
        "Civil-OCS: corridor '{}': {} edge at {station} moved from {:.3} to {:.3} m ({how}). Saved (RD_RESTORE LAST takes it back).",
        stored.name,
        side_word(d.side),
        drag.at.x.abs(),
        o.abs()
    )));
    match &drag.mode {
        _ if done.regions == 0 => {}
        Mode::Slot { piece, slot, .. } => host.push_output(&say_the_buttons(&format!("  Slot '{slot}' of piece {piece} follows it in {}; RD_CORREDGE lists and removes edge lines.", plural(done.regions, "region")))),
        Mode::Width { piece, parameter, mirrored, .. } => {
            let both = *mirrored || core.load_assembly_copy(&drag.assembly).is_ok_and(|(f, _)| f.pieces.get(piece - 1).is_some_and(|q| q.mirror));
            host.push_output(&say_the_buttons(&format!(
                "  No offset target on this side: '{parameter}' of piece {piece} is {:.3} from {station}{}; RD_CORREDGE lists and removes edge lines.",
                d.at.value.unwrap_or_default(),
                if both { " (both sides: the piece is mirrored)" } else { "" }
            )));
        }
    }
    after_save(host, &p, &stored.name, &undo_label("Move corridor edge", &stored.name))
}

/// `RD_CORRGRIPS EDGE [ON|OFF]`: show or hide the edge grips only.
pub(super) fn corr_edge_grips(host: &mut dyn HostApi, args: &str) {
    let on = match args.trim().to_ascii_uppercase().as_str() {
        "" => !switch(|s| s.load(Ordering::Relaxed)),
        "ON" | "YES" => true,
        "OFF" | "NO" => false,
        other => {
            host.push_error(&format!("Civil-OCS: RD_CORRGRIPS EDGE takes ON or OFF, not '{other}'."));
            return;
        }
    };
    switch(|s| s.store(on, Ordering::Relaxed));
    host.push_info(&say_the_buttons(match (on, super::region_grips::grips_on()) {
        (true, true) => "Civil-OCS: corridor edge grips are on: select a corridor and drag a triangle at its edge to move the edge at that station.",
        (true, false) => "Civil-OCS: corridor edge grips are on, but all corridor grips are off (RD_CORRGRIPS brings them back).",
        (false, _) => "Civil-OCS: corridor edge grips are off for this session (RD_CORRGRIPS EDGE brings them back).",
    }));
}

/// What a typed `RD_CORREDGE` line asks for.
#[derive(Debug, Clone, PartialEq)]
enum Action {
    List,
    /// An edge line by number (from 1) or name (`E2`).
    Remove(String),
    RemoveAll,
}

/// (the action, the corridor named, or empty).
fn parse_args(args: &str) -> Result<(Action, String), String> {
    let words: Vec<&str> = args.split_whitespace().collect();
    let Some(v) = words.iter().rposition(|w| ["LIST", "REMOVE"].iter().any(|a| a.eq_ignore_ascii_case(w))) else {
        return Ok((Action::List, words.join(" ")));
    };
    let name = words[..v].join(" ");
    let rest = &words[v + 1..];
    if words[v].eq_ignore_ascii_case("LIST") {
        return if rest.is_empty() { Ok((Action::List, name)) } else { Err(format!("LIST takes nothing after it ('{}' given)", rest.join(" "))) };
    }
    match rest {
        [one] if one.eq_ignore_ascii_case("ALL") => Ok((Action::RemoveAll, name)),
        [one] => Ok((Action::Remove(one.trim_start_matches("N=").trim_start_matches("n=").to_owned()), name)),
        _ => Err("REMOVE needs the edge line's number or name (RD_CORREDGE LIST numbers them), or ALL".into()),
    }
}

/// The corridor a line names; with no name the selected one, else the only
/// one.
fn corridor_named(host: &dyn HostApi, p: &Project, name: &str) -> Result<CorridorData, String> {
    let corridors = p.corridors();
    let names: Vec<&str> = corridors.iter().map(|c| c.name.as_str()).collect();
    if corridors.is_empty() {
        return Err(format!("Project '{}' has no corridors. Make one with RD_CORRIDOR.", p.name));
    }
    let i = if !name.is_empty() {
        find_named(&names, name).ok_or_else(|| format!("No corridor named '{name}' (corridors: {}).", names.join(", ")))?
    } else if let Some(sel) = crate::panels::selected(host, p).corridor.and_then(|s| names.iter().position(|n| n.eq_ignore_ascii_case(&s))) {
        sel
    } else if corridors.len() == 1 {
        0
    } else {
        return Err(format!("Name the corridor, or select it (corridors: {}).", names.join(", ")));
    };
    Ok(corridors[i].clone())
}

/// The Remove Edge dialog: the edge lines of every corridor that has any.
struct EdgeDialog {
    /// (corridor, edge line name, its list text).
    lines: Vec<(String, String, String)>,
    chosen: usize,
}

impl InteractiveCommand for EdgeDialog {
    fn prompt(&self) -> String {
        "RD_CORREDGE:".into()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        Some(
            DialogDef::new("Remove Edge")
                .width(520.0)
                .with_control(DialogControl::InfoText {
                    text: "An edge line is what a dragged edge grip left: the corridor's edge follows it there. Removing it gives the regions back what they followed before and merges the regions it split.".into(),
                    align_h: None,
                })
                .with_control(DialogControl::Choice { id: "edge".into(), label: "Edge line:".into(), options: self.lines.iter().map(|(c, _, t)| format!("{c}: {t}")).collect(), default_index: self.chosen })
                .submit_label("Remove"),
        )
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else { return CommandStep::Done };
        let index = match values.get("edge") {
            Some(DialogValue::Choice { index, .. }) => *index,
            _ => self.chosen,
        };
        match self.lines.get(index) {
            Some((corridor, name, _)) => CommandStep::Dispatch(format!("RD_CORREDGE {corridor} REMOVE {name}")),
            None => CommandStep::Done,
        }
    }
}

/// `RD_CORREDGE [<corridor>] LIST | REMOVE <n>|<name>|ALL`: the corridor's
/// edge lines. Bare, the Remove Edge dialog.
pub fn corr_edge(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            let selected = crate::panels::selected(host, &p).corridor;
            let mut lines = Vec::new();
            let mut chosen = 0;
            let mut without = None;
            for c in p.corridors() {
                let edges = edge::read(&p.dir, &c.name).edges;
                if selected.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(&c.name)) {
                    chosen = lines.len();
                    if edges.is_empty() {
                        without = Some(c.name.clone());
                    }
                }
                lines.extend(edges.iter().map(|e| (c.name.clone(), e.name.clone(), e.listed(&c))));
            }
            if lines.is_empty() {
                host.push_info("Civil-OCS: no corridor has an edge line. Select a corridor and drag a triangle grip at its edge to make one.");
                return Ok(());
            }
            // The selected corridor has none: the dialog would open on
            // another corridor's edge line, one Enter from removing it.
            if let Some(name) = without {
                host.push_info(&say_the_buttons(&format!("Civil-OCS: corridor '{name}' has no edge line (drag a triangle grip at its edge to make one). RD_CORREDGE shows another corridor's.")));
                return Ok(());
            }
            host.start_interactive(crate::commands::polished(Box::new(EdgeDialog { chosen: chosen.min(lines.len() - 1), lines })));
            return Ok(());
        }
        let (action, name) = parse_args(args)?;
        let c = corridor_named(host, &p, &name)?;
        let mut file = edge::read(&p.dir, &c.name);
        let indices: Vec<usize> = match &action {
            Action::List => {
                if file.edges.is_empty() {
                    host.push_info(&format!("Civil-OCS: corridor '{}' has no edge lines (select it and drag a triangle grip at its edge to make one).", c.name));
                } else {
                    host.push_info(&format!("Civil-OCS: corridor '{}' has {}:", c.name, plural(file.edges.len(), "edge line")));
                    for (k, e) in file.edges.iter().enumerate() {
                        host.push_output(&format!("  {}. {}", k + 1, e.listed(&c)));
                    }
                }
                return Ok(());
            }
            Action::Remove(which) => {
                let i = match which.parse::<usize>() {
                    Ok(n) => n.checked_sub(1).filter(|i| *i < file.edges.len()),
                    Err(_) => file.edges.iter().position(|e| e.name.eq_ignore_ascii_case(which)),
                };
                vec![i.ok_or_else(|| format!("Corridor '{}' has no edge line '{which}' (RD_CORREDGE {} LIST shows them)", c.name, c.name))?]
            }
            Action::RemoveAll if file.edges.is_empty() => return Err(format!("Corridor '{}' has no edge lines", c.name)),
            Action::RemoveAll => (0..file.edges.len()).rev().collect(),
        };
        let core = p.core();
        let stored = core.corridor_stored(&c.name)?;
        let a = Alignment::new(&p.alignment(&stored.alignment)?).map_err(|e| e.to_string())?;
        let mut edited = stored.clone();
        let (mut gone, mut merged) = (Vec::new(), 0);
        for i in indices {
            let (e, n) = edge::remove(&mut edited, &a, &mut file, i)?;
            gone.push(e.name);
            merged += n;
        }
        civil_engine::history::apply_corridor_edges(&core, &stored, &edited, &file, "RD_CORREDGE")?;
        gone.reverse();
        host.push_info(&say_the_buttons(&format!(
            "Civil-OCS: corridor '{}': removed edge line {}; its regions follow what they did before{}. Saved (RD_RESTORE LAST takes it back).",
            stored.name,
            gone.join(", "),
            match merged {
                0 => String::new(),
                n => format!(", {n_split_region} merged back", n_split_region = plural(n, "split region")),
            }
        )));
        after_save(host, &p, &stored.name, &undo_label("Remove corridor edge", &stored.name))
    });
}

/// Per drawn corridor (lowercased name), what the region layer holds of
/// it: its region tints, and whether anything else of its regions (the
/// boundary lines and bars) is drawn.
#[derive(Clone)]
pub(super) struct RegionLayer {
    pub tints: HashMap<String, Vec<Handle>>,
    others: HashSet<String>,
}

/// One read of the region layer.
pub(super) fn region_layer(sender: &dyn ocs_plugin_api::host::PluginRequestSender) -> Result<RegionLayer, String> {
    Ok(region_layer_of(crate::history_watch::query_civil(sender, crate::corrstyle::LAYER_CORR_RGN)?.iter()))
}

/// [`RegionLayer`] of the region layer's entities, as a read handed them
/// over (each with its tag on it).
pub(super) fn region_layer_of<'a>(entities: impl IntoIterator<Item = &'a EntityType>) -> RegionLayer {
    let mut out = RegionLayer { tints: HashMap::new(), others: HashSet::new() };
    for e in entities {
        let Some(tag) = e.common().extended_data.get_record(draw::XDATA_APP).and_then(Tag::from_record) else { continue };
        if tag.kind != "CORR" {
            continue;
        }
        let key = tag.name.to_lowercase();
        if crate::objsel::is_region_tint(e) {
            out.tints.entry(key).or_default().push(e.common().handle);
        } else {
            out.others.insert(key);
        }
    }
    out
}

impl RegionLayer {
    /// The corridors among `before` (those that had tints) whose tints are
    /// gone while their region boundaries are still drawn: the Delete key
    /// on a selected corridor, whose selection is its tints (user-choices
    /// A1). A corridor erased or redrawn whole, or drawn with the regions
    /// switched off, has neither left and is not one of them.
    pub(super) fn lost(&self, before: &HashSet<String>) -> Vec<String> {
        let mut out: Vec<String> = before.iter().filter(|n| !self.tints.contains_key(*n) && self.others.contains(*n)).cloned().collect();
        out.sort();
        out
    }
}

/// Draw the region tints of corridors `names` again, as their last build
/// has them, in one undo group. A corridor that is out of date (its next
/// rebuild draws them), gone from the project or not buildable is left.
/// The corridors that got their tints back (as stored), with the handles.
pub(super) fn restore_tints(sender: &Arc<dyn ocs_plugin_api::host::PluginRequestSender>, p: &Project, names: &[String]) -> Result<Vec<(String, Vec<Handle>)>, String> {
    use ocs_plugin_api::ipc::protocol::{PluginRequest, PluginResponse};
    let mut jobs: Vec<(String, Vec<EntityType>)> = Vec::new();
    for name in names {
        let Some(b) = built(p, name, crate::region_live_watch::project_stamp(&p.dir)) else { continue };
        if civil_engine::corridor_state::read(&p.dir, &b.c.name).out_of_date.is_some() {
            continue;
        }
        let record = Tag::corridor(&b.c.name).record();
        let mut tints = crate::corrstyle::region_tints(&b.sections, &crate::corrstyle::DrawStyle::of(p, &b.c));
        for e in &mut tints {
            e.common_mut().extended_data.upsert_record(record.clone());
        }
        if !tints.is_empty() {
            jobs.push((b.c.name.clone(), tints));
        }
    }
    if jobs.is_empty() {
        return Ok(Vec::new());
    }
    crate::history_watch::request(sender.as_ref(), PluginRequest::BeginUndoGroup { label: "Civil-OCS: region tints drawn again".into() })?;
    let mut done = Vec::new();
    let mut failed = None;
    for (name, tints) in jobs {
        match crate::history_watch::request(sender.as_ref(), PluginRequest::AddEntities(tints)) {
            Ok(PluginResponse::Handles(handles)) => done.push((name, handles)),
            Ok(other) => failed = Some(format!("unexpected answer adding entities: {other:?}")),
            Err(e) => failed = Some(e),
        }
    }
    let _ = crate::history_watch::request(sender.as_ref(), PluginRequest::EndUndoGroup);
    match failed {
        Some(e) if done.is_empty() => Err(e),
        _ => Ok(done),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_parses_the_action_and_the_name_with_spaces() {
        assert_eq!(parse_args("Main Road").unwrap(), (Action::List, "Main Road".into()));
        assert_eq!(parse_args("Main Road LIST").unwrap(), (Action::List, "Main Road".into()));
        assert_eq!(parse_args("Main Road REMOVE 2").unwrap(), (Action::Remove("2".into()), "Main Road".into()));
        assert_eq!(parse_args("remove E1").unwrap(), (Action::Remove("E1".into()), String::new()));
        assert_eq!(parse_args("Main Road REMOVE all").unwrap(), (Action::RemoveAll, "Main Road".into()));
        assert!(parse_args("REMOVE").unwrap_err().contains("number or name"));
        assert!(parse_args("LIST 3").unwrap_err().contains("nothing after"));
    }

    #[test]
    fn only_selected_corridors_and_a_dragged_one_are_chosen() {
        let h = |n: u64| Handle::new(n);
        let tagged: HashMap<String, Vec<Handle>> = [("main road".to_owned(), vec![h(1), h(2)]), ("side road".to_owned(), vec![h(3), h(4)])].into();
        assert!(chosen(&tagged, &[], None).is_empty(), "nothing selected: no edge grips");
        assert_eq!(chosen(&tagged, &[h(4), h(9)], None), [("side road".to_owned(), h(3))]);
        assert_eq!(chosen(&tagged, &[h(2), h(3)], None).len(), 2);
        // A drag in progress keeps its corridor through a deselect.
        assert_eq!(chosen(&tagged, &[], Some("Main Road")), [("main road".to_owned(), h(1))]);
    }

    #[test]
    fn thinning_keeps_the_first_every_nth_and_the_last() {
        assert_eq!(kept(11, 1), (0..11).collect::<Vec<_>>());
        assert_eq!(kept(11, 3), [0, 3, 6, 9, 10]);
        assert_eq!(kept(11, 5), [0, 5, 10]);
        assert_eq!(kept(0, 2), Vec::<usize>::new());
    }
}
