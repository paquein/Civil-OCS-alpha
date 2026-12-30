// SPDX-License-Identifier: GPL-3.0-or-later
//! Geometry warnings for an alignment: things that are legal but are not a
//! proper tangent - curve - tangent layout. Civil-OCS code (not ported from
//! Road). They warn only; nothing here blocks a save.

use super::{Alignment, Element};
use crate::Point;

/// A tangent shorter than this (m) between two other elements is "very
/// short". (A guess; the leader may change it.)
pub const SHORT_TANGENT: f64 = 5.0;

/// Two lines meeting at more than this many degrees are an angle point with
/// no curve.
pub const ANGLE_POINT_DEG: f64 = 0.01;

/// What is odd about the geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WarningKind {
    /// A curve or spiral joint that is not tangent (deflection in degrees).
    Kink { angle: f64 },
    /// Two curves (or a curve and a spiral of another group) meet with no
    /// tangent line between them.
    NoTangentBetween,
    /// A tangent line between two curves, shorter than [`SHORT_TANGENT`].
    ShortTangent { length: f64 },
    /// Two lines meet at an angle with no curve (deflection in degrees).
    AngleNoCurve { angle: f64 },
}

/// One warning, at a displayed station and a plan point for the marker.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeometryWarning {
    pub station: f64,
    pub point: Point,
    pub kind: WarningKind,
}

impl GeometryWarning {
    /// The warning as one line for a list.
    pub fn text(&self) -> String {
        match self.kind {
            WarningKind::Kink { angle } => format!("Kink of {angle:.2}° at station {}", crate::format::format_station(self.station, 2)),
            WarningKind::NoTangentBetween => format!("Curves with no tangent between at station {}", crate::format::format_station(self.station, 2)),
            WarningKind::ShortTangent { length } => format!("Very short tangent ({length:.3} m) at station {}", crate::format::format_station(self.station, 2)),
            WarningKind::AngleNoCurve { angle } => format!("Angle point of {angle:.2}° with no curve at station {}", crate::format::format_station(self.station, 2)),
        }
    }
}

fn is_curved(e: &Element) -> bool {
    !matches!(e, Element::Line(_))
}

/// Direction in and out of an element, as the kink check reads them.
fn dirs(e: &Element) -> (f64, f64) {
    match e {
        Element::Line(l) => (l.direction, l.direction),
        Element::Curve(c) => (c.dir_start, c.dir_end),
        Element::Spiral(s) => (s.direction_at(0.0), s.direction_at(s.length)),
    }
}

/// All the warnings for `a`, by station.
pub fn geometry_warnings(a: &Alignment) -> Vec<GeometryWarning> {
    use std::f64::consts::{PI, TAU};
    let els = &a.elements;
    let mut out = Vec::new();
    for w in els.windows(2) {
        let turn = ((dirs(&w[1]).0 - dirs(&w[0]).1 + PI).rem_euclid(TAU) - PI).to_degrees().abs();
        let (station, point) = (w[1].sta_start(), w[1].start());
        match (&w[0], &w[1]) {
            (Element::Line(_), Element::Line(_)) => {
                if turn > ANGLE_POINT_DEG {
                    out.push(GeometryWarning { station, point, kind: WarningKind::AngleNoCurve { angle: turn } });
                }
            }
            (x, y) => {
                if turn > crate::save_review::KINK_TOLERANCE_DEG {
                    out.push(GeometryWarning { station, point, kind: WarningKind::Kink { angle: turn } });
                }
                // Curved on both sides with no line between, other than a
                // curve and its own spiral.
                if is_curved(x) && is_curved(y) && !is_one_group(x, y) {
                    out.push(GeometryWarning { station, point, kind: WarningKind::NoTangentBetween });
                }
            }
        }
    }
    for i in 1..els.len().saturating_sub(1) {
        if let Element::Line(l) = &els[i] {
            if is_curved(&els[i - 1]) && is_curved(&els[i + 1]) && l.length < SHORT_TANGENT {
                let kind = WarningKind::ShortTangent { length: l.length };
                out.push(GeometryWarning { station: els[i].sta_start(), point: els[i].start(), kind });
            }
        }
    }
    out.sort_by(|x, y| x.station.total_cmp(&y.station));
    out
}

/// Whether the joint is inside one curve group: an entry spiral into its
/// curve, or a curve into its exit spiral. Any other joint of two curved
/// elements has no tangent line between them.
fn is_one_group(x: &Element, y: &Element) -> bool {
    match (x, y) {
        (Element::Spiral(s), Element::Curve(_)) => !s.radius_start.is_finite() && s.radius_end.is_finite(),
        (Element::Curve(_), Element::Spiral(s)) => s.radius_start.is_finite() && !s.radius_end.is_finite(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alignment::build::{from_pis, from_segments, Pi, Segment};
    use crate::alignment::AlignmentData;

    fn alignment(pis: &[Pi]) -> Alignment {
        Alignment::new(&AlignmentData { coord_geom: from_pis(pis).unwrap(), ..Default::default() }).unwrap()
    }
    fn pi(n: f64, e: f64, r: Option<f64>) -> Pi {
        Pi::new(Point::new(n, e), r)
    }

    #[test]
    fn a_clean_tangent_curve_tangent_has_no_warnings() {
        let a = alignment(&[pi(0.0, 0.0, None), pi(0.0, 100.0, Some(30.0)), pi(100.0, 100.0, None)]);
        assert!(geometry_warnings(&a).is_empty());
    }

    #[test]
    fn an_angle_point_with_no_curve_is_listed_at_its_station() {
        let a = alignment(&[pi(0.0, 0.0, None), pi(0.0, 100.0, None), pi(100.0, 100.0, None)]);
        let w = geometry_warnings(&a);
        assert_eq!(w.len(), 1);
        assert!((w[0].station - 100.0).abs() < 1e-9 && w[0].point.distance(Point::new(0.0, 100.0)) < 1e-9);
        let WarningKind::AngleNoCurve { angle } = w[0].kind else { panic!("{:?}", w[0]) };
        assert!((angle - 90.0).abs() < 1e-9);
        assert!(w[0].text().contains("Angle point") && w[0].text().contains("0+100.00"));
    }

    #[test]
    fn a_non_tangent_arc_is_a_kink() {
        let p = |x: f64, y: f64| Point::new(y, x);
        let b = (std::f64::consts::FRAC_PI_2 / 4.0).tan();
        let segs = vec![
            Segment { start: p(0.0, 0.0), end: p(100.0, 0.0), bulge: 0.0 },
            Segment { start: p(100.0, 0.0), end: p(200.0, 0.0), bulge: -b },
        ];
        let a = Alignment::new(&AlignmentData { coord_geom: from_segments(&segs).unwrap(), ..Default::default() }).unwrap();
        let w = geometry_warnings(&a);
        assert_eq!(w.len(), 1);
        let WarningKind::Kink { angle } = w[0].kind else { panic!("{:?}", w[0]) };
        assert!((angle - 45.0).abs() < 1e-9 && (w[0].station - 100.0).abs() < 1e-9);
    }

    #[test]
    fn curves_with_no_tangent_between_and_a_very_short_tangent() {
        // Two 90° corners 20 m apart with R 10: tangents 10 + 10 leave no line.
        let touching = alignment(&[pi(0.0, 0.0, None), pi(0.0, 100.0, Some(10.0)), pi(20.0, 100.0, Some(10.0)), pi(20.0, 0.0, None)]);
        let w = geometry_warnings(&touching);
        assert_eq!(w.len(), 1, "{w:?}");
        assert_eq!(w[0].kind, WarningKind::NoTangentBetween);
        // 3 m of tangent left between them.
        let short = alignment(&[pi(0.0, 0.0, None), pi(0.0, 100.0, Some(10.0)), pi(23.0, 100.0, Some(10.0)), pi(23.0, 0.0, None)]);
        let w = geometry_warnings(&short);
        assert_eq!(w.len(), 1, "{w:?}");
        let WarningKind::ShortTangent { length } = w[0].kind else { panic!("{:?}", w[0]) };
        assert!((length - 3.0).abs() < 1e-9);
        // 10 m is a fine tangent.
        let fine = alignment(&[pi(0.0, 0.0, None), pi(0.0, 100.0, Some(10.0)), pi(30.0, 100.0, Some(10.0)), pi(30.0, 0.0, None)]);
        assert!(geometry_warnings(&fine).is_empty());
    }
}
