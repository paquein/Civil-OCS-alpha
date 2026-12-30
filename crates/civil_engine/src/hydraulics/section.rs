// SPDX-License-Identifier: GPL-3.0-or-later
//! Channel sections and their hydraulic properties at a depth.
//!
//! [`Shape`] holds the prismatic shapes of HCanales (rectangular,
//! trapezoidal, triangular, circular, parabolic, plus a U-shape: a
//! semicircle with vertical walls). [`IrregularSection`] is a HEC-RAS
//! cross section: station-elevation points, bank stations and Manning n
//! values that change across the section, with conveyance subdivided at the
//! n-value break points (HEC-RAS Hydraulic Reference Manual, ch. 2,
//! "Subdivision of the cross section for conveyance calculations").
//! [`Section`] wraps either one; every solver takes `&dyn FlowSection`.

use super::{invalid, HydResult, Units};
use std::f64::consts::PI;

/// Area, perimeter, top width and conveyance of one subarea (left
/// overbank, main channel or right overbank).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SubArea {
    pub area: f64,
    pub perimeter: f64,
    pub top_width: f64,
    pub conveyance: f64,
}

/// Hydraulic properties of a section at one depth.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HydProps {
    /// Depth above the section's lowest point.
    pub depth: f64,
    pub area: f64,
    pub wetted_perimeter: f64,
    pub top_width: f64,
    /// R = A / P.
    pub hydraulic_radius: f64,
    /// D = A / T (infinite for a full closed conduit).
    pub hydraulic_depth: f64,
    /// Depth of the flow area's centroid below the water surface (for
    /// specific force: M = Q²/(gA) + A·ȳ).
    pub centroid_depth: f64,
    /// Total conveyance K = Σ k/n·A·R^(2/3) over the subdivisions.
    pub conveyance: f64,
    /// Velocity distribution coefficient α = (Σ Kᵢ³/Aᵢ²)·A²/K³ (HEC-RAS
    /// eq. 2-8); a prismatic section uses its own fixed α.
    pub alpha: f64,
    /// Left overbank, main channel, right overbank. A prismatic section is
    /// all channel.
    pub lob: SubArea,
    pub channel: SubArea,
    pub rob: SubArea,
    /// The water surface is above an end of an irregular section, which
    /// is extended with a vertical wall (HEC-RAS does the same and warns).
    pub extended: bool,
}

/// Anything the solvers can work on.
pub trait FlowSection {
    /// Properties at depth `y` above [`FlowSection::invert`].
    fn props(&self, y: f64, u: &Units) -> HydProps;
    /// Elevation of the lowest point (0 for prismatic shapes).
    fn invert(&self) -> f64 {
        0.0
    }
    /// Crown depth of a closed conduit; `None` for open sections.
    fn max_depth(&self) -> Option<f64> {
        None
    }
    /// A length scale used to start searches (width, diameter, height).
    fn depth_hint(&self) -> f64;
    /// The prismatic shape, when there is one (jump length formulas).
    fn shape(&self) -> Option<&Shape> {
        None
    }
}

/// Prismatic channel shapes. Side slopes z are horizontal per vertical.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    Rectangular { b: f64 },
    /// Unequal side slopes allowed (zl left, zr right).
    Trapezoidal { b: f64, zl: f64, zr: f64 },
    Triangular { zl: f64, zr: f64 },
    /// Circular conduit flowing partly full.
    Circular { d: f64 },
    /// y = x² / (4·focal). See [`Shape::parabolic_from_top_width`].
    Parabolic { focal: f64 },
    /// Semicircular bottom of diameter `d` with vertical walls (open).
    UShaped { d: f64 },
}

impl Shape {
    pub fn trapezoidal(b: f64, z: f64) -> Shape {
        Shape::Trapezoidal { b, zl: z, zr: z }
    }
    pub fn triangular(z: f64) -> Shape {
        Shape::Triangular { zl: z, zr: z }
    }
    /// The parabola whose top width is `t` at depth `y_ref`.
    pub fn parabolic_from_top_width(t: f64, y_ref: f64) -> Shape {
        Shape::Parabolic { focal: t * t / (16.0 * y_ref) }
    }

    pub fn validate(&self) -> HydResult<()> {
        let ok = |v: f64| v.is_finite() && v >= 0.0;
        let pos = |v: f64| v.is_finite() && v > 0.0;
        let good = match *self {
            Shape::Rectangular { b } => pos(b),
            Shape::Trapezoidal { b, zl, zr } => ok(b) && ok(zl) && ok(zr) && (b > 0.0 || zl + zr > 0.0),
            Shape::Triangular { zl, zr } => ok(zl) && ok(zr) && zl + zr > 0.0,
            Shape::Circular { d } | Shape::UShaped { d } => pos(d),
            Shape::Parabolic { focal } => pos(focal),
        };
        if good {
            Ok(())
        } else {
            invalid(format!("bad section dimensions {self:?}"))
        }
    }

    /// (area, wetted perimeter, top width, first moment of area about the
    /// water surface) at depth `y`. A circle above its crown is full.
    pub fn geometry(&self, y: f64) -> (f64, f64, f64, f64) {
        let y = y.max(0.0);
        match *self {
            Shape::Rectangular { b } => (b * y, b + 2.0 * y, b, b * y * y / 2.0),
            Shape::Trapezoidal { b, zl, zr } => trapezoid(b, zl, zr, y),
            Shape::Triangular { zl, zr } => trapezoid(0.0, zl, zr, y),
            Shape::Circular { d } => circle(d, y.min(d)),
            Shape::Parabolic { focal } => {
                if y == 0.0 {
                    return (0.0, 0.0, 0.0, 0.0);
                }
                let t = 4.0 * (focal * y).sqrt();
                let a = 2.0 / 3.0 * t * y;
                let u = 4.0 * y / t;
                let s = (1.0 + u * u).sqrt();
                let p = t / 2.0 * (s + u.asinh() / u);
                (a, p, t, a * 0.4 * y)
            }
            Shape::UShaped { d } => {
                let r = d / 2.0;
                if y <= r {
                    circle(d, y)
                } else {
                    let h = y - r;
                    let a_semi = PI * r * r / 2.0;
                    let a = a_semi + d * h;
                    let p = PI * r + 2.0 * h;
                    let m = a_semi * (h + 4.0 * r / (3.0 * PI)) + d * h * h / 2.0;
                    (a, p, d, m)
                }
            }
        }
    }

    pub fn max_depth(&self) -> Option<f64> {
        match *self {
            Shape::Circular { d } => Some(d),
            _ => None,
        }
    }

    pub fn depth_hint(&self) -> f64 {
        match *self {
            Shape::Rectangular { b } => b,
            Shape::Trapezoidal { b, .. } => b.max(1.0),
            Shape::Triangular { .. } => 1.0,
            Shape::Circular { d } | Shape::UShaped { d } => d,
            Shape::Parabolic { focal } => focal.max(0.1),
        }
    }
}

fn trapezoid(b: f64, zl: f64, zr: f64, y: f64) -> (f64, f64, f64, f64) {
    let a = b * y + (zl + zr) * y * y / 2.0;
    let p = b + y * ((1.0 + zl * zl).sqrt() + (1.0 + zr * zr).sqrt());
    let t = b + (zl + zr) * y;
    let m = b * y * y / 2.0 + (zl + zr) * y * y * y / 6.0;
    (a, p, t, m)
}

/// Circular segment of depth `y` (0..=d) in a circle of diameter `d`.
fn circle(d: f64, y: f64) -> (f64, f64, f64, f64) {
    if y <= 0.0 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let r = d / 2.0;
    let theta = 2.0 * (1.0 - 2.0 * y / d).clamp(-1.0, 1.0).acos();
    let tms = if theta < 1e-3 {
        theta.powi(3) / 6.0 - theta.powi(5) / 120.0
    } else {
        theta - theta.sin()
    };
    let a = d * d * tms / 8.0;
    let p = d * theta / 2.0;
    let s2 = (theta / 2.0).sin();
    let t = d * s2;
    // Centroid of the segment lies 4 r sin³(θ/2) / (3(θ − sin θ)) below
    // the centre, which is r above the invert.
    let dbar = 4.0 * r * s2.powi(3) / (3.0 * tms);
    let ybar = y - r + dbar;
    (a, p, t, a * ybar)
}

/// Fill the derived fields from (A, P, T, first moment) and conveyance.
fn finish(depth: f64, a: f64, p: f64, t: f64, m: f64, k: f64, alpha: f64) -> HydProps {
    HydProps {
        depth,
        area: a,
        wetted_perimeter: p,
        top_width: t,
        hydraulic_radius: if p > 0.0 { a / p } else { 0.0 },
        hydraulic_depth: if t > 1e-12 { a / t } else if a > 0.0 { f64::INFINITY } else { 0.0 },
        centroid_depth: if a > 0.0 { m / a } else { 0.0 },
        conveyance: k,
        alpha,
        ..Default::default()
    }
}

fn manning_k(u: &Units, n: f64, a: f64, p: f64) -> f64 {
    if a <= 0.0 || p <= 0.0 {
        0.0
    } else {
        u.kn / n * a * (a / p).powf(2.0 / 3.0)
    }
}

/// A prismatic section: a shape, one Manning n and a fixed α (1 unless the
/// caller knows better, as in Chow's examples with α = 1.10).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PrismaticSection {
    pub shape: Shape,
    pub n: f64,
    pub alpha: f64,
}

impl PrismaticSection {
    pub fn new(shape: Shape, n: f64) -> HydResult<Self> {
        shape.validate()?;
        if !(n.is_finite() && n > 0.0) {
            return invalid("Manning n must be positive");
        }
        Ok(PrismaticSection { shape, n, alpha: 1.0 })
    }
    pub fn with_alpha(mut self, alpha: f64) -> Self {
        self.alpha = alpha;
        self
    }
}

impl FlowSection for PrismaticSection {
    fn props(&self, y: f64, u: &Units) -> HydProps {
        let (a, p, t, m) = self.shape.geometry(y);
        let k = manning_k(u, self.n, a, p);
        let mut h = finish(y.max(0.0), a, p, t, m, k, self.alpha);
        h.channel = SubArea { area: a, perimeter: p, top_width: t, conveyance: k };
        h
    }
    fn max_depth(&self) -> Option<f64> {
        self.shape.max_depth()
    }
    fn depth_hint(&self) -> f64 {
        self.shape.depth_hint()
    }
    fn shape(&self) -> Option<&Shape> {
        Some(&self.shape)
    }
}

/// Which part of an irregular section a conveyance element lies in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    LeftOverbank,
    Channel,
    RightOverbank,
}

#[derive(Debug, Clone, PartialEq)]
struct Element {
    xa: f64,
    xb: f64,
    n: f64,
    zone: Zone,
}

/// A natural cross section (HEC-RAS style).
#[derive(Debug, Clone, PartialEq)]
pub struct IrregularSection {
    /// (station, elevation), stations non-decreasing (equal stations make
    /// a vertical wall).
    points: Vec<(f64, f64)>,
    left_bank: f64,
    right_bank: f64,
    /// (start station, n): each n applies from its station to the next.
    n_values: Vec<(f64, f64)>,
    elements: Vec<Element>,
    /// The channel holds several n values and a side steeper than 5H:1V:
    /// it is one element with a composite n (HEC-RAS eq. 2-6).
    composite_channel: bool,
    invert: f64,
    /// Ineffective flow areas, left and right (HEC-RAS normal,
    /// non-permanent ones): everything beyond the station carries no flow
    /// and holds no active area until the water rises above the elevation.
    ineffective: [Option<Limit>; 2],
    /// Levees, left and right: no water beyond the station until the
    /// water rises above the levee's elevation. Where the levee stands
    /// above the ground, its face is a vertical wall (wetted perimeter).
    levees: [Option<Limit>; 2],
}

/// A station and an elevation: an ineffective flow area's or a levee's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limit {
    pub station: f64,
    pub elevation: f64,
}

impl IrregularSection {
    /// The same section with ineffective flow areas and levees, each
    /// `[left, right]`. A left limit cuts off what lies left of its
    /// station, a right one what lies right of it.
    pub fn with_limits(mut self, ineffective: [Option<Limit>; 2], levees: [Option<Limit>; 2]) -> HydResult<Self> {
        let (x0, x1) = (self.points[0].0, self.points[self.points.len() - 1].0);
        for l in ineffective.iter().chain(&levees).flatten() {
            if !(l.station.is_finite() && l.elevation.is_finite()) {
                return invalid("ineffective area or levee is not finite");
            }
            if l.station < x0 - 1e-9 || l.station > x1 + 1e-9 {
                return invalid("ineffective area or levee station lies outside the section");
            }
        }
        for pair in [&ineffective, &levees] {
            if let [Some(l), Some(r)] = pair {
                if l.station >= r.station {
                    return invalid("the left ineffective area or levee must lie left of the right one");
                }
            }
        }
        self.ineffective = ineffective;
        self.levees = levees;
        Ok(self)
    }

    /// `[left, right]` ineffective flow areas.
    pub fn ineffective(&self) -> [Option<Limit>; 2] {
        self.ineffective
    }
    /// `[left, right]` levees.
    pub fn levees(&self) -> [Option<Limit>; 2] {
        self.levees
    }

    /// Ground elevation at station `x` (the higher one on a vertical wall).
    pub fn ground_at(&self, x: f64) -> f64 {
        let pts = &self.points;
        let mut best: Option<f64> = None;
        for w in pts.windows(2) {
            let ((xa, ya), (xb, yb)) = (w[0], w[1]);
            if x < xa - 1e-12 || x > xb + 1e-12 {
                continue;
            }
            let z = if xb - xa <= 1e-12 { ya.max(yb) } else { ya + (yb - ya) * (x - xa) / (xb - xa) };
            best = Some(best.map_or(z, |b: f64| b.max(z)));
        }
        best.unwrap_or(if x < pts[0].0 { pts[0].1 } else { pts[pts.len() - 1].1 })
    }

    /// The stations between which water at `ws` is active, and the levee
    /// walls wetted: (lo, hi, left wall height, right wall height).
    fn active_window(&self, ws: f64) -> (f64, f64, f64, f64) {
        let (mut lo, mut hi) = (self.points[0].0, self.points[self.points.len() - 1].0);
        let (mut wl, mut wr) = (0.0, 0.0);
        if let Some(l) = self.levees[0].filter(|l| ws <= l.elevation) {
            if l.station > lo {
                lo = l.station;
                wl = (ws.min(l.elevation) - self.ground_at(l.station)).max(0.0);
            }
        }
        if let Some(r) = self.levees[1].filter(|r| ws <= r.elevation) {
            if r.station < hi {
                hi = r.station;
                wr = (ws.min(r.elevation) - self.ground_at(r.station)).max(0.0);
            }
        }
        if let Some(l) = self.ineffective[0].filter(|l| ws <= l.elevation) {
            if l.station > lo {
                lo = l.station;
                wl = 0.0;
            }
        }
        if let Some(r) = self.ineffective[1].filter(|r| ws <= r.elevation) {
            if r.station < hi {
                hi = r.station;
                wr = 0.0;
            }
        }
        if hi < lo {
            hi = lo;
        }
        (lo, hi, wl, wr)
    }
    /// LOB / channel / ROB n values (the usual HEC-RAS entry).
    pub fn new(
        points: Vec<(f64, f64)>,
        left_bank: f64,
        right_bank: f64,
        n_lob: f64,
        n_channel: f64,
        n_rob: f64,
    ) -> HydResult<Self> {
        let x0 = points.first().map(|p| p.0).unwrap_or(0.0);
        let n = vec![(x0, n_lob), (left_bank, n_channel), (right_bank, n_rob)];
        Self::with_n_values(points, left_bank, right_bank, n)
    }

    /// Horizontal variation of n: `n_values` are (start station, n),
    /// sorted; the first applies from the left end whatever its station.
    pub fn with_n_values(
        points: Vec<(f64, f64)>,
        left_bank: f64,
        right_bank: f64,
        n_values: Vec<(f64, f64)>,
    ) -> HydResult<Self> {
        if points.len() < 2 {
            return invalid("a cross section needs at least two points");
        }
        if points.iter().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
            return invalid("cross section point is not finite");
        }
        if points.windows(2).any(|w| w[1].0 < w[0].0) {
            return invalid("cross section stations must not decrease");
        }
        let (x0, x1) = (points[0].0, points[points.len() - 1].0);
        if x1 <= x0 {
            return invalid("cross section has no width");
        }
        if !(left_bank <= right_bank && left_bank >= x0 && right_bank <= x1) {
            return invalid("bank stations must lie inside the section, left before right");
        }
        if n_values.is_empty() || n_values.iter().any(|v| !(v.1.is_finite() && v.1 > 0.0)) {
            return invalid("Manning n values must be positive");
        }
        if n_values.windows(2).any(|w| w[1].0 < w[0].0) {
            return invalid("n value stations must not decrease");
        }
        let n_at = |x: f64| {
            let mut n = n_values[0].1;
            for v in &n_values {
                if v.0 <= x {
                    n = v.1;
                }
            }
            n
        };
        let mut breaks: Vec<f64> = vec![x0, x1, left_bank, right_bank];
        breaks.extend(n_values.iter().map(|v| v.0).filter(|&s| s > x0 && s < x1));
        breaks.sort_by(|a, b| a.total_cmp(b));
        breaks.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        let mut elements = Vec::new();
        for w in breaks.windows(2) {
            let (xa, xb) = (w[0], w[1]);
            let mid = (xa + xb) / 2.0;
            let zone = if xb <= left_bank + 1e-9 {
                Zone::LeftOverbank
            } else if xa >= right_bank - 1e-9 {
                Zone::RightOverbank
            } else {
                Zone::Channel
            };
            elements.push(Element { xa, xb, n: n_at(mid), zone });
        }
        let ch: Vec<&Element> = elements.iter().filter(|e| e.zone == Zone::Channel).collect();
        let several_n = ch.windows(2).any(|w| (w[0].n - w[1].n).abs() > 1e-12);
        let steep = points.windows(2).any(|w| {
            let (a, b) = (w[0], w[1]);
            let inside = a.0 >= left_bank - 1e-9 && b.0 <= right_bank + 1e-9;
            let dx = b.0 - a.0;
            inside && (dx <= 0.0 || (b.1 - a.1).abs() / dx > 0.2)
        });
        let invert = points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
        Ok(IrregularSection {
            points,
            left_bank,
            right_bank,
            n_values,
            elements,
            composite_channel: several_n && steep,
            invert,
            ineffective: [None, None],
            levees: [None, None],
        })
    }

    pub fn points(&self) -> &[(f64, f64)] {
        &self.points
    }
    pub fn banks(&self) -> (f64, f64) {
        (self.left_bank, self.right_bank)
    }
    pub fn n_values(&self) -> &[(f64, f64)] {
        &self.n_values
    }
    /// Highest of the two end points: above it the ends are extended.
    pub fn top(&self) -> f64 {
        self.points[0].1.max(self.points[self.points.len() - 1].1)
    }

    /// Properties for water surface elevation `ws`.
    pub fn props_at_ws(&self, ws: f64, u: &Units) -> HydProps {
        let pts = &self.points;
        let last = self.elements.len() - 1;
        // Ineffective areas and levees narrow the active flow width.
        let (wlo, whi, wall_l, wall_r) = self.active_window(ws);
        let (x_first, x_last) = (pts[0].0, pts[pts.len() - 1].0);
        // (A, P, T, first moment) per element.
        let mut geo = vec![[0.0f64; 4]; self.elements.len()];
        for (ei, e) in self.elements.iter().enumerate() {
            let g = &mut geo[ei];
            for w in pts.windows(2) {
                let ((xa, ya), (xb, yb)) = (w[0], w[1]);
                if xb - xa <= 0.0 {
                    // A rising wall faces the element on its left, a
                    // falling one the element on its right.
                    let x = xa;
                    if x < wlo - 1e-9 || x > whi + 1e-9 {
                        continue;
                    }
                    let mine = if yb > ya {
                        (x > e.xa && x <= e.xb) || (ei == 0 && x <= e.xa)
                    } else {
                        (x >= e.xa && x < e.xb) || (ei == last && x >= e.xb)
                    };
                    if mine {
                        let lo = ya.min(yb);
                        let hi = ya.max(yb).min(ws);
                        g[1] += (hi - lo).max(0.0);
                    }
                    continue;
                }
                let s0 = xa.max(e.xa).max(wlo);
                let s1 = xb.min(e.xb).min(whi);
                if s1 - s0 <= 0.0 {
                    continue;
                }
                let at = |x: f64| ya + (yb - ya) * (x - xa) / (xb - xa);
                wet_piece(s0, at(s0), s1, at(s1), ws, g);
            }
        }
        // A levee's face standing above the ground.
        if wall_l > 0.0 {
            let ei = self.elements.iter().position(|e| e.xb > wlo + 1e-9).unwrap_or(last);
            geo[ei][1] += wall_l;
        }
        if wall_r > 0.0 {
            let ei = self.elements.iter().rposition(|e| e.xa < whi - 1e-9).unwrap_or(0);
            geo[ei][1] += wall_r;
        }
        let mut extended = false;
        let (first, lastp) = (pts[0].1, pts[pts.len() - 1].1);
        if ws > first && wlo <= x_first + 1e-9 {
            geo[0][1] += ws - first;
            extended = true;
        }
        if ws > lastp && whi >= x_last - 1e-9 {
            geo[last][1] += ws - lastp;
            extended = true;
        }

        let mut subs = [SubArea::default(); 3];
        let zi = |z: Zone| match z {
            Zone::LeftOverbank => 0,
            Zone::Channel => 1,
            Zone::RightOverbank => 2,
        };
        // Conveyance elements as (K, A).
        let mut ka: Vec<(f64, f64)> = Vec::new();
        let (mut ch_p_n15, mut ch_a, mut ch_p) = (0.0, 0.0, 0.0);
        let (mut a_tot, mut p_tot, mut t_tot, mut m_tot) = (0.0, 0.0, 0.0, 0.0);
        for (e, g) in self.elements.iter().zip(&geo) {
            let s = &mut subs[zi(e.zone)];
            s.area += g[0];
            s.perimeter += g[1];
            s.top_width += g[2];
            a_tot += g[0];
            p_tot += g[1];
            t_tot += g[2];
            m_tot += g[3];
            if e.zone == Zone::Channel && self.composite_channel {
                ch_p_n15 += g[1] * e.n.powf(1.5);
                ch_a += g[0];
                ch_p += g[1];
            } else {
                let k = manning_k(u, e.n, g[0], g[1]);
                s.conveyance += k;
                if k > 0.0 {
                    ka.push((k, g[0]));
                }
            }
        }
        if self.composite_channel && ch_p > 0.0 {
            let nc = (ch_p_n15 / ch_p).powf(2.0 / 3.0);
            let k = manning_k(u, nc, ch_a, ch_p);
            subs[1].conveyance += k;
            if k > 0.0 {
                ka.push((k, ch_a));
            }
        }
        let k_tot: f64 = ka.iter().map(|v| v.0).sum();
        let alpha = if k_tot > 0.0 {
            let s: f64 = ka.iter().map(|&(k, a)| k * k * k / (a * a)).sum();
            s * a_tot * a_tot / (k_tot * k_tot * k_tot)
        } else {
            1.0
        };
        let mut h = finish((ws - self.invert).max(0.0), a_tot, p_tot, t_tot, m_tot, k_tot, alpha);
        h.lob = subs[0];
        h.channel = subs[1];
        h.rob = subs[2];
        h.extended = extended;
        h
    }
}

/// Add the wet part of the ground piece (x0, g0)-(x1, g1) under `ws`.
fn wet_piece(x0: f64, g0: f64, x1: f64, g1: f64, ws: f64, acc: &mut [f64; 4]) {
    let (d0, d1) = (ws - g0, ws - g1);
    let w = x1 - x0;
    if d0 <= 0.0 && d1 <= 0.0 {
        return;
    }
    if d0 >= 0.0 && d1 >= 0.0 {
        acc[0] += w * (d0 + d1) / 2.0;
        acc[1] += w.hypot(g1 - g0);
        acc[2] += w;
        acc[3] += w * (d0 * d0 + d0 * d1 + d1 * d1) / 6.0;
        return;
    }
    let d = d0.max(d1);
    let wp = w * d / (d0 - d1).abs();
    acc[0] += wp * d / 2.0;
    acc[1] += wp.hypot(d);
    acc[2] += wp;
    acc[3] += wp * d * d / 6.0;
}

impl FlowSection for IrregularSection {
    fn props(&self, y: f64, u: &Units) -> HydProps {
        self.props_at_ws(self.invert + y.max(0.0), u)
    }
    fn invert(&self) -> f64 {
        self.invert
    }
    fn depth_hint(&self) -> f64 {
        (self.top() - self.invert).max(0.1)
    }
}

/// Either kind of section, owned (cross-section lists for the steady
/// solver hold these).
#[derive(Debug, Clone, PartialEq)]
pub enum Section {
    Prismatic(PrismaticSection),
    Irregular(IrregularSection),
}

impl FlowSection for Section {
    fn props(&self, y: f64, u: &Units) -> HydProps {
        match self {
            Section::Prismatic(s) => s.props(y, u),
            Section::Irregular(s) => s.props(y, u),
        }
    }
    fn invert(&self) -> f64 {
        match self {
            Section::Prismatic(s) => s.invert(),
            Section::Irregular(s) => s.invert(),
        }
    }
    fn max_depth(&self) -> Option<f64> {
        match self {
            Section::Prismatic(s) => s.max_depth(),
            Section::Irregular(s) => s.max_depth(),
        }
    }
    fn depth_hint(&self) -> f64 {
        match self {
            Section::Prismatic(s) => s.depth_hint(),
            Section::Irregular(s) => s.depth_hint(),
        }
    }
    fn shape(&self) -> Option<&Shape> {
        match self {
            Section::Prismatic(s) => Some(&s.shape),
            Section::Irregular(_) => None,
        }
    }
}
