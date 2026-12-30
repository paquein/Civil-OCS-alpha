// SPDX-License-Identifier: GPL-3.0-or-later
//! Channel design, HCanales style (Villón, *Hidráulica de canales*, ch. 4;
//! Chow ch. 7).
//!
//! - Best hydraulic trapezoid (least perimeter for an area): for side
//!   slopes zl, zr, `b/y = √(1+zl²) + √(1+zr²) − (zl + zr)`, which is
//!   `2(√(1+z²) − z)` for equal slopes, 2 for a rectangle, and R = y/2.
//!   The best triangle has z = 1 (a right angle at the bottom).
//! - Minimum infiltration (Villón): `b/y = 4(√(1+z²) − z)`.
//! - Design for a velocity: A = Q/V and R = (V·n/(k√S))^(3/2) fix A and P;
//!   y then solves `y²·((zl+zr)/2 − (sl+sr)) + P·y − A = 0`.
//! - Freeboard (USBR, Chow §7-7): F = √(C·y) in feet, C from 1.5 at
//!   20 ft³/s to 2.5 at 3000 ft³/s (interpolated linearly in Q here).
//! - Circular pipe at a fill ratio r = y/D: A = cA·D², R = cR·D, so
//!   `D = (Q·n / (k·√S·cA·cR^(2/3)))^(3/8)`.

use super::flow::{froude_of, manning_discharge, normal_depth, velocity};
use super::section::{FlowSection, PrismaticSection, Shape};
use super::solve::brent;
use super::{invalid, HydError, HydResult, Units};

/// A designed trapezoidal (or rectangular, triangular) channel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChannelDesign {
    pub b: f64,
    pub y: f64,
    pub zl: f64,
    pub zr: f64,
    pub area: f64,
    pub wetted_perimeter: f64,
    pub top_width: f64,
    pub hydraulic_radius: f64,
    pub velocity: f64,
    pub froude: f64,
}

impl ChannelDesign {
    fn new(b: f64, y: f64, zl: f64, zr: f64, n: f64, q: f64, u: &Units) -> HydResult<Self> {
        let sec = PrismaticSection::new(Shape::Trapezoidal { b, zl, zr }, n)?;
        let p = sec.props(y, u);
        Ok(ChannelDesign {
            b,
            y,
            zl,
            zr,
            area: p.area,
            wetted_perimeter: p.wetted_perimeter,
            top_width: p.top_width,
            hydraulic_radius: p.hydraulic_radius,
            velocity: velocity(&p, q),
            froude: froude_of(&p, q, u),
        })
    }
}

fn check(q: f64, n: f64, s: f64, zl: f64, zr: f64) -> HydResult<()> {
    if !(q > 0.0 && n > 0.0 && s > 0.0) || !(q.is_finite() && n.is_finite() && s.is_finite()) {
        return invalid("Q, n and S must be positive");
    }
    if !(zl >= 0.0 && zr >= 0.0) {
        return invalid("side slopes must not be negative");
    }
    Ok(())
}

/// b/y of the best hydraulic trapezoid for side slopes zl, zr.
pub fn best_section_ratio(zl: f64, zr: f64) -> f64 {
    (1.0 + zl * zl).sqrt() + (1.0 + zr * zr).sqrt() - (zl + zr)
}

/// b/y of the minimum-infiltration trapezoid (Villón).
pub fn min_infiltration_ratio(z: f64) -> f64 {
    4.0 * ((1.0 + z * z).sqrt() - z)
}

/// Trapezoid with b = ratio·y carrying `q` uniformly.
pub fn design_for_ratio(q: f64, n: f64, s: f64, zl: f64, zr: f64, ratio: f64, u: &Units) -> HydResult<ChannelDesign> {
    check(q, n, s, zl, zr)?;
    if !(ratio >= 0.0) || (ratio == 0.0 && zl + zr == 0.0) {
        return invalid("b/y ratio must be positive (or zero with sloped sides)");
    }
    let qy = |y: f64| {
        let shape = Shape::Trapezoidal { b: ratio * y, zl, zr };
        let (a, p, _, _) = shape.geometry(y);
        if a <= 0.0 || p <= 0.0 {
            return 0.0;
        }
        u.kn / n * a * (a / p).powf(2.0 / 3.0) * s.sqrt()
    };
    // Q grows as y^(8/3): bracket by doubling.
    let mut hi = 1.0;
    while qy(hi) < q {
        hi *= 2.0;
        if hi > 1e9 {
            return Err(HydError::NoSolution("design depth search diverged".into()));
        }
    }
    let y = brent(&mut |y| qy(y) - q, 0.0, hi, 1e-13 * hi)
        .ok_or_else(|| HydError::NoSolution("design depth".into()))?;
    ChannelDesign::new(ratio * y, y, zl, zr, n, q, u)
}

/// Best hydraulic trapezoid for equal side slopes `z`.
pub fn best_trapezoid(q: f64, n: f64, s: f64, z: f64, u: &Units) -> HydResult<ChannelDesign> {
    design_for_ratio(q, n, s, z, z, best_section_ratio(z, z), u)
}

/// Best hydraulic rectangle (b = 2y).
pub fn best_rectangle(q: f64, n: f64, s: f64, u: &Units) -> HydResult<ChannelDesign> {
    design_for_ratio(q, n, s, 0.0, 0.0, 2.0, u)
}

/// Best hydraulic triangle (z = 1).
pub fn best_triangle(q: f64, n: f64, s: f64, u: &Units) -> HydResult<ChannelDesign> {
    design_for_ratio(q, n, s, 1.0, 1.0, 0.0, u)
}

/// Bottom width for a set flow depth `y`.
pub fn design_bottom_width(q: f64, n: f64, s: f64, zl: f64, zr: f64, y: f64, u: &Units) -> HydResult<ChannelDesign> {
    check(q, n, s, zl, zr)?;
    if !(y > 0.0) {
        return invalid("depth must be positive");
    }
    let qb = |b: f64| {
        let (a, p, _, _) = Shape::Trapezoidal { b, zl, zr }.geometry(y);
        if a <= 0.0 {
            0.0
        } else {
            u.kn / n * a * (a / p).powf(2.0 / 3.0) * s.sqrt()
        }
    };
    if qb(0.0) >= q {
        return Err(HydError::NoSolution(format!(
            "depth {y} carries {:.4} with no bottom width: lower the depth",
            qb(0.0)
        )));
    }
    let mut hi = y.max(1.0);
    while qb(hi) < q {
        hi *= 2.0;
        if hi > 1e9 {
            return Err(HydError::NoSolution("bottom width search diverged".into()));
        }
    }
    let b = brent(&mut |b| qb(b) - q, 0.0, hi, 1e-13 * hi)
        .ok_or_else(|| HydError::NoSolution("bottom width".into()))?;
    ChannelDesign::new(b, y, zl, zr, n, q, u)
}

/// Channels that carry `q` at exactly velocity `v` (both roots with b ≥ 0:
/// usually a deep narrow one and a wide shallow one).
pub fn design_for_velocity(q: f64, v: f64, n: f64, s: f64, zl: f64, zr: f64, u: &Units) -> HydResult<Vec<ChannelDesign>> {
    check(q, n, s, zl, zr)?;
    if !(v > 0.0) {
        return invalid("velocity must be positive");
    }
    let a = q / v;
    let r = (v * n / (u.kn * s.sqrt())).powf(1.5);
    let p = a / r;
    let (sl, sr) = ((1.0 + zl * zl).sqrt(), (1.0 + zr * zr).sqrt());
    let c2 = (zl + zr) / 2.0 - (sl + sr);
    let disc = p * p + 4.0 * c2 * a;
    if disc < 0.0 {
        return Err(HydError::NoSolution(format!(
            "velocity {v} needs R = {r:.4}, more than the best section of that area allows"
        )));
    }
    let mut out = Vec::new();
    for sign in [1.0, -1.0] {
        let y = (-p + sign * disc.sqrt()) / (2.0 * c2);
        let b = p - y * (sl + sr);
        if y > 0.0 && b >= -1e-12 {
            out.push(ChannelDesign::new(b.max(0.0), y, zl, zr, n, q, u)?);
        }
    }
    out.sort_by(|x, y| x.y.total_cmp(&y.y));
    out.dedup_by(|x, y| (x.y - y.y).abs() < 1e-12);
    if out.is_empty() {
        return Err(HydError::NoSolution("no channel with a non-negative bottom width".into()));
    }
    Ok(out)
}

/// Normal depth of `sec` for `q` on slope `s` and its velocity, and
/// whether that velocity stays at or under `v_max`.
pub fn check_velocity(sec: &dyn FlowSection, q: f64, s: f64, v_max: f64, u: &Units) -> HydResult<(f64, f64, bool)> {
    let y = normal_depth(sec, q, s, u)?.depth();
    let v = velocity(&sec.props(y, u), q);
    Ok((y, v, v <= v_max))
}

/// USBR freeboard in metres for flow `q` (m³/s) at depth `y` (m).
pub fn freeboard_usbr(q: f64, y: f64) -> f64 {
    const FT: f64 = 0.3048;
    let q_cfs = q / FT.powi(3);
    let c = 1.5 + (q_cfs.clamp(20.0, 3000.0) - 20.0) / (3000.0 - 20.0);
    (c * y.max(0.0) / FT).sqrt() * FT
}

/// cA = A/D² and cR = R/D of a circle filled to `ratio` = y/D.
pub fn circular_fill_coefficients(ratio: f64) -> (f64, f64) {
    let (a, p, _, _) = Shape::Circular { d: 1.0 }.geometry(ratio.clamp(0.0, 1.0));
    (a, if p > 0.0 { a / p } else { 0.0 })
}

/// Pipe diameter carrying `q` at fill ratio y/D (0 < ratio ≤ 1).
pub fn circular_diameter(q: f64, n: f64, s: f64, ratio: f64, u: &Units) -> HydResult<f64> {
    check(q, n, s, 0.0, 0.0)?;
    if !(ratio > 0.0 && ratio <= 1.0) {
        return invalid("fill ratio y/D must be in (0, 1]");
    }
    let (ca, cr) = circular_fill_coefficients(ratio);
    Ok((q * n / (u.kn * s.sqrt() * ca * cr.powf(2.0 / 3.0))).powf(3.0 / 8.0))
}

/// Smallest of `sizes` (ascending diameters) whose normal depth stays at or
/// under `max_ratio`·D; `None` when none does.
pub fn pick_pipe(q: f64, n: f64, s: f64, max_ratio: f64, sizes: &[f64], u: &Units) -> Option<f64> {
    sizes.iter().copied().find(|&d| {
        PrismaticSection::new(Shape::Circular { d }, n)
            .ok()
            .is_some_and(|sec| manning_discharge(&sec, max_ratio * d, s, u) >= q)
    })
}
