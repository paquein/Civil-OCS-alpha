// SPDX-License-Identifier: GPL-3.0-or-later
//! Uniform and critical flow, specific energy, specific force and the
//! hydraulic jump on any [`FlowSection`].
//!
//! - Manning: `Q = K·√S`, `K = k/n·A·R^(2/3)` (Chow §6-3).
//! - Froude with α: `Fr² = α·Q²·T / (g·A³)` (Chow §3-3).
//! - Specific energy `E = y + α·Q²/(2gA²)`; critical depth is every local
//!   minimum of E(y), which is `Fr = 1` when α is constant (Chow §3-2) and
//!   HEC-RAS's multiple-critical-depth search in compound sections.
//! - Specific force `M = Q²/(gA) + A·ȳ` (Chow §3-4); conjugate depths have
//!   equal M; rectangular Bélanger `y2/y1 = (√(1+8Fr1²) − 1)/2`.

use super::section::{FlowSection, HydProps, Shape};
use super::solve::{brent, golden_min, local_minima, roots_by_scan};
use super::{invalid, HydError, HydResult, Units};

fn check_q(q: f64) -> HydResult<()> {
    if q.is_finite() && q > 0.0 {
        Ok(())
    } else {
        invalid("discharge must be positive")
    }
}

/// Mean velocity Q/A.
pub fn velocity(p: &HydProps, q: f64) -> f64 {
    if p.area > 0.0 {
        q / p.area
    } else {
        f64::INFINITY
    }
}

/// Manning discharge at depth `y` on slope `s`.
pub fn manning_discharge(sec: &dyn FlowSection, y: f64, s: f64, u: &Units) -> f64 {
    sec.props(y, u).conveyance * s.max(0.0).sqrt()
}

/// Manning velocity at depth `y` on slope `s`.
pub fn manning_velocity(sec: &dyn FlowSection, y: f64, s: f64, u: &Units) -> f64 {
    let p = sec.props(y, u);
    velocity(&p, p.conveyance * s.max(0.0).sqrt())
}

/// Friction slope `Sf = (Q/K)²`.
pub fn friction_slope(p: &HydProps, q: f64) -> f64 {
    if p.conveyance > 0.0 {
        (q / p.conveyance).powi(2)
    } else {
        f64::INFINITY
    }
}

/// Froude number from properties (α included).
pub fn froude_of(p: &HydProps, q: f64, u: &Units) -> f64 {
    if p.area <= 0.0 {
        return f64::INFINITY;
    }
    (p.alpha * q * q * p.top_width / (u.g * p.area.powi(3))).sqrt()
}

pub fn froude(sec: &dyn FlowSection, q: f64, y: f64, u: &Units) -> f64 {
    froude_of(&sec.props(y, u), q, u)
}

/// |Fr − 1| below this counts as critical.
pub const CRITICAL_TOL: f64 = 1e-3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Regime {
    Subcritical,
    Critical,
    Supercritical,
}

pub fn regime(fr: f64) -> Regime {
    if (fr - 1.0).abs() < CRITICAL_TOL {
        Regime::Critical
    } else if fr < 1.0 {
        Regime::Subcritical
    } else {
        Regime::Supercritical
    }
}

/// Specific energy from properties: y + α·V²/2g.
pub fn energy_of(p: &HydProps, q: f64, u: &Units) -> f64 {
    let v = velocity(p, q);
    p.depth + p.alpha * v * v / (2.0 * u.g)
}

pub fn specific_energy(sec: &dyn FlowSection, q: f64, y: f64, u: &Units) -> f64 {
    energy_of(&sec.props(y, u), q, u)
}

/// Specific force (momentum function) M = Q²/(gA) + A·ȳ.
pub fn specific_force(sec: &dyn FlowSection, q: f64, y: f64, u: &Units) -> f64 {
    let p = sec.props(y, u);
    if p.area <= 0.0 {
        return f64::INFINITY;
    }
    q * q / (u.g * p.area) + p.area * p.centroid_depth
}

/// Double `y` from `start` until `pred(y)` holds (open sections).
fn grow(mut pred: impl FnMut(f64) -> bool, start: f64) -> Option<f64> {
    let mut y = start.max(1e-6);
    for _ in 0..80 {
        if pred(y) {
            return Some(y);
        }
        y *= 2.0;
    }
    None
}

/// The crown depth just below full (a full conduit has no free surface).
fn crown(d: f64) -> f64 {
    d * (1.0 - 1e-9)
}

/// Largest free-surface discharge of a closed section on slope `s`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Capacity {
    pub depth: f64,
    pub q: f64,
}

/// Normal depths for `q` on slope `s`. Open sections have one (an
/// irregular one may have more); a circle carrying more than its full-pipe
/// flow but less than its maximum (~1.076 Qfull at ~0.938 D) has two.
#[derive(Debug, Clone, PartialEq)]
pub struct NormalDepth {
    /// Ascending.
    pub depths: Vec<f64>,
    /// Closed sections only.
    pub capacity: Option<Capacity>,
}

impl NormalDepth {
    /// The lowest normal depth (the one used for profile classification).
    pub fn depth(&self) -> f64 {
        self.depths[0]
    }
}

/// Free-surface capacity of a closed section (maximum Q over depth).
pub fn capacity(sec: &dyn FlowSection, s: f64, u: &Units) -> Option<Capacity> {
    let d = sec.max_depth()?;
    let n = 400;
    let ys: Vec<f64> = (1..=n).map(|i| crown(d) * i as f64 / n as f64).collect();
    let qs: Vec<f64> = ys.iter().map(|&y| manning_discharge(sec, y, s, u)).collect();
    let i = (0..n).max_by(|&a, &b| qs[a].total_cmp(&qs[b])).unwrap_or(n - 1);
    let lo = if i == 0 { 0.0 } else { ys[i - 1] };
    let hi = ys[(i + 1).min(n - 1)];
    let y = golden_min(&mut |y| -manning_discharge(sec, y, s, u), lo, hi);
    Some(Capacity { depth: y, q: manning_discharge(sec, y, s, u) })
}

pub fn normal_depth(sec: &dyn FlowSection, q: f64, s: f64, u: &Units) -> HydResult<NormalDepth> {
    check_q(q)?;
    if !(s.is_finite() && s > 0.0) {
        return invalid("normal depth needs a positive (downhill) slope");
    }
    let mut f = |y: f64| manning_discharge(sec, y, s, u) - q;
    if let Some(d) = sec.max_depth() {
        let cap = capacity(sec, s, u);
        let roots = roots_by_scan(&mut f, crown(d) * 1e-9, crown(d), 400);
        if roots.is_empty() {
            return Err(HydError::AboveCapacity { q_max: cap.map(|c| c.q).unwrap_or(0.0) });
        }
        return Ok(NormalDepth { depths: roots, capacity: cap });
    }
    let hi = grow(|y| manning_discharge(sec, y, s, u) > q, sec.depth_hint())
        .ok_or_else(|| HydError::NoSolution("normal depth search did not converge".into()))?;
    let roots = roots_by_scan(&mut f, hi * 1e-9, hi * 1.25, 400);
    if roots.is_empty() {
        return Err(HydError::NoSolution("no normal depth found".into()));
    }
    Ok(NormalDepth { depths: roots, capacity: None })
}

/// Critical depths: every local minimum of E(y).
#[derive(Debug, Clone, PartialEq)]
pub struct CriticalDepth {
    /// Ascending; more than one only in compound sections.
    pub depths: Vec<f64>,
    /// The one the solvers use: the valid minimum with the lowest specific
    /// energy, as HEC-RAS picks among several (see `primary_critical`).
    pub primary: f64,
}

/// The depth range searched for critical depth and alternate depths.
fn search_top(sec: &dyn FlowSection, q: f64, u: &Units) -> f64 {
    if let Some(d) = sec.max_depth() {
        return crown(d);
    }
    let y_fr = grow(|y| froude(sec, q, y, u) < 0.5, sec.depth_hint()).unwrap_or(1e6);
    y_fr.max(sec.depth_hint()) * 1.2
}

pub fn critical_depths(sec: &dyn FlowSection, q: f64, u: &Units) -> HydResult<CriticalDepth> {
    check_q(q)?;
    let top = search_top(sec, q, u);
    let n = 800;
    let lo = top * 1e-7;
    let ratio = (top / lo).powf(1.0 / n as f64);
    let ys: Vec<f64> = (0..=n).map(|i| lo * ratio.powi(i as i32)).collect();
    let mut depths = local_minima(&mut |y| specific_energy(sec, q, y, u), &ys, true, lo * 1e-3);
    if sec.shape().is_some() {
        // Constant α: the minimum is exactly Fr = 1; polish the golden
        // section result (flat E limits it to ~1e-8 relative).
        for y in depths.iter_mut() {
            let (a, b) = (*y / (ratio * ratio), *y * ratio * ratio);
            let b = sec.max_depth().map_or(b, |d| b.min(crown(d)));
            let mut f = |y: f64| froude(sec, q, y, u).powi(2) - 1.0;
            if let Some(r) = brent(&mut f, a, b, 1e-15 * *y) {
                *y = r;
            }
        }
    }
    depths.sort_by(|a, b| a.total_cmp(b));
    if depths.is_empty() {
        return Err(HydError::NoSolution("no specific energy minimum in the section".into()));
    }
    Ok(CriticalDepth { primary: primary_critical(sec, q, &depths, u), depths })
}

/// HEC-RAS's choice among several critical depths (Hydraulic Reference
/// Manual, "Critical Depth Determination", multiple critical depth
/// search): the minimum with the lowest specific energy, a minimum with
/// the water above an end of the section (on a vertically extended wall)
/// not being a valid one.
///
/// Where α varies (an overbank starting to flow) E(y) can also dip at a
/// depth where the water is far from critical: at a few centimetres the
/// velocity head is so large that a small rise of α outweighs the depth,
/// giving a "minimum" at Fr ≫ 1 (seen on a real sample line, Fr 10⁶ at
/// 1.6 cm). Such dips are not critical depths and are never taken while a
/// minimum near Fr = 1 exists ([`near_critical`]). So the pick is, in
/// order: the lowest-energy near-critical minimum within the section's
/// ends, then one on the extended walls (a sample line cut short by the
/// surface edge can hold every real minimum there), then the
/// lowest-energy minimum of all.
fn primary_critical(sec: &dyn FlowSection, q: f64, depths: &[f64], u: &Units) -> f64 {
    let lowest = |pick: &dyn Fn(f64) -> bool| {
        depths
            .iter()
            .copied()
            .filter(|&y| pick(y))
            .map(|y| (y, specific_energy(sec, q, y, u)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(y, _)| y)
    };
    let near = |y: f64| near_critical(froude(sec, q, y, u));
    lowest(&|y| near(y) && !sec.props(y, u).extended)
        .or_else(|| lowest(&|y| near(y)))
        .or_else(|| lowest(&|_| true))
        .unwrap_or(depths[0])
}

/// A specific energy minimum counts as a critical depth when its Froude
/// number is within a factor 2 of 1. At a smooth minimum
/// Fr² = 1 + (dα/dy)·V²/2g, so a varying α moves it off 1 a little; the
/// spurious dips at very small depths sit at Fr in the hundreds or more.
pub fn near_critical(fr: f64) -> bool {
    (0.5..=2.0).contains(&fr)
}

pub fn critical_depth(sec: &dyn FlowSection, q: f64, u: &Units) -> HydResult<f64> {
    critical_depths(sec, q, u).map(|c| c.primary)
}

/// Rectangular closed form yc = (q²/g)^(1/3), q per unit width (α = 1).
pub fn critical_depth_rectangular(q_unit: f64, u: &Units) -> f64 {
    (q_unit * q_unit / u.g).cbrt()
}

/// Slope at which `q` flows uniformly at critical depth: (Q/K(yc))².
pub fn critical_slope(sec: &dyn FlowSection, q: f64, u: &Units) -> HydResult<f64> {
    let yc = critical_depth(sec, q, u)?;
    Ok(friction_slope(&sec.props(yc, u), q))
}

/// E–y curve samples from `y0` to `y1` (inclusive), for the calculator.
pub fn energy_curve(sec: &dyn FlowSection, q: f64, y0: f64, y1: f64, n: usize, u: &Units) -> Vec<(f64, f64)> {
    let n = n.max(1);
    (0..=n)
        .map(|i| {
            let y = y0 + (y1 - y0) * i as f64 / n as f64;
            (y, specific_energy(sec, q, y, u))
        })
        .collect()
}

/// (yc, Emin) for the primary critical depth.
pub fn minimum_energy(sec: &dyn FlowSection, q: f64, u: &Units) -> HydResult<(f64, f64)> {
    let yc = critical_depth(sec, q, u)?;
    Ok((yc, specific_energy(sec, q, yc, u)))
}

/// The two depths with the same specific energy.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AlternateDepths {
    pub supercritical: Option<f64>,
    pub subcritical: Option<f64>,
    pub critical: f64,
}

/// Depths with specific energy `e` (on the primary critical depth's two
/// branches). A closed conduit may have no subcritical one.
pub fn alternate_depths(sec: &dyn FlowSection, q: f64, e: f64, u: &Units) -> HydResult<AlternateDepths> {
    let (yc, emin) = minimum_energy(sec, q, u)?;
    if e < emin - 1e-12 * emin.abs().max(1.0) {
        return Err(HydError::NoSolution(format!("energy {e} below the minimum {emin}")));
    }
    let mut f = |y: f64| specific_energy(sec, q, y, u) - e;
    let mut lo = yc;
    for _ in 0..200 {
        lo /= 2.0;
        if f(lo) > 0.0 {
            break;
        }
    }
    let tol = 1e-13 * yc.max(1e-9);
    let sup = brent(&mut f, lo, yc, tol).or(Some(yc));
    let sub = match sec.max_depth() {
        Some(d) => brent(&mut f, yc, crown(d), tol),
        None => grow(|y| y > yc && f(y) > 0.0, yc * 1.5).and_then(|hi| brent(&mut f, yc, hi, tol)),
    };
    Ok(AlternateDepths { supercritical: sup, subcritical: sub, critical: yc })
}

/// Depth of minimum specific force (equals yc when α = 1).
fn momentum_min_depth(sec: &dyn FlowSection, q: f64, u: &Units) -> HydResult<f64> {
    let yc = critical_depth(sec, q, u)?;
    let hi = match sec.max_depth() {
        Some(d) => (yc * 3.0).min(crown(d)),
        None => yc * 3.0,
    };
    Ok(golden_min(&mut |y| specific_force(sec, q, y, u), yc / 3.0, hi))
}

/// The sequent depth of `y1` (equal specific force, other side of the
/// momentum minimum).
pub fn conjugate_depth(sec: &dyn FlowSection, q: f64, y1: f64, u: &Units) -> HydResult<f64> {
    check_q(q)?;
    if !(y1 > 0.0) {
        return invalid("depth must be positive");
    }
    let ym = momentum_min_depth(sec, q, u)?;
    let m1 = specific_force(sec, q, y1, u);
    let mut f = |y: f64| specific_force(sec, q, y, u) - m1;
    let tol = 1e-13 * ym;
    let r = if y1 < ym {
        let hi = match sec.max_depth() {
            Some(d) => Some(crown(d)).filter(|&h| f(h) >= 0.0),
            None => grow(|y| y > ym && f(y) > 0.0, ym * 1.5),
        };
        hi.and_then(|hi| brent(&mut f, ym, hi, tol))
    } else {
        let mut lo = ym;
        for _ in 0..200 {
            lo /= 2.0;
            if f(lo) > 0.0 {
                break;
            }
        }
        brent(&mut f, lo, ym, tol)
    };
    r.ok_or_else(|| HydError::NoSolution("no sequent depth (the jump would fill the conduit)".into()))
}

/// Bélanger's sequent depth for a rectangular channel.
pub fn belanger(y1: f64, fr1: f64) -> f64 {
    y1 / 2.0 * ((1.0 + 8.0 * fr1 * fr1).sqrt() - 1.0)
}

/// USBR jump classes by upstream Froude number (Chow §15-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JumpKind {
    /// 1 – 1.7
    Undular,
    /// 1.7 – 2.5
    Weak,
    /// 2.5 – 4.5
    Oscillating,
    /// 4.5 – 9
    Steady,
    /// > 9
    Strong,
}

pub fn jump_kind(fr1: f64) -> Option<JumpKind> {
    Some(match fr1 {
        f if f <= 1.0 => return None,
        f if f < 1.7 => JumpKind::Undular,
        f if f < 2.5 => JumpKind::Weak,
        f if f < 4.5 => JumpKind::Oscillating,
        f if f < 9.0 => JumpKind::Steady,
        _ => JumpKind::Strong,
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HydraulicJump {
    pub y1: f64,
    pub y2: f64,
    pub fr1: f64,
    pub fr2: f64,
    pub v1: f64,
    pub v2: f64,
    pub e1: f64,
    pub e2: f64,
    /// ΔE = E1 − E2.
    pub energy_loss: f64,
    /// E2 / E1.
    pub efficiency: f64,
    /// y2 − y1.
    pub height: f64,
    /// USBR (Peterka): L ≈ 6.1·y2, the flat part of the USBR curve
    /// (good for Fr1 above ~4.5, long below).
    pub length_usbr: f64,
    /// Silvester (1964), rectangular channels: L/y1 = 9.75·(Fr1 − 1)^1.01.
    pub length_silvester: Option<f64>,
    pub kind: JumpKind,
}

/// Jump from supercritical depth `y1` (numeric momentum, any section).
pub fn hydraulic_jump(sec: &dyn FlowSection, q: f64, y1: f64, u: &Units) -> HydResult<HydraulicJump> {
    check_q(q)?;
    let p1 = sec.props(y1, u);
    let fr1 = froude_of(&p1, q, u);
    let kind = match jump_kind(fr1) {
        Some(k) => k,
        None => return invalid("a jump needs supercritical flow upstream (Fr1 > 1)"),
    };
    let y2 = conjugate_depth(sec, q, y1, u)?;
    let p2 = sec.props(y2, u);
    let (e1, e2) = (energy_of(&p1, q, u), energy_of(&p2, q, u));
    let rect = matches!(sec.shape(), Some(Shape::Rectangular { .. }));
    Ok(HydraulicJump {
        y1,
        y2,
        fr1,
        fr2: froude_of(&p2, q, u),
        v1: velocity(&p1, q),
        v2: velocity(&p2, q),
        e1,
        e2,
        energy_loss: e1 - e2,
        efficiency: e2 / e1,
        height: y2 - y1,
        length_usbr: 6.1 * y2,
        length_silvester: rect.then(|| 9.75 * y1 * (fr1 - 1.0).powf(1.01)),
        kind,
    })
}
