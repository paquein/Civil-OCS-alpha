// SPDX-License-Identifier: LGPL-2.1-or-later
//! Straight alignment element.
//! Ported from Road `freecad/road/geometry/alignment/line.py` (© Hakan Seven).

use std::f64::consts::FRAC_PI_2;

use super::data::LineData;
use super::{Side, OVERRUN_TOLERANCE};
use crate::{err, Point, Result};

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub name: Option<String>,
    pub desc: Option<String>,
    /// Displayed start station. Filled in by the alignment when not given.
    pub sta_start: f64,
    pub start: Point,
    pub end: Point,
    pub length: f64,
    pub direction: f64,
}

impl Line {
    pub(super) fn new(d: &LineData) -> Result<Self> {
        // From the coordinates, never from `LineData::dir`: LandXML files
        // disagree on that attribute's convention (azimuth or math angle;
        // Civil 3D's export writes the latter), and Start/End fix the line.
        // Old project files that stored a misread `dir` heal on their next
        // build this way.
        // A hand-edited file can carry anything; a non-finite coordinate
        // would make every point and station on the alignment NaN.
        if !(d.start.n.is_finite() && d.start.e.is_finite() && d.end.n.is_finite() && d.end.e.is_finite()) {
            return err("Line start and end coordinates must be finite numbers");
        }
        let direction = d.start.angle_to(d.end);
        let length = d.length.unwrap_or_else(|| d.start.distance(d.end));
        if !length.is_finite() {
            return err(format!("Line length {length} is not a finite number"));
        }
        if length < 0.0 {
            return err("Length must be positive");
        }
        Ok(Self {
            name: d.name.clone(),
            desc: d.desc.clone(),
            sta_start: d.sta_start.unwrap_or(f64::NAN),
            start: d.start,
            end: d.end,
            length,
            direction,
        })
    }

    /// Point at distance `s` from the start. Overruns up to 1 mm snap to the end.
    pub fn point_at(&self, s: f64) -> Result<Point> {
        if s > self.length {
            if s - self.length <= OVERRUN_TOLERANCE {
                return Ok(self.end);
            }
            return err(format!(
                "Distance {s:.6} exceeds line length {:.6} by {:.6}m",
                self.length,
                s - self.length
            ));
        }
        Ok(self.start.polar(self.direction, s))
    }

    pub fn orthogonal(&self, s: f64, side: Side) -> Result<(Point, Point)> {
        let p = self.point_at(s)?;
        // Real-world left: the (N, E) frame is mirrored (see `Side`).
        let a = match side {
            Side::Left => self.direction - FRAC_PI_2,
            Side::Right => self.direction + FRAC_PI_2,
        };
        Ok((p, Point::new(a.cos(), a.sin())))
    }

    /// Distance along the line of the foot of `p`, or `None` past either end.
    pub fn project(&self, p: Point) -> Option<f64> {
        self.project_within(p, 0.0)
    }

    /// As [`Self::project`], but a foot up to `tol` metres past either end
    /// still counts (and is taken as the end).
    pub fn project_within(&self, p: Point, tol: f64) -> Option<f64> {
        let d = (p.n - self.start.n) * self.direction.cos() + (p.e - self.start.e) * self.direction.sin();
        (-tol..=self.length + tol).contains(&d).then(|| d.clamp(0.0, self.length))
    }
}
