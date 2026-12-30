// SPDX-License-Identifier: GPL-3.0-or-later
//! Section, uniform/critical flow, jump and design tests. Golden values
//! cite their textbook example; the rest are consistency checks.

use super::*;
use std::f64::consts::PI;

const SI: Units = Units::si();
const US: Units = Units::us();

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

macro_rules! assert_close {
    ($a:expr, $b:expr, $tol:expr) => {{
        let (a, b): (f64, f64) = ($a, $b);
        assert!(close(a, b, $tol), "{} = {a}, expected {b} ± {}", stringify!($a), $tol);
    }};
}

fn prism(shape: Shape, n: f64) -> PrismaticSection {
    PrismaticSection::new(shape, n).unwrap()
}

/// Chow, Open-Channel Hydraulics, Example 6.2 (also the channel of
/// Example 10.1): trapezoid b = 20 ft, z = 2, n = 0.025, S0 = 0.0016,
/// Q = 400 ft³/s.
fn chow_channel() -> PrismaticSection {
    prism(Shape::trapezoidal(20.0, 2.0), 0.025)
}

// ---------------------------------------------------------------- sections

#[test]
fn trapezoid_geometry_closed_form() {
    let s = prism(Shape::Trapezoidal { b: 3.0, zl: 1.0, zr: 2.0 }, 0.015);
    let p = s.props(1.5, &SI);
    assert_close!(p.area, 3.0 * 1.5 + 3.0 * 1.5 * 1.5 / 2.0, 1e-12);
    assert_close!(p.wetted_perimeter, 3.0 + 1.5 * (2f64.sqrt() + 5f64.sqrt()), 1e-12);
    assert_close!(p.top_width, 3.0 + 3.0 * 1.5, 1e-12);
    assert_close!(p.hydraulic_depth, p.area / p.top_width, 1e-12);
    let k = 1.0 / 0.015 * p.area * (p.area / p.wetted_perimeter).powf(2.0 / 3.0);
    assert_close!(p.conveyance, k, 1e-9);
    assert_eq!(p.alpha, 1.0);
}

#[test]
fn circle_full_half_and_centroid() {
    let s = prism(Shape::Circular { d: 2.0 }, 0.013);
    let half = s.props(1.0, &SI);
    assert_close!(half.area, PI / 2.0, 1e-12);
    assert_close!(half.wetted_perimeter, PI, 1e-12);
    assert_close!(half.top_width, 2.0, 1e-12);
    // Semicircle centroid 4r/(3π) below the diameter.
    assert_close!(half.centroid_depth, 4.0 / (3.0 * PI), 1e-12);
    let full = s.props(2.0, &SI);
    assert_close!(full.area, PI, 1e-12);
    assert_close!(full.top_width, 0.0, 1e-12);
    assert_close!(full.centroid_depth, 1.0, 1e-12);
    assert!(full.hydraulic_depth.is_infinite());
}

#[test]
fn parabola_from_top_width() {
    let shape = Shape::parabolic_from_top_width(4.0, 1.0);
    let (a, _, t, m) = shape.geometry(1.0);
    assert_close!(t, 4.0, 1e-12);
    assert_close!(a, 2.0 / 3.0 * 4.0, 1e-12);
    assert_close!(m / a, 0.4, 1e-12);
    // At a quarter of the depth the top width halves (T ∝ √y).
    assert_close!(shape.geometry(0.25).2, 2.0, 1e-12);
}

/// Dense polyline of a shape's boundary for the irregular solver.
fn polyline(shape: Shape, h: f64, n: usize) -> Vec<(f64, f64)> {
    match shape {
        Shape::Circular { d } | Shape::UShaped { d } => {
            let r = d / 2.0;
            let mut pts = vec![];
            if matches!(shape, Shape::UShaped { .. }) {
                pts.push((0.0, h));
            }
            for i in 0..=n {
                let a = PI + PI * i as f64 / n as f64; // 180°..360°: lower half
                pts.push((r + r * a.cos(), r + r * a.sin()));
            }
            if matches!(shape, Shape::UShaped { .. }) {
                pts.push((d, h));
            }
            pts
        }
        Shape::Parabolic { focal } => {
            let half = (4.0 * focal * h).sqrt();
            (0..=n)
                .map(|i| {
                    let x = -half + 2.0 * half * i as f64 / n as f64;
                    (x + half, x * x / (4.0 * focal))
                })
                .collect()
        }
        Shape::Trapezoidal { b, zl, zr } => vec![(0.0, h), (zl * h, 0.0), (zl * h + b, 0.0), (zl * h + b + zr * h, h)],
        _ => unreachable!(),
    }
}

#[test]
fn irregular_matches_prismatic_shapes() {
    let cases = [
        (Shape::Trapezoidal { b: 3.0, zl: 1.5, zr: 0.5 }, 1e-11, 0.8),
        (Shape::Parabolic { focal: 0.7 }, 1e-5, 0.9),
        (Shape::UShaped { d: 1.2 }, 2e-5, 0.9),
    ];
    for (shape, tol, y) in cases {
        let h = 2.0;
        let pts = polyline(shape, h, 4000);
        let x1 = pts.last().unwrap().0;
        let irr = IrregularSection::new(pts, 0.0, x1, 0.02, 0.02, 0.02).unwrap();
        let (a, p, t, m) = shape.geometry(y);
        let q = irr.props(y, &SI);
        assert_close!(q.area, a, tol * a.max(1.0));
        assert_close!(q.wetted_perimeter, p, tol * p.max(1.0));
        assert_close!(q.top_width, t, tol * t.max(1.0) * 10.0);
        assert_close!(q.centroid_depth, m / a, tol * 10.0);
        assert!(!q.extended);
    }
    // Circle, partly full above the centre: compare a closed polyline's
    // lower half below the centre only (the irregular section is open).
    let shape = Shape::Circular { d: 1.0 };
    let irr = IrregularSection::new(polyline(shape, 0.5, 4000), 0.0, 1.0, 0.013, 0.013, 0.013).unwrap();
    let (a, p, t, _) = shape.geometry(0.3);
    let q = irr.props(0.3, &SI);
    assert_close!(q.area, a, 1e-6);
    assert_close!(q.wetted_perimeter, p, 1e-6);
    assert_close!(q.top_width, t, 1e-5);
}

/// Narrow deep channel (vertical walls, 10 m wide, 3 m deep) between two
/// 200 m flat overbanks at elevation 3.
fn compound() -> IrregularSection {
    let pts = vec![(0.0, 3.0), (200.0, 3.0), (200.0, 0.0), (210.0, 0.0), (210.0, 3.0), (410.0, 3.0)];
    IrregularSection::new(pts, 200.0, 210.0, 0.035, 0.025, 0.035).unwrap()
}

#[test]
fn irregular_subdivided_conveyance_and_alpha() {
    let s = compound();
    let p = s.props_at_ws(4.0, &SI);
    // LOB: 200 x 1 m, perimeter 200 m of ground + 1 m extended end wall.
    let k_ob = 1.0 / 0.035 * 200.0 * (200.0f64 / 201.0).powf(2.0 / 3.0);
    // Channel: 10 x 4 m; wetted floor 10 m + both 3 m walls.
    let k_ch = 1.0 / 0.025 * 40.0 * (40.0f64 / 16.0).powf(2.0 / 3.0);
    assert_close!(p.lob.conveyance, k_ob, 1e-9);
    assert_close!(p.rob.conveyance, k_ob, 1e-9);
    assert_close!(p.channel.conveyance, k_ch, 1e-9);
    assert_close!(p.conveyance, 2.0 * k_ob + k_ch, 1e-9);
    assert_close!(p.area, 440.0, 1e-9);
    assert_close!(p.top_width, 410.0, 1e-9);
    assert_close!(p.wetted_perimeter, 201.0 * 2.0 + 16.0, 1e-9);
    let kt = 2.0 * k_ob + k_ch;
    let alpha = (2.0 * k_ob.powi(3) / 200f64.powi(2) + k_ch.powi(3) / 40f64.powi(2)) * 440f64.powi(2) / kt.powi(3);
    assert_close!(p.alpha, alpha, 1e-9);
    assert!(p.alpha > 1.5);
    assert!(p.extended, "water above both ends extends them vertically (HEC-RAS)");
    // In-bank flow: one element, α = 1, not extended.
    let low = s.props_at_ws(2.0, &SI);
    assert_close!(low.alpha, 1.0, 1e-12);
    assert!(!low.extended);
    assert_close!(low.wetted_perimeter, 14.0, 1e-12);
}

#[test]
fn composite_channel_n_with_steep_sides() {
    // V-ish channel with steep sides (1:1) and two n values: HEC-RAS
    // eq. 2-6 composite n = (Σ P n^1.5 / P)^(2/3), one channel element.
    let pts = vec![(0.0, 2.0), (2.0, 0.0), (4.0, 2.0)];
    let s = IrregularSection::with_n_values(pts, 0.0, 4.0, vec![(0.0, 0.02), (2.0, 0.04)]).unwrap();
    let p = s.props(1.0, &SI);
    let side = 2f64.sqrt();
    let nc = ((side * 0.02f64.powf(1.5) + side * 0.04f64.powf(1.5)) / (2.0 * side)).powf(2.0 / 3.0);
    let k = 1.0 / nc * 1.0 * (1.0 / (2.0 * side)).powf(2.0 / 3.0);
    assert_close!(p.conveyance, k, 1e-9);
    assert_close!(p.alpha, 1.0, 1e-12);
}

#[test]
fn irregular_rejects_bad_input() {
    assert!(IrregularSection::new(vec![(0.0, 1.0)], 0.0, 0.0, 0.03, 0.03, 0.03).is_err());
    assert!(IrregularSection::new(vec![(0.0, 1.0), (-1.0, 0.0)], 0.0, 0.0, 0.03, 0.03, 0.03).is_err());
    assert!(IrregularSection::new(vec![(0.0, 1.0), (1.0, 0.0)], 0.5, 2.0, 0.03, 0.03, 0.03).is_err());
    assert!(IrregularSection::new(vec![(0.0, 1.0), (1.0, 0.0)], 0.0, 1.0, 0.0, 0.03, 0.03).is_err());
    assert!(PrismaticSection::new(Shape::Rectangular { b: -1.0 }, 0.013).is_err());
    assert!(PrismaticSection::new(Shape::Rectangular { b: 1.0 }, 0.0).is_err());
}

// ---------------------------------------------------------------- uniform

#[test]
fn chow_example_6_2_normal_depth() {
    // Chow Example 6.2: yn = 3.36 ft.
    let s = chow_channel();
    let yn = normal_depth(&s, 400.0, 0.0016, &US).unwrap();
    assert_eq!(yn.depths.len(), 1);
    assert_close!(yn.depth(), 3.36, 0.005);
    // Manning at yn gives Q back.
    assert_close!(manning_discharge(&s, yn.depth(), 0.0016, &US), 400.0, 1e-7);
}

#[test]
fn normal_depth_gives_q_back_on_every_shape() {
    let shapes = [
        Shape::Rectangular { b: 2.0 },
        Shape::Trapezoidal { b: 1.0, zl: 1.5, zr: 0.5 },
        Shape::triangular(1.0),
        Shape::Parabolic { focal: 0.5 },
        Shape::UShaped { d: 1.0 },
        Shape::Circular { d: 2.0 },
    ];
    for shape in shapes {
        let s = prism(shape, 0.014);
        let yn = normal_depth(&s, 1.5, 0.002, &SI).unwrap();
        for &y in &yn.depths {
            assert_close!(manning_discharge(&s, y, 0.002, &SI), 1.5, 1e-8);
        }
        assert_close!(manning_velocity(&s, yn.depth(), 0.002, &SI) * s.props(yn.depth(), &SI).area, 1.5, 1e-8);
    }
}

#[test]
fn circular_capacity_near_0_938_d() {
    // Partly-full circular pipe: Q is largest at y/D = 0.938, about 1.076
    // times the full-pipe flow (Chow ch. 6, circular sections; any sewer design text).
    let (d, n, s): (f64, f64, f64) = (1.0, 0.013, 0.001);
    let sec = prism(Shape::Circular { d }, n);
    let q_full = 1.0 / n * (PI * d * d / 4.0) * (d / 4.0f64).powf(2.0 / 3.0) * s.sqrt();
    let cap = capacity(&sec, s, &SI).unwrap();
    assert_close!(cap.depth / d, 0.938, 0.001);
    assert_close!(cap.q / q_full, 1.076, 0.001);
    // Between Qfull and Qmax: two normal depths, on either side of 0.938 D.
    let two = normal_depth(&sec, 1.04 * q_full, s, &SI).unwrap();
    assert_eq!(two.depths.len(), 2, "{:?}", two.depths);
    assert!(two.depths[0] < cap.depth && two.depths[1] > cap.depth);
    for &y in &two.depths {
        assert_close!(manning_discharge(&sec, y, s, &SI), 1.04 * q_full, 1e-8);
    }
    // Below Qfull: one.
    assert_eq!(normal_depth(&sec, 0.9 * q_full, s, &SI).unwrap().depths.len(), 1);
    // Above Qmax: no solution, capacity reported.
    match normal_depth(&sec, 1.1 * q_full, s, &SI) {
        Err(HydError::AboveCapacity { q_max }) => assert_close!(q_max, cap.q, 1e-9),
        other => panic!("{other:?}"),
    }
}

#[test]
fn normal_depth_rejects_flat_slope() {
    let s = chow_channel();
    assert!(normal_depth(&s, 10.0, 0.0, &SI).is_err());
    assert!(normal_depth(&s, -1.0, 0.001, &SI).is_err());
}

// ---------------------------------------------------------------- critical

#[test]
fn rectangular_critical_depth_closed_form() {
    // yc = (q²/g)^(1/3) and Emin = 1.5 yc (Chow ch. 3, rectangular sections).
    let s = prism(Shape::Rectangular { b: 3.0 }, 0.015);
    let yc = critical_depth(&s, 6.0, &SI).unwrap();
    let exact = (2.0f64 * 2.0 / 9.81).cbrt();
    assert_close!(yc, exact, 1e-9);
    assert_close!(critical_depth_rectangular(2.0, &SI), exact, 1e-15);
    assert_close!(froude(&s, 6.0, yc, &SI), 1.0, 1e-7);
    let (_, emin) = minimum_energy(&s, 6.0, &SI).unwrap();
    assert_close!(emin, 1.5 * yc, 1e-9);
    // Gravity is a parameter.
    let g = Units::with_g(9.80665);
    assert_close!(critical_depth(&s, 6.0, &g).unwrap(), (4.0f64 / 9.80665).cbrt(), 1e-9);
}

#[test]
fn chow_example_10_1_critical_depth() {
    // Chow Example 10.1 channel with α = 1.10: yc = 2.212 ft (Fr = 1 with
    // α), recomputed independently in Python.
    let s = chow_channel().with_alpha(1.10);
    let yc = critical_depth(&s, 400.0, &US).unwrap();
    assert_close!(yc, 2.212, 0.002);
    assert_close!(froude(&s, 400.0, yc, &US), 1.0, 1e-6);
}

#[test]
fn energy_minimum_is_at_critical_depth() {
    for shape in [Shape::trapezoidal(1.0, 1.5), Shape::Circular { d: 1.5 }, Shape::Parabolic { focal: 0.3 }, Shape::triangular(2.0)] {
        let s = prism(shape, 0.015);
        let q = 1.2;
        let yc = critical_depth(&s, q, &SI).unwrap();
        let e = specific_energy(&s, q, yc, &SI);
        assert!(e < specific_energy(&s, q, yc * 1.01, &SI));
        assert!(e < specific_energy(&s, q, yc * 0.99, &SI));
        assert_close!(froude(&s, q, yc, &SI), 1.0, 1e-6);
        let top = (3.0 * yc).min(s.max_depth().map_or(f64::INFINITY, |d| 0.99 * d));
        let curve = energy_curve(&s, q, yc * 0.3, top, 200, &SI);
        let min = curve.iter().map(|c| c.1).fold(f64::INFINITY, f64::min);
        assert!(min >= e - 1e-12);
    }
}

#[test]
fn compound_section_has_several_critical_depths() {
    let s = compound();
    let c = critical_depths(&s, 100.0, &SI).unwrap();
    assert!(c.depths.len() >= 2, "{:?}", c.depths);
    // The in-channel one is the 10 m rectangle's (q²/g)^(1/3).
    assert_close!(c.depths[0], (10.0f64 * 10.0 / 9.81).cbrt(), 1e-7);
    // HEC-RAS's primary: the valid minimum with the lowest energy.
    let e = |y: f64| specific_energy(&s, 100.0, y, &SI);
    let best = c.depths.iter().copied().filter(|&y| !s.props(y, &SI).extended).min_by(|a, b| e(*a).total_cmp(&e(*b))).unwrap();
    assert_close!(c.primary, best, 0.0);
    assert!(c.depths.iter().all(|&y| e(y) >= e(c.primary) || s.props(y, &SI).extended));
    assert!(c.depths[1] > 3.0, "the second is with the overbanks flowing");
}

#[test]
fn critical_slope_gives_critical_normal_depth() {
    let s = prism(Shape::trapezoidal(2.0, 1.0), 0.016);
    let q = 3.0;
    let sc = critical_slope(&s, q, &SI).unwrap();
    let yn = normal_depth(&s, q, sc, &SI).unwrap().depth();
    assert_close!(yn, critical_depth(&s, q, &SI).unwrap(), 1e-7);
}

#[test]
fn regime_from_froude() {
    assert_eq!(regime(0.5), Regime::Subcritical);
    assert_eq!(regime(1.0002), Regime::Critical);
    assert_eq!(regime(2.0), Regime::Supercritical);
}

#[test]
fn alternate_depths_share_energy() {
    let s = prism(Shape::trapezoidal(2.0, 1.0), 0.016);
    let q = 4.0;
    let e = specific_energy(&s, q, 0.25, &SI);
    let alt = alternate_depths(&s, q, e, &SI).unwrap();
    assert_close!(alt.supercritical.unwrap(), 0.25, 1e-9);
    let y2 = alt.subcritical.unwrap();
    assert!(y2 > alt.critical);
    assert_close!(specific_energy(&s, q, y2, &SI), e, 1e-9);
    assert!(alternate_depths(&s, q, 0.1, &SI).is_err(), "below Emin");
}

// ---------------------------------------------------------------- jump

#[test]
fn belanger_jump_rectangular() {
    // Bélanger (Chow ch. 15): y2/y1 = (√(1+8Fr1²) − 1)/2, and for a
    // rectangle ΔE = (y2 − y1)³ / (4 y1 y2) (Chow ch. 15).
    let s = prism(Shape::Rectangular { b: 2.0 }, 0.014);
    let (q, y1) = (10.0, 0.3);
    let j = hydraulic_jump(&s, q, y1, &SI).unwrap();
    let fr1 = (q / (2.0 * y1)) / (9.81 * y1).sqrt();
    assert_close!(j.fr1, fr1, 1e-12);
    assert_close!(j.y2, belanger(y1, fr1), 1e-9);
    assert_close!(j.energy_loss, (j.y2 - y1).powi(3) / (4.0 * y1 * j.y2), 1e-9);
    assert_eq!(j.kind, JumpKind::Strong);
    assert!(j.fr2 < 1.0);
    assert_close!(j.length_silvester.unwrap(), 9.75 * y1 * (fr1 - 1.0).powf(1.01), 1e-12);
    assert_close!(j.length_usbr, 6.1 * j.y2, 1e-12);
    assert!(hydraulic_jump(&s, q, 3.0, &SI).is_err(), "subcritical y1");
}

#[test]
fn trapezoidal_jump_conserves_specific_force() {
    let s = prism(Shape::trapezoidal(1.5, 1.0), 0.015);
    let (q, y1) = (6.0, 0.35);
    let j = hydraulic_jump(&s, q, y1, &SI).unwrap();
    assert_close!(specific_force(&s, q, j.y2, &SI), specific_force(&s, q, y1, &SI), 1e-9);
    assert!(j.y2 > critical_depth(&s, q, &SI).unwrap());
    assert!(j.length_silvester.is_none());
    // Conjugate of the conjugate is the start depth.
    assert_close!(conjugate_depth(&s, q, j.y2, &SI).unwrap(), y1, 1e-8);
}

#[test]
fn jump_classes() {
    assert_eq!(jump_kind(0.9), None);
    assert_eq!(jump_kind(1.5), Some(JumpKind::Undular));
    assert_eq!(jump_kind(2.0), Some(JumpKind::Weak));
    assert_eq!(jump_kind(3.0), Some(JumpKind::Oscillating));
    assert_eq!(jump_kind(6.0), Some(JumpKind::Steady));
}

// ---------------------------------------------------------------- design

#[test]
fn best_hydraulic_sections() {
    // Chow ch. 7 (best hydraulic sections): best trapezoid b/y = 2(√(1+z²) − z), R = y/2;
    // half-hexagon z = 1/√3; rectangle b = 2y; triangle z = 1.
    let (q, n, s) = (5.0, 0.014, 0.0008);
    for z in [0.0, 1.0 / 3f64.sqrt(), 1.0, 1.5, 2.0] {
        let d = best_trapezoid(q, n, s, z, &SI).unwrap();
        assert_close!(d.b / d.y, 2.0 * ((1.0 + z * z).sqrt() - z), 1e-9);
        assert_close!(d.hydraulic_radius, d.y / 2.0, 1e-9);
        let sec = prism(Shape::trapezoidal(d.b, z), n);
        assert_close!(manning_discharge(&sec, d.y, s, &SI), q, 1e-7);
    }
    let r = best_rectangle(q, n, s, &SI).unwrap();
    assert_close!(r.b, 2.0 * r.y, 1e-9);
    let t = best_triangle(q, n, s, &SI).unwrap();
    assert_eq!(t.b, 0.0);
    assert_close!(t.hydraulic_radius, t.y / (2.0 * 2f64.sqrt()), 1e-9);
    // Among trapezoids of z = 1.5 the best ratio has the least perimeter.
    let best = best_trapezoid(q, n, s, 1.5, &SI).unwrap();
    for ratio in [0.3, 0.5, 1.0, 2.0] {
        let other = design_for_ratio(q, n, s, 1.5, 1.5, ratio, &SI).unwrap();
        assert!(other.area >= best.area - 1e-9);
    }
    assert_close!(min_infiltration_ratio(1.0), 4.0 * (2f64.sqrt() - 1.0), 1e-15);
}

#[test]
fn design_bottom_width_for_depth() {
    let (q, n, s) = (3.0, 0.025, 0.001);
    let d = design_bottom_width(q, n, s, 1.0, 1.5, 0.9, &SI).unwrap();
    let sec = prism(Shape::Trapezoidal { b: d.b, zl: 1.0, zr: 1.5 }, n);
    assert_close!(manning_discharge(&sec, 0.9, s, &SI), q, 1e-7);
    assert!(design_bottom_width(q, n, s, 2.0, 2.0, 5.0, &SI).is_err(), "too deep even with b = 0");
}

#[test]
fn design_for_a_velocity() {
    let (q, n, s, z, v) = (4.0, 0.016, 0.0006, 1.0, 0.9);
    let ds = design_for_velocity(q, v, n, s, z, z, &SI).unwrap();
    assert!(!ds.is_empty());
    for d in &ds {
        assert_close!(d.velocity, v, 1e-9);
        let sec = prism(Shape::trapezoidal(d.b, z), n);
        assert_close!(manning_discharge(&sec, d.y, s, &SI), q, 1e-7);
    }
    // Too fast for any section of that area: no solution.
    assert!(design_for_velocity(q, 5.0, n, s, z, z, &SI).is_err());
    let sec = prism(Shape::trapezoidal(ds[0].b, z), n);
    let (_, vv, ok) = check_velocity(&sec, q, s, 1.0, &SI).unwrap();
    assert_close!(vv, v, 1e-6);
    assert!(ok);
}

#[test]
fn usbr_freeboard() {
    // F = √(C·y) in feet, C = 1.5 at 20 ft³/s, 2.5 at 3000 ft³/s.
    let ft: f64 = 0.3048;
    let small = freeboard_usbr(20.0 * ft.powi(3), 1.0);
    assert_close!(small, (1.5 * 1.0 / ft).sqrt() * ft, 1e-12);
    let big = freeboard_usbr(5000.0 * ft.powi(3), 1.0);
    assert_close!(big, (2.5 / ft).sqrt() * ft, 1e-12);
    assert!(freeboard_usbr(10.0, 1.0) > small && freeboard_usbr(10.0, 1.0) < big);
}

#[test]
fn circular_diameter_for_fill_ratio() {
    let (q, n, s) = (0.25, 0.013, 0.005);
    for ratio in [0.5, 0.75, 1.0] {
        let d = circular_diameter(q, n, s, ratio, &SI).unwrap();
        let sec = prism(Shape::Circular { d }, n);
        assert_close!(manning_discharge(&sec, ratio * d, s, &SI), q, 1e-9);
    }
    // Half-full: cA = π/8, cR = 1/4.
    let (ca, cr) = circular_fill_coefficients(0.5);
    assert_close!(ca, PI / 8.0, 1e-12);
    assert_close!(cr, 0.25, 1e-12);
    let d = circular_diameter(q, n, s, 0.75, &SI).unwrap();
    let pick = pick_pipe(q, n, s, 0.75, &[0.3, 0.375, 0.45, 0.525, 0.6], &SI).unwrap();
    assert!(pick >= d);
    assert!(circular_diameter(q, n, s, 1.2, &SI).is_err());
}
