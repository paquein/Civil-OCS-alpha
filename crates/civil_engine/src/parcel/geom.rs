// SPDX-License-Identifier: GPL-3.0-or-later
//! Plan geometry of parcel segments: straight lines and circular arcs given
//! by their DWG bulge, in drawing coordinates `[x, y]` = `[easting,
//! northing]`. Rings (closed boundaries) are runs of segments, each ending
//! where the next starts.
//!
//! - **Bulge** `b = tan(sweep / 4)`, positive counter-clockwise.
//! - **Area** of a ring: the shoelace sum of its chords plus each arc's
//!   circular segment `R²/2 (|θ| − sin|θ|)`, signed by the sweep; positive
//!   for a counter-clockwise ring.
//! - **Centroid**: chord triangles and circular segments (centroid at
//!   `4 R sin³(θ/2) / (3 (θ − sin θ))` from the centre), area-weighted.

use serde::{Deserialize, Serialize};

pub type P2 = [f64; 2];

/// Two points closer than this are one point (m).
pub const SNAP: f64 = 1e-4;

pub fn sub(a: P2, b: P2) -> P2 {
    [a[0] - b[0], a[1] - b[1]]
}
pub fn add(a: P2, b: P2) -> P2 {
    [a[0] + b[0], a[1] + b[1]]
}
pub fn scale(a: P2, k: f64) -> P2 {
    [a[0] * k, a[1] * k]
}
pub fn dot(a: P2, b: P2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
pub fn cross(a: P2, b: P2) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
pub fn dist(a: P2, b: P2) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}
pub fn unit(a: P2) -> P2 {
    let l = a[0].hypot(a[1]);
    if l > 0.0 { [a[0] / l, a[1] / l] } else { [0.0, 0.0] }
}
/// `a` turned a quarter turn counter-clockwise.
pub fn left(a: P2) -> P2 {
    [-a[1], a[0]]
}
pub fn rotate(a: P2, ang: f64) -> P2 {
    let (s, c) = ang.sin_cos();
    [a[0] * c - a[1] * s, a[0] * s + a[1] * c]
}
pub fn same(a: P2, b: P2) -> bool {
    dist(a, b) <= SNAP
}
/// Azimuth of the direction `d` (radians from north, clockwise).
pub fn azimuth(d: P2) -> f64 {
    d[0].atan2(d[1]).rem_euclid(std::f64::consts::TAU)
}
/// The unit direction of azimuth `az`.
pub fn from_azimuth(az: f64) -> P2 {
    [az.sin(), az.cos()]
}

/// A line or arc from `a` to `b`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Seg {
    pub a: P2,
    pub b: P2,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub bulge: f64,
}

fn is_zero(b: &f64) -> bool {
    *b == 0.0
}

impl Seg {
    pub fn line(a: P2, b: P2) -> Self {
        Self { a, b, bulge: 0.0 }
    }
    pub fn arc(a: P2, b: P2, bulge: f64) -> Self {
        Self { a, b, bulge }
    }
    /// The arc from `a` through `m` to `b` (a line when `m` is on the chord).
    pub fn through(a: P2, m: P2, b: P2) -> Self {
        let c = dist(a, b);
        if c <= SNAP {
            return Self::line(a, b);
        }
        // Sagitta of `m` off the chord, positive to the right of a→b (a
        // counter-clockwise arc bulges right).
        let s = -cross(sub(b, a), sub(m, a)) / c;
        if s.abs() < 1e-9 * c.max(1.0) {
            return Self::line(a, b);
        }
        // m is the arc's midpoint only when equidistant from a and b; in
        // general use the inscribed angle: the sweep is twice the angle
        // a-m-b's supplement.
        let (ma, mb) = (sub(a, m), sub(b, m));
        let inscribed = cross(ma, mb).atan2(dot(ma, mb)); // signed angle at m
        let sweep = 2.0 * (std::f64::consts::PI - inscribed.abs()) * s.signum();
        Self::arc(a, b, (sweep / 4.0).tan())
    }
    pub fn is_arc(&self) -> bool {
        self.bulge.abs() > 1e-12
    }
    pub fn reversed(&self) -> Self {
        Self { a: self.b, b: self.a, bulge: -self.bulge }
    }
    pub fn chord(&self) -> f64 {
        dist(self.a, self.b)
    }
    /// The signed sweep (counter-clockwise positive), 0 for a line.
    pub fn sweep(&self) -> f64 {
        4.0 * self.bulge.atan()
    }
    pub fn radius(&self) -> f64 {
        let t = self.sweep().abs();
        if t < 1e-12 { f64::INFINITY } else { self.chord() / (2.0 * (t / 2.0).sin()) }
    }
    pub fn center(&self) -> P2 {
        let t = self.sweep();
        let m = scale(add(self.a, self.b), 0.5);
        let nl = unit(left(sub(self.b, self.a)));
        let h = (self.chord() / 2.0) / (t.abs() / 2.0).tan();
        add(m, scale(nl, h * t.signum()))
    }
    pub fn length(&self) -> f64 {
        if self.is_arc() { self.radius() * self.sweep().abs() } else { self.chord() }
    }
    /// The point at share `t` (0..1) of the length.
    pub fn point_at(&self, t: f64) -> P2 {
        if !self.is_arc() {
            return add(self.a, scale(sub(self.b, self.a), t));
        }
        let c = self.center();
        add(c, rotate(sub(self.a, c), self.sweep() * t))
    }
    pub fn mid(&self) -> P2 {
        self.point_at(0.5)
    }
    /// The share `t` of `q` (a point on the line or circle) along the
    /// segment; a little below 0 or above 1 just outside it.
    pub fn param_of(&self, q: P2) -> f64 {
        if !self.is_arc() {
            let d = sub(self.b, self.a);
            let l2 = dot(d, d);
            return if l2 > 0.0 { dot(sub(q, self.a), d) / l2 } else { 0.0 };
        }
        let c = self.center();
        let th = self.sweep();
        let (va, vq) = (sub(self.a, c), sub(q, c));
        let ang = cross(va, vq).atan2(dot(va, vq)) * th.signum(); // in (-π, π]
        let mut d = ang.rem_euclid(std::f64::consts::TAU);
        if d > th.abs() / 2.0 + std::f64::consts::PI {
            d -= std::f64::consts::TAU;
        }
        d / th.abs()
    }
    /// Direction of travel at the start (unit).
    pub fn dir_start(&self) -> P2 {
        unit(rotate(sub(self.b, self.a), -self.sweep() / 2.0))
    }
    /// Direction of travel at the end (unit).
    pub fn dir_end(&self) -> P2 {
        unit(rotate(sub(self.b, self.a), self.sweep() / 2.0))
    }
    /// Direction from `a` to a point a little along the segment (to sort
    /// edges leaving a node; tangent ties break by curvature).
    pub fn leaving_angle(&self) -> f64 {
        let len = self.length();
        let t = if len > 0.0 { (0.05 / len).min(0.25) } else { 0.25 };
        let d = sub(self.point_at(t), self.a);
        d[1].atan2(d[0])
    }
    /// This segment's term of a ring's signed area.
    pub fn area_term(&self) -> f64 {
        let mut a = cross(self.a, self.b) / 2.0;
        if self.is_arc() {
            let t = self.sweep();
            let r = self.radius();
            a += t.signum() * r * r / 2.0 * (t.abs() - t.abs().sin());
        }
        a
    }
    /// The part from share `t0` to `t1`.
    pub fn part(&self, t0: f64, t1: f64) -> Self {
        let (a, b) = (self.point_at(t0), self.point_at(t1));
        if self.is_arc() { Self::arc(a, b, (self.sweep() * (t1 - t0) / 4.0).tan()) } else { Self::line(a, b) }
    }
    /// Points from `a` (included) towards `b` (not included), arcs in
    /// chords whose sagitta is at most `sagitta`.
    pub fn densify(&self, sagitta: f64) -> Vec<P2> {
        if !self.is_arc() {
            return vec![self.a];
        }
        let r = self.radius();
        let th = self.sweep().abs();
        let step = if r > sagitta { 2.0 * (1.0 - sagitta / r).acos() } else { th / 8.0 };
        let n = ((th / step.max(1e-6)).ceil() as usize).clamp(2, 512);
        (0..n).map(|k| self.point_at(k as f64 / n as f64)).collect()
    }
    /// Shares along this segment where it meets the infinite line
    /// `{q : (q − p)·n = 0}` (inside or just outside 0..1).
    pub fn cross_line(&self, p: P2, n: P2) -> Vec<f64> {
        let f = |q: P2| dot(sub(q, p), n);
        if !self.is_arc() {
            let (fa, fb) = (f(self.a), f(self.b));
            if (fa - fb).abs() < 1e-15 {
                return Vec::new();
            }
            return vec![fa / (fa - fb)];
        }
        let c = self.center();
        let r = self.radius();
        let nn = unit(n);
        let h = f(c) / n[0].hypot(n[1]);
        if h.abs() > r {
            return Vec::new();
        }
        let foot = sub(c, scale(nn, h));
        let w = (r * r - h * h).max(0.0).sqrt();
        let u = left(nn);
        let mut out = vec![self.param_of(add(foot, scale(u, w)))];
        if w > 1e-12 {
            out.push(self.param_of(sub(foot, scale(u, w))));
        }
        out
    }
    /// Distance from `q` to the segment.
    pub fn distance_to(&self, q: P2) -> f64 {
        let t = if self.is_arc() {
            let c = self.center();
            let t = self.param_of(add(c, scale(unit(sub(q, c)), self.radius())));
            t
        } else {
            self.param_of(q)
        };
        if (0.0..=1.0).contains(&t) {
            dist(q, self.point_at(t))
        } else {
            dist(q, self.a).min(dist(q, self.b))
        }
    }
    /// Smallest box holding the segment: (min, max).
    pub fn bbox(&self) -> (P2, P2) {
        let mut lo = [self.a[0].min(self.b[0]), self.a[1].min(self.b[1])];
        let mut hi = [self.a[0].max(self.b[0]), self.a[1].max(self.b[1])];
        if self.is_arc() {
            for p in self.densify(0.001) {
                lo = [lo[0].min(p[0]), lo[1].min(p[1])];
                hi = [hi[0].max(p[0]), hi[1].max(p[1])];
            }
        }
        (lo, hi)
    }
}

/// Signed area of a ring (counter-clockwise positive).
/// Area of a closed ring (counter-clockwise positive). The shoelace terms
/// are taken from the ring's first point: at real coordinates (E 525 000,
/// N 5 589 000) the products from the origin are ~3e12 and lost the area's
/// third decimal (hunt).
pub fn ring_area(ring: &[Seg]) -> f64 {
    let o = ring.first().map_or([0.0, 0.0], |s| s.a);
    ring.iter().map(|s| Seg { a: sub(s.a, o), b: sub(s.b, o), ..*s }.area_term()).sum()
}

pub fn ring_perimeter(ring: &[Seg]) -> f64 {
    ring.iter().map(Seg::length).sum()
}

/// The centroid of a ring's area.
pub fn ring_centroid(ring: &[Seg]) -> P2 {
    let o = ring.first().map_or([0.0, 0.0], |s| s.a);
    let (mut a, mut mx, mut my) = (0.0, 0.0, 0.0);
    for s in ring {
        let s = &Seg { a: sub(s.a, o), b: sub(s.b, o), ..*s };
        let t = cross(s.a, s.b) / 2.0;
        a += t;
        mx += t * (s.a[0] + s.b[0]) / 3.0;
        my += t * (s.a[1] + s.b[1]) / 3.0;
        if s.is_arc() {
            let th = s.sweep();
            let r = s.radius();
            let k = th.abs();
            let area = th.signum() * r * r / 2.0 * (k - k.sin());
            let c = s.center();
            let d = 4.0 * r * (k / 2.0).sin().powi(3) / (3.0 * (k - k.sin()));
            let g = add(c, scale(unit(sub(s.mid(), c)), d));
            a += area;
            mx += area * g[0];
            my += area * g[1];
        }
    }
    if a.abs() < 1e-12 {
        let n = ring.len().max(1) as f64;
        return [ring.iter().map(|s| s.a[0]).sum::<f64>() / n, ring.iter().map(|s| s.a[1]).sum::<f64>() / n];
    }
    [mx / a + o[0], my / a + o[1]]
}

/// The ring as a polygon (arcs in chords of 1 mm sagitta).
pub fn ring_polygon(ring: &[Seg]) -> Vec<P2> {
    ring.iter().flat_map(|s| s.densify(0.001)).collect()
}

/// Whether `q` is inside polygon `poly` (even-odd).
pub fn in_polygon(poly: &[P2], q: P2) -> bool {
    let mut inside = false;
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        if (a[1] > q[1]) != (b[1] > q[1]) {
            let x = a[0] + (q[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if q[0] < x {
                inside = !inside;
            }
        }
    }
    inside
}

pub fn in_ring(ring: &[Seg], q: P2) -> bool {
    in_polygon(&ring_polygon(ring), q)
}

/// A point well inside the ring: the centroid when it is inside and clear of
/// the edges, else the middle of the widest inside run of a horizontal line
/// (tried at several heights).
pub fn interior_point(ring: &[Seg]) -> P2 {
    let poly = ring_polygon(ring);
    let c = ring_centroid(ring);
    let near = ring.iter().map(|s| s.distance_to(c)).fold(f64::INFINITY, f64::min);
    let (lo, hi) = poly.iter().fold(([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]), |(lo, hi), p| ([lo[0].min(p[0]), lo[1].min(p[1])], [hi[0].max(p[0]), hi[1].max(p[1])]));
    let size = (hi[0] - lo[0]).min(hi[1] - lo[1]);
    if in_polygon(&poly, c) && near > 0.15 * size {
        return c;
    }
    let mut best: Option<(f64, P2)> = None;
    let mut ys = vec![c[1]];
    for k in 1..20 {
        ys.push(lo[1] + (hi[1] - lo[1]) * k as f64 / 20.0);
    }
    for y in ys {
        let mut xs: Vec<f64> = Vec::new();
        let n = poly.len();
        for i in 0..n {
            let (a, b) = (poly[i], poly[(i + 1) % n]);
            if (a[1] > y) != (b[1] > y) {
                xs.push(a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]));
            }
        }
        xs.sort_by(f64::total_cmp);
        for w in xs.chunks(2) {
            if let [x0, x1] = w {
                let width = x1 - x0;
                if best.is_none_or(|(bw, _)| width > bw) {
                    best = Some((width, [(x0 + x1) / 2.0, y]));
                }
            }
        }
    }
    best.map_or(c, |(_, p)| p)
}

/// Where segments `s` and `t` meet: shares along each, pairs `(ts, tt)`
/// within the segments (ends included, to [`SNAP`]). Collinear overlapping
/// lines give the ends of the overlap.
pub fn intersect(s: &Seg, t: &Seg) -> Vec<(f64, f64)> {
    let (sl, sh) = s.bbox();
    let (tl, th) = t.bbox();
    if sl[0] > th[0] + SNAP || tl[0] > sh[0] + SNAP || sl[1] > th[1] + SNAP || tl[1] > sh[1] + SNAP {
        return Vec::new();
    }
    let on = |seg: &Seg, u: f64| u >= -SNAP / seg.length().max(SNAP) && u <= 1.0 + SNAP / seg.length().max(SNAP);
    let mut out = Vec::new();
    let mut push = |q: P2| {
        let (us, ut) = (s.param_of(q), t.param_of(q));
        if on(s, us) && on(t, ut) && same(s.point_at(us.clamp(0.0, 1.0)), q) && same(t.point_at(ut.clamp(0.0, 1.0)), q) {
            out.push((us.clamp(0.0, 1.0), ut.clamp(0.0, 1.0)));
        }
    };
    match (s.is_arc(), t.is_arc()) {
        (false, false) => {
            let (d1, d2) = (sub(s.b, s.a), sub(t.b, t.a));
            let den = cross(d1, d2);
            let l1 = d1[0].hypot(d1[1]);
            let l2 = d2[0].hypot(d2[1]);
            if den.abs() <= 1e-12 * l1 * l2 {
                // Parallel: collinear overlap gives the ends inside the other.
                if (cross(d1, sub(t.a, s.a)) / l1.max(1e-12)).abs() <= SNAP {
                    for q in [s.a, s.b, t.a, t.b] {
                        push(q);
                    }
                }
            } else {
                let u = cross(sub(t.a, s.a), d2) / den;
                push(add(s.a, scale(d1, u)));
            }
        }
        (true, false) | (false, true) => {
            let (arc, line) = if s.is_arc() { (s, t) } else { (t, s) };
            let d = sub(line.b, line.a);
            let n = unit(left(d));
            for u in arc.cross_line(line.a, n) {
                push(arc.point_at(u));
            }
        }
        (true, true) => {
            let (c1, r1, c2, r2) = (s.center(), s.radius(), t.center(), t.radius());
            let d = dist(c1, c2);
            if d < 1e-9 {
                // Concentric: the same circle overlaps at the ends.
                if (r1 - r2).abs() <= SNAP {
                    for q in [s.a, s.b, t.a, t.b] {
                        push(q);
                    }
                }
            } else if d <= r1 + r2 + SNAP && d >= (r1 - r2).abs() - SNAP {
                let a = (r1 * r1 - r2 * r2 + d * d) / (2.0 * d);
                let h = (r1 * r1 - a * a).max(0.0).sqrt();
                let u = unit(sub(c2, c1));
                let m = add(c1, scale(u, a));
                push(add(m, scale(left(u), h)));
                if h > 1e-9 {
                    push(sub(m, scale(left(u), h)));
                }
            }
        }
    }
    out.sort_by(|x, y| x.0.total_cmp(&y.0));
    out.dedup_by(|x, y| (x.0 - y.0).abs() * s.length() <= SNAP && (x.1 - y.1).abs() * t.length() <= SNAP);
    out
}

/// The ring clipped to the half-plane `{q : (q − p)·n ≤ 0}` (Sutherland–
/// Hodgman with arcs: the pieces inside, joined along the cut line). Its
/// area is the area of the ring on that side.
pub fn clip_half(ring: &[Seg], p: P2, n: P2) -> Vec<Seg> {
    let f = |q: P2| dot(sub(q, p), n);
    let mut pieces: Vec<Seg> = Vec::new();
    for s in ring {
        let mut ts: Vec<f64> = s.cross_line(p, n).into_iter().filter(|t| *t > 1e-12 && *t < 1.0 - 1e-12).collect();
        ts.sort_by(f64::total_cmp);
        let mut cuts = vec![0.0];
        cuts.extend(ts);
        cuts.push(1.0);
        for w in cuts.windows(2) {
            let part = s.part(w[0], w[1]);
            if f(part.mid()) <= 0.0 {
                pieces.push(part);
            }
        }
    }
    let mut out: Vec<Seg> = Vec::new();
    for (k, s) in pieces.iter().enumerate() {
        if k > 0 && !same(out.last().expect("one").b, s.a) {
            out.push(Seg::line(out.last().expect("one").b, s.a));
        }
        out.push(*s);
    }
    if let (Some(first), Some(last)) = (out.first().copied(), out.last().copied()) {
        if !same(last.b, first.a) {
            out.push(Seg::line(last.b, first.a));
        }
    }
    out
}

/// Shares `λ` along the infinite line `p + λ·d` where it crosses the ring,
/// sorted, close repeats merged.
pub fn line_crossings(ring: &[Seg], p: P2, d: P2) -> Vec<f64> {
    let n = left(d);
    let dd = dot(d, d);
    let mut out: Vec<f64> = Vec::new();
    for s in ring {
        for t in s.cross_line(p, n) {
            if (-1e-9..=1.0 + 1e-9).contains(&t) {
                let q = s.point_at(t.clamp(0.0, 1.0));
                out.push(dot(sub(q, p), d) / dd);
            }
        }
    }
    out.sort_by(f64::total_cmp);
    let scale = dd.sqrt();
    out.dedup_by(|x, y| (*x - *y).abs() * scale <= SNAP);
    out
}
