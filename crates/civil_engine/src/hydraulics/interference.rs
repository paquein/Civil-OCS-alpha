// SPDX-License-Identifier: GPL-3.0-or-later
//! Interference (conflict) check (U3): Civil 3D's Interference Check over
//! every utility network of a project (storm, sanitary, water), extended
//! with a clearance rules table, the water-above-sewer rule and a cover
//! check, each finding with a suggested fix.
//!
//! Not from Road. Geometry (all at the **outside** size, from the parts
//! catalog's walls):
//! - a **pipe** is its 3D centre line (one segment for a gravity pipe, one
//!   per profile vertex for a water pipe, U2) swept by its outside radius:
//!   a chain of capsules. A box pipe takes, in the direction between the
//!   two closest centre points, its rectangle's support distance
//!   (h·span/2 + v·rise/2), an approximation of its true outline;
//! - a **structure** with an outside size (manholes, inlets, cleanouts) is
//!   a vertical cylinder of its outside diameter from its floor (lowest
//!   invert less the sump) to its rim. Outfalls, headwalls and water nodes
//!   have no body (their pipes are checked);
//! - distances: capsule to capsule from the closest points of the centre
//!   segments, less both radii (exact for circular pipes); capsule to
//!   cylinder by a ternary search along each segment of the (convex)
//!   point-to-cylinder distance, less the pipe radius; cylinder to cylinder
//!   exactly (the plan and height gaps combine);
//! - at a **crossing** in plan, the vertical clear distance is the upper
//!   pipe's outside bottom less the lower pipe's outside top at the plan
//!   intersection point; the **horizontal** clear distance is the plan
//!   distance between the two pipes' outside edges.
//!
//! Rules ([`Clearances`], `hydraulics/pipes/clearances.json`): per pair of
//! kinds, the minimum horizontal separation of pipes running alongside
//! (applied when they do not cross at [`PARALLEL_DEG`] or more and run
//! within that separation for at least `parallelLength` m), the minimum
//! vertical clear distance at crossings, whether the water pipe must pass
//! above the sewer, and the least clear distance to a structure; per kind,
//! the minimum and maximum cover (ground to outside crown) against the
//! chosen surface. The shipped values are typical separations, not a code;
//! edit them per project with `RD_CONFLICTS RULES`.
//!
//! Inside one network only parts that are not connected are checked: two
//! pipes sharing a structure, a pipe and a structure it ends at, and two
//! structures joined by a pipe are skipped.
//!
//! Broad phase: plan bounding boxes grown by the largest rule distance on a
//! uniform grid ([`check_nets`] with `broad` true); every candidate pair is
//! then measured exactly. The brute-force path (`broad` false) is kept for
//! the tests.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::pipenet::{self, profile_z, NetKind, PipeNetwork, PipeShape};
use super::waternet::{self, Lower};
use crate::alignment::Alignment;
use crate::project::Project;
use crate::Point;

/// The clearance rules' file in `hydraulics/pipes/`.
pub const CLEARANCES_FILE: &str = "clearances.json";
/// The saved check's file in `hydraulics/pipes/`.
pub const CONFLICTS_FILE: &str = "conflicts.json";
/// The shipped table's note.
pub const GENERIC_NOTE: &str = "Typical default clearances (not a code); edit with RD_CONFLICTS RULES";
/// Pipes crossing at this angle (degrees) or more are a crossing (the
/// vertical rule); under it they run alongside (the horizontal rule too).
pub const PARALLEL_DEG: f64 = 30.0;
/// Closer than this (m) counts as touching (HARD).
pub const TOUCH: f64 = 0.001;
/// Cover is sampled along each pipe this often (m), and at its vertices.
pub const COVER_STEP: f64 = 1.0;
/// Cover within this (m) of a limit passes (a layout measures cover at
/// the structures' rims, the check along the ground).
pub const COVER_TOL: f64 = 0.005;

// ── Rules ───────────────────────────────────────────────────────────────

/// The clearances between two kinds of network.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairRule {
    pub a: NetKind,
    pub b: NetKind,
    /// Least horizontal clear distance (outside to outside) of pipes
    /// running alongside, m.
    pub horizontal: f64,
    /// Least vertical clear distance at a crossing, m.
    pub vertical: f64,
    /// At a crossing of a water pipe and a gravity one, the water pipe
    /// must pass above.
    #[serde(default)]
    pub water_above: bool,
    /// The horizontal rule applies when the pipes run within it for at
    /// least this length, m.
    #[serde(default)]
    pub parallel_length: f64,
    /// Least clear distance (3D) from a pipe or structure to a structure,
    /// m.
    #[serde(default)]
    pub structure: f64,
}

impl PairRule {
    pub fn is(&self, a: NetKind, b: NetKind) -> bool {
        (self.a == a && self.b == b) || (self.a == b && self.b == a)
    }
}

/// The cover limits of one kind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverRule {
    pub kind: NetKind,
    /// m, ground to outside crown.
    pub min: f64,
    pub max: f64,
}

/// The clearance rules table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Clearances {
    pub note: String,
    pub pairs: Vec<PairRule>,
    pub cover: Vec<CoverRule>,
}

impl Default for Clearances {
    fn default() -> Self {
        Self::generic()
    }
}

/// The kind pairs in the table's order.
pub const PAIRS: [(NetKind, NetKind); 6] = [
    (NetKind::Water, NetKind::Sanitary),
    (NetKind::Water, NetKind::Storm),
    (NetKind::Water, NetKind::Water),
    (NetKind::Sanitary, NetKind::Storm),
    (NetKind::Sanitary, NetKind::Sanitary),
    (NetKind::Storm, NetKind::Storm),
];

impl Clearances {
    /// The shipped generic table (see [`GENERIC_NOTE`]): water–sanitary 3.0 m
    /// horizontal and 0.45 m vertical with the water above; 0.3 m vertical
    /// for every other pair.
    pub fn generic() -> Self {
        let p = |a, b, horizontal, vertical, water_above| PairRule { a, b, horizontal, vertical, water_above, parallel_length: 6.0, structure: 0.3 };
        Clearances {
            note: GENERIC_NOTE.into(),
            pairs: vec![
                p(NetKind::Water, NetKind::Sanitary, 3.0, 0.45, true),
                p(NetKind::Water, NetKind::Storm, 1.0, 0.3, false),
                p(NetKind::Water, NetKind::Water, 0.5, 0.3, false),
                p(NetKind::Sanitary, NetKind::Storm, 1.0, 0.3, false),
                p(NetKind::Sanitary, NetKind::Sanitary, 0.5, 0.3, false),
                p(NetKind::Storm, NetKind::Storm, 0.5, 0.3, false),
            ],
            cover: vec![
                CoverRule { kind: NetKind::Storm, min: 0.9, max: 6.0 },
                CoverRule { kind: NetKind::Sanitary, min: 0.9, max: 6.0 },
                CoverRule { kind: NetKind::Water, min: 1.0, max: 3.0 },
            ],
        }
    }

    /// The rule of a pair (any order); a pair the table lacks: 0.3 m
    /// vertical and structure, no horizontal rule.
    pub fn pair(&self, a: NetKind, b: NetKind) -> PairRule {
        self.pairs.iter().find(|r| r.is(a, b)).cloned().unwrap_or(PairRule { a, b, horizontal: 0.0, vertical: 0.3, water_above: false, parallel_length: 0.0, structure: 0.3 })
    }

    pub fn pair_mut(&mut self, a: NetKind, b: NetKind) -> &mut PairRule {
        if let Some(i) = self.pairs.iter().position(|r| r.is(a, b)) {
            return &mut self.pairs[i];
        }
        let r = self.pair(a, b);
        self.pairs.push(r);
        self.pairs.last_mut().expect("pushed")
    }

    /// The cover limits of `kind` (none in the table: 0 to unlimited).
    pub fn cover_of(&self, kind: NetKind) -> CoverRule {
        self.cover.iter().find(|c| c.kind == kind).cloned().unwrap_or(CoverRule { kind, min: 0.0, max: f64::INFINITY })
    }

    pub fn cover_mut(&mut self, kind: NetKind) -> &mut CoverRule {
        if let Some(i) = self.cover.iter().position(|c| c.kind == kind) {
            return &mut self.cover[i];
        }
        self.cover.push(CoverRule { kind, min: 0.0, max: 99.0 });
        self.cover.last_mut().expect("pushed")
    }

    /// Every value usable.
    pub fn check(&self) -> Result<(), String> {
        for r in &self.pairs {
            for (what, v) in [("horizontal", r.horizontal), ("vertical", r.vertical), ("parallel length", r.parallel_length), ("structure", r.structure)] {
                if !(v.is_finite() && (0.0..=100.0).contains(&v)) {
                    return Err(format!("{}–{} {what} clearance {v}: 0 to 100 m", r.a.word(), r.b.word()));
                }
            }
        }
        for c in &self.cover {
            if !(c.min.is_finite() && c.min >= 0.0 && c.max > c.min) {
                return Err(format!("{} cover: the minimum ({}) must be 0 or more and under the maximum ({})", c.kind.word(), c.min, c.max));
            }
        }
        Ok(())
    }

    /// The largest distance any rule looks at (the broad phase's margin).
    pub fn reach(&self) -> f64 {
        self.pairs.iter().map(|r| r.horizontal.max(r.vertical).max(r.structure)).fold(0.3, f64::max) + 0.01
    }
}

pub fn clearances_path(project: &Path) -> PathBuf {
    pipenet::pipes_dir(project).join(CLEARANCES_FILE)
}

pub fn conflicts_path(project: &Path) -> PathBuf {
    pipenet::pipes_dir(project).join(CONFLICTS_FILE)
}

/// The project's table, else the generic one; and whether it is the
/// project's.
pub fn load_clearances(project: &Path) -> Result<(Clearances, bool), String> {
    let path = clearances_path(project);
    if !path.is_file() {
        return Ok((Clearances::generic(), false));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let c: Clearances = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    c.check().map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((c, true))
}

pub fn save_clearances(project: &Path, c: &Clearances) -> Result<PathBuf, String> {
    c.check()?;
    let path = clearances_path(project);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("Cannot create {}: {e}", d.display()))?;
    }
    let text = serde_json::to_string_pretty(c).map_err(|e| e.to_string())?;
    crate::project::write_atomic(&path, text).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    Ok(path)
}

// ── Geometry ────────────────────────────────────────────────────────────

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn add_scaled(a: [f64; 3], d: [f64; 3], t: f64) -> [f64; 3] {
    [a[0] + d[0] * t, a[1] + d[1] * t, a[2] + d[2] * t]
}
fn norm(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}

/// Closest points of segments `p1 q1` and `p2 q2` (Ericson, *Real-Time
/// Collision Detection* 5.1.9): their distance, the points and the
/// parameters along each.
pub fn seg_seg(p1: [f64; 3], q1: [f64; 3], p2: [f64; 3], q2: [f64; 3]) -> (f64, [f64; 3], [f64; 3], f64, f64) {
    let (d1, d2, r) = (sub(q1, p1), sub(q2, p2), sub(p1, p2));
    let (a, e, f) = (dot(d1, d1), dot(d2, d2), dot(d2, r));
    const EPS: f64 = 1e-14;
    let (s, t);
    if a <= EPS && e <= EPS {
        (s, t) = (0.0, 0.0);
    } else if a <= EPS {
        s = 0.0;
        t = (f / e).clamp(0.0, 1.0);
    } else {
        let c = dot(d1, r);
        if e <= EPS {
            t = 0.0;
            s = (-c / a).clamp(0.0, 1.0);
        } else {
            let b = dot(d1, d2);
            let denom = a * e - b * b;
            let mut s0 = if denom > EPS * a * e { ((b * f - c * e) / denom).clamp(0.0, 1.0) } else { 0.0 };
            let mut t0 = (b * s0 + f) / e;
            if t0 < 0.0 {
                t0 = 0.0;
                s0 = (-c / a).clamp(0.0, 1.0);
            } else if t0 > 1.0 {
                t0 = 1.0;
                s0 = ((b - c) / a).clamp(0.0, 1.0);
            }
            (s, t) = (s0, t0);
        }
    }
    let c1 = add_scaled(p1, d1, s);
    let c2 = add_scaled(p2, d2, t);
    (norm(sub(c1, c2)), c1, c2, s, t)
}

/// A pipe's or structure's body.
#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    /// A chain of capsules: centre vertices, half outside span and rise,
    /// circular or box.
    Pipe { centre: Vec<[f64; 3]>, hw: f64, hh: f64, circular: bool },
    /// A vertical cylinder: plan centre, outside radius, floor and rim.
    Cylinder { c: [f64; 2], r: f64, z0: f64, z1: f64 },
}

/// The radius of a pipe body in direction `d` (unit) between centre
/// lines.
fn radius_toward(hw: f64, hh: f64, circular: bool, d: [f64; 3]) -> f64 {
    if circular {
        return hh;
    }
    let h = d[0].hypot(d[1]);
    h * hw + d[2].abs() * hh
}

/// Clear distance between two capsule chains (outside to outside;
/// negative overlapping) and the midpoint of the closest centre points.
pub fn capsule_clear(a: &[[f64; 3]], ra: (f64, f64, bool), b: &[[f64; 3]], rb: (f64, f64, bool)) -> (f64, [f64; 3]) {
    let mut best = (f64::INFINITY, [0.0; 3]);
    for wa in a.windows(2) {
        for wb in b.windows(2) {
            let (d, c1, c2, _, _) = seg_seg(wa[0], wa[1], wb[0], wb[1]);
            let dir = if d > 1e-12 { let v = sub(c2, c1); [v[0] / d, v[1] / d, v[2] / d] } else { [0.0, 0.0, 1.0] };
            let clear = d - radius_toward(ra.0, ra.1, ra.2, dir) - radius_toward(rb.0, rb.1, rb.2, dir);
            if clear < best.0 {
                best = (clear, [(c1[0] + c2[0]) / 2.0, (c1[1] + c2[1]) / 2.0, (c1[2] + c2[2]) / 2.0]);
            }
        }
    }
    best
}

/// Distance from point `p` to a vertical cylinder (0 inside; inside it is
/// less the depth to the nearest face, negative).
pub fn point_cylinder(p: [f64; 3], c: [f64; 2], r: f64, z0: f64, z1: f64) -> f64 {
    let dh = (p[0] - c[0]).hypot(p[1] - c[1]) - r;
    let dv = (z0 - p[2]).max(p[2] - z1);
    if dh > 0.0 || dv > 0.0 {
        dh.max(0.0).hypot(dv.max(0.0))
    } else {
        dh.max(dv)
    }
}

/// Clear distance between a capsule chain (radius `rp`) and a vertical
/// cylinder, and the closest centre point.
pub fn capsule_cylinder(centre: &[[f64; 3]], rp: f64, c: [f64; 2], r: f64, z0: f64, z1: f64) -> (f64, [f64; 3]) {
    let mut best = (f64::INFINITY, [0.0; 3]);
    for w in centre.windows(2) {
        let d = sub(w[1], w[0]);
        let f = |t: f64| point_cylinder(add_scaled(w[0], d, t), c, r, z0, z1);
        let (mut lo, mut hi) = (0.0f64, 1.0f64);
        for _ in 0..100 {
            let (m1, m2) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
            if f(m1) <= f(m2) {
                hi = m2;
            } else {
                lo = m1;
            }
        }
        let t = (lo + hi) / 2.0;
        // The ends too (a flat minimum ternary search may leave).
        for t in [t, 0.0, 1.0] {
            let v = f(t) - rp;
            if v < best.0 {
                best = (v, add_scaled(w[0], d, t));
            }
        }
    }
    best
}

/// Clear distance between two vertical cylinders.
pub fn cylinder_cylinder(a: ([f64; 2], f64, f64, f64), b: ([f64; 2], f64, f64, f64)) -> f64 {
    let dh = (a.0[0] - b.0[0]).hypot(a.0[1] - b.0[1]) - a.1 - b.1;
    let dv = (b.2 - a.3).max(a.2 - b.3);
    if dh > 0.0 || dv > 0.0 {
        dh.max(0.0).hypot(dv.max(0.0))
    } else {
        dh.max(dv)
    }
}

fn dist2(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Distance from point `p` to segment `a b` in plan.
fn point_seg2(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    let t = if l2 <= 1e-18 { 0.0 } else { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0) };
    dist2(p, [a[0] + dx * t, a[1] + dy * t])
}

/// Where plan segments `a0 a1` and `b0 b1` cross: the fractions along each.
pub fn seg_cross2(a0: [f64; 2], a1: [f64; 2], b0: [f64; 2], b1: [f64; 2]) -> Option<(f64, f64)> {
    let (ex, ey) = (a1[0] - a0[0], a1[1] - a0[1]);
    let (fx, fy) = (b1[0] - b0[0], b1[1] - b0[1]);
    let den = ex * fy - ey * fx;
    if den.abs() < 1e-12 {
        return None;
    }
    let (wx, wy) = (b0[0] - a0[0], b0[1] - a0[1]);
    let u = (wx * fy - wy * fx) / den;
    let v = (wx * ey - wy * ex) / den;
    ((-1e-9..=1.0 + 1e-9).contains(&u) && (-1e-9..=1.0 + 1e-9).contains(&v)).then_some((u.clamp(0.0, 1.0), v.clamp(0.0, 1.0)))
}

/// Plan distance between two segments.
fn seg_seg2(a0: [f64; 2], a1: [f64; 2], b0: [f64; 2], b1: [f64; 2]) -> f64 {
    if seg_cross2(a0, a1, b0, b1).is_some() {
        return 0.0;
    }
    point_seg2(a0, b0, b1).min(point_seg2(a1, b0, b1)).min(point_seg2(b0, a0, a1)).min(point_seg2(b1, a0, a1))
}

/// The length of `a0 a1` lying within `band` of `b0 b1` in plan (the
/// distance along it is convex, so the stretch is one interval).
pub fn run_within(a0: [f64; 2], a1: [f64; 2], b0: [f64; 2], b1: [f64; 2], band: f64) -> f64 {
    let at = |t: f64| [a0[0] + (a1[0] - a0[0]) * t, a0[1] + (a1[1] - a0[1]) * t];
    let f = |t: f64| point_seg2(at(t), b0, b1) - band;
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    for _ in 0..100 {
        let (m1, m2) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
        if f(m1) <= f(m2) {
            hi = m2;
        } else {
            lo = m1;
        }
    }
    let tm = (lo + hi) / 2.0;
    if f(tm) >= 0.0 {
        return 0.0;
    }
    let edge = |mut inside: f64, mut outside: f64| {
        if f(outside) < 0.0 {
            return outside;
        }
        for _ in 0..60 {
            let mid = (inside + outside) / 2.0;
            if f(mid) < 0.0 {
                inside = mid;
            } else {
                outside = mid;
            }
        }
        (inside + outside) / 2.0
    };
    let (t0, t1) = (edge(tm, 0.0), edge(tm, 1.0));
    (t1 - t0) * dist2(a0, a1)
}

// ── Parts ───────────────────────────────────────────────────────────────

/// One checked part of a network.
#[derive(Debug, Clone)]
pub struct Part {
    pub net: usize,
    pub kind: NetKind,
    /// The pipe's or structure's id.
    pub id: String,
    /// The pipe's index (pipes) or structure's index.
    pub index: usize,
    pub body: Body,
    /// Plan segment (pipes; a structure: its centre twice).
    pub plan: [[f64; 2]; 2],
    /// Pipe: `[s, centre z]` along its plan segment.
    pub zline: Vec<[f64; 2]>,
    /// Structure ids it touches (a pipe's ends; a structure itself).
    pub touches: Vec<String>,
    /// Plan bounding box: min x, min y, max x, max y.
    pub bbox: [f64; 4],
    /// Outside diameter (rise) or a structure's outside size.
    pub od: f64,
}

impl Part {
    pub fn is_pipe(&self) -> bool {
        matches!(self.body, Body::Pipe { .. })
    }
    /// Pipe: centre elevation at plan fraction `u`.
    fn zc_at(&self, u: f64) -> f64 {
        let len = self.zline.last().map_or(0.0, |v| v[0]);
        profile_z(&self.zline, u * len)
    }
    fn half(&self) -> (f64, f64, bool) {
        match self.body {
            Body::Pipe { hw, hh, circular, .. } => (hw, hh, circular),
            Body::Cylinder { r, .. } => (r, 0.0, true),
        }
    }
    fn plan_len(&self) -> f64 {
        dist2(self.plan[0], self.plan[1])
    }
}

/// The parts of network `net` (index `k` in the checked list).
pub fn parts_of(k: usize, net: &PipeNetwork) -> Vec<Part> {
    let mut out = Vec::new();
    for i in 0..net.pipes.len() {
        let Some((a, b)) = net.pipe_points(i) else { continue };
        let p = &net.pipes[i];
        let r = p.shape.rise() / 2.0;
        let prof = net.profile_points(i);
        let centre: Vec<[f64; 3]> = prof.iter().filter_map(|v| waternet::point_along(net, i, v[0]).map(|q| [q[0], q[1], v[1] + r])).collect();
        if centre.len() < 2 {
            continue;
        }
        let (hw, hh) = (p.outside_span() / 2.0, p.outside_rise() / 2.0);
        let zline: Vec<[f64; 2]> = prof.iter().map(|v| [v[0], v[1] + r]).collect();
        let bbox = [a[0].min(b[0]) - hw, a[1].min(b[1]) - hw, a[0].max(b[0]) + hw, a[1].max(b[1]) + hw];
        out.push(Part {
            net: k,
            kind: net.kind,
            id: p.id.clone(),
            index: i,
            body: Body::Pipe { centre, hw, hh, circular: matches!(p.shape, PipeShape::Circular { .. }) },
            plan: [a, b],
            zline,
            touches: vec![p.from.to_ascii_uppercase(), p.to.to_ascii_uppercase()],
            bbox,
            od: p.outside_rise(),
        });
    }
    for (s_i, s) in net.structures.iter().enumerate() {
        let r = s.outside() / 2.0;
        if s.kind.is_end() || r <= 0.0 {
            continue;
        }
        let z0 = net.bottom(s_i).unwrap_or(s.rim - s.sump);
        out.push(Part {
            net: k,
            kind: net.kind,
            id: s.id.clone(),
            index: s_i,
            body: Body::Cylinder { c: [s.x, s.y], r, z0, z1: s.rim.max(z0) },
            plan: [[s.x, s.y], [s.x, s.y]],
            zline: Vec::new(),
            touches: vec![s.id.to_ascii_uppercase()],
            bbox: [s.x - r, s.y - r, s.x + r, s.y + r],
            od: s.outside(),
        });
    }
    out
}

/// Whether two parts of one network are connected (not checked).
fn connected(a: &Part, b: &Part, net: &PipeNetwork) -> bool {
    if a.net != b.net {
        return false;
    }
    match (a.is_pipe(), b.is_pipe()) {
        (true, true) | (true, false) | (false, true) => a.touches.iter().any(|t| b.touches.contains(t)),
        (false, false) => net.pipes.iter().any(|p| {
            let (f, t) = (p.from.to_ascii_uppercase(), p.to.to_ascii_uppercase());
            (a.touches.contains(&f) && b.touches.contains(&t)) || (a.touches.contains(&t) && b.touches.contains(&f))
        }),
    }
}

// ── Results ─────────────────────────────────────────────────────────────

/// What a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConflictType {
    /// Overlapping or touching.
    Hard,
    /// The sewer passes above the water pipe.
    Order,
    /// Closer than the rule.
    Clearance,
    /// Too shallow or too deep.
    Cover,
}

impl ConflictType {
    pub fn word(self) -> &'static str {
        match self {
            ConflictType::Hard => "HARD",
            ConflictType::Order => "ORDER",
            ConflictType::Clearance => "CLEARANCE",
            ConflictType::Cover => "COVER",
        }
    }
    /// The marker colour (ACI): red, magenta, yellow, orange.
    pub fn color(self) -> i16 {
        match self {
            ConflictType::Hard => 1,
            ConflictType::Order => 6,
            ConflictType::Clearance => 2,
            ConflictType::Cover => 30,
        }
    }
}

/// One side of a finding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartRef {
    pub network: String,
    pub kind: NetKind,
    pub pipe: bool,
    pub id: String,
    /// Outside diameter (a structure: its outside size), m.
    pub od: f64,
    /// Centre elevation at the finding (a structure: its rim).
    pub z: f64,
}

impl PartRef {
    pub fn label(&self) -> String {
        format!("{} {} {}", self.network, if self.pipe { "pipe" } else { "structure" }, self.id)
    }
}

/// A suggested fix.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FixAction {
    /// Nothing to apply: the text says what to do.
    #[default]
    None,
    /// `RD_WATERLOWER`'s change, tried on a copy.
    #[serde(rename_all = "camelCase")]
    Water { network: String, pipe: String, from: f64, to: f64, dz: f64, bends: f64, bend_count: usize, invert_before: f64, invert_after: f64, notes: Vec<String> },
    /// One end invert of a gravity pipe.
    #[serde(rename_all = "camelCase")]
    Gravity { network: String, pipe: String, structure: String, at_end: bool, invert_before: f64, invert_after: f64, slope_before: f64, slope_after: f64, breaks: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fix {
    pub text: String,
    pub action: FixAction,
}

/// One finding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conflict {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: ConflictType,
    /// crossing, parallel, structure, shallow, deep.
    pub what: String,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub a: PartRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b: Option<PartRef>,
    /// Displayed station and offset on the chosen alignment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub station: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<f64>,
    /// Horizontal, vertical, 3D or cover.
    pub direction: String,
    pub measured: f64,
    pub required: f64,
    #[serde(default)]
    pub fix: Fix,
}

impl Conflict {
    pub fn pipes(&self) -> String {
        match &self.b {
            Some(b) => format!("{} / {}", self.a.label(), b.label()),
            None => self.a.label(),
        }
    }
    pub fn networks(&self) -> String {
        match &self.b {
            Some(b) if b.network != self.a.network => format!("{} / {}", self.a.network, b.network),
            _ => self.a.network.clone(),
        }
    }
}

/// A crossing of two pipes of different networks (OK or not).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Crossing {
    pub a: PartRef,
    pub b: PartRef,
    pub x: f64,
    pub y: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub station: Option<f64>,
    /// Inverts at the crossing.
    pub inv_a: f64,
    pub inv_b: f64,
    /// Crossing angle (degrees, 0–90).
    pub angle: f64,
    /// Vertical clear distance (outside to outside).
    pub clear: f64,
    pub required: f64,
    pub ok: bool,
    /// The conflict found there.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub conflict: String,
}

/// What a check was run on.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CheckOptions {
    /// The networks (empty: all).
    pub networks: Vec<String>,
    pub surface: String,
    pub alignment: String,
}

/// A saved check (`conflicts.json`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConflictSet {
    pub options: CheckOptions,
    /// The networks checked (real names).
    pub networks: Vec<String>,
    pub date: String,
    pub inputs_hash: String,
    pub rules_note: String,
    pub conflicts: Vec<Conflict>,
    pub crossings: Vec<Crossing>,
    pub notes: Vec<String>,
    /// Markers drawn (`RD_CONFLICTS CLEAR` sets it false, so views redraw
    /// without them).
    pub shown: bool,
}

impl ConflictSet {
    pub fn conflict(&self, id: &str) -> Option<&Conflict> {
        self.conflicts.iter().find(|c| c.id.eq_ignore_ascii_case(id.trim()))
    }
    pub fn count(&self, t: ConflictType) -> usize {
        self.conflicts.iter().filter(|c| c.kind == t).count()
    }
}

pub fn save_conflicts(project: &Path, s: &ConflictSet) -> Result<PathBuf, String> {
    let path = conflicts_path(project);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("Cannot create {}: {e}", d.display()))?;
    }
    let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    crate::project::write_atomic(&path, text).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    Ok(path)
}

pub fn load_conflicts(project: &Path) -> Option<ConflictSet> {
    serde_json::from_str(&std::fs::read_to_string(conflicts_path(project)).ok()?).ok()
}

// ── The check ───────────────────────────────────────────────────────────

/// What the check reads besides the networks.
pub struct Inputs<'a> {
    pub rules: &'a Clearances,
    /// The chosen surface's ground (cover check; `None`: no cover check).
    pub ground: Option<&'a dyn Fn(f64, f64) -> Option<f64>>,
    pub alignment: Option<&'a Alignment>,
}

fn part_ref(name: &str, net: &PipeNetwork, p: &Part, z: f64) -> PartRef {
    let _ = net;
    PartRef { network: name.to_owned(), kind: p.kind, pipe: p.is_pipe(), id: p.id.clone(), od: p.od, z }
}

/// Candidate pairs whose grown bounding boxes overlap: on a grid
/// (`broad`) or all pairs.
pub fn candidate_pairs(parts: &[Part], margin: f64, broad: bool) -> Vec<(usize, usize)> {
    let grown: Vec<[f64; 4]> = parts.iter().map(|p| [p.bbox[0] - margin / 2.0, p.bbox[1] - margin / 2.0, p.bbox[2] + margin / 2.0, p.bbox[3] + margin / 2.0]).collect();
    let overlap = |a: &[f64; 4], b: &[f64; 4]| a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3];
    let mut out = Vec::new();
    if !broad {
        for i in 0..parts.len() {
            for j in i + 1..parts.len() {
                if overlap(&grown[i], &grown[j]) {
                    out.push((i, j));
                }
            }
        }
        return out;
    }
    if parts.is_empty() {
        return out;
    }
    let mean = grown.iter().map(|b| (b[2] - b[0]).max(b[3] - b[1])).sum::<f64>() / grown.len() as f64;
    let cell = mean.clamp(5.0, 200.0);
    let key = |x: f64, y: f64| ((x / cell).floor() as i64, (y / cell).floor() as i64);
    let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (i, b) in grown.iter().enumerate() {
        let (c0, c1) = (key(b[0], b[1]), key(b[2], b[3]));
        for cx in c0.0..=c1.0 {
            for cy in c0.1..=c1.1 {
                grid.entry((cx, cy)).or_default().push(i);
            }
        }
    }
    for (&c, list) in &grid {
        for (n, &i) in list.iter().enumerate() {
            for &j in &list[n + 1..] {
                let (a, b) = (&grown[i], &grown[j]);
                // Each pair once: in the cell holding the low corner of
                // the two boxes' overlap.
                if overlap(a, b) && key(a[0].max(b[0]), a[1].max(b[1])) == c {
                    out.push((i.min(j), i.max(j)));
                }
            }
        }
    }
    out.sort_unstable();
    out
}

/// A finding before its id and fix.
struct Found {
    kind: ConflictType,
    what: &'static str,
    at: [f64; 3],
    a: usize,
    b: Option<usize>,
    direction: &'static str,
    measured: f64,
    required: f64,
    /// Crossing: plan fractions along a and b; cover: the stretch along
    /// the pipe (m).
    u: Option<(f64, f64)>,
    /// Crossing: sin of the angle.
    sin: f64,
}

/// Check `nets` (name, network) against the rules; the findings (ids C1…
/// by type, then place) and every crossing between networks.
pub fn check_nets(nets: &[(String, PipeNetwork)], inp: &Inputs, broad: bool) -> (Vec<Conflict>, Vec<Crossing>) {
    check_nets_focus(nets, inp, broad, None)
}

/// [`check_nets`] for only the pairs (and cover stretches) that involve a
/// part `focus` takes: the incremental recheck after an edit (U4's
/// Utilities window rechecks the pipes and structures an edit moved, and
/// keeps every other finding). Ids are numbered within the result.
pub fn check_nets_focus(nets: &[(String, PipeNetwork)], inp: &Inputs, broad: bool, focus: Option<&dyn Fn(&Part) -> bool>) -> (Vec<Conflict>, Vec<Crossing>) {
    let parts: Vec<Part> = nets.iter().enumerate().flat_map(|(k, (_, n))| parts_of(k, n)).collect();
    let rules = inp.rules;
    let mut found: Vec<Found> = Vec::new();
    let mut crossings: Vec<(Crossing, usize)> = Vec::new();
    let wanted = |p: &Part| focus.is_none_or(|f| f(p));
    for (i, j) in candidate_pairs(&parts, rules.reach(), broad) {
        let (a, b) = (&parts[i], &parts[j]);
        if !wanted(a) && !wanted(b) {
            continue;
        }
        if connected(a, b, &nets[a.net].1) {
            continue;
        }
        let rule = rules.pair(a.kind, b.kind);
        match (&a.body, &b.body) {
            (Body::Pipe { centre: ca, .. }, Body::Pipe { centre: cb, .. }) => {
                let (clear3, mid) = capsule_clear(ca, a.half(), cb, b.half());
                let cross = seg_cross2(a.plan[0], a.plan[1], b.plan[0], b.plan[1]);
                let (la, lb) = (a.plan_len().max(1e-12), b.plan_len().max(1e-12));
                let da = [(a.plan[1][0] - a.plan[0][0]) / la, (a.plan[1][1] - a.plan[0][1]) / la];
                let db = [(b.plan[1][0] - b.plan[0][0]) / lb, (b.plan[1][1] - b.plan[0][1]) / lb];
                let sin = (da[0] * db[1] - da[1] * db[0]).abs();
                let crossing = cross.is_some() && sin >= PARALLEL_DEG.to_radians().sin();
                let mut f: Option<Found> = None;
                if let Some((ua, ub)) = cross {
                    let (za, zb) = (a.zc_at(ua), b.zc_at(ub));
                    let (hha, hhb) = (a.half().1, b.half().1);
                    let (lo, hi, zlo, zhi, hlo, hhi) = if za <= zb { (i, j, za, zb, hha, hhb) } else { (j, i, zb, za, hhb, hha) };
                    let vclear = (zhi - hhi) - (zlo + hlo);
                    let at = [a.plan[0][0] + (a.plan[1][0] - a.plan[0][0]) * ua, a.plan[0][1] + (a.plan[1][1] - a.plan[0][1]) * ua, ((zhi - hhi) + (zlo + hlo)) / 2.0];
                    let water_low = parts[lo].kind == NetKind::Water && parts[hi].kind.gravity();
                    let order_bad = rule.water_above && water_low;
                    let mut kind = None;
                    if clear3 <= TOUCH || vclear <= TOUCH {
                        kind = Some((ConflictType::Hard, vclear.min(clear3)));
                    } else if order_bad {
                        kind = Some((ConflictType::Order, vclear));
                    } else if vclear < rule.vertical - 1e-9 {
                        kind = Some((ConflictType::Clearance, vclear));
                    }
                    if let Some((t, m)) = kind {
                        f = Some(Found { kind: t, what: "crossing", at, a: i, b: Some(j), direction: "vertical", measured: m, required: rule.vertical, u: Some((ua, ub)), sin });
                    }
                    if a.net != b.net {
                        let r = |p: &Part, z: f64| part_ref(&nets[p.net].0, &nets[p.net].1, p, z);
                        let inv = |p: &Part, z: f64| z - match p.body {
                            Body::Pipe { .. } => nets[p.net].1.pipes[p.index].shape.rise() / 2.0,
                            _ => 0.0,
                        };
                        crossings.push((
                            Crossing {
                                a: r(a, za),
                                b: r(b, zb),
                                x: at[0],
                                y: at[1],
                                station: None,
                                inv_a: inv(a, za),
                                inv_b: inv(b, zb),
                                angle: sin.clamp(0.0, 1.0).asin().to_degrees(),
                                clear: vclear,
                                required: rule.vertical,
                                ok: kind.is_none() && !(clear3 <= TOUCH),
                                conflict: String::new(),
                            },
                            found.len(),
                        ));
                    }
                }
                if !crossing {
                    // Alongside: the horizontal rule over the shared run.
                    let hclear = seg_seg2(a.plan[0], a.plan[1], b.plan[0], b.plan[1]) - a.half().0 - b.half().0;
                    if f.is_none() && clear3 <= TOUCH {
                        f = Some(Found { kind: ConflictType::Hard, what: "parallel", at: mid, a: i, b: Some(j), direction: "3D", measured: clear3, required: rule.horizontal, u: None, sin });
                    } else if f.is_none() && rule.horizontal > 0.0 && hclear < rule.horizontal - 1e-9 {
                        let band = rule.horizontal + a.half().0 + b.half().0;
                        let run = run_within(a.plan[0], a.plan[1], b.plan[0], b.plan[1], band).min(run_within(b.plan[0], b.plan[1], a.plan[0], a.plan[1], band));
                        if run + 1e-9 >= rule.parallel_length {
                            f = Some(Found { kind: ConflictType::Clearance, what: "parallel", at: mid, a: i, b: Some(j), direction: "horizontal", measured: hclear, required: rule.horizontal, u: None, sin });
                        }
                    }
                }
                if f.is_none() && clear3 <= TOUCH {
                    f = Some(Found { kind: ConflictType::Hard, what: "touching", at: mid, a: i, b: Some(j), direction: "3D", measured: clear3, required: rule.vertical, u: None, sin });
                }
                if let Some(f) = f {
                    if let Some(c) = crossings.last_mut().filter(|c| c.1 == found.len()) {
                        c.0.ok = false;
                    }
                    found.push(f);
                }
            }
            (Body::Pipe { centre, hh, .. }, Body::Cylinder { c, r, z0, z1 }) | (Body::Cylinder { c, r, z0, z1 }, Body::Pipe { centre, hh, .. }) => {
                let (clear, at) = capsule_cylinder(centre, *hh, *c, *r, *z0, *z1);
                let (pi, si) = if a.is_pipe() { (i, j) } else { (j, i) };
                let t = if clear <= TOUCH { Some(ConflictType::Hard) } else if clear < rule.structure - 1e-9 { Some(ConflictType::Clearance) } else { None };
                if let Some(t) = t {
                    found.push(Found { kind: t, what: "structure", at, a: pi, b: Some(si), direction: "3D", measured: clear, required: rule.structure, u: None, sin: 0.0 });
                }
            }
            (Body::Cylinder { c: c1, r: r1, z0: a0, z1: a1 }, Body::Cylinder { c: c2, r: r2, z0: b0, z1: b1 }) => {
                let clear = cylinder_cylinder((*c1, *r1, *a0, *a1), (*c2, *r2, *b0, *b1));
                let t = if clear <= TOUCH { Some(ConflictType::Hard) } else if clear < rule.structure - 1e-9 { Some(ConflictType::Clearance) } else { None };
                if let Some(t) = t {
                    let at = [(c1[0] + c2[0]) / 2.0, (c1[1] + c2[1]) / 2.0, (a1.min(*b1) + a0.max(*b0)) / 2.0];
                    found.push(Found { kind: t, what: "structures", at, a: i, b: Some(j), direction: "3D", measured: clear, required: rule.structure, u: None, sin: 0.0 });
                }
            }
        }
    }
    if let Some(g) = inp.ground {
        for (k, p) in parts.iter().enumerate().filter(|(_, p)| p.is_pipe() && wanted(p)) {
            found.extend(cover_findings(k, p, &nets[p.net].1, rules, g));
        }
    }
    // Ids by type, then network, part and place.
    let mut order: Vec<usize> = (0..found.len()).collect();
    let key = |f: &Found| (f.kind, parts[f.a].net, parts[f.a].id.clone(), f.b.map(|b| (parts[b].net, parts[b].id.clone())));
    order.sort_by(|&x, &y| key(&found[x]).cmp(&key(&found[y])).then(found[x].at[0].total_cmp(&found[y].at[0])).then(found[x].at[1].total_cmp(&found[y].at[1])));
    let mut ids = vec![String::new(); found.len()];
    let mut out = Vec::new();
    for (n, &fi) in order.iter().enumerate() {
        let f = &found[fi];
        let id = format!("C{}", n + 1);
        ids[fi] = id.clone();
        let pa = &parts[f.a];
        let za = if pa.is_pipe() { f.u.map_or(f.at[2], |u| if f.what == "crossing" { pa.zc_at(u.0) } else { f.at[2] }) } else { body_top(pa) };
        let a = part_ref(&nets[pa.net].0, &nets[pa.net].1, pa, za);
        let b = f.b.map(|bi| {
            let pb = &parts[bi];
            let zb = if pb.is_pipe() { f.u.map_or(f.at[2], |u| pb.zc_at(u.1)) } else { body_top(pb) };
            part_ref(&nets[pb.net].0, &nets[pb.net].1, pb, zb)
        });
        let (station, offset) = inp.alignment.and_then(|al| al.station_offset(Point::new(f.at[1], f.at[0]))).map_or((None, None), |(s, o)| (Some(s), Some(o)));
        let fix = suggest(f, &parts, nets, rules, inp.ground);
        out.push(Conflict { id, kind: f.kind, what: f.what.to_owned(), x: f.at[0], y: f.at[1], z: f.at[2], a, b, station, offset, direction: f.direction.to_owned(), measured: f.measured, required: f.required, fix });
    }
    let crossings = crossings
        .into_iter()
        .map(|(mut c, fi)| {
            if let Some(id) = ids.get(fi).filter(|_| !c.ok) {
                c.conflict = id.clone();
            }
            c.station = inp.alignment.and_then(|al| al.station_offset(Point::new(c.y, c.x))).map(|(s, _)| s);
            c
        })
        .collect();
    (out, crossings)
}

fn body_top(p: &Part) -> f64 {
    match p.body {
        Body::Cylinder { z1, .. } => z1,
        Body::Pipe { .. } => p.zline.first().map_or(0.0, |v| v[1]),
    }
}

/// Pipe part `k`'s cover findings: one per stretch too shallow or too
/// deep, at its worst point.
fn cover_findings(k: usize, p: &Part, net: &PipeNetwork, rules: &Clearances, ground: &dyn Fn(f64, f64) -> Option<f64>) -> Vec<Found> {
    let rule = rules.cover_of(p.kind);
    let len = p.plan_len();
    let hh = p.half().1;
    let n = ((len / COVER_STEP).ceil() as usize).clamp(1, 2000);
    let mut ss: Vec<f64> = (0..=n).map(|q| len * q as f64 / n as f64).collect();
    ss.extend(p.zline.iter().map(|v| v[0]).filter(|s| *s > 0.0 && *s < len));
    ss.sort_by(f64::total_cmp);
    let _ = net;
    let mut out = Vec::new();
    // (shallow?, start, end, worst s, worst cover, x, y, z)
    let mut run: Option<(bool, f64, f64, f64, f64, [f64; 3])> = None;
    let close = |run: &mut Option<(bool, f64, f64, f64, f64, [f64; 3])>, out: &mut Vec<Found>| {
        if let Some((shallow, s0, s1, _, c, at)) = run.take() {
            out.push(Found {
                kind: ConflictType::Cover,
                what: if shallow { "shallow" } else { "deep" },
                at,
                a: k,
                b: None,
                direction: "cover",
                measured: c,
                required: if shallow { rule.min } else { rule.max },
                u: Some((s0, s1)),
                sin: 0.0,
            });
        }
    };
    for s in ss {
        let u = if len > 1e-12 { s / len } else { 0.0 };
        let (x, y) = (p.plan[0][0] + (p.plan[1][0] - p.plan[0][0]) * u, p.plan[0][1] + (p.plan[1][1] - p.plan[0][1]) * u);
        let Some(g) = ground(x, y).filter(|g| g.is_finite()) else {
            close(&mut run, &mut out);
            continue;
        };
        let top = profile_z(&p.zline, s) + hh;
        let c = g - top;
        let bad = if c < rule.min - COVER_TOL { Some(true) } else if c > rule.max + COVER_TOL { Some(false) } else { None };
        match (bad, &mut run) {
            (Some(sh), Some(r)) if r.0 == sh => {
                r.2 = s;
                let worse = if sh { c < r.4 } else { c > r.4 };
                if worse {
                    r.3 = s;
                    r.4 = c;
                    r.5 = [x, y, top];
                }
            }
            (Some(sh), _) => {
                close(&mut run, &mut out);
                run = Some((sh, s, s, s, c, [x, y, top]));
            }
            (None, _) => close(&mut run, &mut out),
        }
    }
    close(&mut run, &mut out);
    out
}

// ── Fixes ───────────────────────────────────────────────────────────────

/// Up to the next centimetre, plus one.
fn round_up(v: f64) -> f64 {
    ((v.abs() * 100.0).ceil() + 1.0) / 100.0 * v.signum()
}

/// Lower (dz < 0) or raise water pipe `i` of `net` by `dz` between `from`
/// and `to` m along it, on a copy: `RD_WATERLOWER`'s dry run (45° bends,
/// else 90°).
pub fn water_dry_run(name: &str, net: &PipeNetwork, i: usize, from: f64, to: f64, dz: f64, ground: &dyn Fn(f64, f64) -> Option<f64>) -> Result<FixAction, String> {
    let len = net.length(i);
    let (from, to) = (from.max(0.05), to.min(len - 0.05));
    if !(from < to) {
        return Err(format!("pipe {} is {len:.2} m long: no room for bends there", net.pipes[i].id));
    }
    let before = net.invert_at(i, ((from + to) / 2.0 / len.max(1e-12)).clamp(0.0, 1.0));
    let mut last = String::new();
    for bends in [45.0, 90.0] {
        let mut copy = net.clone();
        match waternet::lower_pipe(&mut copy, i, from, to, Lower::By(dz), bends, ground) {
            Ok(notes) => {
                let bend_count = notes.iter().filter(|n| n.contains(" bend at ")).count();
                let after = copy.invert_at(i, ((from + to) / 2.0 / len.max(1e-12)).clamp(0.0, 1.0));
                return Ok(FixAction::Water { network: name.to_owned(), pipe: net.pipes[i].id.clone(), from, to, dz, bends, bend_count, invert_before: before, invert_after: after, notes });
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Change gravity pipe `i`'s invert at the end nearest plan fraction `u`
/// so the pipe moves `dz` there.
pub fn gravity_change(name: &str, net: &PipeNetwork, i: usize, u: f64, dz: f64) -> FixAction {
    let p = &net.pipes[i];
    let at_end = u >= 0.5;
    let w = if at_end { u } else { 1.0 - u }.max(0.5);
    let dend = round_up(dz / w);
    let len = net.length(i).max(1e-9);
    let (mut s, mut e) = (p.inv_start, p.inv_end);
    let before = if at_end { e } else { s };
    if at_end {
        e += dend;
    } else {
        s += dend;
    }
    let slope_before = net.slope(i);
    let slope_after = (s - e) / len;
    let (min, max) = (net.min_slope_for(i), net.rules.max_slope);
    let breaks = if slope_after < min - 1e-9 {
        Some(format!("slope {:.2}% under the minimum {:.2}%", slope_after * 100.0, min * 100.0))
    } else if slope_after > max + 1e-9 {
        Some(format!("slope {:.2}% over the maximum {:.2}%", slope_after * 100.0, max * 100.0))
    } else {
        None
    };
    FixAction::Gravity { network: name.to_owned(), pipe: p.id.clone(), structure: if at_end { p.to.clone() } else { p.from.clone() }, at_end, invert_before: before, invert_after: before + dend, slope_before, slope_after, breaks }
}

/// The text of a fix action.
pub fn fix_text(a: &FixAction) -> String {
    fix_text_named(a, false)
}

/// [`fix_text`], with the pipe's network named when `named`: two networks
/// of one check may each have a `P1`, and `lower water pipe P1` then says
/// which of them only to someone who knows which is the water network
/// (hunt 3). `lower water pipe P1 of 'Water Main' by …`.
pub fn fix_text_named(a: &FixAction, named: bool) -> String {
    let of = |network: &str| if named { format!(" of '{network}'") } else { String::new() };
    match a {
        FixAction::None => String::new(),
        FixAction::Water { network, pipe, from, to, dz, bends, bend_count, invert_after, notes, .. } => {
            let cover: Vec<&String> = notes.iter().filter(|n| n.contains("cover")).collect();
            format!(
                "{} water pipe {pipe}{} by {:.2} m from {from:.2} to {to:.2} m along it ({bend_count} bends of {bends}°; invert {invert_after:.2} there){}",
                if *dz < 0.0 { "lower" } else { "raise" },
                of(network),
                dz.abs(),
                if cover.is_empty() { String::new() } else { format!("; {}", cover.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("; ")) }
            )
        }
        FixAction::Gravity { network, pipe, structure, invert_before, invert_after, slope_before, slope_after, breaks, .. } => format!(
            "{} {} at {structure} from {invert_before:.3} to {invert_after:.3} (slope {:.2}% → {:.2}%){}",
            if invert_after < invert_before { "lower" } else { "raise" },
            if named { format!("the invert of pipe {pipe}{}", of(network)) } else { format!("pipe {pipe}'s invert") },
            slope_before * 100.0,
            slope_after * 100.0,
            match breaks {
                Some(b) => format!(": BREAKS the slope rules ({b})"),
                None => ", within the slope rules".into(),
            }
        ),
    }
}

/// Whether a network of the check other than `network` has a pipe (`pipe`)
/// or a structure named `id` too, so the name alone does not say which.
fn name_clashes(nets: &[(String, PipeNetwork)], network: &str, id: &str, pipe: bool) -> bool {
    nets.iter().filter(|(n, _)| !n.eq_ignore_ascii_case(network)).any(|(_, net)| if pipe { net.pipes.iter().any(|p| p.id.eq_ignore_ascii_case(id)) } else { net.structures.iter().any(|s| s.id.eq_ignore_ascii_case(id)) })
}

/// How much a gravity fix changes things (smaller is better), with a
/// broken slope last.
fn gravity_cost(a: &FixAction) -> (bool, f64) {
    match a {
        FixAction::Gravity { invert_before, invert_after, breaks, .. } => (breaks.is_some(), (invert_after - invert_before).abs()),
        _ => (true, f64::INFINITY),
    }
}

fn suggest(f: &Found, parts: &[Part], nets: &[(String, PipeNetwork)], rules: &Clearances, ground: Option<&dyn Fn(f64, f64) -> Option<f64>>) -> Fix {
    let none = |_: f64, _: f64| None;
    let g: &dyn Fn(f64, f64) -> Option<f64> = ground.unwrap_or(&none);
    let pa = &parts[f.a];
    let net_of = |p: &Part| (&nets[p.net].0, &nets[p.net].1);
    let fixed = |action: FixAction| {
        let named = match &action {
            FixAction::Water { network, pipe, .. } | FixAction::Gravity { network, pipe, .. } => name_clashes(nets, network, pipe, true),
            FixAction::None => false,
        };
        Fix { text: fix_text_named(&action, named), action }
    };
    // A part by its id, with its network when the other part of the
    // finding has the same id (`P1 of 'Storm' or P1 of 'Water'`).
    let id_of = |p: &Part, other: Option<&Part>| match other {
        Some(o) if o.net != p.net && o.id.eq_ignore_ascii_case(&p.id) => format!("{} of '{}'", p.id, nets[p.net].0),
        _ => p.id.clone(),
    };
    match (f.what, f.kind) {
        ("crossing", _) => {
            let (Some(bi), Some((ua, ub))) = (f.b, f.u) else { return Fix::default() };
            let pb = &parts[bi];
            let rule = rules.pair(pa.kind, pb.kind);
            let (za, zb) = (pa.zc_at(ua), pb.zc_at(ub));
            let (hha, hhb) = (pa.half().1, pb.half().1);
            // (part, its fraction, the other's half width / sin, dz).
            let a_low = za <= zb;
            let (lo, hi, ulo, uhi) = if a_low { (pa, pb, ua, ub) } else { (pb, pa, ub, ua) };
            let (hlo, hhi) = if a_low { (hha, hhb) } else { (hhb, hha) };
            let (zlo, zhi) = if a_low { (za, zb) } else { (zb, za) };
            let deficit = rule.vertical - ((zhi - hhi) - (zlo + hlo));
            // (part, its plan fraction, the other's half width, dz): keep
            // the order (the lower down, the upper up), or a water pipe
            // passes to the other side (never under a sewer it must be
            // above).
            let mut options: Vec<(&Part, f64, f64, f64)> = Vec::new();
            let over = round_up((zhi + hhi + rule.vertical) - (zlo - hlo));
            let under = -round_up((zhi + hhi) - (zlo - hlo - rule.vertical));
            if f.kind == ConflictType::Order {
                // The water pipe (lower) goes over, or the sewer under.
                options.push((lo, ulo, hi.half().0, over));
                options.push((hi, uhi, lo.half().0, under));
            } else {
                options.push((lo, ulo, hi.half().0, -round_up(deficit)));
                options.push((hi, uhi, lo.half().0, round_up(deficit)));
                if lo.kind == NetKind::Water {
                    options.push((lo, ulo, hi.half().0, over));
                }
                if hi.kind == NetKind::Water && !(rule.water_above && lo.kind.gravity()) {
                    options.push((hi, uhi, lo.half().0, under));
                }
            }
            let sin = f.sin.max(0.05);
            let mut errs = Vec::new();
            // A water pipe first: the move that keeps its cover, then the
            // smaller one.
            let mut water: Option<((bool, f64), FixAction)> = None;
            for &(p, u, other_hw, dz) in options.iter().filter(|o| o.0.kind == NetKind::Water) {
                let (name, net) = net_of(p);
                let len = net.length(p.index);
                let reach = other_hw / sin + p.half().0 / sin + rule.vertical.max(0.3);
                match water_dry_run(name, net, p.index, u * len - reach, u * len + reach, dz, g) {
                    Ok(a) => {
                        let cover = matches!(&a, FixAction::Water { notes, .. } if notes.iter().any(|n| n.contains("cover")));
                        let score = (cover, dz.abs());
                        if water.as_ref().is_none_or(|w| score < w.0) {
                            water = Some((score, a));
                        }
                    }
                    Err(e) => errs.push(format!("water pipe {}: {e}", p.id)),
                }
            }
            if let Some((_, a)) = water {
                return fixed(a);
            }
            let mut best: Option<FixAction> = None;
            for &(p, u, _, dz) in options.iter().take(2).filter(|o| o.0.kind.gravity()) {
                let (name, net) = net_of(p);
                let a = gravity_change(name, net, p.index, u, dz);
                if best.as_ref().is_none_or(|b| gravity_cost(&a) < gravity_cost(b)) {
                    best = Some(a);
                }
            }
            match best {
                Some(a) => fixed(a),
                None => Fix { text: format!("No fix found: {}", errs.join("; ")), action: FixAction::None },
            }
        }
        ("parallel", _) | ("touching", _) => {
            let need = (f.required - f.measured).max(0.0);
            let pb = f.b.map(|b| &parts[b]);
            let other = pb.map(|b| id_of(b, Some(pa))).unwrap_or_default();
            Fix { text: format!("move pipe {} or {other} {:.2} m apart in plan (horizontal clear {:.2} m, needs {:.2} m)", id_of(pa, pb), round_up(need), f.measured, f.required), action: FixAction::None }
        }
        ("structure", _) | ("structures", _) => {
            let pb = f.b.map(|b| &parts[b]);
            let other = pb.map(|b| id_of(b, Some(pa))).unwrap_or_default();
            Fix { text: format!("move {} or structure {other} {:.2} m further apart (clear {:.2} m, needs {:.2} m)", id_of(pa, pb), round_up((f.required - f.measured).max(0.0)), f.measured, f.required), action: FixAction::None }
        }
        (_, ConflictType::Cover) => {
            let Some((s0, s1)) = f.u else { return Fix::default() };
            let dz = if f.what == "shallow" { -round_up(f.required - f.measured) } else { round_up(f.measured - f.required) };
            let (name, net) = net_of(pa);
            if pa.kind == NetKind::Water {
                return match water_dry_run(name, net, pa.index, s0 - 0.5, s1 + 0.5, dz, g) {
                    Ok(a) => fixed(a),
                    Err(e) => Fix { text: format!("No fix found: water pipe {}: {e}", pa.id), action: FixAction::None },
                };
            }
            let len = pa.plan_len().max(1e-9);
            // At the worst point.
            let worst = (f.at[0] - pa.plan[0][0]).hypot(f.at[1] - pa.plan[0][1]) / len;
            fixed(gravity_change(name, net, pa.index, worst.clamp(0.0, 1.0), dz))
        }
        _ => Fix::default(),
    }
}

// ── Project level ───────────────────────────────────────────────────────

/// The hash of everything a check reads.
pub fn inputs_hash(p: &Project, names: &[String], o: &CheckOptions, rules: &Clearances) -> String {
    let nets: Vec<serde_json::Value> = names.iter().map(|n| pipenet::load_network(&p.dir, n).ok().map(|(_, m)| serde_json::to_value(m).unwrap_or_default()).unwrap_or_default()).collect();
    let surface = if o.surface.trim().is_empty() { None } else { super::river::surface_print(p, o.surface.trim(), None) };
    let align = if o.alignment.trim().is_empty() { None } else { p.alignment(o.alignment.trim()).ok().map(|a| serde_json::to_value(a).unwrap_or_default()) };
    let all = serde_json::json!([names, nets, surface, align, serde_json::to_value(rules).unwrap_or_default()]);
    crate::datarefs::file_hash(all.to_string().as_bytes())
}

/// The networks `o` names (all when empty), by their real names.
pub fn chosen_networks(p: &Project, o: &CheckOptions) -> Result<Vec<String>, String> {
    let all = pipenet::network_names(&p.dir);
    if o.networks.is_empty() || o.networks.iter().any(|n| n.trim() == "*") {
        return Ok(all);
    }
    let mut out = Vec::new();
    for n in &o.networks {
        let real = pipenet::find_network(&p.dir, n).ok_or_else(|| format!("No pipe network '{}' ({})", n.trim(), all.join(", ")))?;
        if !out.contains(&real) {
            out.push(real);
        }
    }
    Ok(out)
}

/// Run the check `o` on project `p`.
pub fn run(p: &Project, o: &CheckOptions) -> Result<ConflictSet, String> {
    let names = chosen_networks(p, o)?;
    if names.is_empty() {
        return Err("The project has no pipe networks yet (RD_PIPENET makes them)".into());
    }
    let nets: Vec<(String, PipeNetwork)> = names.iter().map(|n| pipenet::load_network(&p.dir, n)).collect::<Result<_, _>>()?;
    let (rules, _) = load_clearances(&p.dir)?;
    let surface = if o.surface.trim().is_empty() {
        None
    } else {
        let all = p.surfaces();
        let sn: Vec<&str> = all.iter().map(|s| s.name.as_str()).collect();
        let i = crate::names::find_named(&sn, o.surface.trim()).ok_or_else(|| format!("No surface '{}' in the project ({})", o.surface.trim(), sn.join(", ")))?;
        Some(all.into_iter().nth(i).expect("found"))
    };
    let align_data = if o.alignment.trim().is_empty() { None } else { Some(p.alignment(o.alignment.trim())?) };
    let align = match &align_data {
        Some(d) => Some(Alignment::new(d).map_err(|e| format!("Alignment '{}': {e}", o.alignment.trim()))?),
        None => None,
    };
    let index = surface.as_ref().map(|s| crate::surface::TinIndex::new(&s.tin));
    let ground = |x: f64, y: f64| index.as_ref().and_then(|t| t.elevation_at(Point::new(y, x)));
    let inp = Inputs { rules: &rules, ground: surface.as_ref().map(|_| &ground as &dyn Fn(f64, f64) -> Option<f64>), alignment: align.as_ref() };
    let (conflicts, crossings) = check_nets(&nets, &inp, true);
    let mut options = o.clone();
    if let Some(s) = &surface {
        options.surface = s.name.clone();
    }
    if let Some(d) = &align_data {
        options.alignment = d.name.clone().unwrap_or_else(|| o.alignment.trim().to_owned());
    }
    let mut notes = Vec::new();
    if surface.is_none() {
        notes.push("No surface chosen (SURF=): cover not checked".into());
    }
    Ok(ConflictSet { inputs_hash: inputs_hash(p, &names, &options, &rules), options, networks: names, date: crate::report::today(), rules_note: rules.note.clone(), conflicts, crossings, notes, shown: true })
}

/// Whether the saved check is out of date (`None`: there is none).
pub fn out_of_date(p: &Project) -> Option<bool> {
    let s = load_conflicts(&p.dir)?;
    let rules = load_clearances(&p.dir).map(|r| r.0).unwrap_or_default();
    // Every network when the check named none: a new one makes it stale.
    let names = chosen_networks(p, &s.options).unwrap_or_else(|_| s.networks.clone());
    Some(inputs_hash(p, &names, &s.options, &rules) != s.inputs_hash)
}

/// Unique pairs check for tests: the same findings whatever the broad
/// phase.
pub fn finding_keys(c: &[Conflict]) -> HashSet<String> {
    c.iter().map(|c| format!("{}|{}|{}|{:.6}", c.kind.word(), c.a.label(), c.b.as_ref().map(PartRef::label).unwrap_or_default(), c.measured)).collect()
}
