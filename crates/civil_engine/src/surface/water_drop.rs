// SPDX-License-Identifier: GPL-3.0-or-later
//! Part of the TIN surface module; see mod.rs.
//! Civil 3D's Water Drop: from a picked point, the path water takes down a
//! TIN. Road has no such feature, so the tests use hand-computed planes,
//! valleys and pits.
//!
//! The water follows the steepest descent of the triangle it is on. Where
//! that crosses into a triangle that drains back across the same edge, the
//! edge is a valley: the water runs along it to its lower vertex. From a
//! vertex it takes the steepest incident face whose descent runs into its
//! corner there when that is steeper than every lower edge, and otherwise
//! follows the steepest lower edge. It stops at the surface's edge, at a
//! local low point (a pit), or on level ground (a flat triangle or a level
//! edge), where there is no descent to follow.
//!
//! Every move lowers the elevation, and a step cap stops any path a folded
//! TIN could send round in circles.
//!
//! The catchment builds on this: from every triangle's centroid, a drop; the
//! triangles whose drop ends at the same low point form its catchment, and
//! their outer edges its outline. The index and topology are built once for
//! all those drops.

use super::flat::FLAT_TOL;
use super::*;
use std::collections::{BTreeMap, HashMap};

/// Why a water drop's path ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WaterDropStop {
    /// A local low point inside the surface, with nothing lower around it.
    LowPoint,
    /// The surface's border: the water ran off it.
    SurfaceEdge,
    /// Level ground: a flat triangle or a level edge has no steepest descent.
    Flat,
    /// A folded TIN sent the path in circles; it stopped to avoid looping.
    Loop,
}

impl std::fmt::Display for WaterDropStop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::LowPoint => "local low point",
            Self::SurfaceEdge => "surface edge",
            Self::Flat => "flat ground",
            Self::Loop => "loop (stopped)",
        })
    }
}

/// A water drop's 3D flow path and why it stopped.
#[derive(Debug, Clone, PartialEq)]
pub struct WaterDrop {
    /// The path down the surface: the start, every edge crossing and vertex
    /// it follows, and the stop point.
    pub path: Vec<[f64; 3]>,
    pub stop: WaterDropStop,
    /// The vertex the drop stopped at (a local low point, the border or level
    /// ground), when it stopped at one rather than on an edge crossing.
    pub stop_vertex: Option<u32>,
}

impl WaterDrop {
    /// The path's length in plan (m).
    pub fn length(&self) -> f64 {
        self.path.windows(2).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).sum()
    }

    /// The elevation drop from the start to the stop (m).
    pub fn drop(&self) -> f64 {
        self.path.first().zip(self.path.last()).map_or(0.0, |(a, b)| a[2] - b[2])
    }
}

/// `cross(a, b)` in the (n, e) plane.
fn cross(a: (f64, f64), b: (f64, f64)) -> f64 {
    a.0 * b.1 - a.1 * b.0
}

/// The triangle's plane, z = a·n + b·e + c; `None` when it has no plan area.
fn plane(tin: &Tin, t: usize) -> Option<(f64, f64, f64)> {
    let [p, q, r] = tin.triangles[t].map(|i| tin.vertices[i as usize]);
    let u = [q[0] - p[0], q[1] - p[1], q[2] - p[2]];
    let v = [r[0] - p[0], r[1] - p[1], r[2] - p[2]];
    // The plan area relative to the edges: a sliver has none to speak of.
    let nz = u[0] * v[1] - u[1] * v[0];
    if nz.abs() <= 1e-12 * u[0].hypot(u[1]) * v[0].hypot(v[1]) {
        return None;
    }
    let nx = u[1] * v[2] - u[2] * v[1];
    let ny = u[2] * v[0] - u[0] * v[2];
    let (a, b) = (-nx / nz, -ny / nz);
    Some((a, b, p[2] - a * p[0] - b * p[1]))
}

/// The triangle's plan size: its longest edge in metres.
fn size(tin: &Tin, t: usize) -> f64 {
    let v = tin.triangles[t].map(|i| tin.vertices[i as usize]);
    (0..3).map(|j| (v[(j + 1) % 3][0] - v[j][0]).hypot(v[(j + 1) % 3][1] - v[j][1])).fold(0.0, f64::max)
}

/// The unit steepest-descent direction (n, e) of a triangle; `None` when its
/// vertices are level or it has no plan area.
fn downhill(tin: &Tin, t: usize) -> Option<(f64, f64)> {
    let [p, q, r] = tin.triangles[t].map(|i| tin.vertices[i as usize]);
    let (lo, hi) = (p[2].min(q[2]).min(r[2]), p[2].max(q[2]).max(r[2]));
    if hi - lo <= FLAT_TOL {
        return None;
    }
    let (a, b, _) = plane(tin, t)?;
    let (dn, de) = (-a, -b);
    let len = dn.hypot(de);
    (len > 1e-12).then(|| (dn / len, de / len))
}

/// Where the flow from `p` along `d` leaves triangle `t`.
#[derive(Debug, Clone, Copy)]
enum Exit {
    /// Across this edge, at the point.
    Edge(Point, u32, u32),
    /// Exactly through this vertex.
    Vertex(u32),
}

/// The first edge of triangle `t` the ray from `p` along `d` crosses, other
/// than `skip` — the edge it was just followed across. Crossings at `p`
/// itself are not exits: the point is on that edge (or vertex) already.
///
/// Tolerances are relative to the triangle's size, so they hold just as well
/// at real (UTM) coordinates as at the origin.
fn exit_from(tin: &Tin, t: usize, p: Point, d: (f64, f64), skip: Option<(u32, u32)>) -> Option<Exit> {
    let tri = tin.triangles[t];
    let at = |i: u32| tin.vertices[i as usize];
    let eps = 1e-9 * size(tin, t);
    let mut best: Option<(f64, Exit)> = None;
    for j in 0..3 {
        let (a, b) = (tri[j], tri[(j + 1) % 3]);
        if skip == Some((a.min(b), a.max(b))) {
            continue;
        }
        let (pa, pb) = (at(a), at(b));
        let e = (pb[0] - pa[0], pb[1] - pa[1]);
        let elen = e.0.hypot(e.1);
        let den = cross(d, e);
        // Parallel: the ray runs along the edge and only meets it at an end.
        if den.abs() <= 1e-12 * elen {
            continue;
        }
        let w = (pa[0] - p.n, pa[1] - p.e);
        let s = cross(w, e) / den;
        let along = cross(w, d) / den;
        let along_eps = eps / elen;
        if s <= eps || !(-along_eps..=1.0 + along_eps).contains(&along) {
            continue;
        }
        let hit = if along < along_eps {
            Exit::Vertex(a)
        } else if along > 1.0 - along_eps {
            Exit::Vertex(b)
        } else {
            Exit::Edge(Point::new(p.n + s * d.0, p.e + s * d.1), a, b)
        };
        if best.is_none_or(|(bs, _)| s < bs) {
            best = Some((s, hit));
        }
    }
    best.map(|(_, hit)| hit)
}

/// The edge of triangle `t` that `p` lies on, within a hair of the triangle.
fn edge_at(tin: &Tin, t: usize, p: Point) -> Option<(u32, u32)> {
    let tri = tin.triangles[t];
    let tol = 1e-9 * size(tin, t);
    (0..3).find_map(|j| {
        let (a, b) = (tri[j], tri[(j + 1) % 3]);
        let (pa, pb) = (tin.vertices[a as usize], tin.vertices[b as usize]);
        let e = (pb[0] - pa[0], pb[1] - pa[1]);
        let len2 = e.0 * e.0 + e.1 * e.1;
        let w = (p.n - pa[0], p.e - pa[1]);
        let along = (w.0 * e.0 + w.1 * e.1) / len2;
        let off = (w.0 - along * e.0).hypot(w.1 - along * e.1);
        (len2 > 0.0 && (-1e-9..=1.0 + 1e-9).contains(&along) && off <= tol).then_some((a, b))
    })
}

/// The vertex of triangle `t` that `p` lies on, within a hair.
fn vertex_at(tin: &Tin, t: usize, p: Point) -> Option<u32> {
    let tol = 1e-9 * size(tin, t);
    tin.triangles[t]
        .into_iter()
        .find(|&v| {
            let q = tin.vertices[v as usize];
            (p.n - q[0]).hypot(p.e - q[1]) <= tol
        })
}

/// What following a crossing of edge a–b (out of triangle `tri`) does.
enum Cross {
    /// The neighbour drains away from the edge: enter this triangle.
    Enter(usize),
    /// Both sides drain into the edge: a channel to this lower vertex.
    Channel(u32),
    /// The path stops here.
    Stop(WaterDropStop),
}

fn cross_edge(tin: &Tin, topo: &Topology, tri: usize, a: u32, b: u32) -> Cross {
    let Some(u) = topo.edges.get(&(a.min(b), a.max(b))).and_then(|ts| ts.iter().copied().find(|&u| u != tri)) else {
        return Cross::Stop(WaterDropStop::SurfaceEdge);
    };
    let Some(flow) = downhill(tin, u) else { return Cross::Stop(WaterDropStop::Flat) };
    let into = inward(tin, u, a, b).unwrap_or((0.0, 0.0));
    if flow.0 * into.0 + flow.1 * into.1 <= 1e-9 {
        let (za, zb) = (tin.vertices[a as usize][2], tin.vertices[b as usize][2]);
        if (za - zb).abs() <= FLAT_TOL {
            return Cross::Stop(WaterDropStop::Flat);
        }
        Cross::Channel(if za < zb { a } else { b })
    } else {
        Cross::Enter(u)
    }
}

/// The triangle's lowest vertex, the fallback when no edge is crossed.
fn lowest_vertex(tin: &Tin, t: usize) -> u32 {
    let tri = tin.triangles[t];
    tri[(0..3).min_by(|&a, &b| tin.vertices[tri[a] as usize][2].total_cmp(&tin.vertices[tri[b] as usize][2])).unwrap()]
}

/// The unit normal to edge a–b pointing into triangle `u`.
fn inward(tin: &Tin, u: usize, a: u32, b: u32) -> Option<(f64, f64)> {
    let tri = tin.triangles[u];
    let w = *tri.iter().find(|&&i| i != a && i != b)?;
    let (pa, pb, pw) = (tin.vertices[a as usize], tin.vertices[b as usize], tin.vertices[w as usize]);
    let e = (pb[0] - pa[0], pb[1] - pa[1]);
    let t = (pw[0] - pa[0], pw[1] - pa[1]);
    let len2 = e.0 * e.0 + e.1 * e.1;
    let elen = len2.sqrt();
    if elen <= 0.0 {
        return None;
    }
    let k = (t.0 * e.0 + t.1 * e.1) / len2;
    let perp = (t.0 - k * e.0, t.1 - k * e.1);
    let len = perp.0.hypot(perp.1);
    // The third vertex must stand clear of the edge line, relative to the
    // edge, for "which side" to mean anything.
    (len > 1e-9 * elen).then(|| (perp.0 / len, perp.1 / len))
}

/// The drawing edges and vertices of a TIN, for following a channel and a
/// vertex down.
struct Topology {
    /// The triangles on each edge (vertices with the lower index first).
    edges: HashMap<(u32, u32), Vec<usize>>,
    /// The vertices joined to each vertex by an edge.
    nbrs: Vec<Vec<u32>>,
    /// The triangles at each vertex.
    vtris: Vec<Vec<usize>>,
    /// Whether a vertex is on the surface's border.
    border: Vec<bool>,
}

fn topology(tin: &Tin) -> Topology {
    let mut edges: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (k, t) in tin.triangles.iter().enumerate() {
        for j in 0..3 {
            let (a, b) = (t[j], t[(j + 1) % 3]);
            edges.entry((a.min(b), a.max(b))).or_default().push(k);
        }
    }
    let mut nbrs = vec![Vec::new(); tin.vertices.len()];
    let mut vtris = vec![Vec::new(); tin.vertices.len()];
    let mut border = vec![false; tin.vertices.len()];
    for (k, t) in tin.triangles.iter().enumerate() {
        for &v in t {
            vtris[v as usize].push(k);
        }
    }
    for (&(a, b), ts) in &edges {
        nbrs[a as usize].push(b);
        nbrs[b as usize].push(a);
        if ts.len() == 1 {
            border[a as usize] = true;
            border[b as usize] = true;
        }
    }
    for n in &mut nbrs {
        n.sort_unstable();
        n.dedup();
    }
    Topology { edges, nbrs, vtris, border }
}

/// Normalise an angle to (-pi, pi].
fn wrap(mut a: f64) -> f64 {
    use std::f64::consts::{PI, TAU};
    while a > PI {
        a -= TAU;
    }
    while a <= -PI {
        a += TAU;
    }
    a
}

/// Whether direction `d` from vertex `v` lies inside triangle `t`'s corner
/// at `v` (its interior angle there).
fn faces_at(tin: &Tin, t: usize, v: u32, d: (f64, f64)) -> bool {
    let tri = tin.triangles[t];
    let Some(i) = tri.iter().position(|&w| w == v) else { return false };
    let pv = tin.vertices[v as usize];
    let p = tin.vertices[tri[(i + 1) % 3] as usize];
    let q = tin.vertices[tri[(i + 2) % 3] as usize];
    let u = (p[0] - pv[0], p[1] - pv[1]);
    let w = (q[0] - pv[0], q[1] - pv[1]);
    let (a_u, a_w, a_d) = (u.1.atan2(u.0), w.1.atan2(w.0), d.1.atan2(d.0));
    let sector = wrap(a_w - a_u);
    let rel = wrap(a_d - a_u);
    const EPS: f64 = 1e-9;
    if sector >= 0.0 {
        rel >= -EPS && rel <= sector + EPS
    } else {
        rel <= EPS && rel >= sector - EPS
    }
}

/// The next move from a vertex: into a face, down an edge, or the stop.
enum VertexStep {
    /// Enter this triangle and follow its plane.
    Face(usize),
    /// Follow this edge to the lower vertex.
    Down(u32),
    Stop(WaterDropStop),
}

fn vertex_step(tin: &Tin, topo: &Topology, v: u32) -> VertexStep {
    let pv = tin.vertices[v as usize];
    let mut best_edge: Option<(f64, u32)> = None;
    let mut level = false;
    for &w in &topo.nbrs[v as usize] {
        let pw = tin.vertices[w as usize];
        let dz = pv[2] - pw[2];
        if dz > FLAT_TOL {
            let d = (pw[0] - pv[0]).hypot(pw[1] - pv[1]).max(1e-12);
            let grade = dz / d;
            if best_edge.is_none_or(|(g, _)| grade > g) {
                best_edge = Some((grade, w));
            }
        } else if dz.abs() <= FLAT_TOL {
            level = true;
        }
    }
    // The steepest incident face whose descent at v runs into its corner.
    // Its plane slope is the steepest direction the face allows; a face
    // that would leave through an edge only adds that edge's grade.
    let mut best_face: Option<(f64, usize)> = None;
    for &t in &topo.vtris[v as usize] {
        let Some((a, b, _)) = plane(tin, t) else { continue };
        let (dn, de) = (-a, -b);
        let grade = dn.hypot(de);
        if grade <= 1e-12 {
            continue;
        }
        if !faces_at(tin, t, v, (dn / grade, de / grade)) {
            continue;
        }
        if best_face.is_none_or(|(g, _)| grade > g) {
            best_face = Some((grade, t));
        }
    }
    // A face only wins when it is steeper than the steepest lower edge;
    // otherwise the water follows the edge.
    let edge_grade = best_edge.map_or(0.0, |(g, _)| g);
    if let Some((_, t)) = best_face.filter(|(g, _)| *g > edge_grade + 1e-12) {
        return VertexStep::Face(t);
    }
    match best_edge {
        Some((_, w)) => VertexStep::Down(w),
        None if topo.border[v as usize] => VertexStep::Stop(WaterDropStop::SurfaceEdge),
        None if level => VertexStep::Stop(WaterDropStop::Flat),
        None => VertexStep::Stop(WaterDropStop::LowPoint),
    }
}

/// Append a path point unless it repeats the last one.
fn push(path: &mut Vec<[f64; 3]>, p: [f64; 3]) {
    if path.last().is_none_or(|l| (l[0] - p[0]).hypot(l[1] - p[1]) > 1e-9) {
        path.push(p);
    }
}

/// The lookups many drops on one surface share: its spatial index and its
/// edge/vertex topology, built once rather than per drop.
struct Drops<'a> {
    tin: &'a Tin,
    idx: TinIndex<'a>,
    topo: Topology,
}

impl<'a> Drops<'a> {
    fn new(tin: &'a Tin) -> Self {
        Self { tin, idx: TinIndex::new(tin), topo: topology(tin) }
    }

    /// The drop from `start`, which must be on the surface.
    fn from(&self, start: Point) -> Result<WaterDrop> {
        let Some(tri) = self.idx.triangle_at(start) else {
            return err("The start is not on the surface");
        };
        let start_z = self.tin.elevation_at(start).ok_or_else(|| crate::Error("The start is not on the surface".into()))?;
        Ok(self.trace(tri, start, start_z))
    }

    /// The drop from triangle `t`'s centroid.
    fn centroid(&self, t: usize) -> WaterDrop {
        let [a, b, c] = self.tin.triangles[t].map(|i| self.tin.vertices[i as usize]);
        let start = Point::new((a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0);
        self.trace(t, start, (a[2] + b[2] + c[2]) / 3.0)
    }

    /// The drop from `start`, found in triangle `tri`.
    fn trace(&self, mut tri: usize, start: Point, start_z: f64) -> WaterDrop {
        let tin = self.tin;
        let topo = &self.topo;
        let mut path = vec![[start.n, start.e, start_z]];
        let mut p = start;
        // The edge just crossed, which the next triangle must not cross back:
        // rounding can leave the crossing a hair behind it.
        let mut skip: Option<(u32, u32)> = None;
        // A pick on an edge or vertex: the triangle it was found in may have
        // its flow leave through that very edge, which is no exit at all.
        // Follow the edge as a crossing (into the triangle the flow enters,
        // along a channel, or off the surface); at a vertex, let the vertex
        // rule choose.
        let mut mode = match vertex_at(tin, tri, start) {
            Some(v) => Mode::Vertex(v),
            None => {
                let mut start_mode = Mode::Triangle;
                if let (Some((a, b)), Some(d)) = (edge_at(tin, tri, start), downhill(tin, tri)) {
                    if exit_from(tin, tri, start, d, None).is_none() {
                        match cross_edge(tin, topo, tri, a, b) {
                            Cross::Enter(u) => {
                                tri = u;
                                skip = Some((a.min(b), a.max(b)));
                            }
                            Cross::Channel(v) => {
                                push(&mut path, tin.vertices[v as usize]);
                                start_mode = Mode::Vertex(v);
                            }
                            Cross::Stop(s) => return WaterDrop { path, stop: s, stop_vertex: None },
                        }
                    }
                }
                start_mode
            }
        };
        let cap = tin.triangles.len().saturating_mul(4).max(64);
        let mut steps = 0usize;
        let (stop, stop_vertex) = loop {
            steps += 1;
            if steps > cap {
                break (WaterDropStop::Loop, None);
            }
            match mode {
                Mode::Triangle => {
                    let Some(d) = downhill(tin, tri) else { break (WaterDropStop::Flat, None) };
                    let exit = exit_from(tin, tri, p, d, skip.take()).unwrap_or(Exit::Vertex(lowest_vertex(tin, tri)));
                    match exit {
                        Exit::Vertex(v) => {
                            push(&mut path, tin.vertices[v as usize]);
                            mode = Mode::Vertex(v);
                        }
                        Exit::Edge(q, a, b) => {
                            push(&mut path, [q.n, q.e, plane(tin, tri).map_or(start_z, |(aa, bb, c)| aa * q.n + bb * q.e + c)]);
                            match cross_edge(tin, topo, tri, a, b) {
                                Cross::Enter(u) => {
                                    tri = u;
                                    p = q;
                                    skip = Some((a.min(b), a.max(b)));
                                }
                                Cross::Channel(v) => {
                                    push(&mut path, tin.vertices[v as usize]);
                                    mode = Mode::Vertex(v);
                                }
                                Cross::Stop(s) => break (s, None),
                            }
                        }
                    }
                }
                Mode::Vertex(v) => match vertex_step(tin, topo, v) {
                    VertexStep::Face(t) => {
                        tri = t;
                        p = Point::new(tin.vertices[v as usize][0], tin.vertices[v as usize][1]);
                        mode = Mode::Triangle;
                    }
                    VertexStep::Down(w) => {
                        push(&mut path, tin.vertices[w as usize]);
                        mode = Mode::Vertex(w);
                    }
                    VertexStep::Stop(s) => break (s, Some(v)),
                },
            }
        };
        WaterDrop { path, stop, stop_vertex }
    }
}

/// The water drop's path from `start` down `tin`, and why it stopped.
///
/// The start must be on the surface. The path follows the triangle's
/// steepest descent; where it crosses into a triangle that drains back
/// across the same edge, the water runs along that valley edge to its lower
/// vertex. From a vertex it enters the steepest incident face when that is
/// steeper than every lower edge, and otherwise follows the steepest lower
/// edge. A start exactly on an edge or vertex follows the water into the
/// triangle the flow enters there. It stops at the border, at a local low
/// point, on level ground, or at the step cap.
pub fn water_drop(tin: &Tin, start: Point) -> Result<WaterDrop> {
    Drops::new(tin).from(start)
}

/// A water drop's catchment: the triangles whose water ends at the same low
/// point, at triangle resolution.
#[derive(Debug, Clone, PartialEq)]
pub struct Catchment {
    /// The drop from the point asked about.
    pub drop: WaterDrop,
    /// Every triangle whose centroid drains to the same low point. Empty
    /// when the drop stops anywhere else (surface edge, level ground, loop).
    pub triangles: Vec<usize>,
    /// The catchment's outline: closed rings of surface points (the first
    /// repeated at the end), one per region. Empty with no triangles.
    pub outlines: Vec<Vec<[f64; 3]>>,
    /// The catchment's plan area (m²): the sum of its triangles' areas.
    pub area: f64,
}

/// The catchment of the low point a drop from `start` reaches: every
/// triangle whose centroid drains to that same vertex. Any other stop has no
/// catchment. The index and topology are built once for all the drops.
pub fn catchment(tin: &Tin, start: Point) -> Result<Catchment> {
    let drops = Drops::new(tin);
    let drop = drops.from(start)?;
    let low = if drop.stop == WaterDropStop::LowPoint { drop.stop_vertex } else { None };
    let Some(low) = low else {
        return Ok(Catchment { drop, triangles: Vec::new(), outlines: Vec::new(), area: 0.0 });
    };
    let mut triangles = Vec::new();
    let mut area = 0.0;
    for t in 0..tin.triangles.len() {
        let d = drops.centroid(t);
        if d.stop == WaterDropStop::LowPoint && d.stop_vertex == Some(low) {
            triangles.push(t);
            area += plan_area(tin, t);
        }
    }
    let outlines = triangle_outlines(tin, &triangles);
    Ok(Catchment { drop, triangles, outlines, area })
}

/// The triangle's plan area (m²).
fn plan_area(tin: &Tin, t: usize) -> f64 {
    let [a, b, c] = tin.triangles[t].map(|i| tin.vertices[i as usize]);
    ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs() / 2.0
}

/// The closed outline rings of a set of triangles: the edges used by one of
/// them, each ring repeating its first point at the end.
fn triangle_outlines(tin: &Tin, triangles: &[usize]) -> Vec<Vec<[f64; 3]>> {
    let mut count: HashMap<(u32, u32), usize> = HashMap::new();
    for &k in triangles {
        let t = tin.triangles[k];
        for j in 0..3 {
            let (a, b) = (t[j], t[(j + 1) % 3]);
            *count.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    let edges: Vec<(u32, u32)> = count.into_iter().filter(|&(_, c)| c == 1).map(|(e, _)| e).collect();
    boundary_rings(&edges).into_iter().map(|ring| ring.into_iter().map(|v| tin.vertices[v as usize]).collect()).collect()
}

/// Boundary edges joined into closed rings of vertex indices, each repeating
/// its first vertex at the end. Deterministic.
///
/// Every vertex has an even number of boundary edges, so a walk over unused
/// edges always comes back to where it started. A walk reaching a vertex it
/// has already passed closes that ring there and carries on from the same
/// vertex, so a region touching itself at a corner (two or more edges meeting
/// there) gives two rings rather than open runs, and no ring visits a vertex
/// twice. This differs from [`super::watershed::polylines`], which breaks at
/// any vertex without exactly two edges, right for divides but not for an
/// outline.
fn boundary_rings(edges: &[(u32, u32)]) -> Vec<Vec<u32>> {
    let mut es = edges.to_vec();
    es.sort_unstable();
    es.dedup();
    let mut adj: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (i, &(a, b)) in es.iter().enumerate() {
        adj.entry(a).or_default().push(i);
        adj.entry(b).or_default().push(i);
    }
    let mut used = vec![false; es.len()];
    let mut out = Vec::new();
    for first in 0..es.len() {
        if used[first] {
            continue;
        }
        let start = es[first].0;
        let (mut v, mut e) = (start, first);
        let mut line = vec![start];
        // Where each vertex of `line` sits, so a repeat is found in O(1).
        let mut at: HashMap<u32, usize> = HashMap::from([(start, 0)]);
        loop {
            used[e] = true;
            v = if es[e].0 == v { es[e].1 } else { es[e].0 };
            if v == start {
                line.push(v);
                out.push(line);
                break;
            }
            if let Some(&i) = at.get(&v) {
                let mut ring = line[i..].to_vec();
                ring.push(v);
                out.push(ring);
                for &x in &line[i + 1..] {
                    at.remove(&x);
                }
                line.truncate(i + 1);
            } else {
                at.insert(v, line.len());
                line.push(v);
            }
            match adj[&v].iter().find(|&&n| !used[n]) {
                Some(&n) => e = n,
                // Only a non-manifold border can leave the walk stuck; keep
                // its edges rather than drop them.
                None => {
                    out.push(line);
                    break;
                }
            }
        }
    }
    out
}

/// Which rule the path is following: a triangle's steepest descent, or the
/// decision at a vertex (a face or an edge down).
#[derive(Debug, Clone, Copy)]
enum Mode {
    Triangle,
    Vertex(u32),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two arch-shaped lobes of four triangles each, meeting only at their
    /// end vertices P (0) and Q (1). The boundary has two pinch vertices,
    /// P and Q, each with four edges, and four edge-disjoint paths between
    /// them — the outline of two regions touching at two corners.
    fn two_pinches() -> Tin {
        Tin {
            vertices: vec![
                [-2.0, 0.0, 0.0],  // 0 P
                [2.0, 0.0, 0.0],   // 1 Q
                [-2.0, 2.0, 0.0],  // 2 A
                [2.0, 2.0, 0.0],   // 3 B
                [1.0, 0.5, 0.0],   // 4 C
                [-1.0, 0.5, 0.0],  // 5 D
                [-2.0, -2.0, 0.0], // 6 A2
                [2.0, -2.0, 0.0],  // 7 B2
                [1.0, -0.5, 0.0],  // 8 C2
                [-1.0, -0.5, 0.0], // 9 D2
            ],
            triangles: vec![
                [0, 2, 5],
                [2, 3, 5],
                [3, 1, 4],
                [3, 4, 5],
                [0, 6, 9],
                [6, 7, 9],
                [7, 1, 8],
                [7, 8, 9],
            ],
        }
    }

    #[test]
    fn a_boundary_with_two_pinches_gives_closed_rings() {
        let tin = two_pinches();
        let triangles: Vec<usize> = (0..tin.triangles.len()).collect();

        // The boundary edges and every boundary vertex's degree.
        let mut count: HashMap<(u32, u32), usize> = HashMap::new();
        for t in &tin.triangles {
            for j in 0..3 {
                let (a, b) = (t[j], t[(j + 1) % 3]);
                *count.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
        let boundary: Vec<(u32, u32)> = count.iter().filter(|&(_, c)| *c == 1).map(|(e, _)| *e).collect();
        let mut degree: HashMap<u32, usize> = HashMap::new();
        for &(a, b) in &boundary {
            *degree.entry(a).or_default() += 1;
            *degree.entry(b).or_default() += 1;
        }
        assert_eq!(boundary.len(), 12, "{boundary:?}");
        assert_eq!(degree.values().filter(|&&d| d == 4).count(), 2, "two pinches: {degree:?}");

        let rings = triangle_outlines(&tin, &triangles);
        let index = |p: &[f64; 3]| tin.vertices.iter().position(|v| v == p).expect("a TIN vertex") as u32;
        // Every ring is closed and visits no vertex twice but its close.
        assert_eq!(rings.len(), 2, "{rings:?}");
        let mut seen: HashMap<(u32, u32), usize> = HashMap::new();
        for ring in &rings {
            assert_eq!(ring.first(), ring.last(), "open ring: {ring:?}");
            let mut inner: Vec<u32> = ring[..ring.len() - 1].iter().map(&index).collect();
            let n = inner.len();
            inner.sort_unstable();
            inner.dedup();
            assert_eq!(inner.len(), n, "a vertex twice inside a ring: {ring:?}");
            for w in ring.windows(2) {
                let (a, b) = (index(&w[0]), index(&w[1]));
                *seen.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
        // The rings use every boundary edge exactly once and nothing else.
        for e in &boundary {
            assert_eq!(seen.remove(e), Some(1), "boundary edge {e:?}");
        }
        assert!(seen.is_empty(), "non-boundary edges in the rings: {seen:?}");
    }
}
