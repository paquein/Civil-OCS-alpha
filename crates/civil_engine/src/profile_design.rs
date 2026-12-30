// SPDX-License-Identifier: LGPL-2.1-or-later
//! Design checks of a profile against its alignment's design speeds, like
//! Civil 3D's profile design criteria with AASHTO 2011 metric values. Road
//! has no such feature. Each PVI is checked at the design speed that
//! applies at its station; a PVI before the first design speed is not.
//!
//! - Crest curve: K ≥ K min for stopping sight distance (AASHTO Table 3-34).
//! - Sag curve: K ≥ K min for headlight sight distance (Table 3-36).
//!   K = L / |A| (A in percent, L the whole curve, also when unsymmetric);
//!   for a circular curve that is R / 100.
//! - Curve length ≥ 0.6 · V m (V in km/h), AASHTO's appearance guideline
//!   (3 V in feet and mph).
//! - Our choice: a PVI with no curve where the grade changes by more than
//!   0.5 % is reported ("no vertical curve").
//! - Tangent grade ≤ a maximum, when one is set. AASHTO's maximum depends
//!   on terrain and road class, so it is a project setting (Civil 3D takes
//!   it from the criteria file); it doesn't depend on the design speed, so
//!   it is checked with or without one.

use crate::alignment::Alignment;
use crate::profile::{pvi_report, Pvi, VCurve};
use crate::Result;

/// Design speed (km/h) → K min, crest (stopping sight distance).
const K_CREST: [(f64, f64); 12] =
    [(20.0, 1.0), (30.0, 2.0), (40.0, 4.0), (50.0, 7.0), (60.0, 11.0), (70.0, 17.0), (80.0, 26.0), (90.0, 39.0), (100.0, 52.0), (110.0, 74.0), (120.0, 95.0), (130.0, 124.0)];
/// Design speed (km/h) → K min, sag (headlight sight distance).
const K_SAG: [(f64, f64); 12] =
    [(20.0, 3.0), (30.0, 6.0), (40.0, 9.0), (50.0, 13.0), (60.0, 18.0), (70.0, 23.0), (80.0, 30.0), (90.0, 38.0), (100.0, 45.0), (110.0, 55.0), (120.0, 63.0), (130.0, 73.0)];

/// Grade change (%) above which a PVI should have a vertical curve.
pub const NO_CURVE_GRADE_CHANGE: f64 = 0.5;

/// Linear interpolation in a speed table, clamped at its ends.
fn table(t: &[(f64, f64)], v: f64) -> f64 {
    if v <= t[0].0 {
        return t[0].1;
    }
    for w in t.windows(2) {
        let ((v0, k0), (v1, k1)) = (w[0], w[1]);
        if v <= v1 {
            return k0 + (k1 - k0) * (v - v0) / (v1 - v0);
        }
    }
    t[t.len() - 1].1
}

/// Minimum K of a crest curve at a design speed (km/h).
pub fn k_crest(speed_kmh: f64) -> f64 {
    table(&K_CREST, speed_kmh)
}

/// Minimum K of a sag curve at a design speed (km/h).
pub fn k_sag(speed_kmh: f64) -> f64 {
    table(&K_SAG, speed_kmh)
}

/// Minimum vertical curve length (m) at a design speed (km/h).
pub fn min_curve_length(speed_kmh: f64) -> f64 {
    0.6 * speed_kmh
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileCheckKind {
    CrestK,
    SagK,
    CurveLength,
    /// A grade break with no vertical curve.
    NoCurve,
    /// A tangent steeper than the maximum grade.
    MaxGrade,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProfileCheckFailure {
    /// Index of the PVI (0-based); for a grade, the PVI the tangent starts at.
    pub pvi: usize,
    /// Displayed station of the PVI.
    pub station: f64,
    /// Internal station to mark it at: the PVI, or the middle of the tangent.
    pub at: f64,
    pub kind: ProfileCheckKind,
    /// K, length (m), grade change (%) or grade (%).
    pub value: f64,
    pub required: f64,
    /// Design speed it was checked at (km/h); `None` for a grade.
    pub speed: Option<f64>,
}

/// Check a profile's PVIs (internal stations) against the alignment's
/// design speeds and an optional maximum grade (%).
pub fn check_profile(a: &Alignment, pvis: &[Pvi], max_grade: Option<f64>) -> Result<Vec<ProfileCheckFailure>> {
    let rows = pvi_report(pvis)?;
    let mut out = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        let station = a.internal_to_station(r.station);
        if let (Some(max), Some(g), Some(next)) = (max_grade, r.grade_out, rows.get(i + 1)) {
            let pct = g.abs() * 100.0;
            if pct > max + 1e-9 {
                out.push(ProfileCheckFailure { pvi: i, station, at: (r.station + next.station) / 2.0, kind: ProfileCheckKind::MaxGrade, value: pct, required: max, speed: None });
            }
        }
        let (Some(g1), Some(g2)) = (r.grade_in, r.grade_out) else { continue };
        let Some(v) = a.speed_at(r.station) else { continue };
        let change = (g2 - g1) * 100.0;
        let fail = |kind, value, required| ProfileCheckFailure { pvi: i, station, at: r.station, kind, value, required, speed: Some(v) };
        match &r.curve {
            None => {
                if change.abs() > NO_CURVE_GRADE_CHANGE {
                    out.push(fail(ProfileCheckKind::NoCurve, change.abs(), NO_CURVE_GRADE_CHANGE));
                }
            }
            Some(c) => {
                // A circular curve with a radius: K = R / 100 (its length is the arc).
                let k = match pvis[i].curve {
                    Some(VCurve::Circular { radius: Some(rad), .. }) => rad / 100.0,
                    _ => c.k,
                };
                if k.is_finite() && change.abs() > 1e-9 {
                    let (kind, need) = if change < 0.0 { (ProfileCheckKind::CrestK, k_crest(v)) } else { (ProfileCheckKind::SagK, k_sag(v)) };
                    if k < need - 1e-9 {
                        out.push(fail(kind, k, need));
                    }
                }
                let need = min_curve_length(v);
                if c.length < need - 1e-9 {
                    out.push(fail(ProfileCheckKind::CurveLength, c.length, need));
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alignment::{AlignmentData, DesignSpeed};

    /// A 1000 m straight alignment with design speed `v` from its start.
    fn road(v: Option<f64>) -> Alignment {
        use crate::alignment::build::{from_pis, Pi};
        use crate::Point;
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 1000.0), None)];
        let design_speeds = v.map(|v| vec![DesignSpeed { station: 0.0, speed_kmh: v }]).unwrap_or_default();
        Alignment::new(&AlignmentData { coord_geom: from_pis(&pis).unwrap(), design_speeds, ..Default::default() }).unwrap()
    }

    /// Grades g1 then g2 (%) through a PVI at 500, with `curve`.
    fn pvis(g1: f64, g2: f64, curve: Option<VCurve>) -> Vec<Pvi> {
        vec![Pvi::new(0.0, 100.0 - 5.0 * g1), Pvi { curve, ..Pvi::new(500.0, 100.0) }, Pvi::new(1000.0, 100.0 + 5.0 * g2)]
    }

    fn para(length: f64) -> Option<VCurve> {
        Some(VCurve::Parabola { length: Some(length), k: None })
    }

    #[test]
    fn k_tables() {
        assert_eq!(k_crest(80.0), 26.0);
        assert_eq!(k_sag(80.0), 30.0);
        assert!((k_crest(85.0) - 32.5).abs() < 1e-12);
        assert!((k_sag(65.0) - 20.5).abs() < 1e-12);
        assert_eq!((k_crest(10.0), k_crest(150.0)), (1.0, 124.0), "clamped");
        assert_eq!((k_sag(10.0), k_sag(150.0)), (3.0, 73.0));
        assert_eq!(min_curve_length(80.0), 48.0);
    }

    #[test]
    fn crest_and_sag_k() {
        let a = road(Some(80.0));
        // Crest +2% / −2%, A = 4: L 80 → K 20 < 26.
        let f = check_profile(&a, &pvis(2.0, -2.0, para(80.0)), None).unwrap();
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].kind, f[0].pvi, f[0].station, f[0].speed), (ProfileCheckKind::CrestK, 1, 500.0, Some(80.0)));
        assert!((f[0].value - 20.0).abs() < 1e-9 && f[0].required == 26.0);
        // Sag −2% / +2%: L 140 → K 35 ≥ 30, and long enough.
        assert!(check_profile(&a, &pvis(-2.0, 2.0, para(140.0)), None).unwrap().is_empty());
        // L 40 on a sag of A 1 (K 40 passes): too short (48).
        let f = check_profile(&a, &pvis(-0.5, 0.5, para(40.0)), None).unwrap();
        assert_eq!(f.iter().map(|f| f.kind).collect::<Vec<_>>(), [ProfileCheckKind::CurveLength]);
        assert!((f[0].value - 40.0).abs() < 1e-9 && f[0].required == 48.0);
    }

    #[test]
    fn missing_curves_grades_and_speeds() {
        let a = road(Some(80.0));
        // A 2% break with no curve fails; 0.3% doesn't.
        let f = check_profile(&a, &pvis(1.0, -1.0, None), None).unwrap();
        assert_eq!(f.iter().map(|f| f.kind).collect::<Vec<_>>(), [ProfileCheckKind::NoCurve]);
        assert!((f[0].value - 2.0).abs() < 1e-9);
        assert!(check_profile(&a, &pvis(0.15, -0.15, None), None).unwrap().is_empty());
        // Max grade 6% on a 7% tangent (the first), at the tangent's middle.
        let f = check_profile(&a, &pvis(7.0, 3.0, para(500.0)), Some(6.0)).unwrap();
        assert_eq!(f.iter().map(|f| f.kind).collect::<Vec<_>>(), [ProfileCheckKind::MaxGrade]);
        assert_eq!((f[0].pvi, f[0].at, f[0].speed), (0, 250.0, None));
        assert!((f[0].value - 7.0).abs() < 1e-9);
        // No speed: no curve checks (the grade still is).
        let none = road(None);
        assert!(check_profile(&none, &pvis(2.0, -2.0, para(10.0)), None).unwrap().is_empty());
        assert!(check_profile(&none, &pvis(1.0, -1.0, None), None).unwrap().is_empty());
        assert_eq!(check_profile(&none, &pvis(7.0, -2.0, para(10.0)), Some(6.0)).unwrap().len(), 1);
    }

    #[test]
    fn unsymmetric_and_circular_curves() {
        let a = road(Some(80.0));
        // Unsymmetric 30 + 50 on A 4: K = 80 / 4 = 20 (the whole length).
        let f = check_profile(&a, &pvis(2.0, -2.0, Some(VCurve::Unsymmetric { length_in: 30.0, length_out: 50.0 })), None).unwrap();
        assert_eq!(f.len(), 1);
        assert!((f[0].value - 20.0).abs() < 1e-9 && f[0].kind == ProfileCheckKind::CrestK);
        // Circular R 2000 on a crest: K = R / 100 = 20.
        let f = check_profile(&a, &pvis(2.0, -2.0, Some(VCurve::Circular { length: None, radius: Some(2000.0) })), None).unwrap();
        assert_eq!(f.len(), 1);
        assert!((f[0].value - 20.0).abs() < 1e-12, "{}", f[0].value);
        // R 3000 → K 30 passes at 80 (and L 120 ≥ 48).
        assert!(check_profile(&a, &pvis(2.0, -2.0, Some(VCurve::Circular { length: None, radius: Some(3000.0) })), None).unwrap().is_empty());
    }
}
