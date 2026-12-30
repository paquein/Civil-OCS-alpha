// SPDX-License-Identifier: GPL-3.0-or-later
//! Design checks of an alignment against its design speeds, like Civil 3D's
//! design check sets with AASHTO 2011 metric criteria. Road has no such
//! feature. Each element is checked at the design speed that applies at its
//! start (as Civil 3D does); elements before the first design speed are not
//! checked.
//!
//! - Curve: radius ≥ Rmin = V² / (127 · (e_max/100 + f_max)).
//! - Spiral: length ≥ the larger of √(24 · p_min · R) with p_min = 0.20 m
//!   (AASHTO eq. 3-28) and 0.0214 · V³ / (R · C) with C = 1.2 m/s³
//!   (eq. 3-29), R the radius at its sharp end.
//! - Line between two curves turning the same way (a broken-back curve):
//!   length ≥ the distance travelled in 15 s at the design speed. This is
//!   our choice, a common guideline; Civil 3D checks only what its criteria
//!   file says.

use super::{Alignment, Element, Rotation};
use crate::superelevation::min_radius_for;

/// AASHTO's minimum lateral shift of a spiral (m).
pub const SPIRAL_P_MIN: f64 = 0.20;
/// AASHTO's maximum rate of change of lateral acceleration (m/s³).
pub const SPIRAL_C: f64 = 1.2;
/// Seconds of travel a broken-back tangent should give.
pub const BROKEN_BACK_SECONDS: f64 = 15.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckKind {
    /// A curve sharper than the minimum radius.
    CurveRadius,
    /// A spiral shorter than the minimum length.
    SpiralLength,
    /// A tangent between two curves turning the same way that is too short.
    BrokenBackTangent,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CheckFailure {
    /// Index into the alignment's elements (0-based).
    pub element: usize,
    pub kind: CheckKind,
    /// Displayed start station of the element.
    pub station: f64,
    /// The element's radius or length (m).
    pub value: f64,
    /// The minimum it should have (m).
    pub required: f64,
    /// Design speed it was checked at (km/h).
    pub speed: f64,
}

/// Minimum spiral length (m) for a speed (km/h) and curve radius (m).
pub fn min_spiral_length(speed_kmh: f64, radius: f64) -> f64 {
    let offset = (24.0 * SPIRAL_P_MIN * radius).sqrt();
    let comfort = 0.0214 * speed_kmh.powi(3) / (radius * SPIRAL_C);
    offset.max(comfort)
}

/// Minimum broken-back tangent length (m) for a speed (km/h).
pub fn min_broken_back_tangent(speed_kmh: f64) -> f64 {
    speed_kmh / 3.6 * BROKEN_BACK_SECONDS
}

fn rotation(e: &Element) -> Option<Rotation> {
    match e {
        Element::Line(_) => None,
        Element::Curve(c) => Some(c.rotation),
        Element::Spiral(s) => Some(s.rotation),
    }
}

/// Every failed check of `a`, in element order. `e_max` (%) is for the
/// minimum radius: the alignment's superelevation e_max, or 6%.
pub fn check(a: &Alignment, e_max: f64) -> Vec<CheckFailure> {
    let mut out = Vec::new();
    for (i, e) in a.elements.iter().enumerate() {
        let Some(speed) = a.speed_at(a.station_to_internal(e.sta_start())) else { continue };
        let fail = |kind, value: f64, required: f64| {
            (value < required - 1e-9).then_some(CheckFailure { element: i, kind, station: e.sta_start(), value, required, speed })
        };
        let failure = match e {
            Element::Curve(c) => fail(CheckKind::CurveRadius, c.radius, min_radius_for(speed, e_max)),
            Element::Spiral(s) => {
                let r = s.radius_start.min(s.radius_end);
                fail(CheckKind::SpiralLength, s.length, min_spiral_length(speed, r))
            }
            Element::Line(l) => {
                let before = i.checked_sub(1).and_then(|k| rotation(&a.elements[k]));
                let after = a.elements.get(i + 1).and_then(rotation);
                match (before, after) {
                    (Some(x), Some(y)) if x == y => fail(CheckKind::BrokenBackTangent, l.length, min_broken_back_tangent(speed)),
                    _ => None,
                }
            }
        };
        out.extend(failure);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alignment::build::{from_pis, Pi};
    use crate::alignment::{AlignmentData, DesignSpeed};
    use crate::Point;

    fn close(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() <= tol, "{a} != {b}");
    }

    fn alignment(pis: &[Pi], speeds: &[(f64, f64)]) -> Alignment {
        let design_speeds = speeds.iter().map(|&(station, speed_kmh)| DesignSpeed { station, speed_kmh }).collect();
        Alignment::new(&AlignmentData { sta_start: Some(1000.0), coord_geom: from_pis(pis).unwrap(), design_speeds, ..Default::default() }).unwrap()
    }

    fn pi(n: f64, e: f64, r: Option<f64>) -> Pi {
        Pi::new(Point::new(n, e), r)
    }

    /// North 500 m, then 45° right on `r`.
    fn one_curve(r: f64, speeds: &[(f64, f64)]) -> Alignment {
        alignment(&[pi(0.0, 0.0, None), pi(500.0, 0.0, Some(r)), pi(1000.0, 500.0, None)], speeds)
    }

    #[test]
    fn speed_table() {
        let a = one_curve(200.0, &[(1300.0, 60.0), (1100.0, 80.0)]);
        // Sorted by station; internal = displayed here.
        assert_eq!(a.design_speeds, [(1100.0, 80.0), (1300.0, 60.0)]);
        assert_eq!(a.speed_at(1000.0), None);
        assert_eq!(a.speed_at(1099.99), None);
        assert_eq!(a.speed_at(1100.0), Some(80.0));
        assert_eq!(a.speed_at(1299.99), Some(80.0));
        assert_eq!(a.speed_at(1300.0), Some(60.0));
        assert_eq!(a.speed_at(5000.0), Some(60.0));
    }

    #[test]
    fn curve_radius() {
        let f = check(&one_curve(200.0, &[(1000.0, 80.0)]), 6.0);
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].element, f[0].kind, f[0].speed), (1, CheckKind::CurveRadius, 80.0));
        close(f[0].value, 200.0, 1e-9);
        close(f[0].required, 251.97, 0.01);
        close(f[0].station, 1000.0 + 500.0 - 200.0 * (std::f64::consts::PI / 8.0).tan(), 1e-6);
        assert!(check(&one_curve(200.0, &[(1000.0, 60.0)]), 6.0).is_empty());
        // The speed at the curve's start counts: 60 from just before it.
        assert!(check(&one_curve(200.0, &[(1000.0, 80.0), (1400.0, 60.0)]), 6.0).is_empty());
        // No speed there: no check.
        assert!(check(&one_curve(200.0, &[]), 6.0).is_empty());
        // A higher e_max allows a sharper curve: 80 km/h at 10% → 229 m.
        close(min_radius_for(80.0, 10.0), 6400.0 / (127.0 * 0.24), 1e-9);
    }

    #[test]
    fn spiral_length() {
        // R 300 at 80 km/h: √(24·0.2·300) = 37.947 m; 0.0214·80³/(300·1.2) = 30.436 m.
        close(min_spiral_length(80.0, 300.0), 1440f64.sqrt(), 1e-12);
        close(0.0214 * 512_000.0 / 360.0, 30.4356, 1e-4);
        // At 120 km/h on R 300 the comfort term governs: 102.72 m.
        close(min_spiral_length(120.0, 300.0), 0.0214 * 1_728_000.0 / 360.0, 1e-9);
        let mut p = pi(500.0, 0.0, Some(300.0));
        (p.spiral_in, p.spiral_out) = (30.0, 40.0);
        let a = alignment(&[pi(0.0, 0.0, None), p, pi(1000.0, 500.0, None)], &[(1000.0, 80.0)]);
        let f = check(&a, 6.0);
        // Only the 30 m entry spiral is short; the curve (R 300 > 252) and the 40 m exit pass.
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!((f[0].element, f[0].kind), (1, CheckKind::SpiralLength));
        close(f[0].value, 30.0, 1e-9);
        close(f[0].required, 37.947, 1e-3);
    }

    #[test]
    fn broken_back() {
        close(min_broken_back_tangent(80.0), 333.333, 1e-3);
        // Two right curves with a short tangent between them, then a left one.
        let a = alignment(
            &[
                pi(0.0, 0.0, None),
                pi(400.0, 0.0, Some(300.0)),
                pi(700.0, 300.0, Some(300.0)),
                pi(700.0, 900.0, Some(300.0)),
                pi(1200.0, 1400.0, None),
            ],
            &[(1000.0, 60.0)],
        );
        let kinds: Vec<&str> = a.elements.iter().map(Element::type_name).collect();
        assert_eq!(kinds, ["Line", "Curve", "Line", "Curve", "Line", "Curve", "Line"]);
        let f = check(&a, 6.0);
        // Line 3 is between two right curves; line 5 is between a right and a left one.
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!((f[0].element, f[0].kind), (2, CheckKind::BrokenBackTangent));
        close(f[0].value, a.elements[2].length(), 1e-9);
        close(f[0].required, 250.0, 1e-9);
    }

    #[test]
    fn old_json_loads() {
        let d: AlignmentData = serde_json::from_str(r#"{"name":"A","CoordGeom":[{"Type":"Line","Start":[0,0],"End":[100,0]}]}"#).unwrap();
        assert!(d.design_speeds.is_empty());
        assert!(!serde_json::to_string(&d).unwrap().contains("designSpeeds"));
        let d = AlignmentData { design_speeds: vec![DesignSpeed { station: 0.0, speed_kmh: 80.0 }], ..d };
        let back: AlignmentData = serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();
        assert_eq!(back, d);
    }

    #[test]
    fn reverse_and_restation_keep_the_table() {
        let a = one_curve(200.0, &[(1000.0, 80.0), (1300.0, 60.0)]);
        let d = AlignmentData { sta_start: Some(1000.0), coord_geom: from_pis(&[pi(0.0, 0.0, None), pi(500.0, 0.0, Some(200.0)), pi(1000.0, 500.0, None)]).unwrap(), design_speeds: vec![DesignSpeed { station: 1000.0, speed_kmh: 80.0 }, DesignSpeed { station: 1300.0, speed_kmh: 60.0 }], ..Default::default() };
        let l = a.length;
        // Reversed: 60 km/h on the first L − 300 m, then 80.
        let r = crate::alignment::build::reverse(&d).unwrap();
        assert_eq!(r.design_speeds.len(), 2);
        close(r.design_speeds[0].station, 1000.0, 1e-9);
        assert_eq!(r.design_speeds[0].speed_kmh, 60.0);
        close(r.design_speeds[1].station, 1000.0 + l - 300.0, 1e-6);
        assert_eq!(r.design_speeds[1].speed_kmh, 80.0);
        // Twice is the original.
        let rr = crate::alignment::build::reverse(&r).unwrap();
        for (x, y) in rr.design_speeds.iter().zip(&d.design_speeds) {
            close(x.station, y.station, 1e-6);
            assert_eq!(x.speed_kmh, y.speed_kmh);
        }
        // A gap before the first speed takes the first speed when reversed.
        let g = AlignmentData { design_speeds: vec![DesignSpeed { station: 1100.0, speed_kmh: 80.0 }], ..d.clone() };
        let gr = crate::alignment::build::reverse(&g).unwrap();
        assert_eq!(gr.design_speeds, [DesignSpeed { station: 1000.0, speed_kmh: 80.0 }]);
        // Restationing keeps them in place along the alignment.
        let st = crate::alignment::restation(&d, 2000.0, &[]).unwrap();
        close(st.design_speeds[0].station, 2000.0, 1e-9);
        close(st.design_speeds[1].station, 2300.0, 1e-9);
        let eq = crate::alignment::EquationAt { at: 100.0, ahead: 5000.0, desc: None };
        let st = crate::alignment::restation(&d, 1000.0, &[eq]).unwrap();
        close(st.design_speeds[0].station, 1000.0, 1e-9);
        close(st.design_speeds[1].station, 5200.0, 1e-9);
        let b = Alignment::new(&st).unwrap();
        assert_eq!(b.speed_at(b.internal_start() + 299.0), Some(80.0));
        assert_eq!(b.speed_at(b.internal_start() + 300.0), Some(60.0));
    }
}
