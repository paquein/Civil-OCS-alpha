// SPDX-License-Identifier: GPL-3.0-or-later
//! Intersections and cul-de-sacs (Civil 3D's Create Intersection and its
//! cul-de-sac; Road has neither).
//!
//! An intersection is two roads, each an alignment with a design profile:
//! the **primary** road runs through (its crown and corridor are kept), the
//! **secondary** stops at the primary's edges. The intersection makes:
//!
//! - an offset alignment along each road's edge of travelled way, left and
//!   right, over only the stretch the intersection uses ([`reach`]), so a
//!   tight curve elsewhere doesn't refuse it (`<name> - <road> Left Edge`;
//!   one with the same parent and offset covering that stretch is reused);
//! - a curb return alignment in each corner that fits
//!   ([`crate::alignment::build::curb_return`]), oriented so the roadside
//!   (the corner, away from the pavement) is on its right;
//! - a profile on each curb return (its edge of pavement): from the
//!   primary's edge elevation (design profile + the assembly's fall to the
//!   edge) at its start to the secondary's at its end, each road's lane
//!   carried on at its cross slope and blended across the middle (a smooth
//!   cubic between the edges when a road has no elevation there), stored as
//!   a point profile every metre, as a superimposed profile is;
//! - a corridor along each curb return, with the curb-return assembly and
//!   the **corner pavement**: the lanes' left half on the return's left,
//!   whose outer point follows the corner's edge (the primary's edge to
//!   where the edges meet, then the secondary's: an alignment
//!   `<name> - CR <corner> Edge` with a profile "Corner" at the roads' edge
//!   elevations) in width and elevation, with its pavement layers;
//! - the secondary road's corridor split: lanes only from the curb returns'
//!   ends to the primary's edges, nothing across the primary;
//! - the **primary** road's corridor cut across the secondary's mouth: from
//!   one curb return's end to the other on each side the secondary leaves
//!   from, that side's roadside stops (`<assembly> - No Left Roadside`, or
//!   the lanes alone where both sides' mouths overlap); the lanes run on;
//! - the secondary's profile **tied** to the primary's crown (Civil 3D's
//!   offset/crown tie): `<profile> - Tied`, the user's profile outside the
//!   intersection's reach (the outer curb return ends), the primary's
//!   surface between its edges, and a smooth curve between the two. The
//!   secondary's corridor runs on it; the user's profile is not touched.
//!   Several intersections on one secondary profile share it. Hand edits of
//!   it outside every tie survive a rebuild; inside a tie the tie replaces
//!   them, and the rebuild says so ([`keep_hand_edits`]).
//!
//! **T-junctions** ([`meeting`]): when the secondary's start or end lies
//! within [`t_tolerance`] of the primary (short of its centreline or past
//! it), the two meet as a T: curb returns only on the side the secondary
//! arrives from, the secondary's corridor ending at the primary's edge,
//! the primary's roadside cut on that side only. The design carries the
//! secondary straight on across the primary for its geometry only. An end
//! that stops short by more than that, up to [`T_EXTEND_MAX`], is a T too
//! when its end tangent carried on reaches the primary: the secondary's
//! alignment file is then extended along it to the primary's centreline
//! (the corridor runs on the stored alignment), so the corridor and the
//! tie run over the extension; deleting the intersection takes it off. Two
//! alignments meeting end to end are refused (a continuation or a corner).
//!
//! A road's alignment or profile save rebuilds the intersection at once
//! (below). Any other change of its inputs (an assembly edit, say) makes it
//! out of date by hash ([`Project::intersection_out_of_date`]; cul-de-sacs
//! likewise, [`Project::culdesac_out_of_date`]); the corridor rebuild after
//! a save rebuilds it first when one of its corridors rebuilds after a
//! save ([`Project::rebuild_stale_intersections`]).
//!
//! **Assembly rule** (the simplest that works with the composer's pieces):
//! the secondary corridor's assembly is cut in two. Its *lanes* are the
//! pieces attached at the centreline; the *roadside* is every other piece
//! on the right side (or mirrored), placed alone with the pieces that hung
//! off the lane edge attached at the origin instead. A curb return's
//! corridor uses the roadside (or `ASSEMBLY=`), the secondary's stretch in
//! the intersection uses the lanes. The edge of travelled way is where the
//! roadside hung: its offset and its height below the crown come from the
//! placed lanes.
//!
//! The curb return's profile (its edge of pavement) carries the nearer
//! road's lane on at its cross slope, blended from the primary's to the
//! secondary's across the corner's middle ([`corner_eop_pvis`]), so the
//! corner pavement continues each road's lane with no ridge or step.
//!
//! Known limits: across the corner's middle (the blend) the corner's cross
//! slope is a straight line between the two roads' (no crown in the
//! corner); a side of the primary with only one curb return (the other
//! corner did not fit) has its mouth taken as wide again past the
//! crossing.
//!
//! Everything is kept in `intersections/<name>.json` (and
//! `culdesacs/<name>.json`) and rebuilt from the two roads whenever one of
//! their alignments or profiles is saved ([`Project::rebuild_intersections_for`]).

use std::cell::Cell;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::alignment::build::{self, curb_return};
use crate::alignment::data::{OffsetOf, Rotation};
use crate::alignment::{Alignment, AlignmentData, AlignmentKind, Side as ASide};
use crate::corridor::{CorridorData, ElevationTarget, Region, Side, Target};
use crate::profile::{ProfileData, Pvi, Source};
use crate::project::Project;
use crate::subassembly::{AssemblyFile, PCodeLibrary, Piece, Subassembly};
use crate::{err, Error, Point, Result};

// ── Assembly split ──────────────────────────────────────────────────────

/// A road's edges of travelled way: offsets (0 or more) and the height of
/// each edge relative to the profile grade line (the crown), left and right.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Edges {
    pub left: f64,
    pub right: f64,
    #[serde(default)]
    pub fall_left: f64,
    #[serde(default)]
    pub fall_right: f64,
}

impl Edges {
    /// The same offset both sides, with no fall (a typed `OFFSET=`).
    pub fn flat(offset: f64) -> Self {
        Self { left: offset, right: offset, fall_left: 0.0, fall_right: 0.0 }
    }

    /// Offset and fall on a side (-1 left, +1 right).
    pub fn side(&self, side: i8) -> (f64, f64) {
        if side < 0 { (self.left, self.fall_left) } else { (self.right, self.fall_right) }
    }
}

/// An assembly cut at its lane edges (the module's assembly rule).
#[derive(Debug, Clone, PartialEq)]
pub struct RoadSplit {
    pub edges: Edges,
    /// The pieces attached at the centreline.
    pub lanes: AssemblyFile,
    /// The right side's other pieces, hung off the origin, unmirrored.
    pub roadside: Option<AssemblyFile>,
}

fn at_centre(attach: &Option<String>) -> bool {
    attach.as_deref().is_none_or(|a| a.trim().is_empty() || a.eq_ignore_ascii_case(crate::corridor::ORIGIN))
}

/// Swap a `_L` suffix for `_R`.
fn right_name(n: &str) -> String {
    match n.strip_suffix("_L") {
        Some(stem) => format!("{stem}_R"),
        None => n.to_owned(),
    }
}

/// Cut assembly `file` (its subassemblies `subs`) into its lanes and its
/// right roadside, named `<name> - Lanes` and `<name> - Roadside`, and find
/// the lane edges by placing the lanes alone (no ground).
pub fn split_assembly(file: &AssemblyFile, subs: &[Subassembly], codes: &PCodeLibrary) -> Result<RoadSplit> {
    let lane_pieces: Vec<_> = file.pieces.iter().filter(|p| at_centre(&p.attach)).cloned().collect();
    if lane_pieces.is_empty() {
        return err(format!("Assembly '{}' has no piece at the centreline (no lanes to cut at)", file.name));
    }
    let lanes = AssemblyFile { version: file.version, name: format!("{} - Lanes", file.name), pieces: lane_pieces };
    let placed = lanes.resolve_with(subs, codes)?.place(None)?;
    let has = |n: &str| placed.get(n);
    // Where the other pieces hang off the lanes: the lane edges.
    let mut right: Option<(f64, f64)> = None;
    let mut left: Option<(f64, f64)> = None;
    for p in file.pieces.iter().filter(|p| !at_centre(&p.attach)) {
        let a = p.attach.as_deref().unwrap_or_default();
        let mut names = vec![a.to_owned()];
        if p.mirror {
            names.push(right_name(a));
            names.push(a.strip_suffix("_R").map_or_else(|| a.to_owned(), |s| format!("{s}_L")));
        }
        for n in names {
            if let Some((x, y)) = has(&n) {
                if x > 0.0 && right.is_none_or(|r| x > r.0) {
                    right = Some((x, y));
                }
                if x < 0.0 && left.is_none_or(|l| x < l.0) {
                    left = Some((x, y));
                }
            }
        }
    }
    // No roadside hanging off the lanes: the lanes' outermost points.
    let outer = |sign: f64| placed.points.iter().filter(|(_, x, _)| x * sign > 0.0).map(|(_, x, y)| (*x, *y)).max_by(|a, b| (a.0 * sign).total_cmp(&(b.0 * sign)));
    let right = right.or_else(|| outer(1.0));
    let left = left.or_else(|| outer(-1.0)).or(right.map(|(x, y)| (-x, y)));
    let right = right.or(left.map(|(x, y)| (-x, y)));
    let (Some(r), Some(l)) = (right, left) else {
        return err(format!("Assembly '{}': its lanes place no edge (give OFFSET=)", file.name));
    };
    let edges = Edges { left: l.0.abs(), right: r.0.abs(), fall_left: l.1, fall_right: r.1 };
    // Edge names the roadside hung from.
    let edge_names: Vec<String> = placed.points.iter().map(|(n, _, _)| n.clone()).collect();
    let mut pieces = Vec::new();
    for p in file.pieces.iter().filter(|p| !at_centre(&p.attach)) {
        let side = p.side.unwrap_or_else(|| subs.iter().find(|s| s.name.eq_ignore_ascii_case(&p.subassembly)).map_or(Side::Right, |s| s.side));
        if side != Side::Right && !p.mirror {
            continue;
        }
        let mut q = p.clone();
        let attach = q.attach.clone().unwrap_or_default();
        let attach = if side == Side::Right { attach } else { right_name(&attach) };
        q.attach = if edge_names.iter().any(|n| n.eq_ignore_ascii_case(&attach) || right_name(n).eq_ignore_ascii_case(&attach)) { None } else { Some(attach) };
        q.side = Some(Side::Right);
        q.mirror = false;
        pieces.push(q);
    }
    let roadside = (!pieces.is_empty()).then(|| AssemblyFile { version: file.version, name: format!("{} - Roadside", file.name), pieces });
    Ok(RoadSplit { edges, lanes, roadside })
}

// ── Curb returns and their profiles ─────────────────────────────────────

/// Right-hand unit normal and unit tangent of `a` at a displayed station.
fn frame(a: &Alignment, sta: f64) -> Result<(Point, Point, Point)> {
    let (p, r) = a.orthogonal_at_station(sta, ASide::Right)?;
    Ok((p, r, Point::new(r.e, -r.n)))
}

/// The profile's elevation and grade at a displayed station of `a`.
fn zg(a: &Alignment, p: &crate::profile::Profile, sta: f64, what: &str) -> Result<(f64, f64)> {
    let s = a.station_to_internal(sta);
    match (p.elevation_at(s), p.grade_at(s)) {
        (Some(z), Some(g)) => Ok((z, g)),
        _ => err(format!("The profile of {what} has no elevation at station {sta:.3}")),
    }
}

/// A smooth curve from (0, z0) with grade g0 to (len, z1) with grade g1:
/// the cubic Hermite, as points every `step` metres (at least 4 pieces).
pub fn hermite_pvis(len: f64, z0: f64, g0: f64, z1: f64, g1: f64, step: f64) -> Vec<Pvi> {
    let n = ((len / step).ceil() as usize).max(4);
    (0..=n)
        .map(|i| {
            let t = i as f64 / n as f64;
            let (t2, t3) = (t * t, t * t * t);
            let z = (2.0 * t3 - 3.0 * t2 + 1.0) * z0 + (t3 - 2.0 * t2 + t) * len * g0 + (-2.0 * t3 + 3.0 * t2) * z1 + (t3 - t2) * len * g1;
            Pvi::new(t * len, z)
        })
        .collect()
}

/// A road's lane surface carried on past its edge on side `side` (its
/// crown falling straight to the edge, at the same cross slope beyond),
/// at `q`, and how far past the edge `q` is. `None` off the road's
/// alignment or profile.
fn lane_plane(a: &Alignment, p: &crate::profile::Profile, edges: &Edges, side: i8, q: Point) -> Option<(f64, f64)> {
    let (st, off) = a.station_offset(q)?;
    let zc = p.elevation_at(a.station_to_internal(st))?;
    let (edge, fall) = edges.side(side);
    let z = zc + if edge > 1e-9 { fall * off.abs() / edge } else { fall };
    Some((z, (off.abs() - edge).max(0.0)))
}

/// Share of the primary in the corner pavement's edge, from how far a point
/// is past the primary's edge (`dp`) and past the secondary's (`ds`): all
/// the primary nearer the primary, all the secondary nearer the secondary,
/// a smooth blend where they are about as far ([`CORNER_BLEND`] each way of
/// the middle).
fn primary_share(dp: f64, ds: f64) -> f64 {
    let sum = dp + ds;
    let ratio = if sum > 1e-9 { dp / sum } else { 0.5 };
    let t = ((ratio - (0.5 - CORNER_BLEND)) / (2.0 * CORNER_BLEND)).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}

/// Half-width of the blend of [`primary_share`], as a share of the distances.
const CORNER_BLEND: f64 = 0.2;

/// A curb return's edge-of-pavement profile, every metre (stations from 0):
/// at each point the nearer road's lane carried on at its cross slope
/// ([`lane_plane`]), blended across the corner's middle ([`primary_share`]).
/// At its ends it is each road's edge elevation with that road's grade, and
/// the corner pavement from the roads' edges out to it lies in the nearer
/// road's lane surface (no ridge or step where it meets either road), as in
/// a Civil 3D intersection. `None` when a point is off a road or its profile.
fn corner_eop_pvis(primary: &Road, pa: &Alignment, secondary: &Road, sa: &Alignment, r: &Alignment, q: [i8; 2]) -> Option<Vec<Pvi>> {
    let n = (r.length.ceil() as usize).max(4);
    (0..=n)
        .map(|i| {
            let s = r.length * i as f64 / n as f64;
            let p = r.point_at_station(r.sta_start + s).ok()?;
            let (zp, dp) = lane_plane(pa, primary.profile, &primary.edges, q[0], p)?;
            let (zs, ds) = lane_plane(sa, secondary.profile, &secondary.edges, q[1], p)?;
            let w = primary_share(dp, ds);
            Some(Pvi::new(s, w * zp + (1.0 - w) * zs))
        })
        .collect()
}

/// One designed curb return.
#[derive(Debug, Clone)]
pub struct ReturnDesign {
    /// Side of the primary and of the secondary the corner is on (-1 left,
    /// +1 right).
    pub quadrant: [i8; 2],
    /// Its geometry (no name), roadside on the right.
    pub geom: Vec<crate::alignment::ElementData>,
    pub length: f64,
    pub sta_primary: f64,
    pub sta_secondary: f64,
    /// Its profile, stations from 0.
    pub pvis: Vec<Pvi>,
}

/// The designed intersection (geometry only, nothing saved).
#[derive(Debug, Clone)]
pub struct Design {
    pub sta_primary: f64,
    pub sta_secondary: f64,
    pub point: Point,
    pub returns: Vec<ReturnDesign>,
    /// Corners with no curb return, and why (a T's far side is not tried).
    pub skipped: Vec<([i8; 2], String)>,
    /// Stations of the secondary where it crosses the primary's left and
    /// right edges (`None` past the secondary's end).
    pub edge_stations: [Option<f64>; 2],
    /// A T: which end of the secondary meets the primary (`None`: a crossing).
    pub tee: Option<TeeEnd>,
}

/// The road being designed: alignment, design profile, edges.
pub struct Road<'a> {
    pub alignment: &'a Alignment,
    pub profile: &'a crate::profile::Profile,
    pub edges: Edges,
    pub name: &'a str,
}

/// Station of `b` nearest `from` (marching `dir`) where its offset from
/// `a` is `target`; `None` when `b` ends first.
fn station_at_offset(a: &Alignment, b: &Alignment, from: f64, dir: f64, target: f64) -> Option<f64> {
    let f = |s: f64| -> Option<f64> { Some(a.station_offset(b.point_at_station(s).ok()?)?.1 - target) };
    let (lo, hi) = (b.station_to_internal(b.sta_start), b.station_to_internal(b.built_sta_end()));
    let mut s0 = b.station_to_internal(from);
    let mut f0 = f(b.internal_to_station(s0))?;
    if f0.abs() < 1e-12 {
        return Some(from);
    }
    loop {
        let s1 = (s0 + dir * 0.5).clamp(lo, hi);
        if (s1 - s0).abs() < 1e-12 {
            return None;
        }
        let f1 = f(b.internal_to_station(s1))?;
        if f0.signum() != f1.signum() {
            let (mut x0, mut x1, mut y0) = (s0, s1, f0);
            for _ in 0..60 {
                let m = 0.5 * (x0 + x1);
                let ym = f(b.internal_to_station(m))?;
                if ym.signum() == y0.signum() {
                    (x0, y0) = (m, ym);
                } else {
                    x1 = m;
                }
            }
            return Some(b.internal_to_station(0.5 * (x0 + x1)));
        }
        (s0, f0) = (s1, f1);
    }
}

// ── How the two roads meet: a crossing or a T ───────────────────────────

/// Smallest T tolerance: a secondary end this close to the primary meets it.
pub const T_TOLERANCE_MIN: f64 = 0.5;

/// A first, wide T tolerance, only to find where the roads meet before
/// the primary's lane widths (and so the real tolerance) are known.
const T_TOLERANCE_PROBE: f64 = 8.0;

/// How far a secondary's end may stop short of the primary and still meet
/// it as a T, when its end tangent carried on reaches the primary within
/// this distance (side roads drawn to stop short of the main road). The
/// secondary is then extended along that tangent to the primary's
/// centreline ([`extend_tee`]).
pub const T_EXTEND_MAX: f64 = 15.0;

/// Within this many degrees of straight, two alignments meeting end to
/// end continue each other (one road), not an intersection.
pub const CONTINUATION_DEG: f64 = 20.0;

/// Which end of the secondary alignment meets the primary at a T.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TeeEnd {
    Start,
    End,
}

/// How far a secondary's end may stop short of the primary's centreline,
/// or run past it, and still meet it as a T: the larger of
/// [`T_TOLERANCE_MIN`] and the primary's edge offset (its narrower side;
/// one lane's width on a two-lane road). Only the secondary's own end
/// counts: an end near the primary's ends, or past them, is no T.
pub fn t_tolerance(primary: &Edges) -> f64 {
    T_TOLERANCE_MIN.max(primary.left.min(primary.right))
}

/// Where the two roads meet: their stations and the point, and for a T
/// which end of the secondary meets the primary (its station is that end).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Meeting {
    pub sta_primary: f64,
    pub sta_secondary: f64,
    pub point: Point,
    pub tee: Option<TeeEnd>,
    /// A T whose end stops short of the primary by more than the T
    /// tolerance: how far its end tangent runs to the primary's centreline
    /// (0 otherwise). The secondary is extended by that much to meet it.
    pub gap: f64,
}

/// Angle in degrees between two unit directions (0 to 180).
fn angle_deg(t: Point, u: Point) -> f64 {
    (t.n * u.n + t.e * u.e).clamp(-1.0, 1.0).acos().to_degrees()
}

/// Where `pa` (primary) and `sa` (secondary) meet nearest primary station
/// `near` (the first meeting when `None`): a crossing, or a T where the
/// secondary's start or end is within `tol` of the primary
/// ([`t_tolerance`]), short of it or past it (a crossing that close to
/// the secondary's end is the T's). Two alignments meeting end to end are
/// refused: in line, one continues the other; at an angle, it is a corner.
/// A primary whose end touches the secondary is refused with the roles
/// to swap.
pub fn meeting(pa: &Alignment, sa: &Alignment, near: Option<f64>, tol: f64, pname: &str, sname: &str) -> Result<Meeting> {
    let crossings = build::alignment_crossings(pa, sa)?;
    let ends_a = [pa.sta_start, pa.built_sta_end()];
    let ends_s = [(TeeEnd::Start, sa.sta_start), (TeeEnd::End, sa.built_sta_end())];
    let pt_a = [pa.point_at_station(ends_a[0])?, pa.point_at_station(ends_a[1])?];
    let ia = |s: f64| pa.station_to_internal(s);
    let is = |s: f64| sa.station_to_internal(s);
    let mut tees: Vec<Meeting> = Vec::new();
    // Crossings that are a T's own, or at the primary's ends (where the
    // primary ends on the secondary, or both end).
    let mut taken: Vec<bool> = crossings.iter().map(|c| ends_a.iter().any(|e| (ia(*e) - ia(c.0)).abs() <= tol)).collect();
    let mut end_to_end: Option<f64> = None;
    for (end, sta) in ends_s {
        let p = sa.point_at_station(sta)?;
        let (_, _, ts) = frame(sa, sta)?;
        // Touching an end of the primary: end to end (a continuation or a corner).
        if let Some(k) = (0..2).find(|&k| p.distance(pt_a[k]) <= tol) {
            let (_, _, tp) = frame(pa, ends_a[k])?;
            // The directions leaving the joint along each: in line is 180°.
            let out_p = if k == 0 { tp } else { Point::new(-tp.n, -tp.e) };
            let out_s = if end == TeeEnd::Start { ts } else { Point::new(-ts.n, -ts.e) };
            end_to_end = Some(angle_deg(out_p, out_s));
            continue;
        }
        let Some((st, _)) = pa.station_offset(p).filter(|(_, o)| o.abs() <= tol) else {
            // Short of the primary by more than the tolerance: its end
            // tangent carried on must reach the primary within T_EXTEND_MAX.
            if let Some((sp, x, gap)) = tangent_hit(pa, p, if end == TeeEnd::End { ts } else { Point::new(-ts.n, -ts.e) }) {
                if !ends_a.iter().any(|e| (ia(*e) - ia(sp)).abs() <= tol) {
                    tees.push(Meeting { sta_primary: sp, sta_secondary: sta, point: x, tee: Some(end), gap });
                }
            }
            continue;
        };
        if ends_a.iter().any(|e| (ia(*e) - ia(st)).abs() <= tol) {
            continue;
        }
        // The centrelines' crossing when the end runs past the primary
        // (or stops on it), else the foot of the end on it.
        let (_, na, _) = frame(pa, st)?;
        let reach = tol / (na.n * ts.n + na.e * ts.e).abs().max(0.2) + 1e-6;
        let own = (0..crossings.len()).filter(|&k| (is(crossings[k].1) - is(sta)).abs() <= reach).min_by(|&x, &y| (is(crossings[x].1) - is(sta)).abs().total_cmp(&(is(crossings[y].1) - is(sta)).abs()));
        let (sp, x) = match own {
            Some(k) => {
                taken[k] = true;
                (crossings[k].0, crossings[k].2)
            }
            None => (st, pa.point_at_station(st)?),
        };
        tees.push(Meeting { sta_primary: sp, sta_secondary: sta, point: x, tee: Some(end), gap: 0.0 });
    }
    let mut all: Vec<Meeting> = crossings
        .iter()
        .zip(&taken)
        .filter(|(_, t)| !**t)
        .map(|(c, _)| Meeting { sta_primary: c.0, sta_secondary: c.1, point: c.2, tee: None, gap: 0.0 })
        .collect();
    all.extend(tees);
    let pick = all.iter().copied().min_by(|a, b| {
        let d = |m: &Meeting| near.map_or(0.0, |n| (ia(m.sta_primary) - ia(n)).abs());
        d(a).total_cmp(&d(b))
    });
    if let Some(m) = pick {
        return Ok(m);
    }
    if let Some(angle) = end_to_end {
        if angle >= 180.0 - CONTINUATION_DEG {
            return err(format!("'{sname}' continues '{pname}' end to end ({angle:.0}° between them): that is one road, not an intersection"));
        }
        if angle <= CONTINUATION_DEG {
            return err(format!(
                "'{pname}' and '{sname}' start or end side by side ({angle:.0}° between them, within {tol:.2} m): an intersection needs the secondary to cross the primary, or to end on it away from the primary's ends"
            ));
        }
        return err(format!(
            "'{pname}' and '{sname}' meet at their ends (a corner, {angle:.0}°): an intersection needs the secondary to cross the primary, or to end on it away from the primary's ends"
        ));
    }
    // The roles the other way round: the primary ends on the secondary.
    for s in ends_a {
        let p = pa.point_at_station(s)?;
        if sa.station_offset(p).is_some_and(|(_, o)| o.abs() <= tol) {
            return err(format!("'{pname}' ends on '{sname}': make '{sname}' the primary road (the secondary is the one that ends at a T)"));
        }
    }
    err(format!(
        "'{pname}' and '{sname}' don't cross, and neither end of '{sname}' is within {tol:.2} m of '{pname}', or within {T_EXTEND_MAX:.0} m with its end line carried on reaching it (a T)"
    ))
}

/// Where the ray from `p` along unit direction `dir` first meets `pa`
/// within [`T_EXTEND_MAX`]: its station on `pa`, the point and the
/// distance from `p`.
fn tangent_hit(pa: &Alignment, p: Point, dir: Point) -> Option<(f64, Point, f64)> {
    let q = Point::new(p.n + dir.n * T_EXTEND_MAX, p.e + dir.e * T_EXTEND_MAX);
    let geom = build::from_pis(&[build::Pi::new(p, None), build::Pi::new(q, None)]).ok()?;
    let ray = Alignment::new(&AlignmentData { sta_start: Some(0.0), coord_geom: geom, ..Default::default() }).ok()?;
    build::alignment_crossings(pa, &ray).ok()?.into_iter().map(|(sp, sr, x)| (sp, x, sr)).filter(|c| c.2 > 1e-9 && c.2 <= T_EXTEND_MAX + 1e-9).min_by(|a, b| a.2.total_cmp(&b.2))
}

/// The alignment file `data` extended straight along its end tangent by
/// `len` after its end (`at_end`) or before its start (its start station
/// moves back by `len`, so every station stays where it was): the line a
/// T whose end stops short of the primary runs on to meet it. The added
/// line is its own element (returned as its start and end points), so
/// [`unextend_tee`] can take it off again.
pub fn extend_tee(data: &AlignmentData, at_end: bool, len: f64) -> Result<(AlignmentData, [Point; 2])> {
    let a = Alignment::new(data)?;
    let sta = if at_end { a.built_sta_end() } else { a.sta_start };
    let (p, _, t) = frame(&a, sta)?;
    let k = if at_end { len } else { -len };
    let q = Point::new(p.n + t.n * k, p.e + t.e * k);
    let (from, to) = if at_end { (p, q) } else { (q, p) };
    let line = build::from_pis(&[build::Pi::new(from, None), build::Pi::new(to, None)])?.into_iter().next().ok_or_else(|| Error("The extension has no line".into()))?;
    let mut x = data.clone();
    if at_end {
        x.coord_geom.push(line);
    } else {
        x.coord_geom.insert(0, line);
        x.sta_start = Some(a.sta_start - len);
        if x.start.is_some() {
            x.start = Some(from);
        }
    }
    if let Some(l) = x.length.as_mut() {
        *l += len;
    }
    Alignment::new(&x)?;
    Ok((x, [from, to]))
}

/// `data` without the line [`extend_tee`] added (`line`: its start and end
/// points) at its end (`at_end`) or start; `None` when that end's element
/// is no longer that line (the alignment was edited since).
pub fn unextend_tee(data: &AlignmentData, at_end: bool, line: [Point; 2]) -> Option<AlignmentData> {
    if data.coord_geom.len() < 2 {
        return None;
    }
    let el = if at_end { data.coord_geom.last()? } else { data.coord_geom.first()? };
    let crate::alignment::ElementData::Line(l) = el else { return None };
    if l.start.distance(line[0]) > 1e-6 || l.end.distance(line[1]) > 1e-6 {
        return None;
    }
    let len = line[0].distance(line[1]);
    let mut x = data.clone();
    if at_end {
        x.coord_geom.pop();
    } else {
        x.coord_geom.remove(0);
        x.sta_start = x.sta_start.map(|s| s + len);
        if x.start.is_some() {
            x.start = Some(line[1]);
        }
    }
    if let Some(l) = x.length.as_mut() {
        *l -= len;
    }
    Alignment::new(&x).ok()?;
    Some(x)
}

/// A T's extension of the secondary, kept with the intersection so a
/// rebuild can lay it again from the original end and a delete can take
/// it off: which end, and the added line's start and end points.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TeeExtension {
    pub end: TeeEnd,
    pub line: [Point; 2],
}

/// `a` with a straight line of `len` added after its end (`at_end`) or
/// before its start, along its direction there. Stations stay as they are
/// (the start station moves back by `len`): the added line carries a T's
/// design across the primary.
fn extend_straight(a: &Alignment, at_end: bool, len: f64) -> Result<Alignment> {
    let sta = if at_end { a.built_sta_end() } else { a.sta_start };
    let (p, _, t) = frame(a, sta)?;
    let k = if at_end { len } else { -len };
    let q = Point::new(p.n + t.n * k, p.e + t.e * k);
    let (from, to, s0) = if at_end { (p, q, sta) } else { (q, p, a.sta_start - len) };
    let one = Alignment::new(&AlignmentData { sta_start: Some(s0), coord_geom: build::from_pis(&[build::Pi::new(from, None), build::Pi::new(to, None)])?, ..Default::default() })?;
    let e = one.elements.into_iter().next().ok_or_else(|| Error("The extension has no line".into()))?;
    let mut x = a.clone();
    if at_end {
        x.elements.push(e);
    } else {
        x.elements.insert(0, e);
        x.sta_start = s0;
        x.start = from;
    }
    x.length += len;
    Ok(x)
}

/// Design an intersection of `primary` and `secondary` with curb returns
/// of `radius`, where they meet nearest primary station `near` (the
/// first meeting when `None`): a crossing, or a T ([`meeting`]). A T has
/// curb returns only on the side the secondary arrives from, and no
/// secondary past the primary.
pub fn design(primary: &Road, secondary: &Road, radius: f64, near: Option<f64>) -> Result<Design> {
    let pa = primary.alignment;
    let tol = t_tolerance(&primary.edges);
    let m = meeting(pa, secondary.alignment, near, tol, primary.name, secondary.name)?;
    // A T that stops short: the secondary as extended to the primary's
    // centreline ([`extend_tee`]), its stations those of the extended file.
    let extended;
    let real: &Alignment = match m.tee {
        Some(t) if m.gap > 0.0 => {
            extended = extend_straight(secondary.alignment, t == TeeEnd::End, m.gap)?;
            &extended
        }
        _ => secondary.alignment,
    };
    // A T: the secondary carried straight on across the primary, for the
    // geometry only (its stations are the secondary's own).
    let ext;
    let sa: &Alignment = match m.tee {
        Some(t) => {
            ext = extend_straight(real, t == TeeEnd::End, tol + primary.edges.left.max(primary.edges.right) + 1.0)?;
            &ext
        }
        None => real,
    };
    let (sp, ss, x) = match m.tee {
        None => (m.sta_primary, m.sta_secondary, m.point),
        Some(_) => match build::alignment_crossings(pa, sa)?.into_iter().min_by(|p, q| p.2.distance(m.point).total_cmp(&q.2.distance(m.point))) {
            Some(c) => c,
            None => return err(format!("'{}' carried on from its end does not cross '{}'", secondary.name, primary.name)),
        },
    };
    let (_, na, _) = frame(pa, sp)?;
    let (_, nb, tb) = frame(sa, ss)?;
    let det = na.n * nb.e - na.e * nb.n;
    if det.abs() < 1e-6 {
        return err("The two roads are parallel where they cross");
    }
    // A T's side of the primary: where the secondary comes from (its end)
    // or goes to (its start).
    let toward = (na.n * tb.n + na.e * tb.e).signum() as i8;
    let sides: Vec<i8> = match m.tee {
        None => vec![-1, 1],
        Some(TeeEnd::End) => vec![-toward],
        Some(TeeEnd::Start) => vec![toward],
    };
    let mut returns = Vec::new();
    let mut skipped = Vec::new();
    for &qa in &sides {
        for qb in [-1i8, 1] {
            let (oa, fa) = primary.edges.side(qa);
            let (ob, fb) = secondary.edges.side(qb);
            // Roughly the return's centre: offset qa(oa + R) from A, qb(ob + R) from B.
            let (ka, kb) = (f64::from(qa) * (oa + radius), f64::from(qb) * (ob + radius));
            let corner = Point::new(x.n + (ka * nb.e - kb * na.e) / det, x.e + (na.n * kb - nb.n * ka) / det);
            let c = match curb_return(pa, sa, oa, ob, radius, corner) {
                Ok(c) => c,
                Err(e) => {
                    // The curb return's own words are `alignment A` and
                    // `alignment B` (its two arguments); here they are the
                    // two roads, by name (hunt 3: `beyond the ends of
                    // alignment B` named nothing the user had typed).
                    skipped.push(([qa, qb], e.0.replace("alignment A", &format!("'{}'", primary.name)).replace("alignment B", &format!("'{}'", secondary.name))));
                    continue;
                }
            };
            let rot = match &c.geom[0] {
                crate::alignment::ElementData::Curve(k) => k.rot,
                _ => Rotation::Cw,
            };
            // Clockwise keeps the centre (the corner) on the right.
            let mut data = AlignmentData { sta_start: Some(0.0), coord_geom: c.geom.clone(), ..Default::default() };
            let from_a = rot == Rotation::Cw;
            if !from_a {
                data = build::reverse(&data)?;
            }
            let r = Alignment::new(&data)?;
            let (za, ga) = zg(pa, primary.profile, c.sta_a, primary.name)?;
            let (zb, gb) = zg(sa, secondary.profile, c.sta_b, secondary.name)?;
            let (za, zb) = (za + fa, zb + fb);
            // Grades along the return: each road's grade, signed by whether
            // the return runs with it or against it at that end.
            let along = |road: &Alignment, sta: f64, at_start: bool| -> Result<f64> {
                let (_, _, t) = frame(road, sta)?;
                let (_, _, tr) = frame(&r, if at_start { r.sta_start } else { r.sta_end() })?;
                Ok((t.n * tr.n + t.e * tr.e).signum())
            };
            let (z0, g0, z1, g1) = if from_a {
                (za, ga * along(pa, c.sta_a, true)?, zb, gb * along(sa, c.sta_b, false)?)
            } else {
                (zb, gb * along(sa, c.sta_b, true)?, za, ga * along(pa, c.sta_a, false)?)
            };
            // The roads' lanes carried on into the corner, blended across
            // its middle; the smooth curve when a road has no elevation there.
            let pvis = corner_eop_pvis(primary, pa, secondary, sa, &r, [qa, qb]).unwrap_or_else(|| hermite_pvis(r.length, z0, g0, z1, g1, 1.0));
            returns.push(ReturnDesign { quadrant: [qa, qb], geom: data.coord_geom, length: r.length, sta_primary: c.sta_a, sta_secondary: c.sta_b, pvis });
        }
    }
    if returns.is_empty() {
        return err(format!("No curb return fits at the {}{}", if m.tee.is_some() { "T" } else { "crossing" }, why_no_return(&skipped, primary.name, secondary.name)));
    }
    // A T: the secondary meets the near edge back from its end (or at its
    // end, when it stops short of the edge); nothing past the primary.
    if let Some(t) = m.tee {
        let qa = sides[0];
        let off = if qa < 0 { -primary.edges.left } else { primary.edges.right };
        let i = |s: f64| real.station_to_internal(s);
        let mut edge_stations = [None, None];
        match t {
            TeeEnd::End => {
                let end = real.built_sta_end();
                let e = station_at_offset(pa, sa, ss, -1.0, off).filter(|e| i(*e) < i(end)).unwrap_or(end);
                edge_stations[0] = Some(e);
            }
            TeeEnd::Start => {
                let start = real.sta_start;
                let e = station_at_offset(pa, sa, ss, 1.0, off).filter(|e| i(*e) > i(start)).unwrap_or(start);
                edge_stations[1] = Some(e);
            }
        }
        return Ok(Design { sta_primary: sp, sta_secondary: ss, point: x, returns, skipped, edge_stations, tee: Some(t) });
    }
    // Where the secondary meets the primary's edges, each way from the crossing.
    let mut edge_stations = [None, None];
    for (i, dir) in [-1.0, 1.0].into_iter().enumerate() {
        // The side of the primary the secondary goes to that way.
        let probe = sa.point_at_station(sa.internal_to_station((sa.station_to_internal(ss) + dir * 0.01).clamp(sa.station_to_internal(sa.sta_start), sa.station_to_internal(sa.built_sta_end()))))?;
        let side = pa.station_offset(probe).map_or(0.0, |(_, o)| o.signum());
        if side == 0.0 {
            continue;
        }
        let off = if side < 0.0 { -primary.edges.left } else { primary.edges.right };
        edge_stations[i] = station_at_offset(pa, sa, ss, dir, off);
    }
    Ok(Design { sta_primary: sp, sta_secondary: ss, point: x, returns, skipped, edge_stations, tee: None })
}

/// Cut the secondary corridor `c` (on alignment `a`) for the intersection:
/// lanes only (`lanes`) from the outermost curb return ends to the
/// primary's edges, no corridor between the edges. `returns` are the curb
/// returns' stations on `a`; `crossing` the station of the crossing.
pub fn split_secondary(c: &mut CorridorData, a: &Alignment, d: &Design, lanes: Option<&str>) -> Result<()> {
    let i = |s: f64| a.station_to_internal(s);
    let x = i(d.sta_secondary);
    let (start, end) = (a.sta_start, a.built_sta_end());
    let e_lo = d.edge_stations[0].unwrap_or(start);
    let e_hi = d.edge_stations[1].unwrap_or(end);
    let before = d.returns.iter().map(|r| r.sta_secondary).filter(|s| i(*s) < x).min_by(|p, q| i(*p).total_cmp(&i(*q)));
    let after = d.returns.iter().map(|r| r.sta_secondary).filter(|s| i(*s) > x).max_by(|p, q| i(*p).total_cmp(&i(*q)));
    if let (Some(l), Some(r0)) = (lanes, before) {
        if i(r0) < i(e_lo) - 1e-6 {
            c.set_region(a, r0, e_lo, Some(l), None)?;
        }
    }
    if let (Some(l), Some(r1)) = (lanes, after) {
        if i(r1) > i(e_hi) + 1e-6 {
            c.set_region(a, e_hi, r1, Some(l), None)?;
        }
    }
    if i(e_hi) > i(e_lo) + 1e-6 {
        c.set_region(a, e_lo, e_hi, None, None)?;
    }
    Ok(())
}

// ── Primary mouth, corner pavement and the secondary's tie ──────────────

/// Swap a `_R` suffix for `_L`.
fn left_name(n: &str) -> String {
    match n.strip_suffix("_R") {
        Some(stem) => format!("{stem}_L"),
        None => n.to_owned(),
    }
}

/// A piece's side: its own, or its subassembly's.
fn piece_side(p: &Piece, subs: &[Subassembly]) -> Side {
    p.side.unwrap_or_else(|| subs.iter().find(|s| s.name.eq_ignore_ascii_case(&p.subassembly)).map_or(Side::Right, |s| s.side))
}

fn side_name(side: i8) -> &'static str {
    if side < 0 { "Left" } else { "Right" }
}

/// Assembly `file` with no roadside on `side` (-1 left, +1 right): its
/// lanes, and the other side's pieces only (a mirrored piece keeps the
/// copy on the side that stays). Named `<name> - No Left Roadside`. The
/// primary road's corridor uses it across the secondary's mouth.
pub fn without_roadside(file: &AssemblyFile, subs: &[Subassembly], side: i8) -> AssemblyFile {
    let (drop, keep) = if side < 0 { (Side::Left, Side::Right) } else { (Side::Right, Side::Left) };
    let mut pieces = Vec::new();
    for p in &file.pieces {
        if at_centre(&p.attach) {
            pieces.push(p.clone());
            continue;
        }
        let own = piece_side(p, subs);
        if own != drop {
            pieces.push(Piece { side: Some(own), mirror: false, ..p.clone() });
        } else if p.mirror {
            let attach = p.attach.as_deref().map(|a| if keep == Side::Right { right_name(a) } else { left_name(a) });
            pieces.push(Piece { side: Some(keep), mirror: false, attach, ..p.clone() });
        }
    }
    AssemblyFile { version: file.version, name: format!("{} - No {} Roadside", file.name, side_name(side)), pieces }
}

/// A curb return's assembly with the corner pavement: `roadside` (on the
/// return's right, away from the roads) and the left half of `lanes`
/// (toward the roads), named `<roadside> + Corner`. `None` when `roadside`
/// already places pieces on its left (a typed assembly): it is used as it is.
pub fn corner_assembly(roadside: &AssemblyFile, lanes: &AssemblyFile, subs: &[Subassembly]) -> Option<AssemblyFile> {
    if roadside.pieces.iter().any(|p| p.mirror || piece_side(p, subs) == Side::Left) {
        return None;
    }
    let left: Vec<&Piece> = lanes.pieces.iter().filter(|p| p.mirror || piece_side(p, subs) == Side::Left).collect();
    let pick: Vec<&Piece> = if left.is_empty() { lanes.pieces.iter().collect() } else { left };
    let mut pieces = roadside.pieces.clone();
    pieces.extend(pick.into_iter().map(|p| Piece { side: Some(Side::Left), mirror: false, ..p.clone() }));
    Some(AssemblyFile { version: roadside.version, name: format!("{} + Corner", roadside.name), pieces })
}

/// The corner pavement's outer edge point: the left top point farthest
/// from the origin (the one whose width and elevation follow the corner's
/// edge line).
pub fn corner_point(placed: &crate::corridor::Placed) -> Option<String> {
    placed
        .points
        .iter()
        .zip(placed.below.iter().chain(std::iter::repeat(&false)))
        .filter(|((_, x, _), below)| *x < -1e-9 && !**below)
        .min_by(|a, b| a.0 .1.total_cmp(&b.0 .1))
        .map(|((n, _, _), _)| n.clone())
}

/// An edge of `a` at `offset` (right positive) as an alignment of its own,
/// only `half` metres each way of displayed station `around` (within its
/// ends): a tight curve elsewhere on the road doesn't matter.
fn edge_line(a: &Alignment, offset: f64, around: f64, half: f64) -> Result<Alignment> {
    let (lo, hi) = (a.station_to_internal(a.sta_start), a.station_to_internal(a.built_sta_end()));
    let x = a.station_to_internal(around);
    let (s0, s1) = (a.internal_to_station((x - half).max(lo)), a.internal_to_station((x + half).min(hi)));
    let link = OffsetOf { parent: String::new(), offset, start: Some(s0), end: Some(s1), ..Default::default() };
    Alignment::new(&AlignmentData { sta_start: Some(s0), coord_geom: build::offset_of(a, &link)?, ..Default::default() })
}

/// Pad on each end of [`reach`], in metres.
const REACH_PAD: f64 = 1.0;

/// The stretch of each road an intersection uses, as displayed stations
/// (from, to), primary then secondary: the curb returns' ends and the
/// meeting point on each, and on the secondary its edge stations and the
/// tie's reach too, [`REACH_PAD`] more each way, within the alignments.
/// The edge offsets are made and checked only over it, so a tight curve
/// elsewhere on a road doesn't refuse the intersection.
pub fn reach(pa: &Alignment, sa: &Alignment, d: &Design, tie: &[TiePart]) -> [(f64, f64); 2] {
    let span = |a: &Alignment, internal: Vec<f64>| -> (f64, f64) {
        let (lo, hi) = (a.station_to_internal(a.sta_start), a.station_to_internal(a.built_sta_end()));
        let min = internal.iter().copied().fold(f64::INFINITY, f64::min);
        let max = internal.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        (a.internal_to_station((min - REACH_PAD).max(lo)), a.internal_to_station((max + REACH_PAD).min(hi)))
    };
    let ip = |s: f64| pa.station_to_internal(s);
    let is = |s: f64| sa.station_to_internal(s);
    let p: Vec<f64> = d.returns.iter().map(|r| ip(r.sta_primary)).chain([ip(d.sta_primary)]).collect();
    let s: Vec<f64> = d
        .returns
        .iter()
        .map(|r| is(r.sta_secondary))
        .chain([is(d.sta_secondary)])
        .chain(d.edge_stations.iter().flatten().map(|e| is(*e)))
        .chain(tie.iter().flat_map(|t| [t.start, t.end]))
        .collect();
    [span(pa, p), span(sa, s)]
}

/// `pvis` carried on along their end grade to internal station `to`, after
/// the last (`at_end`) or before the first: the user's profile over a T's
/// extension ([`extend_tee`]), for the design only.
pub fn extend_pvis(pvis: &[Pvi], at_end: bool, to: f64) -> Vec<Pvi> {
    let mut v = pvis.to_vec();
    let n = v.len();
    if n == 0 {
        return v;
    }
    let (k, j) = if at_end { (n - 1, n.saturating_sub(2)) } else { (0, 1.min(n - 1)) };
    let (p, q) = (&v[k], &v[j]);
    if (at_end && to <= p.station + 1e-6) || (!at_end && to >= p.station - 1e-6) {
        return v;
    }
    let g = if (p.station - q.station).abs() > 1e-9 { (p.elevation - q.elevation) / (p.station - q.station) } else { 0.0 };
    let z = Pvi::new(to, p.elevation + g * (to - p.station));
    if at_end {
        v.push(z);
    } else {
        v.insert(0, z);
    }
    v
}

/// Points every `step` metres along `a` from displayed station `s0` to `s1`
/// (either way), both ends included.
fn along(a: &Alignment, s0: f64, s1: f64, step: f64) -> Result<Vec<Point>> {
    let (i0, i1) = (a.station_to_internal(s0), a.station_to_internal(s1));
    let n = (((i1 - i0).abs() / step).ceil() as usize).max(1);
    (0..=n).map(|k| a.point_at_station(a.internal_to_station(i0 + (i1 - i0) * k as f64 / n as f64))).collect()
}

/// The corner pavement's outer edge for curb return `r`: the primary's
/// edge from the return's end on it to where the two roads' edges meet,
/// then the secondary's edge to the return's other end, running the way
/// the return runs. Returns its points (every metre or so) and its
/// profile: each road's edge elevation (design profile + its fall to the
/// edge), stations from 0.
pub fn corner_boundary(primary: &Road, secondary: &Road, r: &ReturnDesign) -> Result<(Vec<Point>, Vec<Pvi>)> {
    let (pa, sa) = (primary.alignment, secondary.alignment);
    let [qa, qb] = r.quadrant;
    let (oa, fa) = primary.edges.side(qa);
    let (ob, fb) = secondary.edges.side(qb);
    // The edges near the corner only: the edges meet R·tan(Δ/2) from the
    // return's ends (Δ/2 capped at 80° for a very sharp corner).
    let radius = match r.geom.first() {
        Some(crate::alignment::ElementData::Curve(c)) => c.start.distance(c.center),
        _ => r.length,
    };
    let delta = if radius > 1e-9 { r.length / radius } else { 0.0 };
    let half = radius * (delta / 2.0).min(80f64.to_radians()).tan() + oa + ob + 5.0;
    let ea = edge_line(pa, f64::from(qa) * oa, r.sta_primary, half)?;
    let eb = edge_line(sa, f64::from(qb) * ob, r.sta_secondary, half)?;
    let ra = Alignment::new(&AlignmentData { sta_start: Some(0.0), coord_geom: r.geom.clone(), ..Default::default() })?;
    let (start, mid) = (ra.point_at_station(ra.sta_start)?, ra.point_at_station(ra.sta_start + ra.length / 2.0)?);
    let end = ra.point_at_station(ra.sta_end())?;
    let (on_a, n_a, _) = frame(pa, r.sta_primary)?;
    let on_a = Point::new(on_a.n + n_a.n * f64::from(qa) * oa, on_a.e + n_a.e * f64::from(qa) * oa);
    let from_a = start.distance(on_a) <= end.distance(on_a);
    let (at_a, at_b) = if from_a { (start, end) } else { (end, start) };
    let Some(&(xa, xb, _)) = build::alignment_crossings(&ea, &eb)?.iter().min_by(|x, y| x.2.distance(mid).total_cmp(&y.2.distance(mid))) else {
        return err("The two roads' edges don't meet at this corner");
    };
    let sta_on = |a: &Alignment, p: Point| a.station_offset(p).map(|s| s.0).ok_or_else(|| Error("A curb return end is off its road's edge".into()));
    let mut pts: Vec<(Point, bool)> = along(&ea, sta_on(&ea, at_a)?, xa, 1.0)?.into_iter().map(|p| (p, true)).collect();
    pts.extend(along(&eb, xb, sta_on(&eb, at_b)?, 1.0)?.into_iter().skip(1).map(|p| (p, false)));
    if !from_a {
        pts.reverse();
    }
    pts.dedup_by(|x, y| x.0.distance(y.0) < 1e-6);
    let mut pvis = Vec::with_capacity(pts.len());
    let mut s = 0.0;
    for (k, &(p, primary_edge)) in pts.iter().enumerate() {
        if k > 0 {
            s += p.distance(pts[k - 1].0);
        }
        let z = if primary_edge {
            let st = pa.station_offset(p).map(|x| x.0).unwrap_or(r.sta_primary);
            zg(pa, primary.profile, st, primary.name)?.0 + fa
        } else {
            let st = sa.station_offset(p).map(|x| x.0).unwrap_or(r.sta_secondary);
            zg(sa, secondary.profile, st, secondary.name)?.0 + fb
        };
        pvis.push(Pvi::new(s, z));
    }
    Ok((pts.into_iter().map(|x| x.0).collect(), pvis))
}

/// One stretch of the secondary's design profile replaced by an
/// intersection's tie: internal stations of the secondary, and the points
/// that replace the profile between them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TiePart {
    pub start: f64,
    pub end: f64,
    pub pvis: Vec<Pvi>,
}

/// The primary road's finished surface under displayed station `s` of the
/// secondary: its crown (design profile) falling straight to each edge's
/// fall, flat past the edge.
fn primary_surface(primary: &Road, sa: &Alignment, s: f64) -> Result<f64> {
    let q = sa.point_at_station(s)?;
    let (st, off) = primary.alignment.station_offset(q).ok_or_else(|| Error(format!("Station {s:.3} of the secondary is off the primary")))?;
    let (zc, _) = zg(primary.alignment, primary.profile, st, primary.name)?;
    let (edge, fall) = primary.edges.side(if off < 0.0 { -1 } else { 1 });
    Ok(zc + if edge > 1e-9 { fall * (off.abs() / edge).min(1.0) } else { fall })
}

/// Civil 3D's secondary-road tie ("adjust the secondary profile to the
/// primary's crown"): over the intersection's reach of the secondary
/// (from the outer curb return ends, or `radius` past the primary's edge
/// where a side has none, to the same on the far side), its profile is
/// replaced by the primary's surface between the primary's edges and a
/// smooth curve from there to `user` at the reach's ends, meeting both
/// with their grades. The secondary's own profile is kept outside.
pub fn tie_parts(primary: &Road, sa: &Alignment, user: &crate::profile::Profile, d: &Design, radius: f64) -> Result<Vec<TiePart>> {
    let i = |s: f64| sa.station_to_internal(s);
    let (lo, hi) = (i(sa.sta_start), i(sa.built_sta_end()));
    let x = i(d.sta_secondary);
    let user_at = |si: f64| -> Result<(f64, f64)> {
        match (user.elevation_at(si), user.grade_at(si)) {
            (Some(z), Some(g)) => Ok((z, g)),
            _ => err(format!("The secondary's profile has no elevation at station {:.3}", sa.internal_to_station(si))),
        }
    };
    let surf = |si: f64| primary_surface(primary, sa, sa.internal_to_station(si.clamp(lo, hi)));
    // The outer curb return end that way, or `radius` past the edge.
    let reach = |edge: f64, dir: f64| -> f64 {
        let outer = d.returns.iter().map(|r| i(r.sta_secondary)).filter(|s| (s - x) * dir > 0.0).max_by(|p, q| (p * dir).total_cmp(&(q * dir)));
        outer.filter(|r| (r - edge) * dir > 0.5).unwrap_or(edge + dir * radius.max(1.0)).clamp(lo, hi)
    };
    let h = 0.1;
    let mut pvis: Vec<Pvi> = Vec::new();
    let e_lo = d.edge_stations[0].map(i);
    let e_hi = d.edge_stations[1].map(i);
    let (a0, a1) = (e_lo.unwrap_or(lo), e_hi.unwrap_or(hi));
    let mut start = a0;
    if let Some(e) = e_lo {
        let r0 = reach(e, -1.0);
        if e - r0 > 0.5 {
            let (zu, gu) = user_at(r0)?;
            let (ze, ge) = (surf(e)?, (surf(e + h)? - surf(e)?) / h);
            pvis.extend(hermite_pvis(e - r0, zu, gu, ze, ge, 1.0).into_iter().map(|p| Pvi::new(p.station + r0, p.elevation)));
            start = r0;
        }
    }
    // Across the primary every metre, and at the crown.
    let n = ((a1 - a0).ceil() as usize).max(1);
    let across = (0..=n).map(|k| a0 + (a1 - a0) * k as f64 / n as f64).chain((a0 < x && x < a1).then_some(x));
    for s in across {
        pvis.push(Pvi::new(s, surf(s)?));
    }
    let mut end = a1;
    if let Some(e) = e_hi {
        let r1 = reach(e, 1.0);
        if r1 - e > 0.5 {
            let (zu, gu) = user_at(r1)?;
            let (ze, ge) = (surf(e)?, (surf(e)? - surf(e - h)?) / h);
            pvis.extend(hermite_pvis(r1 - e, ze, ge, zu, gu, 1.0).into_iter().map(|p| Pvi::new(p.station + e, p.elevation)));
            end = r1;
        }
    }
    pvis.sort_by(|a, b| a.station.total_cmp(&b.station));
    pvis.dedup_by(|a, b| (a.station - b.station).abs() < 1e-6);
    Ok(vec![TiePart { start, end, pvis }])
}

/// The secondary's profile with every tie in `parts` laid on `user` (its
/// own points `user_pvis`): `user` sampled every metre outside the ties
/// (and at its own PVIs), the ties' points inside.
pub fn tied_pvis(user: &crate::profile::Profile, user_pvis: &[Pvi], parts: &[TiePart]) -> Vec<Pvi> {
    let (Some(first), Some(last)) = (user_pvis.first(), user_pvis.last()) else { return Vec::new() };
    let (s0, s1) = (first.station, last.station);
    let inside = |s: f64| parts.iter().any(|p| p.start - 1e-6 <= s && s <= p.end + 1e-6);
    let n = ((s1 - s0).ceil() as usize).max(1);
    let mut stations: Vec<f64> = (0..=n).map(|k| s0 + (s1 - s0) * k as f64 / n as f64).collect();
    stations.extend(user_pvis.iter().map(|p| p.station));
    let mut out: Vec<Pvi> = stations.into_iter().filter(|s| !inside(*s)).filter_map(|s| Some(Pvi::new(s, user.elevation_at(s)?))).collect();
    for p in parts {
        out.extend(p.pvis.iter().filter(|q| q.station >= s0 - 1e-6 && q.station <= s1 + 1e-6).map(|q| Pvi::new(q.station, q.elevation)));
    }
    out.sort_by(|a, b| a.station.total_cmp(&b.station));
    out.dedup_by(|a, b| (a.station - b.station).abs() < 1e-6);
    out
}

/// What [`keep_hand_edits`] did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EditsKept {
    /// Edited stretches kept (outside every tie), as (from, to) stations.
    pub kept: Vec<(f64, f64)>,
    /// Edited stretches inside a tie, which the tie replaced.
    pub replaced: Vec<(f64, f64)>,
}

/// Hand edits of the tied profile, kept on a rebuild. `fresh` is the tied
/// profile the rebuild makes, `existing` the one in the project now and
/// `made` the one the last build made (before edits were kept). Where `existing` differs from
/// `made` by more than a millimetre the user edited it: outside the ties
/// (`parts`) the edited stretch keeps `existing`'s points; inside a tie the
/// tie wins, and the stretch is listed to warn about.
pub fn keep_hand_edits(fresh: &[Pvi], existing: &[Pvi], made: &[Pvi], parts: &[TiePart]) -> (Vec<Pvi>, EditsKept) {
    let mut out = EditsKept::default();
    let (Ok(pe), Ok(pm)) = (crate::profile::Profile::new(existing), crate::profile::Profile::new(made)) else { return (fresh.to_vec(), out) };
    let mut samples: Vec<f64> = existing.iter().chain(made).map(|p| p.station).collect();
    samples.sort_by(f64::total_cmp);
    samples.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    let edited = |s: f64| match (pe.elevation_at(s), pm.elevation_at(s)) {
        (Some(a), Some(b)) => (a - b).abs() > 1e-3,
        (None, None) => false,
        _ => true,
    };
    let in_part = |s: f64| parts.iter().any(|p| p.start - 1e-6 <= s && s <= p.end + 1e-6);
    // Edited stretches: from the last unedited sample before an edited run
    // to the first one after it (open at both ends).
    let mut stretches: Vec<(f64, f64, Vec<f64>)> = Vec::new();
    let mut k = 0;
    while k < samples.len() {
        if !edited(samples[k]) {
            k += 1;
            continue;
        }
        let from = if k > 0 { samples[k - 1] } else { samples[k] - 1e-6 };
        let mut run = Vec::new();
        while k < samples.len() && edited(samples[k]) {
            run.push(samples[k]);
            k += 1;
        }
        let to = samples.get(k).copied().unwrap_or(run[run.len() - 1] + 1e-6);
        stretches.push((from, to, run));
    }
    if stretches.is_empty() {
        return (fresh.to_vec(), out);
    }
    let in_edit = |s: f64| stretches.iter().any(|(a, b, _)| *a + 1e-6 < s && s < *b - 1e-6);
    let mut pvis: Vec<Pvi> = fresh.iter().filter(|p| in_part(p.station) || !in_edit(p.station)).cloned().collect();
    pvis.extend(existing.iter().filter(|p| !in_part(p.station) && in_edit(p.station)).cloned());
    pvis.sort_by(|a, b| a.station.total_cmp(&b.station));
    pvis.dedup_by(|a, b| (a.station - b.station).abs() < 1e-6);
    for (_, _, run) in &stretches {
        let (inside, outside): (Vec<f64>, Vec<f64>) = run.iter().partition(|s| in_part(**s));
        if let (Some(a), Some(b)) = (inside.first(), inside.last()) {
            out.replaced.push((*a, *b));
        }
        if let (Some(a), Some(b)) = (outside.first(), outside.last()) {
            out.kept.push((*a, *b));
        }
    }
    (pvis, out)
}

/// Cut the primary corridor `c` (on `a`) across the secondary's mouth: on
/// each side the curb returns are on, from one return's end to the other,
/// that side's roadside stops; the lanes run through. `no_left` and
/// `no_right` are the assemblies with no roadside on that side, `lanes`
/// the one with none on either (where both sides' mouths overlap).
pub fn split_primary(c: &mut CorridorData, a: &Alignment, d: &Design, lanes: &str, no_left: &str, no_right: &str) -> Result<()> {
    let i = |s: f64| a.station_to_internal(s);
    let x = i(d.sta_primary);
    let mut mouth: [Option<(f64, f64)>; 2] = [None, None];
    for (k, side) in [-1i8, 1].into_iter().enumerate() {
        let st: Vec<f64> = d.returns.iter().filter(|r| r.quadrant[0] == side).map(|r| i(r.sta_primary)).collect();
        let range = match st.as_slice() {
            [] => None,
            // One corner only: as wide again on the crossing's other side.
            [s] => Some((s.min(2.0 * x - s), s.max(2.0 * x - s))),
            _ => Some((st.iter().copied().fold(f64::MAX, f64::min), st.iter().copied().fold(f64::MIN, f64::max))),
        };
        mouth[k] = range.filter(|(p, q)| q - p > 1e-6);
    }
    let mut cuts: Vec<f64> = mouth.iter().flatten().flat_map(|(p, q)| [*p, *q]).collect();
    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|p, q| (*p - *q).abs() < 1e-6);
    let open = |k: usize, s: f64| mouth[k].is_some_and(|(p, q)| p - 1e-6 <= s && s <= q + 1e-6);
    for w in cuts.windows(2) {
        let m = 0.5 * (w[0] + w[1]);
        let asm = match (open(0, m), open(1, m)) {
            (true, true) => lanes,
            (true, false) => no_left,
            (false, true) => no_right,
            (false, false) => continue,
        };
        c.set_region(a, a.internal_to_station(w[0]), a.internal_to_station(w[1]), Some(asm), None)?;
    }
    Ok(())
}

// ── Cul-de-sac ──────────────────────────────────────────────────────────

/// A designed cul-de-sac loop.
#[derive(Debug, Clone)]
pub struct BulbDesign {
    pub geom: Vec<crate::alignment::ElementData>,
    pub length: f64,
    /// Station on the road where the loop leaves (and rejoins) the edges.
    pub sta_road: f64,
    pub pvis: Vec<Pvi>,
}

/// A cul-de-sac at the end of road `road`: a bulb of `radius` centred on
/// the road's end point, joined to the road's left and right edges by
/// returns of `return_radius`. The loop starts on the right edge, runs
/// round the bulb anticlockwise (roadside on its right) and ends on the
/// left edge. Its profile runs from the road's right edge to a bulb at
/// the end's crown elevation plus `fall` (the bulb's edge height relative
/// to the centre: negative falls from the centre to the edge), and back
/// to the left edge, the ends matching the road's edge grades.
pub fn design_bulb(road: &Road, radius: f64, return_radius: f64, fall: f64) -> Result<BulbDesign> {
    let a = road.alignment;
    let (w_r, f_r) = road.edges.side(1);
    let (w_l, f_l) = road.edges.side(-1);
    let w = w_r.max(w_l);
    if !(radius > w) {
        return err(format!("The bulb radius {radius} must be more than the road's edge offset {w:.2} m"));
    }
    if !(return_radius > 0.0) {
        return err("The return radius must be above 0");
    }
    let end = a.built_sta_end();
    let (e, n, t) = frame(a, end)?;
    let pt = |along: f64, side: f64| Point::new(e.n + t.n * along + n.n * side, e.e + t.e * along + n.e * side);
    let rr = return_radius;
    let s_r = ((radius + rr).powi(2) - (w_r + rr).powi(2)).sqrt();
    let s_l = ((radius + rr).powi(2) - (w_l + rr).powi(2)).sqrt();
    let len = a.length;
    if s_r.max(s_l) >= len {
        return err(format!("The cul-de-sac needs {:.3} m of road before its end; the road is {len:.3} m", s_r.max(s_l)));
    }
    let (p1, c1) = (pt(-s_r, w_r), pt(-s_r, w_r + rr));
    let (p2, c2) = (pt(-s_l, -w_l), pt(-s_l, -(w_l + rr)));
    let toward = |c: Point, k: f64| Point::new(c.n + (e.n - c.n) * k, c.e + (e.e - c.e) * k);
    let t1 = toward(c1, rr / (radius + rr));
    let t2 = toward(c2, rr / (radius + rr));
    let geom = vec![
        build::curve(p1, c1, t1, Rotation::Cw, None),
        build::curve(t1, e, t2, Rotation::Ccw, None),
        build::curve(t2, c2, p2, Rotation::Cw, None),
    ];
    let data = AlignmentData { sta_start: Some(0.0), coord_geom: geom.clone(), ..Default::default() };
    let lp = Alignment::new(&data)?;
    let sta_r = a.internal_to_station(a.station_to_internal(end) - s_r);
    let sta_l = a.internal_to_station(a.station_to_internal(end) - s_l);
    let (zr, gr) = zg(a, road.profile, sta_r, road.name)?;
    let (zl, gl) = zg(a, road.profile, sta_l, road.name)?;
    let (ze, _) = zg(a, road.profile, end, road.name)?;
    let zb = ze + fall;
    let el: Vec<f64> = lp.elements.iter().map(|x| x.length()).collect();
    let (l1, l2, l3) = (el[0], el[1], el[2]);
    let mut pvis = hermite_pvis(l1, zr + f_r, gr, zb, 0.0, 1.0);
    pvis.pop();
    pvis.extend(hermite_pvis(l2, zb, 0.0, zb, 0.0, 2.0).into_iter().map(|p| Pvi::new(p.station + l1, p.elevation)));
    pvis.pop();
    // The loop runs back along the road on the left edge: against its grade.
    pvis.extend(hermite_pvis(l3, zb, 0.0, zl + f_l, -gl, 1.0).into_iter().map(|p| Pvi::new(p.station + l1 + l2, p.elevation)));
    Ok(BulbDesign { geom, length: lp.length, sta_road: if s_r >= s_l { sta_r } else { sta_l }, pvis })
}

// ── Project records ─────────────────────────────────────────────────────

/// One curb return of an intersection, as saved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReturnPart {
    pub quadrant: [i8; 2],
    pub alignment: String,
    pub profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corridor: Option<String>,
    pub sta_primary: f64,
    pub sta_secondary: f64,
    /// The corner pavement's outer edge (an alignment with a profile
    /// "Corner"), which the return corridor's corner lane targets. Absent
    /// in files from before the corner was paved, or with no lanes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge: Option<String>,
}

/// A corridor's regions before an intersection or cul-de-sac cut them, so
/// a rebuild starts again from them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CorridorBefore {
    pub corridor: String,
    pub assembly: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<Region>,
    /// The corridor's regions (as `effective_regions` gives them) as the
    /// last cut made them, before hand edits were laid back on, so a rebuild can tell the user's edits since
    /// from the cut's own regions. Absent in files from before it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<Vec<Region>>,
    /// The corridor's profile before an intersection tied it to the
    /// primary's crown. Absent in files from before the tie.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

/// Two regions alike but for their stations.
fn same_content(x: &Region, y: &Region) -> bool {
    Region { start: 0.0, end: 0.0, ..x.clone() } == Region { start: 0.0, end: 0.0, ..y.clone() }
}

impl CorridorBefore {
    fn of(c: &CorridorData) -> Self {
        Self { corridor: c.name.clone(), assembly: c.assembly.clone(), regions: c.regions.clone(), made: None, profile: Some(c.profile.clone()) }
    }
    /// `c` as it was before the cut. A base assembly changed since the cut
    /// (`RD_CORRIDOR … ASSEMBLY=`; a cut never changes it) is the user's:
    /// it is kept, and the regions before that named the old one name it.
    fn restore(&self, c: &mut CorridorData) {
        let base = if c.assembly.eq_ignore_ascii_case(&self.assembly) { self.assembly.clone() } else { c.assembly.clone() };
        c.regions = self
            .regions
            .iter()
            .cloned()
            .map(|mut r| {
                if r.assembly.eq_ignore_ascii_case(&self.assembly) {
                    r.assembly = base.clone();
                }
                r
            })
            .collect();
        c.assembly = base;
        if let Some(p) = &self.profile {
            c.profile = p.clone();
        }
    }

    /// The corridor's assembly at `sta` before the cut.
    fn assembly_at(&self, c: &CorridorData, a: &Alignment, sta: f64) -> String {
        let mut fresh = c.clone();
        self.restore(&mut fresh);
        fresh.assembly_at(a, sta).unwrap_or(fresh.assembly)
    }

    /// Cut `c` (on `a`) again: back to its regions before, `cut` applied,
    /// then every region the user edited since the last cut laid back on
    /// top, as it was. A region counts as the cut's own when the last cut
    /// wrote one alike (assembly, frequency, slots, overrides) that holds
    /// its stations: a remnant of a split or trimmed cut region is not an
    /// edit. Files from before `made` was kept compare only the content
    /// with what the cut makes now (and the regions before). Remembers what
    /// this cut wrote; returns notes (edits kept, edits that no longer fit).
    fn recut(&mut self, c: &mut CorridorData, a: &Alignment, cut: impl FnOnce(&mut CorridorData) -> Result<()>) -> Result<Vec<String>> {
        let i = |s: f64| a.station_to_internal(s);
        let current = c.effective_regions(a);
        let mut fresh = c.clone();
        self.restore(&mut fresh);
        let before = fresh.effective_regions(a);
        // Which corridor, and why: a bare region error names neither.
        cut(&mut fresh).map_err(|e| {
            let why = if e.0.contains("no region") { " (the cut covers all of it)" } else { "" };
            Error(format!("Corridor '{}' can't be cut here: {e}{why}", c.name))
        })?;
        let now = fresh.effective_regions(a);
        let is_cut = |r: &Region| match &self.made {
            Some(made) => made.iter().any(|m| same_content(m, r) && i(m.start) <= i(r.start) + 1e-6 && i(r.end) <= i(m.end) + 1e-6),
            None => now.iter().chain(&before).any(|m| same_content(m, r)),
        };
        let edited: Vec<Region> = current.into_iter().filter(|r| !is_cut(r)).collect();
        let mut notes = Vec::new();
        let mut kept = 0;
        for r in edited {
            match fresh.set_region(a, r.start, r.end, Some(&r.assembly), r.frequency) {
                Ok(()) => {
                    if let Some(slot) = fresh.regions.iter_mut().find(|x| x.start == r.start && x.end == r.end && x.assembly == r.assembly && x.slots.is_empty() && x.overrides.is_empty()) {
                        *slot = r;
                    }
                    kept += 1;
                }
                Err(e) => notes.push(format!("Corridor '{}': a hand-edited region {}–{} ({}) no longer fits and was dropped: {e}", c.name, r.start, r.end, r.assembly)),
            }
        }
        if kept > 0 {
            notes.push(format!("Corridor '{}' keeps {kept} hand-edited region{}", c.name, if kept == 1 { "" } else { "s" }));
        }
        // A changed base assembly is now the one before the cut.
        if !self.assembly.eq_ignore_ascii_case(&fresh.assembly) {
            for r in &mut self.regions {
                if r.assembly.eq_ignore_ascii_case(&self.assembly) {
                    r.assembly = fresh.assembly.clone();
                }
            }
            self.assembly = fresh.assembly.clone();
        }
        *c = fresh;
        // The cut's own regions, not the edits laid on them: an edit stays
        // an edit on the next rebuild too.
        self.made = Some(now);
        Ok(notes)
    }
}

/// An intersection as saved in `intersections/<name>.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IntersectionData {
    pub name: String,
    pub primary: String,
    pub primary_profile: String,
    pub secondary: String,
    pub secondary_profile: String,
    pub radius: f64,
    pub primary_edges: Edges,
    pub secondary_edges: Edges,
    /// The crossing's station on the primary (picks the crossing again on
    /// a rebuild when the roads cross more than once).
    pub station: f64,
    /// The curb returns' corridor assembly; none makes no corridors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_assembly: Option<String>,
    /// The secondary's lanes-only assembly in the intersection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lanes_assembly: Option<String>,
    /// The secondary's corridor, as it was before the cut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_corridor: Option<CorridorBefore>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    #[serde(default)]
    pub returns: Vec<ReturnPart>,
    /// Edge offset alignments (made or reused).
    #[serde(default)]
    pub offsets: Vec<String>,
    /// The primary's corridor, as it was before its roadside was cut back
    /// across the secondary's mouth. Absent in files from before that cut
    /// (the next rebuild takes the corridor as it is then).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_corridor: Option<CorridorBefore>,
    /// The stretch of the secondary's profile tied to the primary's crown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tie: Vec<TiePart>,
    /// The secondary's tied profile (`<profile> - Tied`), shared by every
    /// intersection on the same secondary profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tie_profile: Option<String>,
    /// The tied profile's points as the last build made them (before hand
    /// edits were laid back on), so the next
    /// one can tell hand edits from its own. Absent in older files (their
    /// next rebuild writes the tied profile afresh).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tie_made: Option<Vec<Pvi>>,
    /// Hash of the roads' alignments, profiles and assemblies at the last
    /// build: a different one now means the intersection is out of date.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs: Option<String>,
    /// Why the last automatic rebuild failed; cleared by a rebuild.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_of_date: Option<String>,
    /// A T: which end of the secondary meets the primary (set by each
    /// build; absent for a crossing and in files from before T-junctions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tee: Option<TeeEnd>,
    /// A T whose secondary stopped short (up to [`T_EXTEND_MAX`]): the line
    /// added to the secondary's alignment file to reach the primary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extension: Option<TeeExtension>,
}

/// A cul-de-sac as saved in `culdesacs/<name>.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CulDeSacData {
    pub name: String,
    pub alignment: String,
    pub profile: String,
    pub radius: f64,
    pub return_radius: f64,
    pub edges: Edges,
    /// Bulb edge height relative to the road's end (crown) elevation.
    pub fall: f64,
    pub loop_alignment: String,
    pub loop_profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_corridor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assembly: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lanes_assembly: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub road_corridor: Option<CorridorBefore>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    /// Road station where the loop leaves the edges.
    #[serde(default)]
    pub sta_road: f64,
    /// Hash of the road's alignment, profile and assemblies at the last
    /// build, as for an intersection. Absent in older files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs: Option<String>,
    /// Why the last automatic rebuild failed; cleared by a rebuild.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_of_date: Option<String>,
}

/// What to make for a new intersection ([`Project::create_intersection`]).
#[derive(Debug, Clone, Default)]
pub struct IntersectionRequest {
    pub name: Option<String>,
    pub primary: String,
    pub secondary: String,
    /// Design profiles; the alignment's only layout profile when `None`.
    pub primary_profile: Option<String>,
    pub secondary_profile: Option<String>,
    pub radius: f64,
    /// Edge offset both roads, both sides; from the corridors' assemblies when `None`.
    pub offset: Option<f64>,
    /// The curb returns' assembly; the secondary's roadside when `None`.
    pub assembly: Option<String>,
    /// Which crossing (station on the primary); the first when `None`.
    pub near: Option<f64>,
}

/// What to make for a new cul-de-sac ([`Project::create_culdesac`]).
#[derive(Debug, Clone, Default)]
pub struct CulDeSacRequest {
    pub name: Option<String>,
    pub alignment: String,
    pub profile: Option<String>,
    pub radius: f64,
    pub return_radius: f64,
    pub offset: Option<f64>,
    /// Bulb edge height relative to the road's end, in percent of the
    /// radius (`-2` falls 2 % from the centre to the edge); the road's
    /// edge fall over the edge offset when `None`.
    pub xfall: Option<f64>,
    pub assembly: Option<String>,
}

/// A rebuild's outcome, to report and redraw.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Built {
    pub name: String,
    /// Alignments written (curb returns, the loop, new offsets).
    pub alignments: Vec<String>,
    /// Corridors written or cut, marked out of date.
    pub corridors: Vec<String>,
    /// Notes (skipped corners, missing corridors).
    pub notes: Vec<String>,
}

/// What [`Project::rebuild_stale_intersections`] did.
#[derive(Debug, Default)]
pub struct StaleRun {
    pub rebuilt: Vec<Built>,
    /// Out of date, waiting: none of its corridors rebuilds after a save.
    pub waiting: Vec<(String, String)>,
    pub failed: Vec<(String, String)>,
    /// The same for the cul-de-sacs.
    pub culdesacs_rebuilt: Vec<Built>,
    pub culdesacs_waiting: Vec<(String, String)>,
    pub culdesacs_failed: Vec<(String, String)>,
}

thread_local! {
    /// Set while an intersection writes its pieces, so the saves it makes
    /// don't start another rebuild.
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

struct Busy;
impl Busy {
    fn take() -> Option<Busy> {
        if BUSY.with(|b| b.replace(true)) { None } else { Some(Busy) }
    }
}
impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.with(|b| b.set(false));
    }
}

fn lc(s: &str) -> String {
    s.to_lowercase()
}

impl Project {
    pub fn intersection_path(&self, name: &str) -> PathBuf {
        self.dir.join("intersections").join(format!("{}.json", crate::names::file_stem(name)))
    }

    pub fn culdesac_path(&self, name: &str) -> PathBuf {
        self.dir.join("culdesacs").join(format!("{}.json", crate::names::file_stem(name)))
    }

    fn read_dir_json<T: serde::de::DeserializeOwned>(&self, dir: &str) -> Vec<T> {
        crate::names::sorted_paths(&self.dir.join(dir))
            .into_iter()
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .filter_map(|p| serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok())
            .collect()
    }

    /// All intersections, sorted by name.
    pub fn intersections(&self) -> Vec<IntersectionData> {
        let mut v: Vec<IntersectionData> = self.read_dir_json("intersections");
        v.sort_by_key(|x| lc(&x.name));
        v
    }

    /// All cul-de-sacs, sorted by name.
    pub fn culdesacs(&self) -> Vec<CulDeSacData> {
        let mut v: Vec<CulDeSacData> = self.read_dir_json("culdesacs");
        v.sort_by_key(|x| lc(&x.name));
        v
    }

    /// The intersections and cul-de-sacs that are up to date now, by name:
    /// taken before a rename, for [`Self::restamp_junctions`].
    pub fn fresh_junctions(&self) -> (Vec<String>, Vec<String>) {
        (
            self.intersections().into_iter().filter(|x| x.inputs.is_some() && self.intersection_out_of_date(x).is_none()).map(|x| x.name).collect(),
            self.culdesacs().into_iter().filter(|x| x.inputs.is_some() && self.culdesac_out_of_date(x).is_none()).map(|x| x.name).collect(),
        )
    }

    /// After a rename of an alignment or a profile: stamp the inputs of the
    /// junctions in `fresh` again. The stamp hashes the roads' records,
    /// names and all, so the rename alone would read as a change and every
    /// junction on the road as out of date. One that can't be written keeps
    /// its old stamp, and reads out of date until its next rebuild.
    pub fn restamp_junctions(&self, fresh: &(Vec<String>, Vec<String>)) {
        for mut x in self.intersections().into_iter().filter(|x| fresh.0.contains(&x.name)) {
            let now = self.intersection_inputs(&x);
            if x.inputs.as_deref() != Some(now.as_str()) {
                x.inputs = Some(now);
                let _ = crate::project::write_json(&self.intersection_path(&x.name), &x);
            }
        }
        for mut x in self.culdesacs().into_iter().filter(|x| fresh.1.contains(&x.name)) {
            let now = self.culdesac_inputs(&x);
            if x.inputs.as_deref() != Some(now.as_str()) {
                x.inputs = Some(now);
                let _ = crate::project::write_json(&self.culdesac_path(&x.name), &x);
            }
        }
    }

    /// An alignment's design profile: `name`, or its only layout profile.
    fn design_profile(&self, alignment: &str, name: Option<&str>) -> Result<ProfileData> {
        let all = self.profiles(alignment);
        if let Some(n) = name {
            // As every typed name is matched: a typed `_` reads as a space,
            // and a stored `_` (`L104 FG_RP`) still matches `L104 FG RP`.
            let names: Vec<&str> = all.iter().map(|p| p.name.as_str()).collect();
            let i = crate::names::find_named(&names, n).ok_or_else(|| Error(format!("'{alignment}' has no profile '{n}'")))?;
            return Ok(all.into_iter().nth(i).expect("found above"));
        }
        // An intersection's tied profile is made from a design profile,
        // not one to design from.
        let tied: Vec<String> = self.intersections().into_iter().filter(|x| x.secondary.eq_ignore_ascii_case(alignment)).filter_map(|x| x.tie_profile).collect();
        let layout: Vec<ProfileData> =
            all.into_iter().filter(|p| matches!(p.source, Source::Layout) && !tied.iter().any(|t| t.eq_ignore_ascii_case(&p.name))).collect();
        match layout.len() {
            1 => Ok(layout.into_iter().next().unwrap()),
            0 => err(format!("'{alignment}' has no design profile")),
            _ => err(format!(
                "'{alignment}' has several design profiles ({}); name one",
                layout.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")
            )),
        }
    }

    fn corridor_on(&self, alignment: &str) -> Option<CorridorData> {
        self.corridors().into_iter().find(|c| c.alignment.eq_ignore_ascii_case(alignment))
    }

    /// Cut a corridor's assembly ([`split_assembly`]) and save its two
    /// halves as project assemblies.
    fn split_saved(&self, assembly: &str) -> Result<RoadSplit> {
        let (file, subs) = self.load_assembly_copy(assembly)?;
        let codes = self.project_codes()?;
        let split = split_assembly(&file, &subs, &codes)?;
        self.save_derived_assembly(&split.lanes)?;
        if let Some(r) = &split.roadside {
            self.save_derived_assembly(r)?;
        }
        Ok(split)
    }

    /// The edges of a road: typed, or from its corridor's assembly at `sta`.
    /// `save`: the assembly's two halves are saved as project assemblies
    /// too; a probe before the roads are known to meet saves nothing, so a
    /// refusal leaves no files behind.
    fn road_edges(&self, alignment: &str, offset: Option<f64>, sta: f64, save: bool) -> Result<(Edges, Option<RoadSplit>)> {
        if let Some(o) = offset {
            return Ok((Edges::flat(o), None));
        }
        let Some(c) = self.corridor_on(alignment) else {
            return err(format!("'{alignment}' has no corridor to take its lane widths from; give OFFSET="));
        };
        let a = Alignment::new(&self.alignment_stored(alignment).map_err(Error)?)?;
        let asm = c.assembly_at(&a, sta).unwrap_or(c.assembly.clone());
        let split = if save {
            self.split_saved(&asm)?
        } else {
            let (file, subs) = self.load_assembly_copy(&asm)?;
            split_assembly(&file, &subs, &self.project_codes()?)?
        };
        Ok((split.edges, Some(split)))
    }

    fn write_corridor(&self, c: &CorridorData, why: &str) -> Result<()> {
        crate::project::write_json(&self.corridor_path(&c.name), c).map_err(Error)?;
        crate::corridor_state::mark_out_of_date(&self.dir, &c.name, why).map_err(Error)
    }

    /// The edge offset alignment of `parent` at `offset` (right positive)
    /// over displayed stations `range` ([`reach`]): an existing one of
    /// another name that covers the range (a whole-length one, say), or the
    /// intersection's own `own` over just the range, written afresh.
    fn edge_offset(&self, parent: &str, offset: f64, range: (f64, f64), own: &str, made: &mut Vec<String>) -> Result<String> {
        let pa = Alignment::new(&self.alignment_stored(parent).map_err(Error)?)?;
        let i = |s: f64| pa.station_to_internal(s);
        if let Some(n) = self.alignments().into_iter().find_map(|d| {
            let l = d.offset_of.as_ref()?;
            let covers = l.start.is_none_or(|s| i(s) <= i(range.0) + 1e-6) && l.end.is_none_or(|e| i(e) >= i(range.1) - 1e-6);
            let name = d.name?;
            (l.parent.eq_ignore_ascii_case(parent) && (l.offset - offset).abs() < 1e-6 && covers && !name.eq_ignore_ascii_case(own)).then_some(name)
        }) {
            return Ok(n);
        }
        let link = OffsetOf { parent: parent.to_owned(), offset, start: Some(range.0), end: Some(range.1), ..Default::default() };
        let name = own.to_owned();
        let data = AlignmentData {
            name: Some(name.clone()),
            sta_start: Some(range.0),
            coord_geom: build::offset_of(&pa, &link).map_err(|x| Error(format!("The edge offset of '{parent}' at {offset} m: {x}")))?,
            offset_of: Some(link),
            kind: Some(AlignmentKind::Offset),
            ..Default::default()
        };
        Alignment::new(&data)?;
        self.save_alignment(&data).map_err(Error)?;
        made.push(name.clone());
        Ok(name)
    }

    /// Make intersection `req`: designs it, saves the record and builds its
    /// pieces ([`Self::rebuild_intersection`]).
    pub fn create_intersection(&self, req: &IntersectionRequest) -> Result<Built> {
        let _busy = Busy::take();
        let pd = self.alignment_stored(&req.primary).map_err(Error)?;
        let sd = self.alignment_stored(&req.secondary).map_err(Error)?;
        let (pn, sn) = (pd.name.clone().unwrap_or_default(), sd.name.clone().unwrap_or_default());
        if pn.eq_ignore_ascii_case(&sn) {
            return err("The primary and secondary roads must be two different alignments");
        }
        if !(req.radius.is_finite() && req.radius > 0.0) {
            return err("R= must be above 0");
        }
        let existing = self.intersections();
        let name = match &req.name {
            Some(n) => {
                if existing.iter().any(|x| x.name.eq_ignore_ascii_case(n)) {
                    return err(format!("There is already an intersection named '{n}'"));
                }
                n.clone()
            }
            None => (1..).map(|i| format!("Intersection {i}")).find(|n| !existing.iter().any(|x| x.name.eq_ignore_ascii_case(n))).unwrap(),
        };
        let pp = self.design_profile(&pn, req.primary_profile.as_deref())?;
        let spf = self.design_profile(&sn, req.secondary_profile.as_deref())?;
        let (pa, sa) = (Alignment::new(&pd)?, Alignment::new(&sd)?);
        // Where they meet, first with a wide T tolerance to find the
        // primary's assembly there, then with the tolerance its lanes give.
        // A typed OFFSET= gives the tolerance at once. When neither probe
        // finds a meeting, the refusal names the tolerance the primary's
        // lanes give (at its start), not the probe's.
        let wide = match req.offset {
            Some(o) => meeting(&pa, &sa, req.near, t_tolerance(&Edges::flat(o)), &pn, &sn)?,
            None => match meeting(&pa, &sa, req.near, T_TOLERANCE_PROBE, &pn, &sn).or_else(|_| meeting(&pa, &sa, req.near, T_TOLERANCE_MIN, &pn, &sn)) {
                Ok(m) => m,
                Err(e) => {
                    let tol = self.road_edges(&pn, None, pa.sta_start, false).map(|(pe, _)| t_tolerance(&pe));
                    return Err(match tol {
                        Ok(t) => meeting(&pa, &sa, req.near, t, &pn, &sn).err().unwrap_or(e),
                        Err(_) => e,
                    });
                }
            },
        };
        let (pe, _) = self.road_edges(&pn, req.offset, wide.sta_primary, false)?;
        let m = meeting(&pa, &sa, req.near, t_tolerance(&pe), &pn, &sn)?;
        let (sp, ss) = (m.sta_primary, m.sta_secondary);
        let (pe, _) = self.road_edges(&pn, req.offset, sp, false)?;
        let (se, _) = self.road_edges(&sn, req.offset, ss, false)?;
        // Checked before anything is written, so a refusal leaves no edge
        // offsets or split assemblies behind: the design with the roads'
        // own profiles, and every edge offset alignment over the reach the
        // intersection uses. A T that stops short is checked as extended.
        let pprof = pp.profile()?;
        let (sa_x, sprof) = match m.tee {
            Some(t) if m.gap > 0.0 => {
                let at_end = t == TeeEnd::End;
                let (x, _) = extend_tee(&sd, at_end, m.gap)?;
                let x = Alignment::new(&x)?;
                let to = x.station_to_internal(if at_end { x.built_sta_end() } else { x.sta_start });
                (x, ProfileData { pvis: extend_pvis(&spf.pvis, at_end, to), ..spf.clone() }.profile()?)
            }
            _ => (sa.clone(), spf.profile()?),
        };
        let proad = Road { alignment: &pa, profile: &pprof, edges: pe, name: &pn };
        let d = design(&proad, &Road { alignment: &sa_x, profile: &sprof, edges: se, name: &sn }, req.radius, Some(sp))?;
        let tie = tie_parts(&proad, &sa_x, &sprof, &d, req.radius).unwrap_or_default();
        let [rp, rs] = reach(&pa, &sa_x, &d, &tie);
        for (road, a, e, r) in [(&pn, &pa, pe, rp), (&sn, &sa_x, se, rs)] {
            for o in [-e.left, e.right] {
                build::offset_of(a, &OffsetOf { parent: road.clone(), offset: o, start: Some(r.0), end: Some(r.1), ..Default::default() })
                    .map_err(|x| Error(format!("The edge offset of '{road}' at {o} m: {x}")))?;
            }
        }
        let (se, split) = self.road_edges(&sn, req.offset, ss, true)?;
        let secondary_corridor = self.corridor_on(&sn);
        let return_assembly = match &req.assembly {
            Some(a) => {
                self.load_assembly_copy(a)?;
                Some(a.clone())
            }
            None => split.as_ref().and_then(|s| s.roadside.as_ref()).map(|r| r.name.clone()),
        };
        let data = IntersectionData {
            name,
            primary: pn.clone(),
            primary_profile: pp.name,
            secondary: sn.clone(),
            secondary_profile: spf.name,
            radius: req.radius,
            primary_edges: pe,
            secondary_edges: se,
            station: sp,
            return_assembly,
            lanes_assembly: split.as_ref().map(|s| s.lanes.name.clone()),
            surface: self.corridor_on(&pn).and_then(|c| c.surface).or(secondary_corridor.as_ref().and_then(|c| c.surface.clone())),
            secondary_corridor: secondary_corridor.as_ref().map(CorridorBefore::of),
            returns: Vec::new(),
            offsets: Vec::new(),
            primary_corridor: self.corridor_on(&pn).as_ref().map(CorridorBefore::of),
            tie: Vec::new(),
            tie_profile: None,
            tie_made: None,
            inputs: None,
            out_of_date: None,
            tee: None,
            extension: None,
        };
        let mut built = Built { name: data.name.clone(), ..Default::default() };
        self.build_intersection(data, &mut built)?;
        Ok(built)
    }

    /// Build intersection `data`'s pieces from its roads as they are now and
    /// save it. Returns what was written.
    pub fn rebuild_intersection(&self, name: &str) -> Result<Built> {
        let _busy = Busy::take();
        let data = self.intersections().into_iter().find(|x| x.name.eq_ignore_ascii_case(name)).ok_or_else(|| Error(format!("No intersection named '{name}'")))?;
        let mut built = Built { name: data.name.clone(), ..Default::default() };
        self.build_intersection(data, &mut built)?;
        Ok(built)
    }

    /// A road's corridor's assembly at `sta` as it was before the cut, cut
    /// in two ([`split_assembly`]) and saved, with the file and its pieces.
    fn before_split(&self, before: &CorridorBefore, a: &Alignment, sta: f64) -> Result<(RoadSplit, AssemblyFile, Vec<Subassembly>)> {
        let c = self.corridors().into_iter().find(|c| c.name.eq_ignore_ascii_case(&before.corridor)).ok_or_else(|| Error(format!("Corridor '{}' is gone", before.corridor)))?;
        let asm = before.assembly_at(&c, a, sta);
        let (file, subs) = self.load_assembly_copy(&asm)?;
        let split = self.split_saved(&asm)?;
        Ok((split, file, subs))
    }

    /// The text every input of intersection `data` reads, hashed: both
    /// alignments, both design profiles, and the assemblies its corridors
    /// had before the cuts (with their subassemblies) and the curb
    /// returns' assembly. A different hash later means it is out of date.
    fn intersection_inputs(&self, data: &IntersectionData) -> String {
        let mut parts: Vec<serde_json::Value> = Vec::new();
        let v = |x: Option<serde_json::Value>| x.unwrap_or(serde_json::Value::Null);
        for a in [&data.primary, &data.secondary] {
            parts.push(v(self.alignment_stored(a).ok().and_then(|d| serde_json::to_value(d).ok())));
        }
        for (a, p) in [(&data.primary, &data.primary_profile), (&data.secondary, &data.secondary_profile)] {
            parts.push(v(self.design_profile(a, Some(p)).ok().and_then(|d| serde_json::to_value(d).ok())));
        }
        let mut asms: Vec<String> = Vec::new();
        let al = |n: &str| self.alignment_stored(n).map_err(Error).and_then(|d| Alignment::new(&d)).ok();
        if let (Some(pa), Some(sa)) = (al(&data.primary), al(&data.secondary)) {
            let sta_s = crossing_on_secondary(&pa, &sa, data.station, t_tolerance(&data.primary_edges));
            for (before, a, sta) in [(&data.primary_corridor, &pa, Some(data.station)), (&data.secondary_corridor, &sa, sta_s)] {
                let (Some(before), Some(sta)) = (before, sta) else { continue };
                let Some(c) = self.corridors().into_iter().find(|c| c.name.eq_ignore_ascii_case(&before.corridor)) else { continue };
                asms.push(before.assembly_at(&c, a, sta));
            }
        }
        asms.extend(data.return_assembly.clone());
        for n in asms {
            parts.push(v(self.load_assembly_copy(&n).ok().and_then(|(f, s)| serde_json::to_value((f, s)).ok())));
        }
        crate::datarefs::file_hash(serde_json::Value::Array(parts).to_string().as_bytes())
    }

    fn build_intersection(&self, mut data: IntersectionData, built: &mut Built) -> Result<()> {
        let pa = Alignment::new(&self.alignment_stored(&data.primary).map_err(Error)?)?;
        let sa = self.extend_secondary(&mut data, &pa, built)?;
        let pp = self.design_profile(&data.primary, Some(&data.primary_profile))?.profile()?;
        let mut user_data = self.design_profile(&data.secondary, Some(&data.secondary_profile))?;
        // Over a T's extension the user's profile carries on along its end
        // grade (for the design and the tie only; its file is not changed).
        if let Some(x) = data.extension {
            let at_end = x.end == TeeEnd::End;
            let to = sa.station_to_internal(if at_end { sa.built_sta_end() } else { sa.sta_start });
            user_data.pvis = extend_pvis(&user_data.pvis, at_end, to);
        }
        let user = user_data.profile()?;
        // Files from before the primary's cut: its corridor as it is now.
        if data.primary_corridor.is_none() {
            data.primary_corridor = self.corridor_on(&data.primary).as_ref().map(CorridorBefore::of);
        }
        // The roads' assemblies again, as they are now: a lane width edited
        // since moves the edges (unless OFFSET= was typed).
        let primary_split = match &data.primary_corridor {
            Some(b) => match self.before_split(b, &pa, data.station) {
                Ok(s) => Some(s),
                Err(e) => {
                    built.notes.push(format!("The primary's corridor '{}' is not cut across the mouth: {e}", b.corridor));
                    None
                }
            },
            None => None,
        };
        // The secondary's crossing, for its assembly there.
        let sta_s = crossing_on_secondary(&pa, &sa, data.station, t_tolerance(&data.primary_edges));
        let secondary_split = match (&data.secondary_corridor, sta_s) {
            (Some(b), Some(s)) => self.before_split(b, &sa, s).ok(),
            _ => None,
        };
        if data.lanes_assembly.is_some() {
            if let Some((s, _, _)) = &primary_split {
                data.primary_edges = s.edges;
            }
            if let Some((s, _, _)) = &secondary_split {
                data.secondary_edges = s.edges;
                data.lanes_assembly = Some(s.lanes.name.clone());
            }
        }
        let proad = Road { alignment: &pa, profile: &pp, edges: data.primary_edges, name: &data.primary };
        let d0 = design(&proad, &Road { alignment: &sa, profile: &user, edges: data.secondary_edges, name: &data.secondary }, data.radius, Some(data.station))?;
        // The secondary's profile tied to the primary's crown, with the
        // ties of the other intersections on the same profile.
        data.tie = match tie_parts(&proad, &sa, &user, &d0, data.radius) {
            Ok(t) => t,
            Err(e) => {
                built.notes.push(format!("The secondary's profile is not tied to the primary's crown: {e}"));
                Vec::new()
            }
        };
        let mut parts = data.tie.clone();
        for x in self.intersections().into_iter().filter(|x| !x.name.eq_ignore_ascii_case(&data.name)) {
            if x.secondary.eq_ignore_ascii_case(&data.secondary) && x.secondary_profile.eq_ignore_ascii_case(&data.secondary_profile) {
                parts.extend(x.tie);
            }
        }
        let tied = if parts.is_empty() {
            data.tie_profile = None;
            data.tie_made = None;
            None
        } else {
            let name = data.tie_profile.clone().unwrap_or_else(|| format!("{} - Tied", data.secondary_profile));
            let fresh = tied_pvis(&user, &user_data.pvis, &parts);
            let (pvis, notes) = self.tied_with_edits(&data.secondary, &name, fresh.clone(), data.tie_made.as_deref(), &parts);
            built.notes.extend(notes);
            let td = ProfileData {
                name: name.clone(),
                alignment: data.secondary.clone(),
                desc: Some(format!("'{}' tied to the primary road's crown at its intersections (rebuilt by them)", data.secondary_profile)),
                pvis,
                ..Default::default()
            };
            let prof = td.profile()?;
            self.write_profile(&td).map_err(Error)?;
            self.sync_tie_made(&data.secondary, &data.secondary_profile, &data.name, &fresh);
            data.tie_made = Some(fresh);
            data.tie_profile = Some(name);
            Some(prof)
        };
        let sp = tied.as_ref().unwrap_or(&user);
        let sroad = Road { alignment: &sa, profile: sp, edges: data.secondary_edges, name: &data.secondary };
        let d = design(&proad, &sroad, data.radius, Some(data.station))?;
        data.station = d.sta_primary;
        data.tee = d.tee;
        // The edge offsets, over the reach the intersection uses only. Its
        // own ones no longer used (an edge moved) go.
        let [rp, rs] = reach(&pa, &sa, &d, &data.tie);
        let mut offsets = Vec::new();
        for (road, e, r) in [(&data.primary, data.primary_edges, rp), (&data.secondary, data.secondary_edges, rs)] {
            for (o, side) in [(-e.left, "Left"), (e.right, "Right")] {
                offsets.push(self.edge_offset(road, o, r, &format!("{} - {road} {side} Edge", data.name), &mut built.alignments)?);
            }
        }
        for old in std::mem::replace(&mut data.offsets, offsets) {
            if is_own_piece(&data.name, &old) && !data.offsets.iter().any(|n| n.eq_ignore_ascii_case(&old)) {
                let _ = self.delete_alignment(&old);
            }
        }
        // The curb returns' assembly with the corner pavement: the
        // secondary's lanes (the primary's when it has none) on its left.
        let lanes_name = secondary_split.as_ref().or(primary_split.as_ref()).map(|s| s.0.lanes.name.clone());
        let corner = match (&data.return_assembly, &lanes_name) {
            (Some(ra), Some(ln)) => match self.corner_saved(ra, ln) {
                Ok(c) => c,
                Err(e) => {
                    built.notes.push(format!("The corners are not paved: {e}"));
                    None
                }
            },
            _ => None,
        };
        for (q, why) in &d.skipped {
            built.notes.push(format!("No curb return in the corner {} of '{}', {} of '{}': {why}", side_word(q[0]), data.primary, side_word(q[1]), data.secondary));
        }
        // Old pieces whose corner no longer has a return go.
        let old = std::mem::take(&mut data.returns);
        for o in old.iter().filter(|o| !d.returns.iter().any(|r| r.quadrant == o.quadrant)) {
            let _ = self.delete_alignment(&o.alignment);
            if let Some(e) = &o.edge {
                let _ = self.delete_alignment(e);
            }
            if let Some(c) = &o.corridor {
                let _ = crate::history::remove_file(self.corridor_path(c));
            }
        }
        let names: Vec<String> = self.alignments().into_iter().filter_map(|a| a.name).collect();
        for r in &d.returns {
            let k = quadrant_label(r.quadrant);
            let prev = old.iter().find(|o| o.quadrant == r.quadrant);
            let an = prev.map(|o| o.alignment.clone()).unwrap_or_else(|| unique(&names, &format!("{} - CR {k}", data.name)));
            let ad = AlignmentData {
                name: Some(an.clone()),
                desc: Some(format!("Curb return of intersection {} ({} / {})", data.name, data.primary, data.secondary)),
                sta_start: Some(0.0),
                coord_geom: r.geom.clone(),
                kind: Some(AlignmentKind::CurbReturn),
                ..Default::default()
            };
            self.save_alignment(&ad).map_err(Error)?;
            built.alignments.push(an.clone());
            let prof = ProfileData { name: "Curb Return".into(), alignment: an.clone(), desc: Some(format!("Intersection {}", data.name)), pvis: r.pvis.clone(), ..Default::default() };
            prof.profile()?;
            self.write_profile(&prof).map_err(Error)?;
            // The corner pavement's outer edge, which its lane follows.
            let mut edge = None;
            let mut fill = None;
            if let Some((casm, pt)) = &corner {
                match corner_boundary(&proad, &sroad, r) {
                    Ok((pts, pvis)) => {
                        let en = prev.and_then(|o| o.edge.clone()).unwrap_or_else(|| unique(&names, &format!("{} - CR {k} Edge", data.name)));
                        let pis: Vec<build::Pi> = pts.iter().map(|p| build::Pi::new(*p, None)).collect();
                        let ed = AlignmentData {
                            name: Some(en.clone()),
                            desc: Some(format!("Corner pavement edge of intersection {} ({} / {})", data.name, data.primary, data.secondary)),
                            sta_start: Some(0.0),
                            coord_geom: build::from_pis(&pis)?,
                            kind: Some(AlignmentKind::Miscellaneous),
                            ..Default::default()
                        };
                        self.save_alignment(&ed).map_err(Error)?;
                        let ep = ProfileData { name: "Corner".into(), alignment: en.clone(), desc: Some(format!("Intersection {}", data.name)), pvis, ..Default::default() };
                        ep.profile()?;
                        self.write_profile(&ep).map_err(Error)?;
                        fill = Some((casm.clone(), pt.clone(), en.clone()));
                        edge = Some(en);
                    }
                    Err(e) => built.notes.push(format!("Corner {k} is not paved: {e}")),
                }
            }
            if edge.is_none() {
                if let Some(o) = prev.and_then(|o| o.edge.as_ref()) {
                    let _ = self.delete_alignment(o);
                }
            }
            let corridor = data.return_assembly.as_ref().map(|asm| -> Result<String> {
                let cn = prev.and_then(|o| o.corridor.clone()).unwrap_or_else(|| format!("{} - CR {k}", data.name));
                let (assembly, targets, elevation_targets) = match &fill {
                    Some((casm, pt, en)) => (
                        casm.clone(),
                        vec![Target { point: pt.clone(), alignment: en.clone() }],
                        vec![ElevationTarget { point: pt.clone(), alignment: en.clone(), profile: "Corner".into() }],
                    ),
                    None => (asm.clone(), Vec::new(), Vec::new()),
                };
                let c = CorridorData {
                    name: cn.clone(),
                    alignment: an.clone(),
                    profile: prof.name.clone(),
                    assembly,
                    surface: data.surface.clone(),
                    start: None,
                    end: None,
                    frequency: 1.0,
                    targets,
                    elevation_targets,
                    regions: Vec::new(),
                    slots: Default::default(),
                    curve_frequency: None,
                };
                self.write_corridor(&c, &format!("Intersection {} rebuilt", data.name))?;
                built.corridors.push(cn.clone());
                Ok(cn)
            });
            let corridor = corridor.transpose()?;
            data.returns.push(ReturnPart { quadrant: r.quadrant, alignment: an, profile: prof.name, corridor, sta_primary: r.sta_primary, sta_secondary: r.sta_secondary, edge });
        }
        let why = format!("Intersection {} rebuilt", data.name);
        // The secondary's corridor, from its regions before the cut, on the
        // tied profile.
        let tie_name = data.tie_profile.clone();
        if let Some(before) = &mut data.secondary_corridor {
            match self.corridors().into_iter().find(|c| c.name.eq_ignore_ascii_case(&before.corridor)) {
                Some(mut c) => {
                    // Files from before the tie: the profile it has now.
                    if before.profile.is_none() && !tie_name.as_ref().is_some_and(|t| t.eq_ignore_ascii_case(&c.profile)) {
                        before.profile = Some(c.profile.clone());
                    }
                    let lanes = data.lanes_assembly.as_deref();
                    let notes = before.recut(&mut c, &sa, |c| {
                        if let Some(t) = &tie_name {
                            c.profile = t.clone();
                        }
                        split_secondary(c, &sa, &d, lanes)
                    })?;
                    built.notes.extend(notes);
                    self.write_corridor(&c, &why)?;
                    built.corridors.push(c.name);
                }
                None => built.notes.push(format!("Corridor '{}' is gone; the secondary road is not cut", before.corridor)),
            }
        }
        // The primary's corridor: its roadside stops across the mouth.
        if let (Some(before), Some((split, file, subs))) = (&mut data.primary_corridor, &primary_split) {
            match self.corridors().into_iter().find(|c| c.name.eq_ignore_ascii_case(&before.corridor)) {
                Some(mut c) => {
                    let (nl, nr) = (without_roadside(file, subs, -1), without_roadside(file, subs, 1));
                    self.save_derived_assembly(&nl)?;
                    self.save_derived_assembly(&nr)?;
                    let notes = before.recut(&mut c, &pa, |c| split_primary(c, &pa, &d, &split.lanes.name, &nl.name, &nr.name))?;
                    built.notes.extend(notes);
                    self.write_corridor(&c, &why)?;
                    built.corridors.push(c.name);
                }
                None => built.notes.push(format!("Corridor '{}' is gone; the primary road is not cut", before.corridor)),
            }
        }
        data.out_of_date = None;
        data.inputs = Some(self.intersection_inputs(&data));
        crate::project::write_json(&self.intersection_path(&data.name), &data).map_err(Error)?;
        Ok(())
    }

    /// The secondary's alignment for intersection `data`, with a T's
    /// extension laid afresh from its original end: when the secondary's
    /// end stops short of the primary by more than the T tolerance (up to
    /// [`T_EXTEND_MAX`], its end line reaching the primary), its file gets
    /// a straight line along the end tangent to the primary's centreline
    /// ([`extend_tee`]), so the corridor and the tied profile run over it.
    /// The corridor runs on the stored alignment, so the file has to change.
    /// An extension no longer needed is taken off; one edited since is the
    /// user's own geometry and stays. Writes the file only when it changes.
    fn extend_secondary(&self, data: &mut IntersectionData, pa: &Alignment, built: &mut Built) -> Result<Alignment> {
        let stored = self.alignment_stored(&data.secondary).map_err(Error)?;
        let base = data.extension.and_then(|x| unextend_tee(&stored, x.end == TeeEnd::End, x.line));
        let original = base.clone().unwrap_or_else(|| stored.clone());
        let m = meeting(pa, &Alignment::new(&original)?, Some(data.station), t_tolerance(&data.primary_edges), "", "").ok();
        let (new, ext) = match m {
            Some(Meeting { tee: Some(end), gap, .. }) if gap > 0.0 => {
                let (x, line) = extend_tee(&original, end == TeeEnd::End, gap)?;
                (x, Some(TeeExtension { end, line }))
            }
            _ => (original, None),
        };
        data.extension = ext;
        if new != stored {
            self.save_alignment(&new).map_err(|e| Error(format!("'{}' can't be extended to meet '{}': {e}", data.secondary, data.primary)))?;
            built.alignments.push(data.secondary.clone());
        }
        Alignment::new(&new)
    }

    /// The tied profile `name` of `secondary` to write: `fresh`, with the
    /// user's hand edits since the last build (`made`) kept outside the
    /// ties ([`keep_hand_edits`]). Notes say what was kept or replaced.
    fn tied_with_edits(&self, secondary: &str, name: &str, fresh: Vec<Pvi>, made: Option<&[Pvi]>, parts: &[TiePart]) -> (Vec<Pvi>, Vec<String>) {
        let Some(made) = made else { return (fresh, Vec::new()) };
        let Some(existing) = self.profiles(secondary).into_iter().find(|p| p.name.eq_ignore_ascii_case(name)) else { return (fresh, Vec::new()) };
        let (pvis, e) = keep_hand_edits(&fresh, &existing.pvis, made, parts);
        let mut notes = Vec::new();
        for (a, b) in e.kept {
            notes.push(format!("'{name}' keeps your edits at {a:.1}–{b:.1}"));
        }
        for (a, b) in e.replaced {
            notes.push(format!("Your edits to '{name}' at {a:.1}–{b:.1} lie inside an intersection's tie to the primary's crown: the tie replaced them"));
        }
        (pvis, notes)
    }

    /// Every other intersection on the tied profile of `secondary`'s
    /// `profile` learns what was written to it (`pvis`).
    fn sync_tie_made(&self, secondary: &str, profile: &str, except: &str, pvis: &[Pvi]) {
        for mut x in self.intersections() {
            if !x.name.eq_ignore_ascii_case(except) && x.secondary.eq_ignore_ascii_case(secondary) && x.secondary_profile.eq_ignore_ascii_case(profile) {
                x.tie_made = Some(pvis.to_vec());
                let _ = crate::project::write_json(&self.intersection_path(&x.name), &x);
            }
        }
    }

    /// The curb returns' assembly with the corner pavement
    /// ([`corner_assembly`]) of `roadside` and `lanes`, saved, and the
    /// point whose width and elevation follow the corner's edge. `None`
    /// when `roadside` is used as it is.
    fn corner_saved(&self, roadside: &str, lanes: &str) -> Result<Option<(String, String)>> {
        let (rf, mut subs) = self.load_assembly_copy(roadside)?;
        let (lf, lsubs) = self.load_assembly_copy(lanes)?;
        for s in lsubs {
            if !subs.iter().any(|x| x.name.eq_ignore_ascii_case(&s.name)) {
                subs.push(s);
            }
        }
        let Some(file) = corner_assembly(&rf, &lf, &subs) else { return Ok(None) };
        let placed = file.resolve_with(&subs, &self.project_codes()?)?.place(None)?;
        let Some(pt) = corner_point(&placed) else { return err(format!("'{}' places no point on its left", lf.name)) };
        self.save_derived_assembly(&file)?;
        Ok(Some((file.name, pt)))
    }

    /// Make cul-de-sac `req` at the end of its road.
    pub fn create_culdesac(&self, req: &CulDeSacRequest) -> Result<Built> {
        let _busy = Busy::take();
        let ad = self.alignment_stored(&req.alignment).map_err(Error)?;
        let an = ad.name.clone().unwrap_or_default();
        let a = Alignment::new(&ad)?;
        let existing = self.culdesacs();
        let name = match &req.name {
            Some(n) => {
                if existing.iter().any(|x| x.name.eq_ignore_ascii_case(n)) {
                    return err(format!("There is already a cul-de-sac named '{n}'"));
                }
                n.clone()
            }
            None => (1..).map(|i| format!("Cul-de-sac {i}")).find(|n| !existing.iter().any(|x| x.name.eq_ignore_ascii_case(n))).unwrap(),
        };
        let pr = self.design_profile(&an, req.profile.as_deref())?;
        let (edges, split) = self.road_edges(&an, req.offset, a.built_sta_end(), true)?;
        let fall = match req.xfall {
            Some(x) => req.radius * x / 100.0,
            None if edges.right > 0.0 => edges.fall_right / edges.right * req.radius,
            None => 0.0,
        };
        let assembly = match &req.assembly {
            Some(x) => {
                self.load_assembly_copy(x)?;
                Some(x.clone())
            }
            None => split.as_ref().and_then(|s| s.roadside.as_ref()).map(|r| r.name.clone()),
        };
        let road_corridor = self.corridor_on(&an);
        let names: Vec<String> = self.alignments().into_iter().filter_map(|a| a.name).collect();
        let data = CulDeSacData {
            loop_alignment: unique(&names, &format!("{name} - Bulb")),
            loop_profile: "Bulb".into(),
            loop_corridor: assembly.as_ref().map(|_| format!("{name} - Bulb")),
            name,
            alignment: an,
            profile: pr.name,
            radius: req.radius,
            return_radius: req.return_radius,
            edges,
            fall,
            assembly,
            lanes_assembly: split.as_ref().map(|s| s.lanes.name.clone()),
            surface: road_corridor.as_ref().and_then(|c| c.surface.clone()),
            road_corridor: road_corridor.as_ref().map(CorridorBefore::of),
            sta_road: 0.0,
            inputs: None,
            out_of_date: None,
        };
        let mut built = Built { name: data.name.clone(), ..Default::default() };
        self.build_culdesac(data, &mut built)?;
        Ok(built)
    }

    pub fn rebuild_culdesac(&self, name: &str) -> Result<Built> {
        let _busy = Busy::take();
        let data = self.culdesacs().into_iter().find(|x| x.name.eq_ignore_ascii_case(name)).ok_or_else(|| Error(format!("No cul-de-sac named '{name}'")))?;
        let mut built = Built { name: data.name.clone(), ..Default::default() };
        self.build_culdesac(data, &mut built)?;
        Ok(built)
    }

    fn build_culdesac(&self, mut data: CulDeSacData, built: &mut Built) -> Result<()> {
        let a = Alignment::new(&self.alignment_stored(&data.alignment).map_err(Error)?)?;
        let pr = self.design_profile(&data.alignment, Some(&data.profile))?.profile()?;
        let b = design_bulb(&Road { alignment: &a, profile: &pr, edges: data.edges, name: &data.alignment }, data.radius, data.return_radius, data.fall)?;
        data.sta_road = b.sta_road;
        let ad = AlignmentData {
            name: Some(data.loop_alignment.clone()),
            desc: Some(format!("Cul-de-sac {} of {}", data.name, data.alignment)),
            sta_start: Some(0.0),
            coord_geom: b.geom.clone(),
            kind: Some(AlignmentKind::CurbReturn),
            ..Default::default()
        };
        self.save_alignment(&ad).map_err(Error)?;
        built.alignments.push(data.loop_alignment.clone());
        let prof = ProfileData { name: data.loop_profile.clone(), alignment: data.loop_alignment.clone(), desc: Some(format!("Cul-de-sac {}", data.name)), pvis: b.pvis, ..Default::default() };
        prof.profile()?;
        self.write_profile(&prof).map_err(Error)?;
        let why = format!("Cul-de-sac {} rebuilt", data.name);
        if let (Some(cn), Some(asm)) = (&data.loop_corridor, &data.assembly) {
            let c = CorridorData {
                name: cn.clone(),
                alignment: data.loop_alignment.clone(),
                profile: prof.name.clone(),
                assembly: asm.clone(),
                surface: data.surface.clone(),
                start: None,
                end: None,
                frequency: 1.0,
                targets: Vec::new(),
                elevation_targets: Vec::new(),
                regions: Vec::new(),
                slots: Default::default(),
                curve_frequency: None,
            };
            self.write_corridor(&c, &why)?;
            built.corridors.push(cn.clone());
        }
        if let Some(before) = &mut data.road_corridor {
            match self.corridors().into_iter().find(|c| c.name.eq_ignore_ascii_case(&before.corridor)) {
                Some(mut c) => {
                    let lanes = data.lanes_assembly.as_deref();
                    let notes = before.recut(&mut c, &a, |c| match lanes {
                        Some(l) => c.set_region(&a, b.sta_road, a.built_sta_end(), Some(l), None),
                        None => Ok(()),
                    })?;
                    built.notes.extend(notes);
                    self.write_corridor(&c, &why)?;
                    built.corridors.push(c.name);
                }
                None => built.notes.push(format!("Corridor '{}' is gone; the road is not cut", before.corridor)),
            }
        }
        data.out_of_date = None;
        data.inputs = Some(self.culdesac_inputs(&data));
        crate::project::write_json(&self.culdesac_path(&data.name), &data).map_err(Error)?;
        Ok(())
    }

    /// The text every input of cul-de-sac `data` reads, hashed: the road's
    /// alignment and design profile, its corridor's assembly at the end
    /// before the cut (with its subassemblies) and the loop's assembly.
    fn culdesac_inputs(&self, data: &CulDeSacData) -> String {
        let v = |x: Option<serde_json::Value>| x.unwrap_or(serde_json::Value::Null);
        let mut parts = vec![
            v(self.alignment_stored(&data.alignment).ok().and_then(|d| serde_json::to_value(d).ok())),
            v(self.design_profile(&data.alignment, Some(&data.profile)).ok().and_then(|d| serde_json::to_value(d).ok())),
        ];
        let mut asms: Vec<String> = Vec::new();
        if let (Some(before), Ok(a)) = (&data.road_corridor, self.alignment_stored(&data.alignment).map_err(Error).and_then(|d| Alignment::new(&d))) {
            if let Some(c) = self.corridors().into_iter().find(|c| c.name.eq_ignore_ascii_case(&before.corridor)) {
                asms.push(before.assembly_at(&c, &a, a.built_sta_end()));
            }
        }
        asms.extend(data.assembly.clone());
        for n in asms {
            parts.push(v(self.load_assembly_copy(&n).ok().and_then(|(f, s)| serde_json::to_value((f, s)).ok())));
        }
        crate::datarefs::file_hash(serde_json::Value::Array(parts).to_string().as_bytes())
    }

    /// Why cul-de-sac `x` is out of date, if it is (as
    /// [`Self::intersection_out_of_date`]).
    pub fn culdesac_out_of_date(&self, x: &CulDeSacData) -> Option<String> {
        if let Some(why) = &x.out_of_date {
            return Some(why.clone());
        }
        let stored = x.inputs.as_ref()?;
        (*stored != self.culdesac_inputs(x)).then(|| format!("The road's alignment, profile or assembly changed since cul-de-sac '{}' was built", x.name))
    }

    fn mark_culdesac(&self, name: &str, why: &str) {
        if let Some(mut x) = self.culdesacs().into_iter().find(|x| x.name.eq_ignore_ascii_case(name)) {
            x.out_of_date = Some(why.to_owned());
            let _ = crate::project::write_json(&self.culdesac_path(&x.name), &x);
        }
    }

    /// Rebuild every intersection and cul-de-sac that uses alignment
    /// `alignment` (as a road; with `profile`, only those using that
    /// profile of it). Called after a save of either; does nothing while an
    /// intersection is writing its own pieces. Failures are returned with
    /// the name; the pieces keep their old shape.
    pub fn rebuild_intersections_for(&self, alignment: &str, profile: Option<&str>) -> Vec<(String, Result<Built>)> {
        if BUSY.with(|b| b.get()) {
            return Vec::new();
        }
        let is = |a: &str, p: &str| a.eq_ignore_ascii_case(alignment) && profile.is_none_or(|q| q.eq_ignore_ascii_case(p));
        let mut out = Vec::new();
        for x in self.intersections() {
            if is(&x.primary, &x.primary_profile) || is(&x.secondary, &x.secondary_profile) {
                let r = self.rebuild_intersection(&x.name);
                if let Err(e) = &r {
                    self.mark_intersection(&x.name, &e.0);
                }
                out.push((x.name.clone(), r));
            }
        }
        for x in self.culdesacs() {
            if is(&x.alignment, &x.profile) {
                let r = self.rebuild_culdesac(&x.name);
                if let Err(e) = &r {
                    self.mark_culdesac(&x.name, &e.0);
                }
                out.push((x.name.clone(), r));
            }
        }
        out
    }

    /// Delete intersection `name` and its pieces (curb returns, their
    /// profiles and corridors); the secondary corridor gets its regions
    /// back. Edge offsets and derived assemblies stay.
    pub fn delete_intersection(&self, name: &str) -> Result<Built> {
        let _busy = Busy::take();
        let data = self.intersections().into_iter().find(|x| x.name.eq_ignore_ascii_case(name)).ok_or_else(|| Error(format!("No intersection named '{name}'")))?;
        let mut built = Built { name: data.name.clone(), ..Default::default() };
        for r in &data.returns {
            let _ = self.delete_alignment(&r.alignment);
            built.alignments.push(r.alignment.clone());
            if let Some(e) = &r.edge {
                let _ = self.delete_alignment(e);
                built.alignments.push(e.clone());
            }
            if let Some(c) = &r.corridor {
                let _ = crate::history::remove_file(self.corridor_path(c));
                built.corridors.push(c.clone());
            }
        }
        // The other intersections on the same secondary profile keep the
        // tied profile, without this one's tie; with none left it goes.
        let others: Vec<IntersectionData> = self
            .intersections()
            .into_iter()
            .filter(|x| !x.name.eq_ignore_ascii_case(&data.name) && x.secondary.eq_ignore_ascii_case(&data.secondary) && x.secondary_profile.eq_ignore_ascii_case(&data.secondary_profile))
            .collect();
        let mut keep_tied = None;
        if let Some(t) = &data.tie_profile {
            let parts: Vec<TiePart> = others.iter().flat_map(|x| x.tie.clone()).collect();
            if parts.is_empty() {
                let _ = self.delete_profile(&data.secondary, t);
            } else if let Ok(user) = self.design_profile(&data.secondary, Some(&data.secondary_profile)) {
                let fresh = tied_pvis(&user.profile()?, &user.pvis, &parts);
                let (pvis, notes) = self.tied_with_edits(&data.secondary, t, fresh.clone(), data.tie_made.as_deref(), &parts);
                built.notes.extend(notes);
                if let Some(mut td) = self.profiles(&data.secondary).into_iter().find(|p| p.name.eq_ignore_ascii_case(t)) {
                    td.pvis = pvis;
                    self.write_profile(&td).map_err(Error)?;
                    self.sync_tie_made(&data.secondary, &data.secondary_profile, &data.name, &fresh);
                }
                keep_tied = Some(t.clone());
            }
        }
        let why = format!("Intersection {} deleted", data.name);
        if let Some(before) = &data.secondary_corridor {
            if let Some(mut c) = self.corridors().into_iter().find(|c| c.name.eq_ignore_ascii_case(&before.corridor)) {
                before.restore(&mut c);
                if let Some(t) = &keep_tied {
                    c.profile = t.clone();
                }
                self.write_corridor(&c, &why)?;
                built.corridors.push(c.name);
            }
        }
        if let Some(before) = &data.primary_corridor {
            if let Some(mut c) = self.corridors().into_iter().find(|c| c.name.eq_ignore_ascii_case(&before.corridor)) {
                before.restore(&mut c);
                self.write_corridor(&c, &why)?;
                built.corridors.push(c.name);
            }
        }
        // Its own edge offsets go (reused ones stay), and a T's extension
        // comes off the secondary unless it was edited since.
        for o in data.offsets.iter().filter(|o| is_own_piece(&data.name, o)) {
            let _ = self.delete_alignment(o);
            built.alignments.push(o.clone());
        }
        if let Some(x) = data.extension {
            match self.alignment_stored(&data.secondary).ok().and_then(|s| unextend_tee(&s, x.end == TeeEnd::End, x.line)) {
                Some(s) => {
                    self.save_alignment(&s).map_err(Error)?;
                    built.alignments.push(data.secondary.clone());
                }
                None => built.notes.push(format!("'{}' keeps the line added to meet '{}' (it was edited since)", data.secondary, data.primary)),
            }
        }
        crate::history::remove_file(self.intersection_path(&data.name)).map_err(|e| Error(format!("Cannot delete intersection '{}': {e}", data.name)))?;
        Ok(built)
    }

    /// Note on intersection `name`'s record why it is out of date (its
    /// pieces keep their old shape).
    fn mark_intersection(&self, name: &str, why: &str) {
        if let Some(mut x) = self.intersections().into_iter().find(|x| x.name.eq_ignore_ascii_case(name)) {
            x.out_of_date = Some(why.to_owned());
            let _ = crate::project::write_json(&self.intersection_path(&x.name), &x);
        }
    }

    /// Why intersection `x` is out of date, if it is: its last automatic
    /// rebuild failed, or a road's alignment, profile or assembly (or the
    /// curb returns' assembly) changed since its last build. A file from
    /// before the inputs were kept is taken as up to date.
    pub fn intersection_out_of_date(&self, x: &IntersectionData) -> Option<String> {
        if let Some(why) = &x.out_of_date {
            return Some(why.clone());
        }
        let stored = x.inputs.as_ref()?;
        (*stored != self.intersection_inputs(x)).then(|| format!("A road's alignment, profile or assembly changed since intersection '{}' was built", x.name))
    }

    /// Rebuild the intersections that are out of date
    /// ([`Self::intersection_out_of_date`]) when their corridors rebuild:
    /// one is rebuilt when any corridor it writes (its roads' and its curb
    /// returns') rebuilds after a save (`ticked`); the others wait, marked.
    /// A rebuild marks the corridors it writes out of date, so the caller's
    /// corridor rebuild that follows picks them up. Cul-de-sacs the same
    /// ([`Self::culdesac_out_of_date`]; their loop and road corridors).
    pub fn rebuild_stale_intersections(&self, ticked: &dyn Fn(&str) -> bool) -> StaleRun {
        self.rebuild_stale_on(ticked, &|_| true)
    }

    /// [`Self::rebuild_stale_intersections`] for only the intersections and
    /// cul-de-sacs on an alignment `on` takes (either road's, or the
    /// cul-de-sac's road): those built from a synced data reference, say.
    pub fn rebuild_stale_on(&self, ticked: &dyn Fn(&str) -> bool, on: &dyn Fn(&str) -> bool) -> StaleRun {
        let mut run = StaleRun::default();
        for x in self.intersections() {
            if !on(&x.primary) && !on(&x.secondary) {
                continue;
            }
            let Some(why) = self.intersection_out_of_date(&x) else { continue };
            let corridors: Vec<String> = x
                .returns
                .iter()
                .filter_map(|r| r.corridor.clone())
                .chain(x.secondary_corridor.as_ref().map(|b| b.corridor.clone()))
                .chain(x.primary_corridor.as_ref().map(|b| b.corridor.clone()))
                .collect();
            if !corridors.is_empty() && !corridors.iter().any(|c| ticked(c)) {
                run.waiting.push((x.name.clone(), why));
                continue;
            }
            match self.rebuild_intersection(&x.name) {
                Ok(b) => run.rebuilt.push(b),
                Err(e) => {
                    self.mark_intersection(&x.name, &format!("Rebuild failed: {e}"));
                    run.failed.push((x.name.clone(), e.0));
                }
            }
        }
        for x in self.culdesacs().into_iter().filter(|x| on(&x.alignment)) {
            let Some(why) = self.culdesac_out_of_date(&x) else { continue };
            let corridors: Vec<String> = x.loop_corridor.iter().cloned().chain(x.road_corridor.as_ref().map(|b| b.corridor.clone())).collect();
            if !corridors.is_empty() && !corridors.iter().any(|c| ticked(c)) {
                run.culdesacs_waiting.push((x.name.clone(), why));
                continue;
            }
            match self.rebuild_culdesac(&x.name) {
                Ok(b) => run.culdesacs_rebuilt.push(b),
                Err(e) => {
                    self.mark_culdesac(&x.name, &format!("Rebuild failed: {e}"));
                    run.culdesacs_failed.push((x.name.clone(), e.0));
                }
            }
        }
        run
    }

    /// Delete cul-de-sac `name`, its loop and corridor; the road's corridor
    /// gets its regions back.
    pub fn delete_culdesac(&self, name: &str) -> Result<Built> {
        let _busy = Busy::take();
        let data = self.culdesacs().into_iter().find(|x| x.name.eq_ignore_ascii_case(name)).ok_or_else(|| Error(format!("No cul-de-sac named '{name}'")))?;
        let mut built = Built { name: data.name.clone(), ..Default::default() };
        let _ = self.delete_alignment(&data.loop_alignment);
        built.alignments.push(data.loop_alignment.clone());
        if let Some(c) = &data.loop_corridor {
            let _ = crate::history::remove_file(self.corridor_path(c));
            built.corridors.push(c.clone());
        }
        if let Some(before) = &data.road_corridor {
            if let Some(mut c) = self.corridors().into_iter().find(|c| c.name.eq_ignore_ascii_case(&before.corridor)) {
                before.restore(&mut c);
                self.write_corridor(&c, &format!("Cul-de-sac {} deleted", data.name))?;
                built.corridors.push(c.name);
            }
        }
        crate::history::remove_file(self.culdesac_path(&data.name)).map_err(|e| Error(format!("Cannot delete cul-de-sac '{}': {e}", data.name)))?;
        Ok(built)
    }
}

/// The secondary's station where it meets the primary nearest primary
/// station `near` (its crossing, or its end at a T within `tol`).
fn crossing_on_secondary(pa: &Alignment, sa: &Alignment, near: f64, tol: f64) -> Option<f64> {
    meeting(pa, sa, Some(near), tol, "", "").ok().map(|m| m.sta_secondary)
}

/// Whether alignment `name` is one of intersection `x`'s own pieces
/// (`<x> - …`), not an offset it reused.
fn is_own_piece(x: &str, name: &str) -> bool {
    let p = format!("{x} - ");
    name.len() > p.len() && name.is_char_boundary(p.len()) && name[..p.len()].eq_ignore_ascii_case(&p)
}

/// Why no corner took a curb return, for the refusal: the one reason
/// when every corner gives the same, else each corner with its own (hunt
/// 3, L100 × Abulet CL: only the first corner's reason was shown, so the
/// user fixed that one and met the next).
fn why_no_return(skipped: &[([i8; 2], String)], primary: &str, secondary: &str) -> String {
    match skipped {
        [] => String::new(),
        [(_, why), rest @ ..] if rest.iter().all(|(_, w)| w == why) => match rest.len() {
            0 => format!(" ({why})"),
            _ => format!(" (each of the {} corners tried: {why})", skipped.len()),
        },
        _ => {
            let each: Vec<String> = skipped.iter().map(|(q, why)| format!("{} of '{primary}', {} of '{secondary}': {why}", side_word(q[0]), side_word(q[1]))).collect();
            format!(". By corner: {}", each.join("; "))
        }
    }
}

fn side_word(s: i8) -> &'static str {
    if s < 0 { "left" } else { "right" }
}

/// `LR` style label of a corner: primary side then secondary side.
fn quadrant_label(q: [i8; 2]) -> String {
    let c = |s: i8| if s < 0 { 'L' } else { 'R' };
    format!("{}{}", c(q[0]), c(q[1]))
}

fn unique(names: &[String], base: &str) -> String {
    if !names.iter().any(|n| n.eq_ignore_ascii_case(base)) {
        return base.to_owned();
    }
    (2..).map(|i| format!("{base} ({i})")).find(|n| !names.iter().any(|m| m.eq_ignore_ascii_case(n))).unwrap()
}

#[cfg(test)]
#[path = "intersection_tests.rs"]
mod tests;
