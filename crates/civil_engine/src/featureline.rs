// SPDX-License-Identifier: GPL-3.0-or-later
//! Feature lines (Civil 3D): a 3D line of PI vertices plus elevation points
//! (points that carry only an elevation, between PIs), with optional arcs
//! between PIs, saved in the project as `featurelines/<site>/<name>.json`.
//!
//! Not from Road (Road has no feature line object). The model:
//! - **PIs** are `[northing, easting, elevation]`; a segment runs from one PI
//!   to the next (and back to the first on a closed line). A segment is
//!   straight, or an arc given by its DWG bulge (`tan(sweep / 4)`, positive
//!   counter-clockwise in plan with x = easting, y = northing).
//! - **Elevation points** sit on a segment at a fraction `t` (0 < t < 1) of
//!   its length. Moving a PI keeps them at the same share of their segment.
//! - **Stations** are plan lengths from the first PI (arcs by their length).
//!   The elevation is linear in station between neighbouring points (PIs and
//!   elevation points together, the line's *nodes*), as in Civil 3D.
//!
//! The edits follow Civil 3D's Edit Elevations tools: set an elevation, set
//! the grade between two points, raise or lower, elevations from a surface,
//! insert or delete an elevation point, fillet, break, trim, join, weed and
//! smooth. Each edit checks the line again before it returns, so a saved
//! line is always valid.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{err, Point, Result};

/// The site a feature line without one is saved under.
pub const DEFAULT_SITE: &str = "default";
/// The layer a feature line is drawn on unless it names its own.
pub const DEFAULT_LAYER: &str = "C-FEAT";
/// Two nodes closer than this along the line are one place (m).
pub const SAME_STATION: f64 = 1e-3;

/// A point that carries only an elevation, on segment `seg` at the share
/// `t` (0 < t < 1) of its length.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ElevPoint {
    pub seg: usize,
    pub t: f64,
    pub z: f64,
}

/// A feature line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeatureLine {
    pub name: String,
    /// The site (Civil 3D's sites group feature lines); `None` is
    /// [`DEFAULT_SITE`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    /// PI vertices, `[northing, easting, elevation]`; a closed line does not
    /// repeat the first.
    pub pis: Vec<[f64; 3]>,
    /// One bulge per segment (0 straight); empty when every one is straight.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bulges: Vec<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elev_points: Vec<ElevPoint>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
    /// Its own layer; [`DEFAULT_LAYER`] when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    /// Its style's name (kept for Civil 3D's feature line styles; drawing
    /// uses the layer's colour).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    /// Where it was made from (`polyline #1F`, `alignment Main / FG`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// What a node of the line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    /// PI number (index into `pis`).
    Pi(usize),
    /// Elevation point (index into `elev_points`).
    Elev(usize),
}

/// A point of the line in station order: a PI or an elevation point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Node {
    pub station: f64,
    pub n: f64,
    pub e: f64,
    pub z: f64,
    pub kind: NodeKind,
}

impl Node {
    pub fn plan(&self) -> Point {
        Point::new(self.n, self.e)
    }
}

/// An arc in plan (x = easting, y = northing): centre, radius, start angle
/// and signed sweep (positive counter-clockwise).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arc {
    pub cx: f64,
    pub cy: f64,
    pub r: f64,
    pub a0: f64,
    pub sweep: f64,
}

/// The arc from `a` to `b` (each `[n, e, …]`) with `bulge`, or `None` for a
/// straight segment.
pub fn arc_of(a: [f64; 3], b: [f64; 3], bulge: f64) -> Option<Arc> {
    if bulge.abs() < 1e-12 {
        return None;
    }
    let (ax, ay, bx, by) = (a[1], a[0], b[1], b[0]);
    let c = (bx - ax).hypot(by - ay);
    if c < 1e-12 {
        return None;
    }
    let sweep = 4.0 * bulge.atan();
    let r = c / (2.0 * (sweep.abs() / 2.0).sin());
    let (ux, uy) = ((bx - ax) / c, (by - ay) / c);
    // Signed distance from the chord's middle to the centre, to the left.
    let d = c * (1.0 - bulge * bulge) / (4.0 * bulge);
    let (cx, cy) = ((ax + bx) / 2.0 - uy * d, (ay + by) / 2.0 + ux * d);
    Some(Arc { cx, cy, r, a0: (ay - cy).atan2(ax - cx), sweep })
}

impl Arc {
    pub fn length(&self) -> f64 {
        self.r * self.sweep.abs()
    }
    /// Plan point `[n, e]` at share `t` of the sweep.
    pub fn at(&self, t: f64) -> [f64; 2] {
        let a = self.a0 + self.sweep * t;
        [self.cy + self.r * a.sin(), self.cx + self.r * a.cos()]
    }
}

fn check_name(name: &str) -> Result<()> {
    if name.trim().is_empty() {
        return err("a feature line needs a name");
    }
    Ok(())
}

impl FeatureLine {
    /// A straight-segment line through `pis`.
    pub fn new(name: &str, pis: Vec<[f64; 3]>, closed: bool) -> Result<Self> {
        let mut fl = Self { name: name.trim().to_owned(), site: None, pis, bulges: Vec::new(), elev_points: Vec::new(), closed, layer: None, style: None, source: None };
        // A closed line given with its first point repeated drops it.
        if fl.closed && fl.pis.len() > 2 {
            let (a, b) = (fl.pis[0], fl.pis[fl.pis.len() - 1]);
            if (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-9 {
                fl.pis.pop();
            }
        }
        fl.check()?;
        Ok(fl)
    }

    pub fn site_name(&self) -> &str {
        self.site.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or(DEFAULT_SITE)
    }

    pub fn layer_name(&self) -> &str {
        self.layer.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or(DEFAULT_LAYER)
    }

    /// Number of segments.
    pub fn segments(&self) -> usize {
        match (self.closed, self.pis.len()) {
            (_, 0) => 0,
            (true, n) => n,
            (false, n) => n - 1,
        }
    }

    pub fn bulge(&self, i: usize) -> f64 {
        self.bulges.get(i).copied().unwrap_or(0.0)
    }

    fn ends(&self, i: usize) -> ([f64; 3], [f64; 3]) {
        (self.pis[i], self.pis[(i + 1) % self.pis.len()])
    }

    pub fn arc(&self, i: usize) -> Option<Arc> {
        let (a, b) = self.ends(i);
        arc_of(a, b, self.bulge(i))
    }

    /// Plan length of segment `i`.
    pub fn seg_len(&self, i: usize) -> f64 {
        match self.arc(i) {
            Some(a) => a.length(),
            None => {
                let (a, b) = self.ends(i);
                (b[0] - a[0]).hypot(b[1] - a[1])
            }
        }
    }

    /// Plan point `[n, e]` at share `t` along segment `i`.
    pub fn seg_point(&self, i: usize, t: f64) -> [f64; 2] {
        match self.arc(i) {
            Some(a) => a.at(t),
            None => {
                let (a, b) = self.ends(i);
                [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]
            }
        }
    }

    /// Plan length of the whole line.
    pub fn length(&self) -> f64 {
        (0..self.segments()).map(|i| self.seg_len(i)).sum()
    }

    /// Station of each segment's start.
    fn seg_starts(&self) -> Vec<f64> {
        let mut s = 0.0;
        (0..self.segments())
            .map(|i| {
                let here = s;
                s += self.seg_len(i);
                here
            })
            .collect()
    }

    /// Why the line is not valid, if it isn't.
    pub fn check(&self) -> Result<()> {
        check_name(&self.name)?;
        let min = if self.closed { 3 } else { 2 };
        if self.pis.len() < min {
            return err(format!("feature line '{}' needs at least {min} vertices", self.name));
        }
        if let Some(p) = self.pis.iter().find(|p| !p.iter().all(|c| c.is_finite())) {
            return err(format!("feature line '{}' has a vertex that is not a finite number: {p:?}", self.name));
        }
        let segs = self.segments();
        if !self.bulges.is_empty() && self.bulges.len() != segs {
            return err(format!("feature line '{}' has {} bulges for {segs} segments", self.name, self.bulges.len()));
        }
        if self.bulges.iter().any(|b| !b.is_finite() || b.abs() > 1e6) {
            return err(format!("feature line '{}' has an arc that is not a finite number", self.name));
        }
        for i in 0..segs {
            let (a, b) = self.ends(i);
            if (b[0] - a[0]).hypot(b[1] - a[1]) < 1e-6 {
                return err(format!("feature line '{}' has two vertices in one place (vertex {})", self.name, (i + 1) % self.pis.len() + 1));
            }
        }
        for e in &self.elev_points {
            if e.seg >= segs || !(e.t > 0.0 && e.t < 1.0) || !e.z.is_finite() {
                return err(format!("feature line '{}' has an elevation point off its segments", self.name));
            }
        }
        Ok(())
    }

    /// The nodes (PIs and elevation points) in station order. A closed line
    /// does not repeat its first PI at the end: see [`Self::profile_nodes`].
    pub fn nodes(&self) -> Vec<Node> {
        let mut out = Vec::new();
        let starts = self.seg_starts();
        for i in 0..self.segments() {
            let p = self.pis[i];
            out.push(Node { station: starts[i], n: p[0], e: p[1], z: p[2], kind: NodeKind::Pi(i) });
            let len = self.seg_len(i);
            let mut on: Vec<usize> = (0..self.elev_points.len()).filter(|&j| self.elev_points[j].seg == i).collect();
            on.sort_by(|&a, &b| self.elev_points[a].t.total_cmp(&self.elev_points[b].t));
            for j in on {
                let ep = self.elev_points[j];
                let [n, e] = self.seg_point(i, ep.t);
                out.push(Node { station: starts[i] + ep.t * len, n, e, z: ep.z, kind: NodeKind::Elev(j) });
            }
        }
        if !self.closed {
            if let Some(p) = self.pis.last() {
                out.push(Node { station: self.length(), n: p[0], e: p[1], z: p[2], kind: NodeKind::Pi(self.pis.len() - 1) });
            }
        }
        out
    }

    /// [`Self::nodes`], with a closed line's first PI again at its end (the
    /// station of the whole length), for grades and drawing.
    pub fn profile_nodes(&self) -> Vec<Node> {
        let mut out = self.nodes();
        if self.closed {
            let p = self.pis[0];
            out.push(Node { station: self.length(), n: p[0], e: p[1], z: p[2], kind: NodeKind::Pi(0) });
        }
        out
    }

    /// Elevation at `station`, linear between nodes; `None` off the line.
    pub fn z_at(&self, station: f64) -> Option<f64> {
        let nodes = self.profile_nodes();
        let (first, last) = (nodes.first()?, nodes.last()?);
        if station < first.station - 1e-9 || station > last.station + 1e-9 {
            return None;
        }
        for w in nodes.windows(2) {
            if station <= w[1].station + 1e-12 {
                let ds = w[1].station - w[0].station;
                let t = if ds > 0.0 { ((station - w[0].station) / ds).clamp(0.0, 1.0) } else { 0.0 };
                return Some(w[0].z + t * (w[1].z - w[0].z));
            }
        }
        Some(last.z)
    }

    /// Segment and share `(i, t)` of `station`, or `None` off the line.
    pub fn locate(&self, station: f64) -> Option<(usize, f64)> {
        let starts = self.seg_starts();
        let total = self.length();
        if station < -1e-9 || station > total + 1e-9 {
            return None;
        }
        for i in (0..self.segments()).rev() {
            if station >= starts[i] - 1e-12 {
                let len = self.seg_len(i);
                return Some((i, ((station - starts[i]) / len).clamp(0.0, 1.0)));
            }
        }
        Some((0, 0.0))
    }

    /// Plan point `[n, e]` at `station`.
    pub fn point_at(&self, station: f64) -> Option<[f64; 2]> {
        self.locate(station).map(|(i, t)| self.seg_point(i, t))
    }

    /// Grade (rise per plan metre) from node `a` to node `b` of
    /// [`Self::profile_nodes`].
    pub fn grade(nodes: &[Node], a: usize, b: usize) -> Option<f64> {
        let (p, q) = (nodes.get(a)?, nodes.get(b)?);
        let ds = q.station - p.station;
        (ds.abs() > 1e-12).then(|| (q.z - p.z) / ds)
    }

    fn set_kind_z(&mut self, kind: NodeKind, z: f64) {
        match kind {
            NodeKind::Pi(i) => self.pis[i][2] = z,
            NodeKind::Elev(j) => self.elev_points[j].z = z,
        }
    }

    fn node(&self, k: usize) -> Result<Node> {
        let nodes = self.nodes();
        let count = nodes.len();
        nodes.get(k).copied().ok_or_else(|| crate::Error(format!("feature line '{}' has {count} points (1 to {count}); there is no point {}", self.name, k + 1)))
    }

    // ── Elevation edits ────────────────────────────────────────────────

    /// Set node `k`'s elevation.
    pub fn set_elevation(&mut self, k: usize, z: f64) -> Result<()> {
        if !z.is_finite() {
            return err("the elevation must be a finite number");
        }
        let n = self.node(k)?;
        self.set_kind_z(n.kind, z);
        Ok(())
    }

    /// Civil 3D's Set Grade/Slope Between Points: node `a` keeps its
    /// elevation; every node after it up to `b` goes onto the grade `g`
    /// (rise per metre) from it.
    pub fn set_grade(&mut self, a: usize, b: usize, g: f64) -> Result<()> {
        if !g.is_finite() {
            return err("the grade must be a finite number");
        }
        let (a, b) = (a.min(b), a.max(b));
        if a == b {
            return err("give two different points");
        }
        let nodes = self.nodes();
        self.node(b)?;
        let (s0, z0) = (nodes[a].station, nodes[a].z);
        for n in &nodes[a + 1..=b] {
            self.set_kind_z(n.kind, z0 + g * (n.station - s0));
        }
        Ok(())
    }

    /// Raise (or lower, negative) every node, or those with a station in
    /// `range` (inclusive), by `dz`. Returns how many moved.
    pub fn raise(&mut self, dz: f64, range: Option<(f64, f64)>) -> Result<usize> {
        if !dz.is_finite() {
            return err("DZ must be a finite number");
        }
        let mut moved = 0;
        for n in self.nodes() {
            if range.is_none_or(|(f, t)| n.station >= f.min(t) - 1e-6 && n.station <= f.max(t) + 1e-6) {
                self.set_kind_z(n.kind, n.z + dz);
                moved += 1;
            }
        }
        if moved == 0 {
            return err("no point of the feature line lies in that station range");
        }
        Ok(moved)
    }

    /// Civil 3D's Elevations from Surface: each node (or those in `range`)
    /// takes the surface elevation plus `dz`. Returns (set, off the
    /// surface); nodes off the surface keep their elevation.
    pub fn from_surface(&mut self, ground: &dyn Fn(Point) -> Option<f64>, dz: f64, range: Option<(f64, f64)>) -> (usize, usize) {
        let (mut set, mut off) = (0, 0);
        for n in self.nodes() {
            if range.is_some_and(|(f, t)| n.station < f.min(t) - 1e-6 || n.station > f.max(t) + 1e-6) {
                continue;
            }
            match ground(n.plan()) {
                Some(z) => {
                    self.set_kind_z(n.kind, z + dz);
                    set += 1;
                }
                None => off += 1,
            }
        }
        (set, off)
    }

    /// Every node on the grade `g` from `z0` at the start (station 0): a
    /// line made "by grade from a start elevation".
    pub fn grade_from_start(&mut self, z0: f64, g: f64) -> Result<()> {
        if !(z0.is_finite() && g.is_finite()) {
            return err("the start elevation and grade must be finite numbers");
        }
        for n in self.nodes() {
            self.set_kind_z(n.kind, z0 + g * n.station);
        }
        Ok(())
    }

    /// Every node at elevation `z`.
    pub fn set_all(&mut self, z: f64) -> Result<()> {
        if !z.is_finite() {
            return err("the elevation must be a finite number");
        }
        for n in self.nodes() {
            self.set_kind_z(n.kind, z);
        }
        Ok(())
    }

    /// Civil 3D's Insert Elevation Point at `station`, at elevation `z` or,
    /// when `None`, the line's own elevation there. Returns its node index.
    pub fn insert_elevation_point(&mut self, station: f64, z: Option<f64>) -> Result<usize> {
        if !station.is_finite() {
            return err("the station must be a finite number");
        }
        let total = self.length();
        let Some((seg, t)) = self.locate(station).filter(|_| station > SAME_STATION && station < total - SAME_STATION) else {
            return err(format!("station {station:.3} is not inside feature line '{}' (0 to {total:.3})", self.name));
        };
        if let Some(n) = self.profile_nodes().iter().find(|n| (n.station - station).abs() < SAME_STATION) {
            return err(format!("there is already a point at station {:.3}", n.station));
        }
        let z = match z {
            Some(z) if z.is_finite() => z,
            Some(_) => return err("the elevation must be a finite number"),
            None => self.z_at(station).unwrap_or(0.0),
        };
        self.elev_points.push(ElevPoint { seg, t, z });
        let j = self.elev_points.len() - 1;
        Ok(self.nodes().iter().position(|n| n.kind == NodeKind::Elev(j)).expect("just added"))
    }

    /// Delete node `k`: an elevation point, or an interior PI (its two
    /// segments become one straight segment; elevation points on them keep
    /// their share of the joined length). A line's end PIs stay.
    pub fn delete_node(&mut self, k: usize) -> Result<()> {
        match self.node(k)?.kind {
            NodeKind::Elev(j) => {
                self.elev_points.remove(j);
                Ok(())
            }
            NodeKind::Pi(i) => self.remove_pi(i),
        }
    }

    fn full_bulges(&mut self) {
        if self.bulges.is_empty() {
            self.bulges = vec![0.0; self.segments()];
        }
    }

    fn tidy_bulges(&mut self) {
        if self.bulges.iter().all(|b| *b == 0.0) {
            self.bulges.clear();
        }
    }

    /// Make PI `k` of a closed line its first (stations then start there).
    pub fn rotate_start(&mut self, k: usize) {
        let n = self.pis.len();
        if !self.closed || k == 0 || k >= n {
            return;
        }
        self.pis.rotate_left(k);
        if !self.bulges.is_empty() {
            self.bulges.rotate_left(k);
        }
        for e in &mut self.elev_points {
            e.seg = (e.seg + n - k) % n;
        }
    }

    /// Remove PI `i` (not an end of an open line).
    pub fn remove_pi(&mut self, i: usize) -> Result<()> {
        let n = self.pis.len();
        if i >= n {
            return err(format!("there is no vertex {}", i + 1));
        }
        if !self.closed && (i == 0 || i == n - 1) {
            return err("the ends of a feature line can't be deleted (trim or break it instead)");
        }
        if n <= if self.closed { 3 } else { 2 } {
            return err("the feature line would have too few vertices");
        }
        if self.closed && i == 0 {
            self.rotate_start(1);
            return self.remove_pi(n - 1);
        }
        let (l1, l2) = (self.seg_len(i - 1), self.seg_len(i));
        let total = l1 + l2;
        let segs = self.segments();
        for e in &mut self.elev_points {
            if e.seg == i - 1 {
                e.t = e.t * l1 / total;
            } else if e.seg == i {
                e.t = (l1 + e.t * l2) / total;
                e.seg = i - 1;
            } else if e.seg > i {
                e.seg -= 1;
            }
        }
        self.pis.remove(i);
        if !self.bulges.is_empty() {
            self.bulges[i - 1] = 0.0;
            self.bulges.remove(i.min(segs - 1));
        }
        self.tidy_bulges();
        self.check()
    }

    /// Civil 3D's Fillet at PI `i` with radius `r`: the corner becomes an arc
    /// tangent to both straight segments. The PI's own elevation goes; the
    /// arc's ends take the old line's elevations there. Elevation points
    /// that fall on the arc are dropped (returned count).
    pub fn fillet(&mut self, i: usize, r: f64) -> Result<usize> {
        if !(r.is_finite() && r > 0.0) {
            return err("the radius must be above 0");
        }
        let n = self.pis.len();
        if i >= n || (!self.closed && (i == 0 || i == n - 1)) {
            return err(format!("vertex {} is not an inside vertex of the feature line", i + 1));
        }
        if self.closed && i == 0 {
            self.rotate_start(1);
            return self.fillet(n - 1, r);
        }
        if self.bulge(i - 1) != 0.0 || self.bulge(i) != 0.0 {
            return err(format!("vertex {} is next to an arc; a fillet needs two straight segments", i + 1));
        }
        let (prev, here, next) = (self.pis[i - 1], self.pis[i], self.pis[(i + 1) % n]);
        let (ix, iy, ox, oy) = (here[1] - prev[1], here[0] - prev[0], next[1] - here[1], next[0] - here[0]);
        let (l1, l2) = (ix.hypot(iy), ox.hypot(oy));
        let delta = (ix * oy - iy * ox).atan2(ix * ox + iy * oy);
        if delta.abs() < 1e-9 {
            return err(format!("vertex {} is not a corner (the line runs straight through it)", i + 1));
        }
        let tl = r * (delta.abs() / 2.0).tan();
        if tl >= l1 - 1e-6 || tl >= l2 - 1e-6 {
            return err(format!("radius {r} needs {tl:.3} m each side of vertex {}, but its segments are {l1:.3} and {l2:.3} m", i + 1));
        }
        let s_pi = self.seg_starts()[i];
        let (z_pc, z_pt) = (self.z_at(s_pi - tl).unwrap_or(here[2]), self.z_at(s_pi + tl).unwrap_or(here[2]));
        let pc = [here[0] - iy / l1 * tl, here[1] - ix / l1 * tl, z_pc];
        let pt = [here[0] + oy / l2 * tl, here[1] + ox / l2 * tl, z_pt];
        let mut dropped = 0;
        let mut kept = Vec::new();
        for e in &self.elev_points {
            let mut e = *e;
            if e.seg == i - 1 {
                if e.t * l1 > l1 - tl - SAME_STATION {
                    dropped += 1;
                    continue;
                }
                e.t = e.t * l1 / (l1 - tl);
            } else if e.seg == i {
                if e.t * l2 < tl + SAME_STATION {
                    dropped += 1;
                    continue;
                }
                e.t = (e.t * l2 - tl) / (l2 - tl);
                e.seg = i + 1;
            } else if e.seg > i {
                e.seg += 1;
            }
            kept.push(e);
        }
        self.elev_points = kept;
        self.full_bulges();
        self.pis[i] = pc;
        self.pis.insert(i + 1, pt);
        self.bulges.insert(i, (delta / 4.0).tan());
        self.check()?;
        Ok(dropped)
    }

    /// Civil 3D's Smooth: each inside corner between two straight segments
    /// becomes an arc. With `radius`, that radius where it fits; otherwise
    /// (or where it doesn't fit) the largest arc whose tangents take at most
    /// half of each segment, so neighbouring arcs never overlap. Returns how
    /// many corners were rounded.
    pub fn smooth(&mut self, radius: Option<f64>) -> Result<usize> {
        let n = self.pis.len();
        let inner: Vec<usize> = if self.closed { (0..n).collect() } else { (1..n.saturating_sub(1)).collect() };
        // Fit every arc on the lengths as they are now.
        let mut plan: Vec<(usize, f64)> = Vec::new();
        for &i in &inner {
            let prev_seg = (i + self.segments() - 1) % self.segments();
            if self.bulge(prev_seg) != 0.0 || self.bulge(i) != 0.0 {
                continue;
            }
            let (prev, here, next) = (self.pis[(i + n - 1) % n], self.pis[i], self.pis[(i + 1) % n]);
            let (ix, iy, ox, oy) = (here[1] - prev[1], here[0] - prev[0], next[1] - here[1], next[0] - here[0]);
            let delta = (ix * oy - iy * ox).atan2(ix * ox + iy * oy);
            if delta.abs() < 1e-6 {
                continue;
            }
            let half = (delta.abs() / 2.0).tan();
            let room = 0.5 * ix.hypot(iy).min(ox.hypot(oy)) * 0.999;
            let r_max = room / half;
            plan.push((i, radius.map_or(r_max, |r| r.min(r_max))));
        }
        // Last first, so earlier indices stay put; PI 0 of a closed line last.
        // (Hunt: PI 0 used to sort first, and its rotation moved every other
        // index by one, so a closed line with an arc refused SMOOTH.)
        plan.sort_by_key(|(i, _)| std::cmp::Reverse(*i));
        let count = plan.len();
        for (i, r) in plan {
            if i == 0 {
                self.rotate_start(1);
                let last = self.pis.len() - 1;
                self.fillet(last, r)?;
            } else {
                self.fillet(i, r)?;
            }
        }
        Ok(count)
    }

    /// Civil 3D's Weed Vertices: drop inside PIs between straight segments
    /// whose deflection is at most `angle` degrees **and** whose grade
    /// changes by at most `grade` (percent), or that lie within `length` m
    /// (plan) of the PI kept before them (0: no length rule). The ends stay.
    /// Returns how many went.
    pub fn weed(&mut self, angle: f64, grade: f64, length: f64) -> Result<usize> {
        if ![angle, grade, length].iter().all(|v| v.is_finite() && *v >= 0.0) {
            return err("ANGLE, GRADE and LENGTH must be 0 or more");
        }
        let mut gone = 0;
        let mut i = 1;
        while i + 1 < self.pis.len() || (self.closed && i < self.pis.len()) {
            let n = self.pis.len();
            if n <= if self.closed { 3 } else { 2 } {
                break;
            }
            let prev_seg = i - 1;
            if self.bulge(prev_seg) != 0.0 || self.bulge(i) != 0.0 {
                i += 1;
                continue;
            }
            let (prev, here, next) = (self.pis[i - 1], self.pis[i], self.pis[(i + 1) % n]);
            let (ix, iy, ox, oy) = (here[1] - prev[1], here[0] - prev[0], next[1] - here[1], next[0] - here[0]);
            let defl = (ix * oy - iy * ox).atan2(ix * ox + iy * oy).abs().to_degrees();
            let nodes = self.profile_nodes();
            let k = nodes.iter().position(|q| q.kind == NodeKind::Pi(i)).expect("a PI is a node");
            let g_in = Self::grade(&nodes, k - 1, k).unwrap_or(0.0);
            let g_out = Self::grade(&nodes, k, k + 1).unwrap_or(0.0);
            let dg = (g_out - g_in).abs() * 100.0;
            let short = length > 0.0 && ix.hypot(iy) < length;
            if (defl <= angle + 1e-12 && dg <= grade + 1e-9) || short {
                self.remove_pi(i)?;
                gone += 1;
            } else {
                i += 1;
            }
        }
        Ok(gone)
    }

    /// Reverse the line's direction.
    pub fn reverse(&mut self) {
        let segs = self.segments();
        if self.closed {
            // Keep PI 0 first: its segments run the other way round.
            self.pis[1..].reverse();
            if !self.bulges.is_empty() {
                let mut b: Vec<f64> = self.bulges.iter().map(|x| -x).collect();
                b.reverse();
                // Old segment k (k → k+1) becomes new segment n-1-k.
                self.bulges = b;
            }
        } else {
            self.pis.reverse();
            if !self.bulges.is_empty() {
                self.bulges.reverse();
                for b in &mut self.bulges {
                    *b = -*b;
                }
            }
        }
        for e in &mut self.elev_points {
            e.seg = segs - 1 - e.seg;
            e.t = 1.0 - e.t;
        }
    }

    /// Put a PI at `station` (an existing PI there is reused) and return its
    /// index. An arc splits into two arcs.
    fn pi_at(&mut self, station: f64) -> Result<usize> {
        let Some((seg, t)) = self.locate(station) else {
            return err(format!("station {station:.3} is not on feature line '{}' (0 to {:.3})", self.name, self.length()));
        };
        let len = self.seg_len(seg);
        if t * len < SAME_STATION {
            return Ok(seg);
        }
        if (1.0 - t) * len < SAME_STATION {
            return Ok((seg + 1) % self.pis.len());
        }
        let [n, e] = self.seg_point(seg, t);
        let z = self.z_at(station).unwrap_or(0.0);
        let b = self.bulge(seg);
        if b != 0.0 {
            self.full_bulges();
            let sweep = 4.0 * b.atan();
            self.bulges[seg] = (sweep * t / 4.0).tan();
            self.bulges.insert(seg + 1, (sweep * (1.0 - t) / 4.0).tan());
        } else if !self.bulges.is_empty() {
            self.bulges.insert(seg + 1, 0.0);
        }
        for ep in &mut self.elev_points {
            if ep.seg == seg {
                if ep.t > t {
                    ep.t = (ep.t - t) / (1.0 - t);
                    ep.seg = seg + 1;
                } else {
                    ep.t /= t;
                }
            } else if ep.seg > seg {
                ep.seg += 1;
            }
        }
        // An elevation point exactly at the new PI would sit on its end.
        self.elev_points.retain(|ep| ep.t > 1e-9 && ep.t < 1.0 - 1e-9);
        self.pis.insert(seg + 1, [n, e, z]);
        Ok(seg + 1)
    }

    /// The part of an open line from PI `a` to PI `b` (a < b).
    fn part(&self, a: usize, b: usize, name: &str) -> Result<FeatureLine> {
        let mut out = self.clone();
        out.name = name.to_owned();
        out.closed = false;
        out.pis = self.pis[a..=b].to_vec();
        out.bulges = if self.bulges.is_empty() { Vec::new() } else { self.bulges[a..b].to_vec() };
        out.elev_points = self.elev_points.iter().filter(|e| e.seg >= a && e.seg < b).map(|e| ElevPoint { seg: e.seg - a, ..*e }).collect();
        out.tidy_bulges();
        out.check()?;
        Ok(out)
    }

    /// Civil 3D's Break at `station`: an open line becomes two (this one up
    /// to the station, keeping its name, and the rest as `second`); a closed
    /// line is opened there (one line starting and ending at the station).
    pub fn break_at(&self, station: f64, second: &str) -> Result<(FeatureLine, Option<FeatureLine>)> {
        let mut w = self.clone();
        let k = w.pi_at(station)?;
        if w.closed {
            w.rotate_start(k);
            // Open it: the first PI again at the end.
            let first = w.pis[0];
            w.pis.push(first);
            w.closed = false;
            w.check()?;
            return Ok((w, None));
        }
        let last = w.pis.len() - 1;
        if k == 0 || k == last {
            return err(format!("station {station:.3} is an end of feature line '{}'; there is nothing to break off", self.name));
        }
        check_name(second)?;
        Ok((w.part(0, k, &self.name)?, Some(w.part(k, last, second)?)))
    }

    /// Civil 3D's Trim: keep only the stations `from` to `to` of an open
    /// line.
    pub fn trim(&self, from: f64, to: f64) -> Result<FeatureLine> {
        if self.closed {
            return err(format!("feature line '{}' is closed: break it open first", self.name));
        }
        let (from, to) = (from.min(to), from.max(to));
        if to - from < SAME_STATION {
            return err("the trimmed part would have no length");
        }
        let mut w = self.clone();
        w.pi_at(to)?;
        let a = w.pi_at(from)?;
        // `pi_at(from)` may have put a PI before `to`'s: find that again.
        let starts = w.seg_starts();
        let at = |i: usize| starts.get(i).copied().unwrap_or_else(|| w.length());
        let b = (a + 1..w.pis.len()).find(|&i| (at(i) - to).abs() < SAME_STATION).ok_or_else(|| crate::Error("the trim stations are not on the feature line".into()))?;
        w.part(a, b, &self.name)
    }

    /// Civil 3D's Join: `other` joined onto this line where their ends meet
    /// in plan (within `tol` m), turning either as needed. Both ends meeting
    /// makes a closed line. Where the ends' elevations differ, the end of
    /// the line that comes first along the joined line is kept. The joined
    /// line keeps this line's name.
    pub fn join(&self, other: &FeatureLine, tol: f64) -> Result<FeatureLine> {
        if self.closed || other.closed {
            return err("a closed feature line can't be joined");
        }
        let near = |p: [f64; 3], q: [f64; 3]| (p[0] - q[0]).hypot(p[1] - q[1]) <= tol;
        let (mut a, mut b) = (self.clone(), other.clone());
        let (a0, a1, b0, b1) = (a.pis[0], *a.pis.last().unwrap(), b.pis[0], *b.pis.last().unwrap());
        if near(a1, b0) {
            // Already end to start.
        } else if near(a1, b1) {
            b.reverse();
        } else if near(a0, b1) {
            std::mem::swap(&mut a, &mut b);
        } else if near(a0, b0) {
            a.reverse();
        } else {
            return err(format!("feature lines '{}' and '{}' don't meet: no end of one is within {tol} m of an end of the other", self.name, other.name));
        }
        let segs_a = a.segments();
        let mut out = a.clone();
        out.name = self.name.clone();
        let (ba, bb) = (a.bulges.clone(), b.bulges.clone());
        out.pis.extend(b.pis.iter().skip(1));
        out.bulges = if ba.is_empty() && bb.is_empty() {
            Vec::new()
        } else {
            let mut v = if ba.is_empty() { vec![0.0; segs_a] } else { ba };
            v.extend(if bb.is_empty() { vec![0.0; b.segments()] } else { bb });
            v
        };
        out.elev_points.extend(b.elev_points.iter().map(|e| ElevPoint { seg: e.seg + segs_a, ..*e }));
        // Both ends meeting: close it.
        let (first, last) = (out.pis[0], *out.pis.last().unwrap());
        if out.pis.len() > 3 && near(first, last) {
            out.pis.pop();
            out.closed = true;
        }
        out.tidy_bulges();
        out.check()?;
        Ok(out)
    }

    /// The line as 3D points through every node, arcs in chords whose
    /// sagitta is at most `sagitta` m, elevations by station. A closed line
    /// ends with its first point again.
    pub fn points3d(&self, sagitta: f64) -> Vec<[f64; 3]> {
        let nodes = self.profile_nodes();
        let mut out: Vec<[f64; 3]> = Vec::new();
        let starts = self.seg_starts();
        for w in nodes.windows(2) {
            let (p, q) = (w[0], w[1]);
            out.push([p.n, p.e, p.z]);
            let (i, _) = self.locate((p.station + q.station) / 2.0).unwrap_or((0, 0.0));
            if let Some(a) = self.arc(i) {
                let ds = q.station - p.station;
                let angle = ds / a.r;
                let pieces = if a.r > sagitta { (angle / (2.0 * (1.0 - sagitta / a.r).acos())).ceil().clamp(1.0, 256.0) as usize } else { 8 };
                let len = self.seg_len(i);
                for k in 1..pieces {
                    let s = p.station + ds * k as f64 / pieces as f64;
                    let t = (s - starts[i]) / len;
                    let [n, e] = a.at(t);
                    out.push([n, e, p.z + (q.z - p.z) * k as f64 / pieces as f64]);
                }
            }
        }
        if let Some(l) = nodes.last() {
            out.push([l.n, l.e, l.z]);
        }
        out
    }

    /// Lowest and highest node elevation.
    pub fn z_range(&self) -> (f64, f64) {
        self.nodes().iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), n| (lo.min(n.z), hi.max(n.z)))
    }
}

/// A feature line from a run of 3D points in order (a corridor feature
/// line, a sampled alignment); consecutive points in one place are merged.
pub fn from_points(name: &str, points: &[[f64; 3]], closed: bool) -> Result<FeatureLine> {
    let mut v: Vec<[f64; 3]> = Vec::with_capacity(points.len());
    for p in points {
        if v.last().is_none_or(|q: &[f64; 3]| (q[0] - p[0]).hypot(q[1] - p[1]) > 1e-6) {
            v.push(*p);
        }
    }
    FeatureLine::new(name, v, closed)
}

/// A feature line along an alignment: `chords` are (internal station,
/// plan point) as [`crate::alignment::Alignment::chords`] gives them (one
/// chord per line, curves in chords). Elevations from `z_at` (internal
/// station; a profile), and elevation points every `step` m on the long
/// chords and at `extra` stations (a profile's PVIs), so the grade follows
/// the profile.
pub fn along_alignment(name: &str, chords: &[(f64, Point)], z_at: &dyn Fn(f64) -> Option<f64>, step: f64, extra: &[f64]) -> Result<FeatureLine> {
    if chords.len() < 2 {
        return err("the alignment is too short for a feature line");
    }
    // A profile that covers only part of the alignment (a design profile
    // starting a few metres in) gives a line over its own stations, cut
    // where the profile starts and ends, as Civil 3D does.
    let has = |s: f64| z_at(s).is_some();
    let (Some(first), Some(last)) = (chords.iter().position(|c| has(c.0)), chords.iter().rposition(|c| has(c.0))) else {
        return err("the profile has no elevation along the alignment");
    };
    let edge = |a: (f64, Point), b: (f64, Point)| -> (f64, Point) {
        // `a` outside the profile, `b` inside: bisect to the profile's end.
        let (mut lo, mut hi) = (a.0, b.0);
        for _ in 0..60 {
            let mid = (lo + hi) / 2.0;
            if has(mid) {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        let t = if (b.0 - a.0).abs() > 0.0 { (hi - a.0) / (b.0 - a.0) } else { 1.0 };
        (hi, Point::new(a.1.n + (b.1.n - a.1.n) * t, a.1.e + (b.1.e - a.1.e) * t))
    };
    let mut cut: Vec<(f64, Point)> = chords[first..=last].to_vec();
    if first > 0 {
        cut.insert(0, edge(chords[first - 1], chords[first]));
    }
    if last + 1 < chords.len() {
        cut.push(edge(chords[last + 1], chords[last]));
    }
    if cut.len() < 2 {
        return err("the profile covers too little of the alignment for a feature line");
    }
    let mut pis = Vec::new();
    let mut stations = Vec::new();
    for &(s, p) in &cut {
        let Some(z) = z_at(s) else {
            return err(format!("the profile has no elevation at internal station {s:.3}"));
        };
        if pis.last().is_some_and(|q: &[f64; 3]| (q[0] - p.n).hypot(q[1] - p.e) < 1e-6) {
            continue;
        }
        pis.push([p.n, p.e, z]);
        stations.push(s);
    }
    let mut fl = FeatureLine::new(name, pis, false)?;
    let s0 = stations[0];
    let mut wanted: Vec<f64> = extra.to_vec();
    if step > 0.0 {
        let total = stations[stations.len() - 1] - s0;
        let mut k = 1;
        while k as f64 * step < total - SAME_STATION {
            wanted.push(s0 + k as f64 * step);
            k += 1;
        }
    }
    wanted.sort_by(f64::total_cmp);
    for s in wanted {
        // Plan length along the chords equals internal station along lines;
        // on curves the chords are a hair shorter, so map by chord share.
        let Some(i) = stations.windows(2).position(|w| s > w[0] + SAME_STATION && s < w[1] - SAME_STATION) else { continue };
        let t = (s - stations[i]) / (stations[i + 1] - stations[i]);
        if let Some(z) = z_at(s) {
            fl.elev_points.push(ElevPoint { seg: i, t, z });
        }
    }
    fl.check()?;
    Ok(fl)
}

// ── Storage ─────────────────────────────────────────────────────────────

/// `<project>/featurelines`.
pub fn root(dir: &Path) -> PathBuf {
    dir.join("featurelines")
}

/// Where `fl` is saved: `featurelines/<site>/<name>.json`.
pub fn path(dir: &Path, fl: &FeatureLine) -> PathBuf {
    root(dir).join(crate::names::file_stem(fl.site_name())).join(format!("{}.json", crate::names::file_stem(&fl.name)))
}

/// Every feature line of the project, by site then name. Unreadable files
/// are skipped.
pub fn all(dir: &Path) -> Vec<FeatureLine> {
    let mut out = Vec::new();
    for site in crate::names::sorted_paths(&root(dir)) {
        if !site.is_dir() || site.file_name().is_some_and(|n| n == "deleted") {
            continue;
        }
        for f in crate::names::sorted_paths(&site) {
            if f.extension().is_some_and(|e| e == "json") {
                if let Some(fl) = std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str::<FeatureLine>(&t).ok()) {
                    out.push(fl);
                }
            }
        }
    }
    out
}

/// The feature line `name` means (typed: `_` may stand for a space).
pub fn find(dir: &Path, name: &str) -> std::result::Result<FeatureLine, String> {
    let mut list = all(dir);
    let names: Vec<&str> = list.iter().map(|f| f.name.as_str()).collect();
    match crate::names::find_named(&names, name.trim()) {
        Some(i) => Ok(list.swap_remove(i)),
        None if list.is_empty() => Err(format!("No feature line named '{}' (the project has none; make one with RD_FEATLINE)", name.trim())),
        None => Err(format!("No feature line named '{}' (feature lines: {})", name.trim(), names.join(", "))),
    }
}

/// Save `fl` (checked first). A line of that name saved under another site
/// is moved.
pub fn save(dir: &Path, fl: &FeatureLine) -> std::result::Result<(), String> {
    fl.check().map_err(|e| e.to_string())?;
    crate::names::check_file_free(&path(dir, fl), &fl.name, "feature line")?;
    for old in all(dir) {
        if old.name.eq_ignore_ascii_case(&fl.name) && path(dir, &old) != path(dir, fl) {
            let _ = crate::history::remove_file(path(dir, &old));
        }
    }
    crate::project::write_json(&path(dir, fl), fl)
}

/// Delete `fl`: its file moves to `featurelines/deleted/`.
pub fn delete(dir: &Path, fl: &FeatureLine) -> std::result::Result<(), String> {
    let from = path(dir, fl);
    let bin = root(dir).join("deleted");
    std::fs::create_dir_all(&bin).map_err(|e| format!("Cannot create {}: {e}", bin.display()))?;
    let to = bin.join(format!("{}__{}.json", crate::names::file_stem(fl.site_name()), crate::names::file_stem(&fl.name)));
    crate::history::rename(&from, &to).map_err(|e| format!("Cannot move {}: {e}", from.display()))
}

#[cfg(test)]
#[path = "featureline_tests.rs"]
mod tests;
