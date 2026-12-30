// SPDX-License-Identifier: GPL-3.0-or-later
//! Culverts (H5), FHWA HDS-5 style, as HEC-RAS's culvert routine uses them:
//! circular or box barrels (one or several), inlet control from the HDS-5
//! regression equations, outlet control from the full-flow energy
//! equation, the controlling headwater, and road overtopping as a
//! broad-crested weir with the flow split between barrels and road.
//!
//! Not from Road. SI units (m, m³/s). References: FHWA HDS-5 *Hydraulic
//! Design of Highway Culverts* (3rd ed., 2012), Appendix A; HEC-RAS
//! Hydraulic Reference Manual, chapter 6 (culverts).
//!
//! **Inlet control** (per barrel, Q the barrel discharge, A the full barrel
//! area, D the rise, S the barrel slope, Ku = 1.811 in SI):
//! - unsubmerged, form 1: HW/D = Hc/D + K·(Ku·Q/(A·D^0.5))^M + Ks·S, with
//!   Hc = dc + Vc²/2g the specific head at critical depth;
//! - unsubmerged, form 2: HW/D = K·(Ku·Q/(A·D^0.5))^M;
//! - submerged: HW/D = c·(Ku·Q/(A·D^0.5))² + Y + Ks·S;
//! - unsubmerged up to Ku·Q/(A·D^0.5) = 3.5, submerged from 4.0, linear
//!   in between (HDS-5's transition zone). Ks = −0.5 (mitered: +0.7).
//!
//! **Outlet control** (full barrel, HDS-5 eq. 3.x): HW = ho + H above the
//! outlet invert, H = (1 + Ke + Kf)·V²/2g with Kf = 2g·n²·L/R^(4/3) (the
//! "1" is the exit loss), ho = max(TW depth, (dc + D)/2). Partly full
//! barrels are approximated by the (dc + D)/2 rule, not a backwater
//! profile (HEC-RAS steps one; this is HDS-5's hand method).
//!
//! The headwater HW is an energy elevation upstream of the culvert (the
//! approach velocity head is in it), as HEC-RAS takes it.
//!
//! **Overtopping**: when HW passes the road crest, the road is a weir
//! (broad-crested, C 1.44 by default: HEC-RAS's 2.6 US; 1.44–1.70 SI is
//! the usual range) with Villemonte's submergence correction, and the flow
//! is split so that barrels and road give the same headwater.

use serde::{Deserialize, Serialize};

use super::pipecalc::critical_depth;
use super::pipenet::PipeShape;
use super::solve::brent;
use super::weir::Weir;

fn g() -> f64 {
    super::Units::si().g
}

/// Ku: the HDS-5 unit factor for SI.
pub const KU_SI: f64 = 1.811;
/// The default road overtopping C (SI; 2.6 US).
pub const C_ROAD: f64 = 1.44;

/// HDS-5 inlet types (Table A.1 / HEC-RAS Table 6-5) the culvert offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InletType {
    /// Concrete pipe, square edge with headwall (chart 1, scale 1).
    #[default]
    ConcreteSquareHeadwall,
    /// Concrete pipe, groove end with headwall (chart 1, scale 2).
    ConcreteGrooveHeadwall,
    /// Concrete pipe, groove end projecting (chart 1, scale 3).
    ConcreteGrooveProjecting,
    /// Corrugated metal pipe, headwall (chart 2, scale 1).
    CmpHeadwall,
    /// Corrugated metal pipe, mitered to the slope (chart 2, scale 2).
    CmpMitered,
    /// Corrugated metal pipe, projecting (chart 2, scale 3).
    CmpProjecting,
    /// Box, 30° to 75° wingwall flares (chart 8, scale 1).
    BoxWingwall30to75,
    /// Box, 90° and 15° wingwall flares (chart 8, scale 2).
    BoxWingwall90and15,
    /// Box, 0° wingwall flares (sides extended) (chart 8, scale 3).
    BoxWingwall0,
}

/// One inlet's HDS-5 coefficients and its usual entrance loss Ke.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InletCoef {
    /// 1 or 2 (the unsubmerged form).
    pub form: u8,
    pub k: f64,
    pub m: f64,
    pub c: f64,
    pub y: f64,
    /// The slope correction factor Ks.
    pub ks: f64,
    /// HDS-5 Table C.2's Ke for this inlet.
    pub ke: f64,
}

impl InletType {
    pub const ALL: [InletType; 9] = [
        InletType::ConcreteSquareHeadwall,
        InletType::ConcreteGrooveHeadwall,
        InletType::ConcreteGrooveProjecting,
        InletType::CmpHeadwall,
        InletType::CmpMitered,
        InletType::CmpProjecting,
        InletType::BoxWingwall30to75,
        InletType::BoxWingwall90and15,
        InletType::BoxWingwall0,
    ];

    pub fn label(self) -> &'static str {
        match self {
            InletType::ConcreteSquareHeadwall => "Concrete pipe, square edge, headwall",
            InletType::ConcreteGrooveHeadwall => "Concrete pipe, groove end, headwall",
            InletType::ConcreteGrooveProjecting => "Concrete pipe, groove end, projecting",
            InletType::CmpHeadwall => "Corrugated metal pipe, headwall",
            InletType::CmpMitered => "Corrugated metal pipe, mitered to slope",
            InletType::CmpProjecting => "Corrugated metal pipe, projecting",
            InletType::BoxWingwall30to75 => "Box, 30° to 75° wingwalls",
            InletType::BoxWingwall90and15 => "Box, 90° and 15° wingwalls",
            InletType::BoxWingwall0 => "Box, 0° wingwalls (sides extended)",
        }
    }

    /// The typed word (`INLET=`).
    pub fn word(self) -> &'static str {
        match self {
            InletType::ConcreteSquareHeadwall => "square",
            InletType::ConcreteGrooveHeadwall => "groove",
            InletType::ConcreteGrooveProjecting => "projecting",
            InletType::CmpHeadwall => "cmp",
            InletType::CmpMitered => "cmpmitered",
            InletType::CmpProjecting => "cmpprojecting",
            InletType::BoxWingwall30to75 => "wing30",
            InletType::BoxWingwall90and15 => "wing90",
            InletType::BoxWingwall0 => "wing0",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let w = s.trim().to_ascii_lowercase();
        InletType::ALL.into_iter().find(|t| t.word() == w)
    }

    pub fn is_box(self) -> bool {
        matches!(self, InletType::BoxWingwall30to75 | InletType::BoxWingwall90and15 | InletType::BoxWingwall0)
    }

    /// HDS-5 Table A.1 coefficients (as HEC-RAS lists them) and Table C.2's Ke.
    pub fn coef(self) -> InletCoef {
        let c = |form, k, m, c, y, ks, ke| InletCoef { form, k, m, c, y, ks, ke };
        match self {
            InletType::ConcreteSquareHeadwall => c(1, 0.0098, 2.0, 0.0398, 0.67, -0.5, 0.5),
            InletType::ConcreteGrooveHeadwall => c(1, 0.0018, 2.0, 0.0292, 0.74, -0.5, 0.2),
            InletType::ConcreteGrooveProjecting => c(1, 0.0045, 2.0, 0.0317, 0.69, -0.5, 0.2),
            InletType::CmpHeadwall => c(1, 0.0078, 2.0, 0.0379, 0.69, -0.5, 0.5),
            InletType::CmpMitered => c(1, 0.0210, 1.33, 0.0463, 0.75, 0.7, 0.7),
            InletType::CmpProjecting => c(1, 0.0340, 1.50, 0.0553, 0.54, -0.5, 0.9),
            InletType::BoxWingwall30to75 => c(1, 0.026, 1.0, 0.0347, 0.81, -0.5, 0.4),
            InletType::BoxWingwall90and15 => c(1, 0.061, 0.75, 0.0400, 0.80, -0.5, 0.5),
            InletType::BoxWingwall0 => c(1, 0.061, 0.75, 0.0423, 0.82, -0.5, 0.7),
        }
    }
}

/// Which inlet-control equation applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Zone {
    Unsubmerged,
    Transition,
    Submerged,
}

/// Which control gives the headwater.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Control {
    Inlet,
    Outlet,
}

impl Control {
    pub fn label(self) -> &'static str {
        match self {
            Control::Inlet => "inlet",
            Control::Outlet => "outlet",
        }
    }
}

/// A culvert with every value resolved.
#[derive(Debug, Clone, PartialEq)]
pub struct Culvert {
    pub shape: PipeShape,
    pub barrels: u32,
    pub length: f64,
    pub inv_up: f64,
    pub inv_dn: f64,
    pub n: f64,
    pub ke: f64,
    pub inlet: InletType,
    /// The road over it, as a weir (crest, length, C).
    pub road: Option<Weir>,
}

/// The headwater of the barrels alone for one discharge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CulvertHw {
    /// Inlet- and outlet-control headwater elevations.
    pub inlet: f64,
    pub outlet: f64,
    pub hw: f64,
    pub control: Control,
    pub zone: Zone,
    /// Full-barrel velocity.
    pub velocity: f64,
}

/// The culvert's answer for a total discharge, with the road.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CulvertFlow {
    pub hw: f64,
    pub q_culvert: f64,
    pub q_weir: f64,
    pub barrels: CulvertHw,
}

impl Culvert {
    pub fn check(&self) -> Result<(), String> {
        if !self.shape.valid() {
            return Err("the culvert barrel needs a size above 0".into());
        }
        if self.barrels == 0 {
            return Err("a culvert needs at least one barrel".into());
        }
        if !(self.length.is_finite() && self.length > 0.0) {
            return Err("the culvert length must be above 0".into());
        }
        if !(self.inv_up.is_finite() && self.inv_dn.is_finite()) {
            return Err("the culvert needs its inverts".into());
        }
        if !(self.n.is_finite() && self.n > 0.0 && self.n < 1.0) {
            return Err("the culvert's Manning n must be between 0 and 1".into());
        }
        if !(self.ke.is_finite() && self.ke >= 0.0) {
            return Err("the entrance loss coefficient Ke must be 0 or more".into());
        }
        if let Some(r) = &self.road {
            r.check().map_err(|e| format!("road: {e}"))?;
            if r.crest <= self.inv_up {
                return Err("the road crest must be above the culvert's upstream invert".into());
            }
        }
        Ok(())
    }

    pub fn slope(&self) -> f64 {
        (self.inv_up - self.inv_dn) / self.length
    }

    /// Ku·Q/(A·D^0.5) for the barrel discharge `qb`.
    pub fn discharge_factor(&self, qb: f64) -> f64 {
        let (a, _) = self.shape.full();
        KU_SI * qb / (a * self.shape.rise().sqrt())
    }

    fn qb_of_factor(&self, x: f64) -> f64 {
        let (a, _) = self.shape.full();
        x * a * self.shape.rise().sqrt() / KU_SI
    }

    /// Specific head at critical depth in one barrel.
    fn hc(&self, qb: f64) -> f64 {
        let dc = critical_depth(&self.shape, qb);
        let (a, _, _) = self.shape.geometry(dc);
        if a <= 0.0 {
            return dc;
        }
        let v = qb / a;
        dc + v * v / (2.0 * g())
    }

    /// HW/D by the unsubmerged equation at factor `x`.
    pub fn unsubmerged(&self, x: f64) -> f64 {
        let c = self.inlet.coef();
        let d = self.shape.rise();
        match c.form {
            1 => self.hc(self.qb_of_factor(x)) / d + c.k * x.powf(c.m) + c.ks * self.slope(),
            _ => c.k * x.powf(c.m),
        }
    }

    /// HW/D by the submerged equation at factor `x`.
    pub fn submerged(&self, x: f64) -> f64 {
        let c = self.inlet.coef();
        c.c * x * x + c.y + c.ks * self.slope()
    }

    /// Inlet-control HW/D at factor `x`, and the zone.
    pub fn inlet_ratio(&self, x: f64) -> (f64, Zone) {
        if x <= 3.5 {
            (self.unsubmerged(x), Zone::Unsubmerged)
        } else if x >= 4.0 {
            (self.submerged(x), Zone::Submerged)
        } else {
            let (a, b) = (self.unsubmerged(3.5), self.submerged(4.0));
            (a + (x - 3.5) / 0.5 * (b - a), Zone::Transition)
        }
    }

    /// Inlet-control headwater elevation for total barrel discharge `q`.
    pub fn inlet_hw(&self, q: f64) -> (f64, Zone) {
        if q <= 0.0 {
            return (self.inv_up, Zone::Unsubmerged);
        }
        let qb = q / f64::from(self.barrels);
        let (r, z) = self.inlet_ratio(self.discharge_factor(qb));
        (self.inv_up + (r * self.shape.rise()).max(0.0), z)
    }

    /// Outlet-control headwater elevation (full-flow energy equation) for
    /// total barrel discharge `q` and tailwater elevation `tw`.
    pub fn outlet_hw(&self, q: f64, tw: f64) -> f64 {
        if q <= 0.0 {
            return tw.max(self.inv_up);
        }
        let qb = q / f64::from(self.barrels);
        let (a, p) = self.shape.full();
        let r = a / p;
        let v = qb / a;
        let kf = 2.0 * g() * self.n * self.n * self.length / r.powf(4.0 / 3.0);
        let h = (1.0 + self.ke + kf) * v * v / (2.0 * g());
        let d = self.shape.rise();
        let dc = critical_depth(&self.shape, qb).min(d);
        let ho = (tw - self.inv_dn).max((dc + d) / 2.0);
        self.inv_dn + ho + h
    }

    /// The barrels' headwater for total discharge `q`.
    pub fn barrels_hw(&self, q: f64, tw: f64) -> CulvertHw {
        let (inlet, zone) = self.inlet_hw(q);
        let outlet = self.outlet_hw(q, tw);
        let (a, _) = self.shape.full();
        let control = if inlet >= outlet { Control::Inlet } else { Control::Outlet };
        CulvertHw { inlet, outlet, hw: inlet.max(outlet), control, zone, velocity: q / f64::from(self.barrels) / a }
    }

    /// The culvert's headwater for total discharge `q` and tailwater `tw`,
    /// splitting the flow with the road when it overtops.
    pub fn flow(&self, q: f64, tw: f64) -> Result<CulvertFlow, String> {
        self.check()?;
        let all = self.barrels_hw(q, tw);
        let Some(road) = &self.road else {
            return Ok(CulvertFlow { hw: all.hw, q_culvert: q, q_weir: 0.0, barrels: all });
        };
        if all.hw <= road.crest {
            return Ok(CulvertFlow { hw: all.hw, q_culvert: q, q_weir: 0.0, barrels: all });
        }
        let h2 = tw - road.crest;
        let weir_hw = |qw: f64| road.head_for(qw, h2).map(|h| road.crest + h);
        // f(qc) = HW of the barrels − HW of the road: rising in qc.
        let mut err = None;
        let mut f = |qc: f64| match weir_hw(q - qc) {
            Ok(hw) => self.barrels_hw(qc, tw).hw - hw,
            Err(e) => {
                err = Some(e);
                f64::NAN
            }
        };
        let qc = brent(&mut f, 0.0, q, 1e-10 * q.max(1.0));
        if let Some(e) = err {
            return Err(e);
        }
        let qc = qc.ok_or("the flow could not be split between the culvert and the road")?;
        let b = self.barrels_hw(qc, tw);
        Ok(CulvertFlow { hw: b.hw, q_culvert: qc, q_weir: q - qc, barrels: b })
    }
}
