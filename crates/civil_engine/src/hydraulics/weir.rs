// SPDX-License-Identifier: GPL-3.0-or-later
//! Weirs (H5): broad-crested and sharp-crested (Rehbock, Francis) weirs,
//! free flow and Villemonte's submergence correction. Used as inline
//! structures in a river model, for road overtopping at culverts, and by
//! the calculator's "Weir" page.
//!
//! Not from Road. SI units throughout (m, m³/s):
//! - **Free flow**: Q = C · L · H^1.5, H the upstream head over the crest
//!   (the energy head in a river run; the static head, approach velocity
//!   neglected, in the calculator).
//! - **Broad-crested**: C = 1.70 by default ((2/3)^1.5·√g = 1.705, the
//!   ideal critical-depth weir); road embankments 1.44–1.70 (HEC-RAS's
//!   2.6–3.1 US; HDS-5 uses 1.66 for paved roads).
//! - **Sharp-crested, Rehbock**: C = (2/3)·√(2g)·Cd, Cd = 0.611 + 0.08·H/P
//!   (P the crest height above the approach bed).
//! - **Sharp-crested, Francis**: C = 1.84 (SI) on the length less 0.1·H
//!   per end contraction.
//! - **Submergence (Villemonte, 1947)**: Q = Q_free(H1) · (1 − (H2/H1)^n)^0.385
//!   with n = 1.5 (a rectangular weir), H2 the downstream head over the
//!   crest. A drowned weir (H2 ≥ H1) passes nothing.

use serde::{Deserialize, Serialize};

use super::solve::brent;

fn g() -> f64 {
    super::Units::si().g
}

/// The kind of weir (which C law).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WeirKind {
    #[default]
    Broad,
    SharpRehbock,
    SharpFrancis,
}

impl WeirKind {
    pub const ALL: [WeirKind; 3] = [WeirKind::Broad, WeirKind::SharpRehbock, WeirKind::SharpFrancis];

    pub fn label(self) -> &'static str {
        match self {
            WeirKind::Broad => "Broad-crested",
            WeirKind::SharpRehbock => "Sharp-crested (Rehbock)",
            WeirKind::SharpFrancis => "Sharp-crested (Francis)",
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            WeirKind::Broad => "broad",
            WeirKind::SharpRehbock => "rehbock",
            WeirKind::SharpFrancis => "francis",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "broad" | "broad-crested" | "b" => Some(WeirKind::Broad),
            "rehbock" | "sharp" | "r" => Some(WeirKind::SharpRehbock),
            "francis" | "f" => Some(WeirKind::SharpFrancis),
            _ => None,
        }
    }
}

/// Villemonte's exponent for a rectangular weir.
pub const VILLEMONTE_N: f64 = 1.5;
/// The broad-crested default C (SI).
pub const C_BROAD: f64 = 1.70;
/// Francis's C (SI).
pub const C_FRANCIS: f64 = 1.84;

/// A weir: crest elevation, crest length and its C law.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Weir {
    #[serde(default)]
    pub kind: WeirKind,
    pub crest: f64,
    pub length: f64,
    /// A C set by hand (SI); `None` takes the kind's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c: Option<f64>,
    /// Crest height above the approach bed (Rehbock); `None`: very high
    /// (Cd = 0.611), or, in a river, the crest above the upstream section's
    /// lowest point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    /// End contractions (Francis): 0, 1 or 2.
    #[serde(default)]
    pub contractions: u32,
}

impl Weir {
    pub fn broad(crest: f64, length: f64, c: f64) -> Self {
        Weir { kind: WeirKind::Broad, crest, length, c: Some(c), height: None, contractions: 0 }
    }

    pub fn check(&self) -> Result<(), String> {
        if !(self.crest.is_finite() && self.length.is_finite() && self.length > 0.0) {
            return Err("a weir needs a crest elevation and a length above 0".into());
        }
        if self.c.is_some_and(|c| !(c.is_finite() && c > 0.0)) {
            return Err("the weir coefficient must be above 0".into());
        }
        if self.height.is_some_and(|p| !(p.is_finite() && p > 0.0)) {
            return Err("the weir height P must be above 0".into());
        }
        if self.contractions > 2 {
            return Err("a weir has 0, 1 or 2 end contractions".into());
        }
        Ok(())
    }

    /// C (SI) at head `h`.
    pub fn coefficient(&self, h: f64) -> f64 {
        if let Some(c) = self.c {
            return c;
        }
        match self.kind {
            WeirKind::Broad => C_BROAD,
            WeirKind::SharpRehbock => {
                let hp = match self.height {
                    Some(p) if p > 0.0 => h.max(0.0) / p,
                    _ => 0.0,
                };
                2.0 / 3.0 * (2.0 * g()).sqrt() * (0.611 + 0.08 * hp)
            }
            WeirKind::SharpFrancis => C_FRANCIS,
        }
    }

    /// The crest length that flows at head `h` (Francis contractions).
    pub fn effective_length(&self, h: f64) -> f64 {
        match self.kind {
            WeirKind::SharpFrancis => (self.length - 0.1 * f64::from(self.contractions) * h.max(0.0)).max(0.0),
            _ => self.length,
        }
    }

    /// Free-flow discharge at head `h` over the crest.
    pub fn q_free(&self, h: f64) -> f64 {
        if h <= 0.0 {
            return 0.0;
        }
        self.coefficient(h) * self.effective_length(h) * h.powf(1.5)
    }

    /// Discharge for upstream head `h1` and downstream head `h2` (both
    /// over the crest; `h2` ≤ 0 is free flow).
    pub fn q(&self, h1: f64, h2: f64) -> f64 {
        self.q_free(h1) * villemonte(h1, h2)
    }

    /// The upstream head that passes `q` with downstream head `h2`.
    pub fn head_for(&self, q: f64, h2: f64) -> Result<f64, String> {
        self.check()?;
        let lo = h2.max(0.0);
        if q <= 0.0 {
            return Ok(lo);
        }
        let mut hi = lo + 0.1;
        for _ in 0..200 {
            if self.q(hi, h2) >= q {
                break;
            }
            hi = lo + 2.0 * (hi - lo);
        }
        if self.q(hi, h2) < q {
            return Err(format!("the weir cannot pass {q:.3} m³/s (its length leaves no flow width)"));
        }
        brent(&mut |h| self.q(h, h2) - q, lo, hi, 1e-10).ok_or_else(|| "no weir head found".to_owned())
    }
}

/// Villemonte's submergence factor (1 − (H2/H1)^1.5)^0.385; 1 for free
/// flow, 0 when drowned.
pub fn villemonte(h1: f64, h2: f64) -> f64 {
    if h2 <= 0.0 {
        return 1.0;
    }
    if h1 <= h2 {
        return 0.0;
    }
    (1.0 - (h2 / h1).powf(VILLEMONTE_N)).powf(0.385)
}
