// SPDX-License-Identifier: GPL-3.0-or-later
//! Channel transitions (H5, HCanales): the head loss of a contraction or
//! an expansion between two channel sections by Hinds' method, and the
//! transition length by the 12.5° rule.
//!
//! Not from Road. After Hinds (1928), as in Chow §11 and Villón,
//! *Hidráulica de canales*, ch. 7 (transiciones):
//! - loss h = K·|hv1 − hv2|, K the inlet (contraction, the flow speeds up)
//!   or outlet (expansion, it slows down) coefficient of the transition
//!   type (USBR values): warped 0.10 / 0.20, cylinder quadrant 0.15 /
//!   0.25, simplified straight line 0.20 / 0.30, straight line 0.30 /
//!   0.50, square ended 0.30 / 0.75;
//! - energy from section 1 (upstream) to section 2 (downstream):
//!   Δz + y1 + hv1 = y2 + hv2 + h, Δz the bed drop through the transition;
//!   y2 known (subcritical flow is controlled downstream), y1 the
//!   subcritical root;
//! - length L = |T1 − T2| / (2·tan 12.5°), T the water surface widths.

use super::section::FlowSection;
use super::solve::brent;
use super::{critical_depth, HydResult, Units};

/// USBR / Hinds transition types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransitionType {
    Warped,
    CylinderQuadrant,
    SimplifiedStraight,
    #[default]
    StraightLine,
    SquareEnded,
}

impl TransitionType {
    pub const ALL: [TransitionType; 5] = [
        TransitionType::Warped,
        TransitionType::CylinderQuadrant,
        TransitionType::SimplifiedStraight,
        TransitionType::StraightLine,
        TransitionType::SquareEnded,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TransitionType::Warped => "Warped",
            TransitionType::CylinderQuadrant => "Cylinder quadrant",
            TransitionType::SimplifiedStraight => "Simplified straight line",
            TransitionType::StraightLine => "Straight line",
            TransitionType::SquareEnded => "Square ended",
        }
    }

    /// (contraction Ki, expansion Ko).
    pub fn k(self) -> (f64, f64) {
        match self {
            TransitionType::Warped => (0.10, 0.20),
            TransitionType::CylinderQuadrant => (0.15, 0.25),
            TransitionType::SimplifiedStraight => (0.20, 0.30),
            TransitionType::StraightLine => (0.30, 0.50),
            TransitionType::SquareEnded => (0.30, 0.75),
        }
    }
}

/// tan 12.5°.
pub fn hinds_length(t1: f64, t2: f64) -> f64 {
    (t1 - t2).abs() / (2.0 * 12.5f64.to_radians().tan())
}

/// A transition's answer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransitionResult {
    pub y1: f64,
    pub y2: f64,
    pub v1: f64,
    pub v2: f64,
    pub hv1: f64,
    pub hv2: f64,
    pub t1: f64,
    pub t2: f64,
    /// True when the flow speeds up (a contraction, inlet K).
    pub contraction: bool,
    pub k: f64,
    pub loss: f64,
    /// The 12.5° rule length.
    pub hinds_length: f64,
    /// Water surface drop from section 1 to 2 (z1 + y1 − z2 − y2).
    pub ws_drop: f64,
    /// Critical depth in section 1 (y1 is above it).
    pub yc1: f64,
}

fn hv(sec: &dyn FlowSection, q: f64, y: f64, u: &Units) -> (f64, f64, f64) {
    let p = sec.props(y, u);
    let v = if p.area > 0.0 { q / p.area } else { f64::INFINITY };
    (v, p.alpha * v * v / (2.0 * u.g), p.top_width)
}

/// Solve the transition from section 1 to section 2 for `q`, the depth
/// `y2` in section 2 and the bed drop `dz` (z1 − z2).
pub fn transition(s1: &dyn FlowSection, s2: &dyn FlowSection, q: f64, y2: f64, dz: f64, kind: TransitionType, u: &Units) -> HydResult<TransitionResult> {
    if !(q > 0.0 && y2 > 0.0 && dz.is_finite()) {
        return super::invalid("a transition needs Q and the downstream depth above 0");
    }
    let (v2, hv2, t2) = hv(s2, q, y2, u);
    let (ki, ko) = kind.k();
    let e2 = y2 + hv2;
    let yc1 = critical_depth(s1, q, u)?;
    let resid = |y1: f64| {
        let (_, h1, _) = hv(s1, q, y1, u);
        let k = if hv2 > h1 { ki } else { ko };
        dz + y1 + h1 - e2 - k * (h1 - hv2).abs()
    };
    if resid(yc1) > 0.0 {
        return Err(super::HydError::NoSolution("the downstream depth is below what section 1 can reach subcritically (y1 would be under critical depth)".into()));
    }
    let mut hi = (e2 - dz).max(yc1) + 0.1 * yc1.max(0.01);
    for _ in 0..100 {
        if resid(hi) > 0.0 {
            break;
        }
        hi += (hi - yc1).max(0.01);
    }
    let y1 = brent(&mut |y| resid(y), yc1, hi, 1e-12).ok_or_else(|| super::HydError::NoSolution("no upstream depth balances the energy".into()))?;
    let (v1, hv1, t1) = hv(s1, q, y1, u);
    let contraction = hv2 > hv1;
    let k = if contraction { ki } else { ko };
    Ok(TransitionResult {
        y1,
        y2,
        v1,
        v2,
        hv1,
        hv2,
        t1,
        t2,
        contraction,
        k,
        loss: k * (hv1 - hv2).abs(),
        hinds_length: hinds_length(t1, t2),
        ws_drop: dz + y1 - y2,
        yc1,
    })
}
