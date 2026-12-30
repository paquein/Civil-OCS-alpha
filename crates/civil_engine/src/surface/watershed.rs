// SPDX-License-Identifier: GPL-3.0-or-later
// Part of the TIN surface module; see mod.rs.
//! Civil 3D's surface watersheds. Road has no such feature, so this follows
//! Civil 3D's watershed kinds and is checked by independent tests.
//!
//! Each triangle drains downhill along its steepest descent. From the
//! centroid, the flow crosses one edge into the next triangle. When the
//! neighbour drains back across the same edge, both sides drain into the
//! edge, so the water runs along that channel to its lower vertex. From a
//! vertex the water takes the steepest edge down to a lower vertex. The
//! water stops where it:
//! - crosses a border edge ([`WatershedKind::BoundarySegment`]; the border
//!   splits into runs at its peaks, and the crossed edges of one run form
//!   one segment, its outlet running from the first crossed edge to the
//!   last),
//! - reaches a border vertex ([`WatershedKind::BoundaryPoint`]),
//! - reaches a flat triangle ([`WatershedKind::FlatArea`]; triangles that
//!   are level with each other and touch form one area),
//! - reaches a vertex with nothing lower around it, or a run of level
//!   vertices with nothing lower ([`WatershedKind::Depression`]).
//!
//! A centroid ray that hits a vertex exactly passes through it into the
//! triangle beyond (or, at the border, leaves across a border edge there);
//! only a channel or a fallback ends at a vertex.
//!
//! Every step goes to a node that is resolved once and remembered. Steps
//! from a vertex only go strictly down, so a loop can only run through
//! triangles (possible with the per-triangle approximation, e.g. around a
//! pit); it continues from the loop's lowest vertex, so it shares that
//! vertex's sink and the trace ends on any TIN.
//!
//! The TIN must be a proper triangulation (no triangles folded over one
//! another, as Delaunay builds it): a folded triangle can turn a plane's
//! flow back into an edge and draw a false channel.
//!
//! Differences from Civil 3D: the basin is per triangle (Civil 3D splits
//! triangles along the exact divide); each triangle's flow is traced from
//! its centroid; from a vertex the water follows edges only. Civil 3D's
//! Multi-Drain and Multi-Drain Notch kinds (a depression or flat area that
//! spills into several others) and its "merge shallow depressions" option
//! need a spill analysis of each depression and aren't done here.

use super::*;
use super::flat::FLAT_TOL;
use std::collections::HashMap;

/// Where a watershed's water ends up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WatershedKind {
    /// Drains to one point on the surface border.
    BoundaryPoint,
    /// Drains across a run of border edges.
    BoundarySegment,
    /// Drains to a low point or a level low run inside the surface.
    Depression,
    /// Drains into an area of flat triangles.
    FlatArea,
}

impl std::fmt::Display for WatershedKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::BoundaryPoint => "Boundary point",
            Self::BoundarySegment => "Boundary segment",
            Self::Depression => "Depression",
            Self::FlatArea => "Flat area",
        })
    }
}

/// One watershed (drainage basin).
#[derive(Debug, Clone, PartialEq)]
pub struct Basin {
    pub kind: WatershedKind,
    /// Where the water ends, as surface vertices: the border point
    /// (BoundaryPoint), the border polyline in order (BoundarySegment), the
    /// low vertex or the level low vertices (Depression), the vertices of
    /// the flat area (FlatArea).
    pub outlet: Vec<[f64; 3]>,
    /// How many triangles drain into it.
    pub triangles: usize,
}

/// The watersheds of a TIN.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Watersheds {
    /// Each triangle's index into `basins`.
    pub triangle_basin: Vec<usize>,
    pub basins: Vec<Basin>,
}

/// Where a trace ends, before border segments are joined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Sink {
    /// Across this border edge (vertex pair, low index first).
    Edge(u32, u32),
    /// At this border vertex.
    Point(u32),
    /// At this level vertex group with nothing lower.
    Low(usize),
    /// In the flat area of this level vertex group.
    Flat(usize),
}

/// The next step from a node.
#[derive(Debug, Clone, Copy)]
enum Step {
    Tri(usize),
    Vert(u32),
    End(Sink),
}

fn key(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}

fn cross(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

struct Uf(Vec<usize>);

impl Uf {
    fn find(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }
    fn union(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            self.0[a.max(b)] = a.min(b);
        }
    }
}

/// What a triangle's flow does, ignoring its neighbour.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Exit {
    Flat,
    Edge(u32, u32),
    /// Ends at this vertex (no edge crossing found).
    Vert(u32),
    /// The centroid ray passes exactly through this vertex, heading this way.
    Through(u32, [f64; 2]),
}

struct Ctx<'a> {
    tin: &'a Tin,
    /// Undirected edge → the triangles on it.
    edges: HashMap<(u32, u32), Vec<usize>>,
    /// Vertex → neighbouring vertices.
    nbrs: Vec<Vec<u32>>,
    /// Vertex → the triangles around it.
    vtris: Vec<Vec<usize>>,
    border: Vec<bool>,
    /// Vertex → its neighbours along the border.
    border_nbrs: Vec<Vec<u32>>,
    /// Level vertex group of each vertex.
    group: Vec<usize>,
    group_flat: Vec<bool>,
    exits: Vec<Exit>,
}

impl Ctx<'_> {
    fn z(&self, v: u32) -> f64 {
        self.tin.vertices[v as usize][2]
    }

    fn plan(&self, v: u32) -> [f64; 2] {
        let p = self.tin.vertices[v as usize];
        [p[0], p[1]]
    }

    fn exit(&self, t: [u32; 3]) -> Exit {
        let p = t.map(|i| self.tin.vertices[i as usize]);
        let z = p.map(|v| v[2]);
        if z[0].max(z[1]).max(z[2]) - z[0].min(z[1]).min(z[2]) <= FLAT_TOL {
            return Exit::Flat;
        }
        let lowest = || Exit::Vert(t[(0..3).min_by(|&a, &b| z[a].total_cmp(&z[b])).unwrap()]);
        let (u, v) = ([p[1][0] - p[0][0], p[1][1] - p[0][1], z[1] - z[0]], [p[2][0] - p[0][0], p[2][1] - p[0][1], z[2] - z[0]]);
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        if n[2].abs() < 1e-12 {
            return lowest();
        }
        // Downhill is minus the gradient, (nx/nz, ny/nz).
        let d = [n[0] / n[2], n[1] / n[2]];
        let c = [(p[0][0] + p[1][0] + p[2][0]) / 3.0, (p[0][1] + p[1][1] + p[2][1]) / 3.0];
        let mut best: Option<(f64, Exit)> = None;
        for j in 0..3 {
            let (a, b) = (t[j], t[(j + 1) % 3]);
            let (pa, pb) = (self.plan(a), self.plan(b));
            let e = [pb[0] - pa[0], pb[1] - pa[1]];
            let den = cross(d, e);
            if den.abs() < 1e-15 {
                continue;
            }
            let w = [pa[0] - c[0], pa[1] - c[1]];
            let (s, along) = (cross(w, e) / den, cross(w, d) / den);
            const EPS: f64 = 1e-9;
            if s <= 0.0 || !(-EPS..=1.0 + EPS).contains(&along) {
                continue;
            }
            let hit = if along < EPS {
                Exit::Through(a, d)
            } else if along > 1.0 - EPS {
                Exit::Through(b, d)
            } else {
                Exit::Edge(a.min(b), a.max(b))
            };
            if best.is_none_or(|(bs, _)| s < bs) {
                best = Some((s, hit));
            }
        }
        best.map_or_else(lowest, |(_, h)| h)
    }

    fn tri_step(&self, k: usize) -> Step {
        match self.exits[k] {
            Exit::Flat => {
                let g = self.group[self.tin.triangles[k][0] as usize];
                Step::End(Sink::Flat(g))
            }
            Exit::Vert(v) => Step::Vert(v),
            Exit::Through(v, d) => self.through(k, v, d),
            Exit::Edge(a, b) => {
                let Some(&u) = self.edges[&(a, b)].iter().find(|&&u| u != k) else {
                    return Step::End(Sink::Edge(a, b));
                };
                match self.exits[u] {
                    Exit::Flat => Step::Tri(u),
                    Exit::Edge(c, d) if (c, d) == (a, b) => {
                        // Both sides drain into the edge: a channel.
                        if (self.z(a) - self.z(b)).abs() <= FLAT_TOL {
                            Step::Vert(a.min(b))
                        } else if self.z(a) < self.z(b) {
                            Step::Vert(a)
                        } else {
                            Step::Vert(b)
                        }
                    }
                    _ => Step::Tri(u),
                }
            }
        }
    }

    /// The flow from triangle `k` passes through vertex `v` heading `d`:
    /// on into the triangle around `v` whose corner holds `d`; at the
    /// border with none there, out across the border edge at `v` closest
    /// to `d`.
    fn through(&self, k: usize, v: u32, d: [f64; 2]) -> Step {
        let pv = self.plan(v);
        let unit = |p: [f64; 2]| {
            let e = [p[0] - pv[0], p[1] - pv[1]];
            let l = e[0].hypot(e[1]).max(1e-300);
            [e[0] / l, e[1] / l]
        };
        let dl = d[0].hypot(d[1]).max(1e-300);
        let d = [d[0] / dl, d[1] / dl];
        const EPS: f64 = 1e-9;
        let mut best: Option<(f64, usize)> = None;
        for &u in &self.vtris[v as usize] {
            if u == k {
                continue;
            }
            let t = self.tin.triangles[u];
            let i = t.iter().position(|&w| w == v).unwrap();
            let (e1, e2) = (unit(self.plan(t[(i + 1) % 3])), unit(self.plan(t[(i + 2) % 3])));
            let sg = cross(e1, e2).signum();
            let m = (cross(e1, d) * sg).min(cross(d, e2) * sg);
            if m >= -EPS && best.is_none_or(|(bm, _)| m > bm) {
                best = Some((m, u));
            }
        }
        if let Some((_, u)) = best {
            return Step::Tri(u);
        }
        if !self.border[v as usize] {
            return Step::Vert(v);
        }
        let n = self.border_nbrs[v as usize].iter().copied().max_by(|&a, &b| {
            let (ua, ub) = (unit(self.plan(a)), unit(self.plan(b)));
            (ua[0] * d[0] + ua[1] * d[1]).total_cmp(&(ub[0] * d[0] + ub[1] * d[1])).then(b.cmp(&a))
        });
        match n {
            Some(n) => Step::End(Sink::Edge(v.min(n), v.max(n))),
            None => Step::End(Sink::Point(v)),
        }
    }

    /// The steepest edge down from `v` to a strictly lower vertex.
    fn down(&self, v: u32) -> Option<(f64, u32)> {
        let (pv, zv) = (self.plan(v), self.z(v));
        self.nbrs[v as usize]
            .iter()
            .filter(|&&n| self.z(n) < zv - FLAT_TOL)
            .map(|&n| {
                let pn = self.plan(n);
                let len = (pn[0] - pv[0]).hypot(pn[1] - pv[1]).max(1e-12);
                ((zv - self.z(n)) / len, n)
            })
            .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)))
    }

    fn vert_step(&self, v: u32, members: &[Vec<u32>]) -> Step {
        let g = self.group[v as usize];
        if self.border[v as usize] {
            return Step::End(Sink::Point(v));
        }
        if let Some((_, n)) = self.down(v) {
            return Step::Vert(n);
        }
        // Nothing lower at `v`: look along its level group.
        if self.group_flat[g] {
            return Step::End(Sink::Flat(g));
        }
        let m = &members[g];
        // A level run reaching the border: out at its nearest border vertex.
        let pv = self.plan(v);
        let dist = |w: u32| {
            let p = self.plan(w);
            (p[0] - pv[0]).hypot(p[1] - pv[1])
        };
        if let Some(&w) = m.iter().filter(|&&w| self.border[w as usize]).min_by(|&&a, &&b| dist(a).total_cmp(&dist(b)).then(a.cmp(&b))) {
            return Step::End(Sink::Point(w));
        }
        let out = m
            .iter()
            .filter_map(|&w| self.down(w).filter(|&(_, n)| self.group[n as usize] != g))
            .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)));
        match out {
            Some((_, n)) => Step::Vert(n),
            None => Step::End(Sink::Low(g)),
        }
    }
}

impl Tin {
    /// Civil 3D's watersheds: the basin of each triangle and where each
    /// basin drains. See the module notes for the rules.
    pub fn watersheds(&self) -> Watersheds {
        let nv = self.vertices.len();
        let nt = self.triangles.len();
        if nt == 0 {
            return Watersheds::default();
        }
        let mut edges: HashMap<(u32, u32), Vec<usize>> = HashMap::with_capacity(nt * 2);
        let mut nbrs = vec![Vec::new(); nv];
        let mut vtris = vec![Vec::new(); nv];
        for (k, t) in self.triangles.iter().enumerate() {
            for j in 0..3 {
                vtris[t[j] as usize].push(k);
                let (a, b) = (t[j], t[(j + 1) % 3]);
                let e = edges.entry(key(a, b)).or_default();
                if e.is_empty() {
                    nbrs[a as usize].push(b);
                    nbrs[b as usize].push(a);
                }
                e.push(k);
            }
        }
        let mut border = vec![false; nv];
        let mut border_nbrs = vec![Vec::new(); nv];
        let mut uf = Uf((0..nv).collect());
        for (&(a, b), ts) in &edges {
            if ts.len() == 1 {
                border[a as usize] = true;
                border[b as usize] = true;
                border_nbrs[a as usize].push(b);
                border_nbrs[b as usize].push(a);
            }
            if (self.vertices[a as usize][2] - self.vertices[b as usize][2]).abs() <= FLAT_TOL {
                uf.union(a as usize, b as usize);
            }
        }
        // Level groups, numbered by their lowest vertex.
        let mut group_id = vec![usize::MAX; nv];
        let mut group = vec![0; nv];
        let mut members: Vec<Vec<u32>> = Vec::new();
        for v in 0..nv {
            let r = uf.find(v);
            if group_id[r] == usize::MAX {
                group_id[r] = members.len();
                members.push(Vec::new());
            }
            group[v] = group_id[r];
            members[group[v]].push(v as u32);
        }
        let mut ctx = Ctx { tin: self, edges, nbrs, vtris, border, border_nbrs, group, group_flat: vec![false; members.len()], exits: Vec::new() };
        ctx.exits = self.triangles.iter().map(|&t| ctx.exit(t)).collect();
        for (k, t) in self.triangles.iter().enumerate() {
            if ctx.exits[k] == Exit::Flat {
                ctx.group_flat[ctx.group[t[0] as usize]] = true;
            }
        }

        // Resolve every node (triangles 0..nt, vertices nt..nt+nv) to its
        // sink, remembering each one; a loop ends at its lowest vertex.
        const UNSEEN: usize = usize::MAX;
        const BUSY: usize = usize::MAX - 1;
        let mut sinks: Vec<Sink> = Vec::new();
        let mut sink_id: HashMap<Sink, usize> = HashMap::new();
        let mut node_sink = vec![UNSEEN; nt + nv];
        let mut intern = |s: Sink, sinks: &mut Vec<Sink>| *sink_id.entry(s).or_insert_with(|| {
            sinks.push(s);
            sinks.len() - 1
        });
        for start in 0..nt {
            let mut path = Vec::new();
            let mut node = start;
            let end = loop {
                match node_sink[node] {
                    UNSEEN => {}
                    BUSY => {
                        let at = path.iter().position(|&n| n == node).unwrap();
                        // A vertex loop: level groups chain within FLAT_TOL,
                        // so a group can step out and back in (u->n->u). It
                        // ends as a depression of its lowest vertex's group.
                        if let Some(low) = path[at..]
                            .iter()
                            .filter(|&&n| n >= nt)
                            .map(|&n| (n - nt) as u32)
                            .min_by(|&a, &b| ctx.z(a).total_cmp(&ctx.z(b)).then(a.cmp(&b)))
                        {
                            break intern(Sink::Low(ctx.group[low as usize]), &mut sinks);
                        }
                        // A loop through triangles only: carry on from its
                        // lowest vertex.
                        let low = path[at..]
                            .iter()
                            .flat_map(|&n| self.triangles[n])
                            .min_by(|&a, &b| ctx.z(a).total_cmp(&ctx.z(b)).then(a.cmp(&b)))
                            .unwrap();
                        node = nt + low as usize;
                        continue;
                    }
                    s => break s,
                }
                node_sink[node] = BUSY;
                path.push(node);
                let step = if node < nt { ctx.tri_step(node) } else { ctx.vert_step((node - nt) as u32, &members) };
                node = match step {
                    Step::Tri(u) => u,
                    Step::Vert(v) => nt + v as usize,
                    Step::End(s) => break intern(s, &mut sinks),
                };
            };
            for n in path {
                node_sink[n] = end;
            }
        }

        // Split the border into runs at its peaks (and at non-manifold
        // vertices); the border-edge sinks of one run form one segment.
        // Sorted: HashMap order must not reach the outlets.
        let mut bedges: Vec<(u32, u32)> = ctx.edges.iter().filter(|(_, ts)| ts.len() == 1).map(|(&e, _)| e).collect();
        bedges.sort_unstable();
        let bindex: HashMap<(u32, u32), usize> = bedges.iter().enumerate().map(|(i, &e)| (e, i)).collect();
        let mut runs = Uf((0..bedges.len()).collect());
        for (w, bn) in ctx.border_nbrs.iter().enumerate() {
            let w = w as u32;
            if bn.len() == 2 && !bn.iter().all(|&n| ctx.z(n) < ctx.z(w) - FLAT_TOL) {
                runs.union(bindex[&key(w, bn[0])], bindex[&key(w, bn[1])]);
            }
        }
        let mut join = Uf((0..sinks.len()).collect());
        let mut run_sink: HashMap<usize, usize> = HashMap::new();
        let mut drained = vec![false; bedges.len()];
        for (i, s) in sinks.iter().enumerate() {
            if let Sink::Edge(a, b) = *s {
                let e = bindex[&(a, b)];
                drained[e] = true;
                let r = runs.find(e);
                let first = *run_sink.entry(r).or_insert(i);
                join.union(first, i);
            }
        }
        let mut run_edges: HashMap<usize, Vec<(u32, u32)>> = HashMap::new();
        for (i, &e) in bedges.iter().enumerate() {
            run_edges.entry(runs.find(i)).or_default().push(e);
        }
        // The outlet of a run: its border from the first drained edge to
        // the last (gaps included), walked as one path. A closed run (a
        // border with one peak, or a level border) is opened at its peak,
        // else just after its longest undrained gap. Anything else
        // (non-manifold) falls back to the drained edges alone.
        let is_peak = |w: u32| {
            let bn = &ctx.border_nbrs[w as usize];
            bn.len() == 2 && bn.iter().all(|&n| ctx.z(n) < ctx.z(w) - FLAT_TOL)
        };
        let outlet_of = |r: usize| -> Vec<u32> {
            let es = &run_edges[&r];
            let mut deg: HashMap<u32, usize> = HashMap::new();
            for &(a, b) in es {
                *deg.entry(a).or_default() += 1;
                *deg.entry(b).or_default() += 1;
            }
            let ends = deg.values().filter(|&&d| d == 1).count();
            let path = chain(es);
            let m = es.len();
            let hit_at = |p: &[u32]| -> Vec<usize> { (0..m).filter(|&i| drained[bindex[&key(p[i], p[i + 1])]]).collect() };
            let simple = deg.values().all(|&d| d <= 2) && path.len() == m + 1;
            if simple && ends == 2 {
                let hit = hit_at(&path);
                if let (Some(&f), Some(&l)) = (hit.first(), hit.last()) {
                    return path[f..=l + 1].to_vec();
                }
            }
            if simple && ends == 0 && path.first() == path.last() {
                let hit = hit_at(&path);
                if hit.len() == m {
                    return path;
                }
                let start = match (0..m).find(|&i| is_peak(path[i])) {
                    Some(s) => s,
                    None => {
                        // After the longest run of undrained edges.
                        let mut best = (0, 0);
                        for (k, &h) in hit.iter().enumerate() {
                            let next = hit[(k + 1) % hit.len()];
                            let gap = (next + m - h - 1) % m;
                            if gap > best.0 {
                                best = (gap, next);
                            }
                        }
                        best.1
                    }
                };
                let rot: Vec<u32> = path[start..m].iter().chain(&path[..=start]).copied().collect();
                let hit = hit_at(&rot);
                if let (Some(&f), Some(&l)) = (hit.first(), hit.last()) {
                    return rot[f..=l + 1].to_vec();
                }
            }
            let d: Vec<(u32, u32)> = es.iter().copied().filter(|e| drained[bindex[e]]).collect();
            chain(&d)
        };

        // Number the basins in order of first triangle.
        let mut basin_of_root: HashMap<usize, usize> = HashMap::new();
        let mut out = Watersheds { triangle_basin: Vec::with_capacity(nt), basins: Vec::new() };
        let vtx = |v: u32| self.vertices[v as usize];
        for &sink in &node_sink[..nt] {
            let root = join.find(sink);
            let b = *basin_of_root.entry(root).or_insert_with(|| {
                let (kind, outlet) = match sinks[root] {
                    Sink::Edge(a, b) => (WatershedKind::BoundarySegment, outlet_of(runs.find(bindex[&(a, b)])).into_iter().map(vtx).collect()),
                    Sink::Point(v) => (WatershedKind::BoundaryPoint, vec![vtx(v)]),
                    Sink::Low(g) => (WatershedKind::Depression, members[g].iter().map(|&v| vtx(v)).collect()),
                    Sink::Flat(g) => (WatershedKind::FlatArea, members[g].iter().map(|&v| vtx(v)).collect()),
                };
                out.basins.push(Basin { kind, outlet, triangles: 0 });
                out.basins.len() - 1
            });
            out.basins[b].triangles += 1;
            out.triangle_basin.push(b);
        }
        out
    }
}

impl Watersheds {
    /// The divides between basins: the TIN edges whose two triangles lie in
    /// different basins, joined into polylines of surface vertices. A line
    /// breaks where three or more divides meet; a closed one (around a
    /// basin inside another) repeats its first vertex at the end.
    pub fn divides(&self, tin: &Tin) -> Vec<Vec<[f64; 3]>> {
        let mut by_edge: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
        for (k, t) in tin.triangles.iter().enumerate() {
            for j in 0..3 {
                by_edge.entry(key(t[j], t[(j + 1) % 3])).or_default().push(k);
            }
        }
        let es: Vec<(u32, u32)> = by_edge
            .into_iter()
            .filter(|(_, ts)| ts.len() == 2 && self.triangle_basin.get(ts[0]) != self.triangle_basin.get(ts[1]))
            .map(|(e, _)| e)
            .collect();
        polylines(&es).into_iter().map(|l| l.into_iter().map(|v| tin.vertices[v as usize]).collect()).collect()
    }

    /// The outline of flat-area basin `b`: the outer edges of its flat
    /// triangles (level within the flat tolerance), as closed polylines
    /// (first vertex repeated at the end) where they close. Empty for a
    /// basin of another kind.
    pub fn flat_outline(&self, tin: &Tin, b: usize) -> Vec<Vec<[f64; 3]>> {
        if self.basins.get(b).is_none_or(|x| x.kind != WatershedKind::FlatArea) {
            return Vec::new();
        }
        let mut count: HashMap<(u32, u32), usize> = HashMap::new();
        for (k, t) in tin.triangles.iter().enumerate() {
            let z = t.map(|i| tin.vertices[i as usize][2]);
            if self.triangle_basin.get(k) != Some(&b) || z[0].max(z[1]).max(z[2]) - z[0].min(z[1]).min(z[2]) > FLAT_TOL {
                continue;
            }
            for j in 0..3 {
                *count.entry(key(t[j], t[(j + 1) % 3])).or_default() += 1;
            }
        }
        let es: Vec<(u32, u32)> = count.into_iter().filter(|&(_, c)| c == 1).map(|(e, _)| e).collect();
        polylines(&es).into_iter().map(|l| l.into_iter().map(|v| tin.vertices[v as usize]).collect()).collect()
    }
}

/// Edges joined into polylines of vertex indices, broken at every vertex
/// that doesn't join exactly two of them; the rest are closed loops, each
/// starting and ending at its lowest vertex index. Deterministic.
fn polylines(edges: &[(u32, u32)]) -> Vec<Vec<u32>> {
    let mut es = edges.to_vec();
    es.sort_unstable();
    es.dedup();
    let mut adj: std::collections::BTreeMap<u32, Vec<usize>> = std::collections::BTreeMap::new();
    for (i, &(a, b)) in es.iter().enumerate() {
        adj.entry(a).or_default().push(i);
        adj.entry(b).or_default().push(i);
    }
    let mut used = vec![false; es.len()];
    let mut out = Vec::new();
    let walk = |start: u32, first: usize, used: &mut Vec<bool>| {
        let mut line = vec![start];
        let (mut v, mut e) = (start, first);
        loop {
            used[e] = true;
            v = if es[e].0 == v { es[e].1 } else { es[e].0 };
            line.push(v);
            if v == start || adj[&v].len() != 2 {
                return line;
            }
            match adj[&v].iter().find(|&&n| !used[n]) {
                Some(&n) => e = n,
                None => return line,
            }
        }
    };
    let ends: Vec<u32> = adj.iter().filter(|(_, ie)| ie.len() != 2).map(|(&v, _)| v).collect();
    for v in ends {
        for &e in &adj[&v] {
            if !used[e] {
                out.push(walk(v, e, &mut used));
            }
        }
    }
    let starts: Vec<u32> = adj.keys().copied().collect();
    for v in starts {
        if let Some(&e) = adj[&v].iter().find(|&&e| !used[e]) {
            out.push(walk(v, e, &mut used));
        }
    }
    out
}

/// Edges joined into a polyline of vertex indices, starting at an end.
/// Separate runs (only on a non-manifold border) follow one another.
fn chain(edges: &[(u32, u32)]) -> Vec<u32> {
    let mut adj: HashMap<u32, Vec<usize>> = HashMap::new();
    for (i, &(a, b)) in edges.iter().enumerate() {
        adj.entry(a).or_default().push(i);
        adj.entry(b).or_default().push(i);
    }
    let mut used = vec![false; edges.len()];
    let mut out = Vec::new();
    while let Some(first) = used.iter().position(|u| !u) {
        // Prefer a start with one unused edge, so an open run is walked whole.
        let ends: Vec<u32> = adj
            .iter()
            .filter(|(_, es)| es.iter().filter(|&&e| !used[e]).count() == 1)
            .map(|(&v, _)| v)
            .collect();
        // A closed run starts at its lowest vertex index.
        let mut v = ends.into_iter().min().unwrap_or_else(|| {
            adj.iter().filter(|(_, es)| es.iter().any(|&e| !used[e])).map(|(&v, _)| v).min().unwrap_or(edges[first].0)
        });
        out.push(v);
        while let Some(&e) = adj[&v].iter().find(|&&e| !used[e]) {
            used[e] = true;
            v = if edges[e].0 == v { edges[e].1 } else { edges[e].0 };
            out.push(v);
        }
    }
    out
}
