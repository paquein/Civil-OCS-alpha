// SPDX-License-Identifier: LGPL-2.1-or-later
//! Spiral alignment element: clothoid, and LandXML's bloss, cosine, sine and
//! biquadratic transitions.
//! Ported from Road `freecad/road/geometry/alignment/spiral.py` (© Hakan Seven).
//!
//! Road accepts the other `spiType`s but computes them all as clothoids.
//! Here each follows its own curvature law k(t) = f(t)/R (t = s/L, from the
//! flat end): bloss 3t² − 2t³, cosine (1 − cos πt)/2, sine
//! t − sin(2πt)/2π, biquadratic 2t² then 1 − 2(1 − t)². The heading is the
//! closed-form integral; positions are integrated numerically. All of them
//! turn through L/2R like the clothoid. They are supported as entry and exit
//! spirals (one radius infinite); compound ones are clothoids only.
//!
//! Three kinds, by their radii: entry (∞ → R), exit (R → ∞) and compound
//! (R1 → R2, both finite). As in Road, a spiral whose radius grows along it
//! ("reversed": exit spirals, and compound spirals that open up) is computed
//! from its end point backwards.
//!
//! Differences from Road (see SPEC, Slice 3 notes):
//! - A compound spiral turns through L/2·(1/R1 + 1/R2); Road uses the
//!   difference of the curvatures.
//! - `totalX`, `totalY`, `tanLong`, `tanShort` and `chord` are measured on the
//!   spiral; Road fills them from the global coordinates of the end point.
//! - Projection returns the distance from the start for exit spirals (Road
//!   returns it from the end) and `None` beyond the ends, like lines and curves.

use std::f64::consts::{FRAC_PI_2, PI};

use super::data::{Rotation, SpiralData};
use super::fresnel::fresnel;
use super::{Side, OVERRUN_TOLERANCE};
use crate::{err, Point, Result};

/// The curvature law of a spiral (LandXML `spiType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpiralKind {
    Clothoid,
    Bloss,
    Cosine,
    Sine,
    Biquadratic,
}

impl SpiralKind {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "clothoid" => Self::Clothoid,
            "bloss" => Self::Bloss,
            "cosine" => Self::Cosine,
            "sine" | "sinusoid" => Self::Sine,
            "biquadratic" => Self::Biquadratic,
            _ => return None,
        })
    }

    /// ∫₀ᵗ f, where the curvature is f(t)/R at t = s/L from the flat end.
    pub fn turn(self, t: f64) -> f64 {
        match self {
            Self::Clothoid => t * t / 2.0,
            Self::Bloss => t.powi(3) - t.powi(4) / 2.0,
            Self::Cosine => t / 2.0 - (PI * t).sin() / (2.0 * PI),
            Self::Sine => t * t / 2.0 + ((2.0 * PI * t).cos() - 1.0) / (4.0 * PI * PI),
            Self::Biquadratic if t <= 0.5 => 2.0 * t.powi(3) / 3.0,
            Self::Biquadratic => 1.0 / 12.0 + (t - 0.5) + 2.0 / 3.0 * ((1.0 - t).powi(3) - 0.125),
        }
    }

    /// f(t): curvature at t as a fraction of 1/R.
    pub fn curvature(self, t: f64) -> f64 {
        match self {
            Self::Clothoid => t,
            Self::Bloss => 3.0 * t * t - 2.0 * t.powi(3),
            Self::Cosine => (1.0 - (PI * t).cos()) / 2.0,
            Self::Sine => t - (2.0 * PI * t).sin() / (2.0 * PI),
            Self::Biquadratic if t <= 0.5 => 2.0 * t * t,
            Self::Biquadratic => 1.0 - 2.0 * (1.0 - t).powi(2),
        }
    }
}

/// x and y of ∫₀ˡ (cos φ, sin φ) for a heading φ(u), by Gauss–Legendre on
/// panels of at most 2 m (exact to well under a micrometre for road spirals).
pub fn integrate_heading(l: f64, phi: impl Fn(f64) -> f64) -> (f64, f64) {
    const X: [f64; 5] = [-0.906_179_845_938_664, -0.538_469_310_105_683, 0.0, 0.538_469_310_105_683, 0.906_179_845_938_664];
    const W: [f64; 5] = [0.236_926_885_056_189, 0.478_628_670_499_366, 0.568_888_888_888_889, 0.478_628_670_499_366, 0.236_926_885_056_189];
    if l <= 0.0 {
        return (0.0, 0.0);
    }
    let n = (l / 2.0).ceil().max(4.0).min(super::MAX_STROKE_PIECES) as usize;
    let h = l / n as f64;
    let (mut x, mut y) = (0.0, 0.0);
    for k in 0..n {
        let mid = (k as f64 + 0.5) * h;
        for (xi, wi) in X.iter().zip(W) {
            let a = phi(mid + xi * h / 2.0);
            x += wi * a.cos() * h / 2.0;
            y += wi * a.sin() * h / 2.0;
        }
    }
    (x, y)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Spiral {
    pub name: Option<String>,
    pub desc: Option<String>,
    /// Displayed start station. Filled in by the alignment when not given.
    pub sta_start: f64,
    pub spi_type: String,
    pub kind: SpiralKind,
    pub rotation: Rotation,
    pub start: Point,
    pub pi: Point,
    pub end: Point,
    pub length: f64,
    pub radius_start: f64,
    pub radius_end: f64,
    /// Clothoid parameter A (A² = R·L for entry and exit spirals).
    pub constant: f64,
    /// Total turning angle, positive.
    pub theta: f64,
    pub dir_start: f64,
    pub dir_end: f64,
    /// End of the sharp side in the frame of the flat side's tangent.
    pub total_x: f64,
    pub total_y: f64,
    pub tan_long: f64,
    pub tan_short: f64,
    pub chord: f64,
}

impl Spiral {
    pub(super) fn new(d: &SpiralData) -> Result<Self> {
        let spi_type = d.spi_type.clone().unwrap_or_else(|| "clothoid".into());
        let Some(kind) = SpiralKind::parse(&spi_type) else {
            return err(format!("spiral type '{spi_type}' is not supported (clothoid, bloss, cosine, sine, biquadratic)"));
        };
        if kind != SpiralKind::Clothoid && d.radius_start.is_finite() && d.radius_end.is_finite() {
            return err(format!("a compound {spi_type} spiral is not supported (only clothoids join two radii)"));
        }
        // A hand-edited file can carry anything; a non-finite point or
        // length would make every point along the spiral NaN.
        for (what, q) in [("Start", d.start), ("PI", d.pi), ("End", d.end)] {
            if !(q.n.is_finite() && q.e.is_finite()) {
                return err(format!("Spiral {what} coordinates must be finite numbers"));
            }
        }
        if !d.length.is_finite() || d.length <= 0.0 {
            return err("Spiral length must be a finite number above 0");
        }
        let (r1, r2) = (d.radius_start, d.radius_end);
        if !(r1 > 0.0 && r2 > 0.0) || (r1.is_infinite() && r2.is_infinite()) || r1 == r2 {
            return err(format!("Spiral radii {r1} → {r2} don't make a spiral"));
        }
        let constant = d.constant.unwrap_or_else(|| {
            if r1.is_infinite() {
                (r2 * d.length).sqrt()
            } else if r2.is_infinite() {
                (r1 * d.length).sqrt()
            } else {
                (r1 * r2 * d.length / (r1 - r2).abs()).sqrt()
            }
        });
        let theta = d.theta.unwrap_or_else(|| {
            if r1.is_infinite() {
                d.length / (2.0 * r2)
            } else if r2.is_infinite() {
                d.length / (2.0 * r1)
            } else {
                d.length / 2.0 * (1.0 / r1 + 1.0 / r2)
            }
        });
        // A stored constant or turn of zero or NaN cannot describe a
        // clothoid, and would make the Fresnel points or the end direction
        // NaN.
        if !(constant.is_finite() && constant > 0.0) {
            return err(format!("Spiral constant {constant} must be a finite number above 0"));
        }
        if !theta.is_finite() {
            return err(format!("Spiral turn {theta} is not a finite number"));
        }
        if d.start.distance(d.pi) == 0.0 {
            return err("Start and PI cannot be identical");
        }
        // From Start→PI, never from `SpiralData::dir_start/dir_end`: LandXML
        // files disagree on that attribute's convention (bug #972), and the
        // start, the PI and the turn fix both tangents.
        let dir_start = d.start.angle_to(d.pi);
        let sign = match d.rot {
            Rotation::Cw => 1.0,
            Rotation::Ccw => -1.0,
        };
        let dir_end = dir_start + theta * sign;
        let mut s = Self {
            name: d.name.clone(),
            desc: d.desc.clone(),
            sta_start: d.sta_start.unwrap_or(f64::NAN),
            spi_type,
            kind,
            rotation: d.rot,
            start: d.start,
            pi: d.pi,
            end: d.end,
            length: d.length,
            radius_start: r1,
            radius_end: r2,
            constant,
            theta,
            dir_start,
            dir_end,
            total_x: 0.0,
            total_y: 0.0,
            tan_long: 0.0,
            tan_short: 0.0,
            chord: 0.0,
        };

        // Measured from the flat end (large radius) towards the sharp end.
        let (flat, flat_dir, sharp) = if s.is_reversed() {
            (s.end, s.dir_end + PI, s.start)
        } else {
            (s.start, s.dir_start, s.end_point_computed())
        };
        let (dn, de) = (sharp.n - flat.n, sharp.e - flat.e);
        let (c, si) = (flat_dir.cos(), flat_dir.sin());
        s.total_x = d.total_x.unwrap_or(dn * c + de * si);
        s.total_y = d.total_y.unwrap_or((-dn * si + de * c).abs());
        // Tangent lengths to the spiral's own PI (where its end tangents meet).
        let (long, short) = if theta.sin().abs() > 1e-12 {
            let short = s.total_y / theta.sin();
            (s.total_x - s.total_y / theta.tan(), short)
        } else {
            (s.total_x, 0.0)
        };
        s.tan_long = d.tan_long.unwrap_or(long);
        s.tan_short = d.tan_short.unwrap_or(short);
        s.chord = d.chord.unwrap_or(flat.distance(sharp));
        Ok(s)
    }

    /// Radius grows along the spiral: computed from the end backwards.
    fn is_reversed(&self) -> bool {
        self.radius_end > self.radius_start
    }

    fn is_compound(&self) -> bool {
        self.radius_start.is_finite() && self.radius_end.is_finite()
    }

    /// +1 when the frame angle grows along the spiral (`Cw`), -1 otherwise.
    fn rot_sign(&self) -> f64 {
        match self.rotation {
            Rotation::Cw => 1.0,
            Rotation::Ccw => -1.0,
        }
    }

    /// Side the local curve bends to: flipped when walking a reversed spiral backwards.
    fn local_sign(&self) -> f64 {
        if self.is_reversed() { -self.rot_sign() } else { self.rot_sign() }
    }

    /// Point at distance `l` from the origin of a clothoid with parameter A,
    /// bending to `sign`.
    fn clothoid_point(&self, l: f64) -> (f64, f64) {
        let a = self.constant * PI.sqrt();
        let (s, c) = fresnel(l / a);
        (a * c, a * s * self.local_sign())
    }

    /// Compound spiral: the piece of the clothoid between curvatures 1/R1 and
    /// 1/R2, moved to start at the origin heading along x.
    fn compound_parts(&self) -> (f64, f64) {
        let (r1, r2) = if self.is_reversed() {
            (self.radius_end, self.radius_start)
        } else {
            (self.radius_start, self.radius_end)
        };
        let a2 = self.constant * self.constant;
        (a2 / r1, a2 / r2)
    }

    /// Radius at the sharp end of a simple (entry or exit) spiral.
    fn sharp_radius(&self) -> f64 {
        self.radius_start.min(self.radius_end)
    }

    /// Local point at `l` from the computation origin (start, or end when reversed).
    fn local_point(&self, l: f64) -> (f64, f64) {
        if self.kind != SpiralKind::Clothoid {
            return integrate_heading(l, |u| self.local_heading(u));
        }
        if !self.is_compound() {
            return self.clothoid_point(l);
        }
        let (s1, s2) = self.compound_parts();
        let s = s1 + l / self.length * (s2 - s1);
        let (x2, y2) = self.clothoid_point(s);
        let (x1, y1) = self.clothoid_point(s1);
        let (dx, dy) = (x2 - x1, y2 - y1);
        let phi = self.local_sign() * s1 * s1 / (2.0 * self.constant * self.constant);
        let (c, si) = (phi.cos(), phi.sin());
        (dx * c + dy * si, -dx * si + dy * c)
    }

    /// Local heading at `l` from the computation origin.
    fn local_heading(&self, l: f64) -> f64 {
        if self.kind != SpiralKind::Clothoid {
            return self.local_sign() * self.length / self.sharp_radius() * self.kind.turn(l / self.length);
        }
        let a2 = self.constant * self.constant;
        if !self.is_compound() {
            return self.local_sign() * l * l / (2.0 * a2);
        }
        let (s1, s2) = self.compound_parts();
        let s = s1 + l / self.length * (s2 - s1);
        self.local_sign() * (s * s - s1 * s1) / (2.0 * a2)
    }

    /// Computation origin and heading.
    fn frame(&self) -> (Point, f64) {
        if self.is_reversed() {
            (self.end, self.dir_end + PI)
        } else {
            (self.start, self.dir_start)
        }
    }

    fn to_global(&self, (xl, yl): (f64, f64)) -> Point {
        let (o, a) = self.frame();
        let (c, s) = (a.cos(), a.sin());
        Point::new(o.n + xl * c - yl * s, o.e + xl * s + yl * c)
    }

    fn local_distance(&self, s: f64) -> f64 {
        if self.is_reversed() { self.length - s } else { s }
    }

    /// End point as the spiral computes it (Road takes the stored one for
    /// reversed spirals, which are computed from it).
    fn end_point_computed(&self) -> Point {
        if self.is_reversed() {
            self.end
        } else {
            self.to_global(self.local_point(self.length))
        }
    }

    /// Point at distance `s` from the start. Overruns up to 1 mm snap to the end.
    pub fn point_at(&self, s: f64) -> Result<Point> {
        if s > self.length {
            if s - self.length <= OVERRUN_TOLERANCE {
                return Ok(self.end);
            }
            return err(format!(
                "Distance {s:.6} exceeds spiral length {:.6} by {:.6}m",
                self.length,
                s - self.length
            ));
        }
        Ok(self.to_global(self.local_point(self.local_distance(s))))
    }

    /// Distances along the spiral for a polyline whose chords stay within
    /// `sagitta` metres of it: from 0 up to, but not including, the end
    /// (the next element starts there). Steps are at most 5 m long and no
    /// fewer than 8 chords are used, as the drawing's spiral polyline does.
    pub fn stroke_stations(&self, sagitta: f64) -> Vec<f64> {
        let r = self.radius_start.min(self.radius_end);
        let step = (8.0 * sagitta * r).sqrt().min(5.0);
        let n = (self.length / step).ceil().max(8.0).min(super::MAX_STROKE_PIECES) as usize;
        (0..n).map(|i| self.length * i as f64 / n as f64).collect()
    }

    /// Travel direction (frame angle) at `s`.
    pub fn direction_at(&self, s: f64) -> f64 {
        let h = self.local_heading(self.local_distance(s));
        if self.is_reversed() { self.dir_end + h } else { self.dir_start + h }
    }

    pub fn orthogonal(&self, s: f64, side: Side) -> Result<(Point, Point)> {
        let p = self.point_at(s)?;
        let t = self.direction_at(s.min(self.length));
        // Real-world left: the (N, E) frame is mirrored (see `Side`).
        let a = match side {
            Side::Left => t - FRAC_PI_2,
            Side::Right => t + FRAC_PI_2,
        };
        Ok((p, Point::new(a.cos(), a.sin())))
    }

    /// Distance from the start of the foot of the perpendicular from `p`, or
    /// `None` when `p` is beyond either end.
    pub fn project(&self, p: Point) -> Option<f64> {
        let d2 = |s: f64| match self.point_at(s) {
            Ok(q) => (q.n - p.n).powi(2) + (q.e - p.e).powi(2),
            Err(_) => f64::INFINITY,
        };
        // Coarse samples, then golden-section search around the best one.
        const N: usize = 64;
        let step = self.length / N as f64;
        let best = (0..=N).min_by(|&i, &j| d2(i as f64 * step).total_cmp(&d2(j as f64 * step)))?;
        let (mut a, mut b) = ((best as f64 - 1.0).max(0.0) * step, ((best + 1) as f64 * step).min(self.length));
        let g = (5f64.sqrt() - 1.0) / 2.0;
        let (mut x1, mut x2) = (b - g * (b - a), a + g * (b - a));
        let (mut f1, mut f2) = (d2(x1), d2(x2));
        while b - a > 1e-6 {
            if f1 < f2 {
                b = x2;
                (x2, f2) = (x1, f1);
                x1 = b - g * (b - a);
                f1 = d2(x1);
            } else {
                a = x1;
                (x1, f1) = (x2, f2);
                x2 = a + g * (b - a);
                f2 = d2(x2);
            }
        }
        // Distance is flat at its minimum; finish with Newton steps on the
        // component of (p - foot) along the tangent, which is zero at the foot.
        let along = |s: f64| -> Option<f64> {
            let foot = self.point_at(s).ok()?;
            let t = self.direction_at(s);
            Some((p.n - foot.n) * t.cos() + (p.e - foot.e) * t.sin())
        };
        let mut s = (a + b) / 2.0;
        for _ in 0..8 {
            const H: f64 = 1e-4;
            let (lo, hi) = ((s - H).max(0.0), (s + H).min(self.length));
            let slope = (along(hi)? - along(lo)?) / (hi - lo);
            if slope.abs() < 1e-12 {
                break;
            }
            let next = (s - along(s)? / slope).clamp(0.0, self.length);
            let done = (next - s).abs() < 1e-12;
            s = next;
            if done {
                break;
            }
        }
        // At an end, the point must be square to the spiral, not beyond it.
        if along(s)?.abs() > 1e-6 {
            return None;
        }
        Some(s)
    }
}
