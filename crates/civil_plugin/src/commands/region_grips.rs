// SPDX-License-Identifier: GPL-3.0-or-later
//! F1.6: a grip at every region boundary of every drawn corridor, the
//! corridor's two ends included (A8). Declared in the same batch as the
//! alignments' PI grips ([`super::grip_pis`]: a declaration replaces the
//! plugin's whole set), and re-declared with them after every command, a
//! settled drag and a drawing change that touches a corridor.
//!
//! A grip sits at the left end of the corridor's drawn region boundary
//! line (`C-CORR-RGN`), just outside the corridor where the region label
//! stands: OCS draws every plugin grip alike (no colour, no label), so the
//! place is what tells a region grip from the alignment's. With no boundary
//! line drawn (the style hides it), the grip sits two label heights left of
//! the alignment, clear of the alignment's own end grip. Dragging it projects the cursor to a station
//! on the alignment, snapped like the region picks (geometry points and the
//! other boundaries within 1 m, else 0.01 m), and shows the station tick
//! and label (red where the drop would be refused). Settling runs `RD_CORRREGION <corridor> MOVE AT= TO=`: one
//! save in the version history, the rebuild and the redraw in one undo
//! step. A boundary dragged onto or past its neighbour is refused with the
//! reason (merge the regions instead), and a grip whose corridor changed
//! since it was declared is refused, never guessed. `RD_CORRGRIPS OFF`
//! takes the grips away for the session; at most [`MAX_REGION_GRIPS`] are
//! declared (the host caps a plugin at 4096 grips, PI grips included).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use civil_engine::corridor::Region;
use civil_engine::corridor_region_edit as edit;
use civil_engine::format::format_station;
use ocs_plugin_api::host::{PluginGrip, PluginGripShape};

use super::*;
use crate::station_pick::StationPick;

/// Never more region grips than this (A8).
pub(super) const MAX_REGION_GRIPS: usize = 2000;
/// How far left of the alignment a grip sits, in label text heights.
const SIDE_HEIGHTS: f64 = 2.0;
/// The tick's reach each side while dragging (the corridor's width is not
/// stored; the same default as the region picks).
const TICK_HALF_WIDTH: f64 = 10.0;

/// `RD_CORRGRIPS ON|OFF`: on by default, for the session.
#[cfg(not(test))]
static ON: AtomicBool = AtomicBool::new(true);

// Tests run in parallel threads, and the hunts run every command bare
// (bare `RD_CORRGRIPS` switches the grips off): each test thread has its
// own switch, so one test never hides another's grips (a flaky "no edge
// grip" in the grip tests before).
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

/// What a declared region grip means.
#[derive(Clone, Debug)]
pub(super) struct RegionDeclared {
    pub corridor: String,
    /// The boundary's displayed station when it was declared.
    pub at: f64,
    pub anchor: Handle,
    /// The corridor's alignment and region stations then.
    pub fingerprint: u64,
}

/// A region boundary drag in progress.
pub(super) struct RegionDrag {
    pub declared: RegionDeclared,
    pick: StationPick,
    regions: Vec<Region>,
    /// A refusal was told once, not on every coalesced move.
    noted: bool,
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn fingerprint(alignment: &str, regions: &[Region]) -> u64 {
    let stations: Vec<(f64, f64)> = regions.iter().map(|r| (r.start, r.end)).collect();
    fnv(format!("{}\0{stations:?}", alignment.to_lowercase()).as_bytes())
}

/// The grip id of the boundary at `at` on corridor `name`: stable while the
/// boundary stays, so the host's diff keeps it.
fn grip_id(name: &str, at: f64) -> u64 {
    fnv(format!("REGION\0{}\0{at:.3}", name.to_lowercase()).as_bytes())
}

/// Every boundary's displayed station, in order, once each (a region's end
/// and the next one's start are one boundary).
pub(super) fn boundaries(regions: &[Region], a: &Alignment) -> Vec<f64> {
    let mut out: Vec<f64> = Vec::new();
    for r in regions {
        for s in [r.start, r.end] {
            if !out.iter().any(|&q| (a.station_to_internal(q) - a.station_to_internal(s)).abs() < 0.006) {
                out.push(s);
            }
        }
    }
    out.sort_by(|x, y| a.station_to_internal(*x).total_cmp(&a.station_to_internal(*y)));
    out
}

pub fn grips_on() -> bool {
    switch(|on| on.load(Ordering::Relaxed))
}

/// The drawn region boundary lines per corridor (lowercase name): their
/// plan end points.
pub(super) type BoundaryLines = HashMap<String, Vec<([f64; 2], [f64; 2])>>;

/// [`BoundaryLines`] from the drawing's entities (any; only the tagged
/// lines on `C-CORR-RGN` count).
pub(super) fn boundary_lines<'a>(entities: impl IntoIterator<Item = &'a EntityType>) -> BoundaryLines {
    let mut out = BoundaryLines::new();
    for e in entities {
        let EntityType::Line(l) = e else { continue };
        if !l.common.layer.eq_ignore_ascii_case(crate::corrstyle::LAYER_CORR_RGN) {
            continue;
        }
        let Some(tag) = l.common.extended_data.get_record(draw::XDATA_APP).and_then(Tag::from_record) else { continue };
        if tag.kind == "CORR" {
            out.entry(tag.name.to_lowercase()).or_default().push(([l.start.x, l.start.y], [l.end.x, l.end.y]));
        }
    }
    out
}

/// Where the grip of the boundary at `at` goes: the end of its drawn
/// boundary line nearest `fallback` (the left side), else `fallback`.
fn grip_point(a: &Alignment, lines: &[([f64; 2], [f64; 2])], at: f64, fallback: [f64; 2]) -> [f64; 2] {
    let d = |p: [f64; 2], q: [f64; 2]| (p[0] - q[0]).hypot(p[1] - q[1]);
    lines
        .iter()
        .filter(|(p, q)| {
            let mid = Point::new((p[1] + q[1]) / 2.0, (p[0] + q[0]) / 2.0);
            a.station_offset(mid).is_some_and(|(s, _)| (a.station_to_internal(s) - a.station_to_internal(at)).abs() < 0.5)
        })
        .flat_map(|(p, q)| [*p, *q])
        .min_by(|p, q| d(*p, fallback).total_cmp(&d(*q, fallback)))
        .unwrap_or(fallback)
}

/// The region grips of the drawn corridors `anchors` (stored name or tag
/// spelling, one drawn entity), in the order given.
pub(super) fn grips_for(p: &Project, anchors: impl IntoIterator<Item = (String, Handle)>, lines: &BoundaryLines) -> (Vec<PluginGrip>, HashMap<u64, RegionDeclared>) {
    let mut grips = Vec::new();
    let mut declared = HashMap::new();
    if !grips_on() {
        return (grips, declared);
    }
    let corridors = p.corridors();
    'corridors: for (name, anchor) in anchors {
        let Some(c) = corridors.iter().find(|c| c.name.eq_ignore_ascii_case(&name)) else { continue };
        let Ok(data) = p.alignment(&c.alignment) else { continue };
        let Ok(a) = Alignment::new(&data) else { continue };
        let regions = c.effective_regions(&a);
        let fp = fingerprint(&c.alignment, &regions);
        let side = SIDE_HEIGHTS * p.label_set_for(&c.alignment).text_height;
        for at in boundaries(&regions, &a) {
            if grips.len() >= MAX_REGION_GRIPS {
                break 'corridors;
            }
            let Ok((on, left)) = a.orthogonal_at_station(at, civil_engine::alignment::Side::Left) else { continue };
            let id = grip_id(&c.name, at);
            let drawn = lines.get(&c.name.to_lowercase()).map(Vec::as_slice).unwrap_or_default();
            let point = grip_point(&a, drawn, at, [on.e + left.e * side, on.n + left.n * side]);
            grips.push(PluginGrip {
                grip_id: id,
                anchor: Some(anchor),
                point: [point[0], point[1], 0.0],
                axis: None,
                shape: PluginGripShape::Square,
                xy_plane: false,
            });
            declared.insert(id, RegionDeclared { corridor: c.name.clone(), at, anchor, fingerprint: fp });
        }
    }
    (grips, declared)
}

/// The regions after moving the boundary at `at` to `to`, or why not.
fn moved(regions: &[Region], a: &Alignment, at: f64, to: f64) -> Result<Vec<Region>, String> {
    let (k, end) = super::corridor_region::boundary_at(regions, a, at).ok_or_else(|| format!("no region starts or ends at {}", format_station(at, 2)))?;
    let mut out = regions.to_vec();
    if end {
        edit::move_end(&mut out, a, k, to).map_err(|e| e.to_string())?;
    } else {
        edit::move_start(&mut out, a, k, to).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// Check the declaration against the drawing and the project and start the
/// drag; every refusal says what is out of date.
pub(super) fn begin(host: &mut dyn HostApi, decl: &RegionDeclared) -> Result<RegionDrag, String> {
    let name = &decl.corridor;
    match Tag::read(host, decl.anchor) {
        Some(tag) if tag.kind == "CORR" && tag.name.eq_ignore_ascii_case(name) => {}
        _ => {
            return Err(format!("{} RD_REBUILD {name} draws a corridor that is not drawn.", super::grip_pis::stale_grip(&format!("the drawing of corridor '{name}'"))))
        }
    }
    let p = project::current(host).map_err(|e| format!("the grip cannot read the project: {e}"))?;
    let c = p
        .corridors()
        .into_iter()
        .find(|c| c.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| format!("the drawing of corridor '{name}' is out of date: the project has no corridor '{name}' any more"))?;
    let a = Alignment::new(&p.alignment(&c.alignment)?).map_err(|e| format!("'{}' doesn't build: {e}", c.alignment))?;
    let regions = c.effective_regions(&a);
    if fingerprint(&c.alignment, &regions) != decl.fingerprint || super::corridor_region::boundary_at(&regions, &a, decl.at).is_none() {
        return Err(super::grip_pis::stale_grip(&format!("the regions of corridor '{name}'")));
    }
    let others: Vec<f64> = boundaries(&regions, &a).into_iter().filter(|s| (a.station_to_internal(*s) - a.station_to_internal(decl.at)).abs() >= 0.006).collect();
    let text_height = p.label_set_for(&c.alignment).text_height;
    let pick = StationPick { alignment: a, left: TICK_HALF_WIDTH, right: TICK_HALF_WIDTH, boundaries: others, text_height };
    Ok(RegionDrag { declared: decl.clone(), pick, regions, noted: false })
}

impl RegionDrag {
    /// The preview at the cursor, and a refusal to tell (once).
    pub(super) fn moving(&mut self, pt: [f64; 3]) -> (Vec<PreviewWire>, Option<String>) {
        let Some((s, snap)) = self.pick.station_at(pt) else { return (Vec::new(), None) };
        let wires = self.pick.wires_at(s, &snap);
        match moved(&self.regions, &self.pick.alignment, self.declared.at, s) {
            Ok(_) => (wires, None),
            // Red: letting go here changes nothing.
            Err(e) if !self.noted => {
                self.noted = true;
                (crate::station_pick::refused(wires), Some(e))
            }
            Err(_) => (crate::station_pick::refused(wires), None),
        }
    }

    /// The `RD_CORRREGION` line a settle at `pt` runs; `Ok(None)` when the
    /// boundary did not move.
    pub(super) fn settle_line(&self, pt: [f64; 3]) -> Result<Option<String>, String> {
        let (s, _) = self.pick.station_at(pt).ok_or("the point is not on the corridor's alignment")?;
        let a = &self.pick.alignment;
        if (a.station_to_internal(s) - a.station_to_internal(self.declared.at)).abs() < 0.005 {
            return Ok(None);
        }
        moved(&self.regions, a, self.declared.at, s)?;
        Ok(Some(format!("{} MOVE AT={:.6} TO={s:.6}", self.declared.corridor, self.declared.at)))
    }
}

/// `RD_CORRGRIPS [ON|OFF]`: show or hide the corridor grips (A8): the region
/// grips and the edge grips with them. `RD_CORRGRIPS EDGE [ON|OFF]`: the edge
/// grips only.
pub fn corr_grips(host: &mut dyn HostApi, args: &str) {
    // `EDGE [ON|OFF]`: the edge grips only (`edge_grips.rs`).
    let mut words = args.split_whitespace();
    if words.next().is_some_and(|w| w.eq_ignore_ascii_case("EDGE") || w.eq_ignore_ascii_case("EDGES")) {
        return super::edge_grips::corr_edge_grips(host, &words.collect::<Vec<_>>().join(" "));
    }
    let on = match args.trim().to_ascii_uppercase().as_str() {
        "" => !grips_on(),
        "ON" | "YES" => true,
        "OFF" | "NO" => false,
        other => {
            host.push_error(&format!("Civil-OCS: RD_CORRGRIPS takes ON or OFF, not '{other}'."));
            return;
        }
    };
    switch(|s| s.store(on, Ordering::Relaxed));
    host.push_info(&say_the_buttons(if on {
        "Civil-OCS: corridor region grips are on: drag a square on a corridor's boundary to move it."
    } else {
        "Civil-OCS: corridor region grips are off for this session (RD_CORRGRIPS brings them back)."
    }));
}
