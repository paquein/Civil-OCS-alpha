// SPDX-License-Identifier: GPL-3.0-or-later
//! Curve widening, ported from the VB6 superelevation app (`Superelevation
//! Manager/sdskreppi.zip`, form `ana1`, `Command2` "Sobreancho", lines
//! 803-840). Not from Road. The VB source was written by FP and is
//! ported to GPL-3.0 with permission.
//!
//! Two formulas exist in the VB and both are returned; this module does not
//! choose which one drives (open user question 5 in `docs/vb6-port-plan.md`):
//!
//! - the **simple** widening `N·(R − √(R²−L²)) + 0.1·V/√R`, with values under
//!   0.6 m set to 0 and over 3 m set to 3 (ana1:809-811);
//! - the **AASHTO** widening `Wc − N·w`, where `Wc = N·(U+C) + (N−1)·Fa + Z`
//!   is the width needed on the curve (ana1:821-838).
//!
//! Units are metres and km/h. No ramp, no stations: a value per radius.
//! `R < L` is refused (the VB writes -1 in the simple column and leaves the
//! other cells at their old values, ana1:808, 814).

use serde::{Deserialize, Serialize};

/// Simple widening below this is reported as 0 (ana1:810).
pub const SIMPLE_MIN: f64 = 0.6;
/// Simple widening above this is reported as this (ana1:811).
pub const SIMPLE_MAX: f64 = 3.0;

/// The design vehicle and clearance. Defaults are the VB's (ana1:1162, 1170-1174).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DesignVehicle {
    /// `u`: track width on tangent, out to out of tyres (Text14), 2.59.
    pub track_width: f64,
    /// `L`: wheel base between consecutive axles (Text15 "Long entre ejes"), 12.07.
    pub wheel_base: f64,
    /// `A`: front overhang (Text16), 0.91.
    pub front_overhang: f64,
    /// `Ltractor`: tractor length used in the overhang formula (Text17), 3.17.
    pub tractor_length: f64,
    /// `C`: lateral clearance per lane (Text18), 0.73.
    pub clearance: f64,
}

impl Default for DesignVehicle {
    fn default() -> Self {
        DesignVehicle {
            track_width: 2.59,
            wheel_base: 12.07,
            front_overhang: 0.91,
            tractor_length: 3.17,
            clearance: 0.73,
        }
    }
}

/// Why a widening could not be computed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WideningError {
    /// An input is NaN or infinite.
    NotFinite(&'static str),
    /// An input that must be above zero is not.
    NotPositive(&'static str),
    /// An input that must not be negative is.
    Negative(&'static str),
    /// `R < L`: the vehicle cannot turn on this radius.
    RadiusBelowWheelBase,
}

impl std::fmt::Display for WideningError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WideningError::NotFinite(n) => write!(f, "widening: {n} is not a finite number"),
            WideningError::NotPositive(n) => write!(f, "widening: {n} must be above zero"),
            WideningError::Negative(n) => write!(f, "widening: {n} must not be negative"),
            WideningError::RadiusBelowWheelBase => {
                write!(f, "widening: radius is smaller than the wheel base")
            }
        }
    }
}

impl std::error::Error for WideningError {}

/// All the VB's widening columns for one radius (ana1 cols 13-18).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Widening {
    /// Simple formula before the limits (the VB never shows it).
    pub simple_raw: f64,
    /// Simple formula after the limits: 0 under 0.6, 3 over 3 (col 13).
    pub simple: f64,
    /// `U = u + R − √(R²−L²)` (col 14).
    pub u: f64,
    /// `Fa = √(R² + A(2·Ltractor + A)) − R` (col 15).
    pub fa: f64,
    /// `Z = 0.1·V/√R` (col 16).
    pub z: f64,
    /// `Wc = N(U+C) + (N−1)Fa + Z` (col 17).
    pub wc: f64,
    /// `Wc − N·w`; may be negative (col 18 "Sa AASHTO").
    pub aashto: f64,
}

fn finite(v: f64, name: &'static str) -> Result<(), WideningError> {
    if v.is_finite() { Ok(()) } else { Err(WideningError::NotFinite(name)) }
}

fn check_vehicle(v: &DesignVehicle) -> Result<(), WideningError> {
    finite(v.track_width, "track width")?;
    finite(v.wheel_base, "wheel base")?;
    finite(v.front_overhang, "front overhang")?;
    finite(v.tractor_length, "tractor length")?;
    finite(v.clearance, "clearance")?;
    if v.wheel_base <= 0.0 {
        return Err(WideningError::NotPositive("wheel base"));
    }
    if v.track_width < 0.0 {
        return Err(WideningError::Negative("track width"));
    }
    if v.front_overhang < 0.0 {
        return Err(WideningError::Negative("front overhang"));
    }
    if v.tractor_length < 0.0 {
        return Err(WideningError::Negative("tractor length"));
    }
    if v.clearance < 0.0 {
        return Err(WideningError::Negative("clearance"));
    }
    Ok(())
}

/// Widening of a curve of `radius` (m) for `lanes` lanes of `lane_width` (m)
/// at design speed `speed_kmh`. `speed_kmh` may be 0 (then `Z` is 0).
pub fn widening(
    vehicle: &DesignVehicle,
    radius: f64,
    lanes: u32,
    speed_kmh: f64,
    lane_width: f64,
) -> Result<Widening, WideningError> {
    check_vehicle(vehicle)?;
    finite(radius, "radius")?;
    finite(speed_kmh, "speed")?;
    finite(lane_width, "lane width")?;
    if radius <= 0.0 {
        return Err(WideningError::NotPositive("radius"));
    }
    if lanes == 0 {
        return Err(WideningError::NotPositive("lanes"));
    }
    if speed_kmh < 0.0 {
        return Err(WideningError::Negative("speed"));
    }
    if lane_width <= 0.0 {
        return Err(WideningError::NotPositive("lane width"));
    }
    let l = vehicle.wheel_base;
    if radius < l {
        return Err(WideningError::RadiusBelowWheelBase); // ana1:808, 814
    }
    let n = lanes as f64;
    let root = (radius * radius - l * l).sqrt();
    let z = 0.1 * speed_kmh / radius.sqrt(); // ana1:830
    let simple_raw = n * (radius - root) + z; // ana1:809
    let simple = if simple_raw < SIMPLE_MIN {
        0.0 // ana1:810
    } else if simple_raw > SIMPLE_MAX {
        SIMPLE_MAX // ana1:811
    } else {
        simple_raw
    };
    let u = vehicle.track_width + radius - root; // ana1:821
    let a = vehicle.front_overhang;
    let fa = (radius * radius + a * (2.0 * vehicle.tractor_length + a)).sqrt() - radius; // ana1:825
    let wc = n * (u + vehicle.clearance) + (n - 1.0) * fa + z; // ana1:836
    let aashto = wc - n * lane_width; // ana1:838
    Ok(Widening { simple_raw, simple, u, fa, z, wc, aashto })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Golden values: tools/widening_vb.py (transcription of ana1:803-840).
    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-5, "{a} vs {b}");
    }

    fn run(r: f64, n: u32, v: f64, w: f64) -> Widening {
        widening(&DesignVehicle::default(), r, n, v, w).unwrap()
    }

    #[test]
    fn r100_matches_vb() {
        let x = run(100.0, 2, 80.0, 3.6);
        close(x.simple_raw, 2.262194);
        close(x.simple, 2.262194);
        close(x.u, 3.321097);
        close(x.fa, 0.032982);
        close(x.z, 0.8);
        close(x.wc, 8.935176);
        close(x.aashto, 1.735176);
    }

    #[test]
    fn r200_and_r500() {
        let a = run(200.0, 2, 80.0, 3.6);
        close(a.simple, 1.294774);
        close(a.wc, 7.951267);
        close(a.aashto, 0.751267);
        let b = run(500.0, 2, 100.0, 3.6);
        close(b.simple, 0.738626);
        close(b.aashto, 0.185223);
    }

    #[test]
    fn simple_capped_at_3() {
        let x = run(50.0, 2, 60.0, 3.6);
        close(x.simple_raw, 3.805958);
        assert_eq!(x.simple, 3.0);
        close(x.aashto, 3.31189);
    }

    #[test]
    fn simple_zeroed_under_0_6_and_aashto_negative() {
        let x = run(1000.0, 2, 110.0, 3.65);
        close(x.simple_raw, 0.493541);
        assert_eq!(x.simple, 0.0);
        close(x.aashto, -0.163161);
    }

    #[test]
    fn three_and_four_lanes() {
        close(run(30.0, 3, 50.0, 3.5).wc, 18.697994);
        close(run(25.0, 4, 40.0, 3.5).aashto, 12.901746);
    }

    #[test]
    fn radius_equal_to_wheel_base_is_allowed() {
        let x = run(12.07, 2, 50.0, 3.6);
        close(x.u, 14.66);
        close(x.wc, 32.48946);
    }

    #[test]
    fn limit_edges() {
        // N=1, V=0: raw = R - sqrt(R^2 - L^2). Pick L for raw just either side
        // of 0.6 at R=100 (the VB tests `< 0.6` and `> 3`).
        let at = |raw: f64| {
            let l = (100.0f64 * 100.0 - (100.0 - raw).powi(2)).sqrt();
            let v = DesignVehicle { wheel_base: l, ..Default::default() };
            widening(&v, 100.0, 1, 0.0, 3.6).unwrap()
        };
        assert_eq!(at(0.59).simple, 0.0);
        close(at(0.61).simple, 0.61);
        close(at(2.99).simple, 2.99);
        assert_eq!(at(3.01).simple, 3.0);
    }

    #[test]
    fn radius_below_wheel_base_refused() {
        let r = widening(&DesignVehicle::default(), 12.0, 2, 50.0, 3.6);
        assert_eq!(r, Err(WideningError::RadiusBelowWheelBase));
    }

    #[test]
    fn bad_inputs_refused() {
        let v = DesignVehicle::default();
        for r in [f64::NAN, f64::INFINITY] {
            assert!(matches!(widening(&v, r, 2, 50.0, 3.6), Err(WideningError::NotFinite(_))));
            assert!(matches!(widening(&v, 100.0, 2, r, 3.6), Err(WideningError::NotFinite(_))));
            assert!(matches!(widening(&v, 100.0, 2, 50.0, r), Err(WideningError::NotFinite(_))));
        }
        assert!(matches!(widening(&v, 0.0, 2, 50.0, 3.6), Err(WideningError::NotPositive(_))));
        assert!(matches!(widening(&v, -5.0, 2, 50.0, 3.6), Err(WideningError::NotPositive(_))));
        assert!(matches!(widening(&v, 100.0, 0, 50.0, 3.6), Err(WideningError::NotPositive(_))));
        assert!(matches!(widening(&v, 100.0, 2, 50.0, 0.0), Err(WideningError::NotPositive(_))));
        assert!(matches!(widening(&v, 100.0, 2, -1.0, 3.6), Err(WideningError::Negative(_))));
        let bad = DesignVehicle { wheel_base: 0.0, ..v };
        assert!(matches!(widening(&bad, 100.0, 2, 50.0, 3.6), Err(WideningError::NotPositive(_))));
        let bad = DesignVehicle { clearance: f64::NAN, ..v };
        assert!(matches!(widening(&bad, 100.0, 2, 50.0, 3.6), Err(WideningError::NotFinite(_))));
    }

    #[test]
    fn zero_speed_has_no_z() {
        let x = run(100.0, 2, 0.0, 3.6);
        assert_eq!(x.z, 0.0);
    }
}
