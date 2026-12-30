// SPDX-License-Identifier: LGPL-2.1-or-later
//! Circular curve alignment element.
//! Ported from Road `freecad/road/geometry/alignment/curve.py` (© Hakan Seven).
//!
//! In the (N, E) frame a clockwise curve turns the frame angle up, so `Cw`
//! adds the traversed angle and `Ccw` subtracts it, exactly as in Road.

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use super::data::{CurveData, Rotation};
use super::{Side, OVERRUN_TOLERANCE};
use crate::{err, Point, Result};

#[derive(Debug, Clone, PartialEq)]
pub struct Curve {
    pub name: Option<String>,
    pub desc: Option<String>,
    /// Displayed start station. Filled in by the alignment when not given.
    pub sta_start: f64,
    pub rotation: Rotation,
    pub crv_type: String,
    pub start: Point,
    pub center: Point,
    pub end: Point,
    pub radius: f64,
    /// Central angle, always positive.
    pub delta: f64,
    pub length: f64,
    pub dir_start: f64,
    pub dir_end: f64,
    pub chord: f64,
    pub tangent: f64,
    pub mid_ord: f64,
    pub external: f64,
    /// First PI (the only one when `delta` < 180°).
    pub pi: Option<Point>,
    /// One PI below 180°, two (start→mid, mid→end) at or above.
    pub pi_points: Vec<Point>,
}

impl Curve {
    pub(super) fn new(d: &CurveData) -> Result<Self> {
        // A hand-edited file can carry anything; a non-finite point would
        // make every point and station on the curve NaN.
        for (what, q) in [("Start", d.start), ("Center", d.center), ("End", d.end)] {
            if !(q.n.is_finite() && q.e.is_finite()) {
                return err(format!("Curve {what} coordinates must be finite numbers"));
            }
        }
        if let Some(delta) = d.delta {
            if !delta.is_finite() {
                return err(format!("Curve delta {delta} is not a finite number"));
            }
        }
        if let Some(length) = d.length {
            if !length.is_finite() {
                return err(format!("Curve length {length} is not a finite number"));
            }
            if length < 0.0 {
                return err("Curve length must be positive");
            }
        }
        let radius = d.start.distance(d.center);
        if !radius.is_finite() {
            return err("Radius must be a finite number");
        }
        if radius <= 0.0 {
            return err("Radius must be positive");
        }
        let mut c = Self {
            name: d.name.clone(),
            desc: d.desc.clone(),
            sta_start: d.sta_start.unwrap_or(f64::NAN),
            rotation: d.rot,
            crv_type: d.crv_type.clone().unwrap_or_else(|| "arc".into()),
            start: d.start,
            center: d.center,
            end: d.end,
            radius,
            delta: 0.0,
            length: 0.0,
            dir_start: 0.0,
            dir_end: 0.0,
            chord: 0.0,
            tangent: 0.0,
            mid_ord: 0.0,
            external: 0.0,
            pi: d.pi,
            pi_points: Vec::new(),
        };

        // A stored negative delta is a sign slip: Road's computed path
        // normalises to a positive angle, and the rotation says which way.
        c.delta = d.delta.map(f64::abs).unwrap_or_else(|| {
            let mut delta = c.center.angle_to(c.end) - c.start_angle();
            match c.rotation {
                Rotation::Ccw if delta > 0.0 => delta -= TAU,
                Rotation::Cw if delta < 0.0 => delta += TAU,
                _ => {}
            }
            delta.abs()
        });
        c.length = d.length.unwrap_or(c.radius * c.delta);
        // From Start/Center/rot, never from `CurveData::dir_start/dir_end`:
        // LandXML files disagree on that attribute's convention (bug #972),
        // and the point, centre and rotation fix both tangents.
        c.dir_start = c.tangent_dir(c.start_angle());
        c.dir_end = c.dir_start + c.delta * c.sign();

        // Road always recomputes the PIs, and the first one replaces a PI from the file.
        c.pi_points = c.compute_pi_points();
        if let Some(&first) = c.pi_points.first() {
            c.pi = Some(first);
        }

        let half = c.delta / 2.0;
        c.chord = d.chord.unwrap_or(2.0 * c.radius * half.sin());
        c.tangent = d.tangent.unwrap_or(c.radius * half.tan());
        c.mid_ord = d.mid_ord.unwrap_or(c.radius * (1.0 - half.cos()));
        c.external = d.external.unwrap_or(c.radius * (1.0 / half.cos() - 1.0));
        Ok(c)
    }

    /// +1 when the frame angle grows along the curve (`Cw`), -1 otherwise.
    fn sign(&self) -> f64 {
        match self.rotation {
            Rotation::Ccw => -1.0,
            Rotation::Cw => 1.0,
        }
    }

    fn start_angle(&self) -> f64 {
        self.center.angle_to(self.start)
    }

    /// Travel direction at the point whose radial angle is `radial`.
    fn tangent_dir(&self, radial: f64) -> f64 {
        radial + self.sign() * FRAC_PI_2
    }

    fn radial_at(&self, s: f64) -> f64 {
        self.start_angle() + self.sign() * (s / self.radius)
    }

    fn compute_pi_points(&self) -> Vec<Point> {
        let pairs = if self.delta >= PI {
            match self.point_at(self.length / 2.0) {
                Ok(mid) => vec![(self.start, mid), (mid, self.end)],
                Err(_) => vec![],
            }
        } else {
            vec![(self.start, self.end)]
        };
        pairs.into_iter().filter_map(|(a, b)| self.single_pi(a, b)).collect()
    }

    /// Intersection of the tangents at two points on the arc, or `None` if parallel.
    fn single_pi(&self, p1: Point, p2: Point) -> Option<Point> {
        let t1 = self.tangent_dir(self.center.angle_to(p1));
        let t2 = self.tangent_dir(self.center.angle_to(p2));
        let (c1, s1, c2, s2) = (t1.cos(), t1.sin(), t2.cos(), t2.sin());
        let denom = c1 * s2 - s1 * c2;
        if denom.abs() < 1e-10 {
            return None;
        }
        let k = ((p2.n - p1.n) * s2 - (p2.e - p1.e) * c2) / denom;
        Some(Point::new(p1.n + k * c1, p1.e + k * s1))
    }

    /// Point at arc distance `s` from the start. Overruns up to 1 mm snap to the end.
    pub fn point_at(&self, s: f64) -> Result<Point> {
        if s > self.length {
            if s - self.length <= OVERRUN_TOLERANCE {
                return Ok(self.end);
            }
            return err(format!(
                "Distance {s:.6} exceeds curve length {:.6} by {:.6}m",
                self.length,
                s - self.length
            ));
        }
        Ok(self.center.polar(self.radial_at(s), self.radius))
    }

    /// Distances along the curve for a polyline whose chords stay within
    /// `sagitta` metres of it: from 0 up to, but not including, the curve's
    /// end (the next element starts there).
    pub fn stroke_stations(&self, sagitta: f64) -> Vec<f64> {
        // A chord of central angle φ is radius·(1 − cos(φ/2)) off the arc.
        let ratio = (1.0 - sagitta / self.radius).clamp(-1.0, 1.0);
        let phi_max = 2.0 * ratio.acos();
        let n = (self.delta / phi_max.max(1e-12)).ceil().max(1.0).min(super::MAX_STROKE_PIECES) as usize;
        (0..n).map(|i| self.length * i as f64 / n as f64).collect()
    }

    pub fn orthogonal(&self, s: f64, side: Side) -> Result<(Point, Point)> {
        let p = self.point_at(s)?;
        let t = self.tangent_dir(self.radial_at(s));
        // Real-world left: the (N, E) frame is mirrored (see `Side`).
        let a = match side {
            Side::Left => t - FRAC_PI_2,
            Side::Right => t + FRAC_PI_2,
        };
        Ok((p, Point::new(a.cos(), a.sin())))
    }

    /// Arc distance of the radial projection of `p`, or `None` outside the arc.
    pub fn project(&self, p: Point) -> Option<f64> {
        self.project_within(p, 0.0)
    }

    /// As [`Self::project`], but a foot up to `tol` metres of arc past either
    /// end still counts (and is taken as that end).
    pub fn project_within(&self, p: Point, tol: f64) -> Option<f64> {
        let mut diff = self.center.angle_to(p) - self.start_angle();
        let traversed = match self.rotation {
            Rotation::Ccw => {
                if diff > 0.0 {
                    diff -= TAU;
                }
                diff.abs()
            }
            Rotation::Cw => {
                if diff < 0.0 {
                    diff += TAU;
                }
                diff
            }
        };
        let slack = tol / self.radius;
        if traversed > self.delta + slack {
            // Just before the start the angle wraps to nearly a full turn.
            return (tol > 0.0 && traversed >= TAU - slack).then_some(0.0);
        }
        Some(self.radius * traversed.min(self.delta))
    }
}
