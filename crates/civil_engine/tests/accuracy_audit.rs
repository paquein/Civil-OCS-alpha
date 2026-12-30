// SPDX-License-Identifier: GPL-3.0-or-later
//! Accuracy audit (2026-11-15): spot checks of engine calculations against
//! independent references. Each check names its reference: a closed form,
//! a textbook formula, or an independent pure-Python re-implementation
//! (`ref.py`, kept outside the repo; its printed values are pasted here).
//! Synthetic data only. The summary table is `docs/accuracy-audit.md`.

use std::f64::consts::PI;

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::data::{LineData, StaEquationData};
use civil_engine::alignment::{Alignment, AlignmentData, Element, ElementData};
use civil_engine::Point;

macro_rules! close {
    ($a:expr, $b:expr, $tol:expr) => {{
        let (a, b): (f64, f64) = ($a, $b);
        assert!((a - b).abs() <= $tol, "{} = {a}, expected {b} ± {}", stringify!($a), $tol);
    }};
}

fn p(n: f64, e: f64) -> Point {
    Point::new(n, e)
}

fn align(pis: &[Pi]) -> Alignment {
    Alignment::new(&AlignmentData { coord_geom: from_pis(pis).unwrap(), ..Default::default() }).unwrap()
}

fn three(pts: [(f64, f64); 3], r: f64) -> Vec<Pi> {
    vec![Pi::new(p(pts[0].0, pts[0].1), None), Pi::new(p(pts[1].0, pts[1].1), Some(r)), Pi::new(p(pts[2].0, pts[2].1), None)]
}

fn first_curve(a: &Alignment) -> &civil_engine::alignment::Curve {
    a.elements.iter().find_map(|e| if let Element::Curve(c) = e { Some(c) } else { None }).unwrap()
}

// ───────────────────────────── Alignments ─────────────────────────────

/// Circular curve elements T = R tan(Δ/2), L = RΔ, E = R(sec(Δ/2) − 1),
/// M = R(1 − cos(Δ/2)), C = 2R sin(Δ/2) (Ghilani & Wolf, Elementary
/// Surveying, ch. 24), Δ from the PI bearings. Reference values: ref.py.
#[test]
fn a1_a3_circular_curve_elements() {
    // (PIs, R, Δ°, T, L, E, M, C, total length)
    let cases = [
        ([(1000.0, 2000.0), (1350.0, 2120.0), (1500.0, 2610.0)], 437.25, 54.05482997242893, 223.05359913147612, 412.51684864585656, 53.606873829332514, 47.75242403965074, 397.38747248000635, 848.8547693956625),
        ([(0.0, 0.0), (80.0, -15.0), (60.0, -120.0)], 12.5, 90.16464259140747, 12.535971148658161, 19.67087352629966, 5.20312324534826, 3.673873794215557, 17.703050155220723, 182.8808258416416),
        (
            [(5000000.0, 500000.0), (5001500.0, 500400.0), (5003000.0, 500880.0)],
            25000.0,
            2.8132544469193763,
            613.8802467249927,
            1227.513819877879,
            7.535843367678652,
            7.533572494783369,
            1227.39051654264,
            3127.0993658626985,
        ),
    ];
    for (pts, r, delta, t, l, e, m, c, total) in cases {
        let a = align(&three(pts, r));
        let cv = first_curve(&a);
        close!(cv.radius, r, 1e-6);
        close!(cv.delta.to_degrees(), delta, 1e-8);
        close!(cv.tangent, t, 1e-6);
        close!(cv.length, l, 1e-6);
        close!(cv.external, e, 1e-6);
        close!(cv.mid_ord, m, 1e-6);
        close!(cv.chord, c, 1e-6);
        close!(a.length, total, 1e-5);
        // The PC is T back from the PI along the entry tangent.
        let (pi, p0) = (p(pts[1].0, pts[1].1), p(pts[0].0, pts[0].1));
        let k = t / pi.distance(p0);
        let pc = p(pi.n + (p0.n - pi.n) * k, pi.e + (p0.e - pi.e) * k);
        assert!(cv.start.distance(pc) < 1e-5, "PC {:?} vs {pc:?}", cv.start);
    }
}

/// Station/offset and point at station/offset on the A1 curve: the
/// mid-curve point lies on the line centre→PI at R from the centre
/// (independent of the engine's centre: the centre is PC + R along the
/// right normal of the entry tangent). A point 7.5 m toward the centre of
/// a right-hand curve is +7.5 (right; Civil 3D's sign).
#[test]
fn a6_station_offset_on_curve() {
    let pts = [(1000.0, 2000.0), (1350.0, 2120.0), (1500.0, 2610.0)];
    let a = align(&three(pts, 437.25));
    let (p0, pi) = (p(pts[0].0, pts[0].1), p(pts[1].0, pts[1].1));
    let l = p0.distance(pi);
    let (un, ue) = ((pi.n - p0.n) / l, (pi.e - p0.e) / l);
    let t = 223.05359913147612;
    let pc = p(pi.n - t * un, pi.e - t * ue);
    // Right normal of (un, ue) in (N, E), azimuths clockwise: (−ue, un).
    let c = p(pc.n - 437.25 * ue, pc.e + 437.25 * un);
    let d = c.distance(pi);
    let mid = p(c.n + (pi.n - c.n) / d * 437.25, c.e + (pi.e - c.e) / d * 437.25);
    let s_mid = 353.2048251914522;
    let got = a.point_at_station(s_mid).unwrap();
    assert!(got.distance(mid) < 1e-6, "{got:?} vs {mid:?}");
    let q = p(c.n + (pi.n - c.n) / d * (437.25 - 7.5), c.e + (pi.e - c.e) / d * (437.25 - 7.5));
    let (s, o) = a.station_offset(q).unwrap();
    close!(s, s_mid, 1e-6);
    close!(o, 7.5, 1e-6);
    // The same distance outside the curve is left (negative).
    let q = p(c.n + (pi.n - c.n) / d * (437.25 + 12.0), c.e + (pi.e - c.e) / d * (437.25 + 12.0));
    let (s, o) = a.station_offset(q).unwrap();
    close!(s, s_mid, 1e-6);
    close!(o, -12.0, 1e-6);
    // A point on the entry tangent: station = distance from start.
    let q = p(p0.n + 100.0 * un - 4.0 * ue, p0.e + 100.0 * ue + 4.0 * un);
    let (s, o) = a.station_offset(q).unwrap();
    close!(s, 100.0, 1e-9);
    close!(o, 4.0, 1e-9);
}

/// Station equation (Ghilani & Wolf: "station equation" back/ahead):
/// start 1+000, back 1+100 = ahead 1+150. Displayed 1+180 is 130 m from
/// the start; the end station grows by the 50 m gap.
#[test]
fn a7_station_equation() {
    let line = ElementData::Line(LineData { name: None, desc: None, sta_start: None, start: p(0.0, 0.0), end: p(300.0, 400.0), length: None, dir: None });
    let d = AlignmentData {
        sta_start: Some(1000.0),
        coord_geom: vec![line],
        sta_equations: vec![StaEquationData { sta_back: 1100.0, sta_ahead: 1150.0, sta_internal: Some(1100.0), desc: None }],
        ..Default::default()
    };
    let a = Alignment::new(&d).unwrap();
    let q = a.point_at_station(1180.0).unwrap();
    close!(q.n, 130.0 * 0.6, 1e-9);
    close!(q.e, 130.0 * 0.8, 1e-9);
    close!(a.sta_end(), 1000.0 + 500.0 + 50.0, 1e-9);
    let (s, o) = a.station_offset(p(78.0, 104.0)).unwrap();
    close!(s, 1180.0, 1e-9);
    close!(o, 0.0, 1e-9);
    // Before the equation, stations are unchanged.
    let q = a.point_at_station(1050.0).unwrap();
    close!(q.n, 30.0, 1e-9);
}

/// Clothoid of Ls = 80, R = 300: θ = Ls/2R, X and Y by the series
/// (AASHTO Green Book / Meyer & Gibson, Route Surveying), long and short
/// tangents LT = X − Y/tanθ, ST = Y/sinθ, and on the spiral–curve–spiral
/// the shift p = Y − R(1 − cosθ) (the curve's centre is R + p off the
/// entry tangent), k = X − R sinθ, total tangent Ts = (R + p)tan(Δ/2) + k.
#[test]
fn a4_a5_clothoid_and_spiral_curve_spiral() {
    let pts = [(1000.0, 2000.0), (1350.0, 2120.0), (1500.0, 2610.0)];
    let mut pis = three(pts, 300.0);
    pis[1].spiral_in = 80.0;
    pis[1].spiral_out = 80.0;
    let a = align(&pis);
    let sp = a.elements.iter().find_map(|e| if let Element::Spiral(s) = e { Some(s) } else { None }).unwrap();
    close!(sp.length, 80.0, 1e-9);
    close!(sp.theta, 0.13333333333333333, 1e-9);
    close!(sp.total_x, 79.85789478509368, 1e-6);
    close!(sp.total_y, 3.551043117515702, 1e-6);
    close!(sp.tan_long, 53.3830829103769, 1e-5);
    close!(sp.tan_short, 26.7118994274855, 1e-5);
    // TS is Ts back from the PI.
    let pi = p(pts[1].0, pts[1].1);
    close!(sp.start.distance(pi), 193.46795755167403, 1e-5);
    // The circular curve: R, length R(Δ − 2θ), centre offset R + p from the
    // entry tangent and k along it from the TS.
    let cv = first_curve(&a);
    close!(cv.radius, 300.0, 1e-6);
    close!(cv.length, 203.03042788738014, 1e-5);
    let p0 = p(pts[0].0, pts[0].1);
    let l = p0.distance(pi);
    let (un, ue) = ((pi.n - p0.n) / l, (pi.e - p0.e) / l);
    let (cn, ce) = (cv.center.n - sp.start.n, cv.center.e - sp.start.e);
    close!(cn * un + ce * ue, 39.976307998399456, 1e-5); // k
    close!((cn * -ue + ce * un).abs() - 300.0, 0.888324727769525, 1e-5); // p
    close!(a.length, 858.5396317967904, 1e-4);
}

// ───────────────────────────── Profiles ─────────────────────────────

use civil_engine::profile::{pvi_report, Profile, Pvi, VCurve};

fn pvi(s: f64, z: f64, c: Option<VCurve>) -> Pvi {
    Pvi { station: s, elevation: z, curve: c }
}

/// Symmetric parabola y = z_BVC + g1·x + (g2 − g1)x²/2L; high/low point at
/// x = −g1·L/(g2 − g1); K = L/|A| (AASHTO Green Book 3.4.6).
#[test]
fn p1_p2_symmetric_vertical_curves() {
    // Crest: PVI 1+250 el 105.6, +3.2 % / −2.4 %, L 180.
    let pv = [pvi(1000.0, 97.6, None), pvi(1250.0, 105.6, Some(VCurve::Parabola { length: Some(180.0), k: None })), pvi(1600.0, 97.2, None)];
    let pr = Profile::new(&pv).unwrap();
    for (s, z) in [(1175.3, 103.173186), (1263.157, 104.36570029904445), (1339.99, 103.44023998444445)] {
        close!(pr.elevation_at(s).unwrap(), z, 1e-9);
    }
    let rep = pvi_report(&pv).unwrap();
    let c = rep[1].curve.as_ref().unwrap();
    let (hs, hz) = c.high_low.unwrap();
    close!(hs, 1262.857142857143, 1e-9);
    close!(hz, 104.36571428571428, 1e-9);
    close!(c.k, 32.14285714285714, 1e-9);
    close!(pr.grade_at(1262.857142857143).unwrap(), 0.0, 1e-12);
    // Sag by K: PVI 2+480 el 54.321, −4.1 % / +1.3 %, K 17 → L 91.8.
    let g1 = -0.041;
    let pv = [pvi(2300.0, 54.321 - g1 * 180.0, None), pvi(2480.0, 54.321, Some(VCurve::Parabola { length: None, k: Some(17.0) })), pvi(2700.0, 54.321 + 0.013 * 220.0, None)];
    let pr = Profile::new(&pv).unwrap();
    for (s, z) in [(2440.0, 55.971238235294116), (2480.0, 54.94065), (2510.5, 54.78725294117647)] {
        close!(pr.elevation_at(s).unwrap(), z, 1e-9);
    }
    let c = pvi_report(&pv).unwrap()[1].curve.clone().unwrap();
    close!(c.length, 91.8, 1e-9);
    let (ls, lz) = c.high_low.unwrap();
    close!(ls, 2503.8, 1e-9);
    close!(lz, 54.77405, 1e-9);
}

/// Unsymmetrical parabola (Hickerson, Route Location and Design; Wolf &
/// Ghilani): e = l1·l2·(g2 − g1)/(2(l1 + l2)) at the PVI, each branch
/// z = z_end + g·x + e(x/l)². l1 60, l2 110, +2 % / −3 %, PVI 5+00 el 20.
#[test]
fn p3_unsymmetric_vertical_curve() {
    let pv = [pvi(300.0, 16.0, None), pvi(500.0, 20.0, Some(VCurve::Unsymmetric { length_in: 60.0, length_out: 110.0 })), pvi(800.0, 11.0, None)];
    let pr = Profile::new(&pv).unwrap();
    for (s, z) in [(470.0, 19.157352941176473), (500.0, 19.029411764705884), (555.0, 18.10735294117647), (600.0, 16.99197860962567)] {
        close!(pr.elevation_at(s).unwrap(), z, 1e-9);
    }
}

/// Flat entry grade: a 0 % / +0.5 % sag has its low point at the BVC.
#[test]
fn p4_zero_grade_low_point() {
    let pv = [pvi(0.0, 10.0, None), pvi(200.0, 10.0, Some(VCurve::Parabola { length: Some(120.0), k: None })), pvi(400.0, 11.0, None)];
    let c = pvi_report(&pv).unwrap()[1].curve.clone().unwrap();
    let (s, z) = c.high_low.unwrap();
    close!(s, 140.0, 1e-9);
    close!(z, 10.0, 1e-12);
}

/// Stopping sight distance on a crest with eye and object on the curve:
/// S = (√2h1 + √2h2)/√r, r = A/(100L); AASHTO's L = AS²/658 (h1 1.08,
/// h2 0.60) gives the same S = 222.15 m (A 8 %, L 600). The engine scans
/// on a 1 m grid, so it reports 222.
#[test]
fn p5_crest_stopping_sight_distance() {
    use civil_engine::sight::{sight_distances, SightOptions};
    let line = ElementData::Line(LineData { name: None, desc: None, sta_start: None, start: p(0.0, 0.0), end: p(1400.0, 0.0), length: None, dir: None });
    let a = Alignment::new(&AlignmentData { coord_geom: vec![line], ..Default::default() }).unwrap();
    let pr = Profile::new(&[pvi(0.0, 100.0, None), pvi(700.0, 128.0, Some(VCurve::Parabola { length: Some(600.0), k: None })), pvi(1400.0, 100.0, None)]).unwrap();
    let o = SightOptions { from: Some(450.0), to: Some(451.0), step: 1.0, ..SightOptions::default() };
    let rows = sight_distances(&a, &pr, None, &o).unwrap();
    let d = rows[0].distance.unwrap();
    assert!(d <= 222.14755 && d > 222.14755 - 1.0 - 1e-9, "{d}");
}

// ───────────────────────────── Superelevation ─────────────────────────────

use civil_engine::superelevation::{design_e, max_relative_gradient, min_radius_for, runoff_length, SuperelevationSettings};

#[test]
fn s1_s4_superelevation() {
    // AASHTO 2018 Table 3-15: Δ 0.55 % at 70 km/h, 0.50 % at 80: 75 → 0.525.
    close!(max_relative_gradient(75.0), 0.525, 1e-12);
    // Lr = w·n·e/Δ (AASHTO eq. 3-23, one lane, b_w = 1): 3.6 × 6 / 0.50.
    let s = SuperelevationSettings::default();
    close!(runoff_length(&s, 6.0), 43.2, 1e-9);
    // Rmin = V²/127(e + f): 80 km/h, 6 %, f 0.14 → 251.97 (AASHTO: 252 m).
    close!(min_radius_for(80.0, 6.0), 251.96850393700785, 1e-9);
    // Method 5 (AASHTO 2018 eqs. 3-8..3-21), independent re-implementation.
    for (v, em, r, want) in [(80.0, 6.0, 400.0, 5.324400460881458), (80.0, 6.0, 1500.0, 2.236872621893392), (100.0, 8.0, 600.0, 6.940598060352022), (50.0, 4.0, 150.0, 3.6943838581780257)] {
        let s = SuperelevationSettings { design_speed_kmh: v, e_max: em, ..SuperelevationSettings::default() };
        close!(design_e(&s, r), want, 1e-9);
    }
}

// ───────────────────────────── Surfaces ─────────────────────────────

use civil_engine::surface::{grid_volume, tin_volume, Tin};

fn tin(pts: &[(f64, f64, f64)]) -> Tin {
    let v: Vec<(Point, f64)> = pts.iter().map(|&(n, e, z)| (p(n, e), z)).collect();
    Tin::build(&v, &[], f64::INFINITY, 180.0).unwrap().0
}

fn plane(a: f64, bn: f64, be: f64, size: f64) -> Tin {
    let z = |n: f64, e: f64| a + bn * n + be * e;
    tin(&[(0.0, 0.0, z(0.0, 0.0)), (size, 0.0, z(size, 0.0)), (size, size, z(size, size)), (0.0, size, z(0.0, size))])
}

/// A plane z = 100 + 0.03n + 0.04e on 50 × 50: elevation exact, slope
/// √(0.03² + 0.04²) = 5 %, downhill azimuth atan2(−0.04, −0.03) =
/// 233.130°, 3D area 2500·√(1 + 0.05²), contour 102 from (0, 50) to
/// (50, 12.5), length 62.5.
#[test]
fn t1_plane_elevation_slope_area_contour() {
    let t = plane(100.0, 0.03, 0.04, 50.0);
    close!(t.elevation_at(p(17.3, 31.9)).unwrap(), 101.795, 1e-9);
    let (slope, az) = t.slope_at(p(10.0, 20.0)).unwrap();
    close!(slope, 5.0, 1e-9);
    close!(az.unwrap().to_degrees(), 233.13010235415598, 1e-7);
    let st = t.statistics().unwrap();
    close!(st.area_2d, 2500.0, 1e-9);
    close!(st.area_3d, 2500.0 * (1.0_f64 + 0.0025).sqrt(), 1e-8);
    close!(st.mean_slope, 5.0, 1e-9);
    let cs = t.contours_at(102.0);
    let len: f64 = cs.iter().flat_map(|c| c.windows(2).map(|w| w[0].distance(w[1]))).sum();
    close!(len, 62.5, 1e-6);
    for c in &cs {
        for q in c {
            close!(100.0 + 0.03 * q.n + 0.04 * q.e, 102.0, 1e-7);
        }
    }
}

/// A pyramid on a 40 × 40 base, apex 6 m: V = A·h/3 = 3200 m³, exactly,
/// from the prismoidal TIN overlay; the grid method converges on it.
#[test]
fn t2_pyramid_volume() {
    let base = plane(0.0, 0.0, 0.0, 40.0);
    let top = tin(&[(0.0, 0.0, 0.0), (40.0, 0.0, 0.0), (40.0, 40.0, 0.0), (0.0, 40.0, 0.0), (20.0, 20.0, 6.0)]);
    let (cut, fill, area) = tin_volume(&base, &top);
    close!(fill, 3200.0, 1e-6);
    close!(cut, 0.0, 1e-9);
    close!(area, 1600.0, 1e-6);
    let (gc, gf, _) = grid_volume(&base, &top, 0.5).unwrap();
    close!(gf, 3200.0, 3200.0 * 1e-3);
    close!(gc, 0.0, 1e-9);
}

/// Two crossing planes, d = 0.5 + 0.02n − 0.05e on 40 × 40: fill =
/// ∫max(d, 0) = 345.3333, cut = 505.3333 (ref.py, exact per-row
/// integral), net = ∫d = 1600 × (0.5 + 0.4 − 1.0) = −160.
#[test]
fn t3_cut_and_fill_between_planes() {
    let base = plane(10.0, 0.0, 0.05, 40.0);
    let comp = plane(10.5, 0.02, 0.0, 40.0);
    let (cut, fill, _) = tin_volume(&base, &comp);
    close!(fill, 345.3333333333333, 1e-6);
    close!(cut, 505.3333333333334, 1e-6);
    close!(fill - cut, -160.0, 1e-6);
}

// ─────────────────────── Corridors, sections, mass haul ───────────────────────

use civil_engine::masshaul::mass_haul;
use civil_engine::section::average_end_area;

/// Average end area V = (A1 + A2)/2·L by hand (Mannering, Principles of
/// Highway Engineering, ch. 3), then the mass ordinate Σ(cut·1.15 −
/// fill·0.90) and the balance point interpolated where it crosses zero.
#[test]
fn c1_c3_end_area_and_mass_haul() {
    let rows = average_end_area(&[(0.0, 12.4, 3.1), (20.0, 18.9, 0.0), (37.5, 6.25, 4.75), (50.0, 0.0, 11.0), (75.0, 0.0, 22.0), (100.0, 0.0, 9.0)]);
    let want = [(0.0, 0.0), (313.0, 31.0), (220.0625, 41.5625), (39.0625, 98.4375), (0.0, 412.5), (0.0, 387.5)];
    for (r, (c, f)) in rows.iter().zip(want) {
        close!(r.cut, c, 1e-9);
        close!(r.fill, f, 1e-9);
    }
    close!(rows[5].cum_cut, 572.125, 1e-9);
    close!(rows[5].cum_fill, 971.0, 1e-9);
    let mh = mass_haul(&rows.iter().map(|r| (r.station, r.cut, r.fill)).collect::<Vec<_>>(), 1.15, 0.90, None).unwrap();
    let ord = [0.0, 332.05, 547.715625, 504.04375, 132.79375, -215.95625];
    for (r, m) in mh.rows.iter().zip(ord) {
        close!(r.mass, m, 1e-9);
    }
    assert_eq!(mh.balance.len(), 1);
    close!(mh.balance[0], 84.51926523297492, 1e-9);
    close!(mh.borrow(), 215.95625, 1e-9);
}

/// Daylight on a plane: from a hinge at z0 the side slope 1:h meets
/// ground g = 40 + 0.05d at d = (z0 − 40)/(1/h + 0.05) (fill, 2:1, z0 50:
/// 18.1818) and d = (40 − z0)/(1/h − 0.05) (cut, 1.5:1, z0 30: 16.2162).
#[test]
fn c4_daylight_on_a_sloping_plane() {
    use civil_engine::grading::{daylight, Criteria, Outcome, Ray};
    let ground = |q: Point| Some(40.0 + 0.05 * q.e);
    let c = Criteria { cut: 1.5, fill: 2.0, ..Criteria::default() };
    let ray = Ray { start: [0.0, 0.0, 50.0], dir: [0.0, 1.0], rate: 1.0, vertex: None, inside_corner: false };
    let pr = daylight(&ray, &c, &ground);
    assert_eq!(pr.outcome, Outcome::Daylight);
    close!(pr.length, 10.0 / 0.55, 1e-6);
    close!(pr.end[2], 40.0 + 0.05 * 10.0 / 0.55, 1e-6);
    let ray = Ray { start: [0.0, 0.0, 30.0], ..ray };
    let pr = daylight(&ray, &c, &ground);
    close!(pr.length, 10.0 / (1.0 / 1.5 - 0.05), 1e-6);
}

// ───────────────────────────── COGO / survey ─────────────────────────────

use civil_engine::survey::adjust::{adjust, Method};
use civil_engine::survey::reduce::azimuth;
use civil_engine::survey::{Control, DistKind, HorizKind, Observation, Reference, Setup, Traverse};

/// Inverse azimuths in all four quadrants (Ghilani & Wolf ch. 10).
#[test]
fn g1_inverse_azimuths() {
    close!(azimuth(0.0, 0.0, 3.0, 4.0).to_degrees(), 53.13010235415598, 1e-9);
    close!(azimuth(0.0, 0.0, -3.0, 4.0).to_degrees(), 126.86989764584402, 1e-9);
    close!(azimuth(0.0, 0.0, -3.0, -4.0).to_degrees(), 233.13010235415598, 1e-9);
    close!(azimuth(0.0, 0.0, 3.0, -4.0).to_degrees(), 306.86989764584405, 1e-9);
    close!(azimuth(10.0, 10.0, 10.0, 5.0).to_degrees(), 270.0, 1e-12);
}

/// A five-station loop with +14" and −4" angle errors and +45 mm / −21 mm
/// distance errors. The angular misclosure (10") is balanced equally, then
/// Compass, Transit and Crandall (formulas in Ghilani & Wolf, Elementary
/// Surveying, ch. 10 and Ghilani, Adjustment Computations, ch. 21) and a
/// parametric least squares (5", 5 mm + 5 ppm; datum azimuth A→E as an
/// observation) — all re-implemented in ref.py.
#[test]
fn g2_g6_traverse_adjustments() {
    let pts = [("A", 5000.0, 3000.0), ("B", 5212.37, 3104.55), ("C", 5250.91, 3388.02), ("D", 5045.66, 3460.13), ("E", 4930.14, 3215.80)];
    let m = pts.len();
    let mut t = Traverse::new("Audit");
    t.set_control(Control { name: "A".into(), n: 5000.0, e: 3000.0, z: None, point: None });
    t.backsight = Some(Reference::Azimuth { az: azimuth(5000.0, 3000.0, 4930.14, 3215.80), name: "E".into() });
    let sec = |s: f64| (s / 3600.0_f64).to_radians();
    for i in 0..m {
        let (pp, b, f) = (pts[i], pts[(i + m - 1) % m], pts[(i + 1) % m]);
        let mut ang = (azimuth(pp.1, pp.2, f.1, f.2) - azimuth(pp.1, pp.2, b.1, b.2)).rem_euclid(2.0 * PI);
        let mut d = (f.1 - pp.1).hypot(f.2 - pp.2);
        match i {
            1 => d += 0.045,
            2 => ang += sec(14.0),
            3 => d -= 0.021,
            4 => ang -= sec(4.0),
            _ => {}
        }
        let mut o = Observation::new(f.0, ang, HorizKind::AngleRight);
        o.dist = Some(d);
        o.dist_kind = DistKind::Horizontal;
        t.setups.push(Setup { station: pp.0.into(), backsight: b.0.into(), bs_reading: 0.0, hi: 0.0, observations: vec![o] });
    }
    t.close_point = Some("A".into());
    let a = adjust(&t, Method::Compass, true).unwrap();
    close!(a.angular.unwrap().to_degrees() * 3600.0, 10.0, 1e-6);
    close!(a.f_n.unwrap(), 0.025860411925968663, 1e-7);
    close!(a.f_e.unwrap(), 0.04944730332982772, 1e-7);
    close!(a.precision.unwrap(), 22175.959683786266, 1.0);
    let at = |a: &civil_engine::survey::adjust::Adjusted, n: &str| {
        let s = a.station(n).unwrap();
        (s.n, s.e)
    };
    let check = |a: &civil_engine::survey::adjust::Adjusted, c: (f64, f64), e: (f64, f64), tol: f64| {
        let (gc, ge) = (at(a, "C"), at(a, "E"));
        close!(gc.0, c.0, tol);
        close!(gc.1, c.1, tol);
        close!(ge.0, e.0, tol);
        close!(ge.1, e.1, tol);
    };
    check(&a, (5250.91164788675, 3388.0408911035047), (4930.144740245432, 3215.809063751744), 1e-6);
    let a = adjust(&t, Method::Transit, true).unwrap();
    check(&a, (5250.912459458157, 3388.04093213525), (4930.1428160525975, 3215.811595111228), 1e-6);
    let a = adjust(&t, Method::Crandall, true).unwrap();
    check(&a, (5250.906440628602, 3388.03710861732), (4930.137082078913, 3215.8090135609905), 1e-6);
    let a = adjust(&t, Method::Lsq, true).unwrap();
    check(&a, (5250.899160367802, 3388.046926791041), (4930.137249187788, 3215.808497348428), 1e-5);
    close!(a.sigma0.unwrap(), 2.570223568876685, 1e-4);
}

/// Curvature and refraction (1 − k)·D²/2R, R 6 371 km, k 0.13: at 1 km
/// 0.0683 m (Ghilani & Wolf eq. 4.8 gives 0.0675 m/km² with k 0.14).
#[test]
fn g7_curvature_refraction() {
    close!(civil_engine::survey::reduce::curvature_refraction(1000.0, 0.13), 0.87 / (2.0 * 6.371), 2e-5);
    close!(civil_engine::survey::reduce::curvature_refraction(1000.0, 0.14), 0.0675, 1e-4);
}

// ───────────────────────────── Parcels ─────────────────────────────

use civil_engine::parcel::bearing::quadrant;
use civil_engine::parcel::geom::{ring_area, ring_perimeter, Seg};
use civil_engine::parcel::text::{courses, mapcheck};

/// A 60 × 40 lot whose north side is an arc with a 6 m sagitta: area =
/// rectangle + segment R²/2(θ − sinθ) = 2641.909 m² (coordinate method
/// plus circular segment, Ghilani & Wolf ch. 12).
#[test]
fn l1_l3_parcel_area_courses_and_bearings() {
    let ring = vec![
        Seg::line([0.0, 0.0], [60.0, 0.0]),
        Seg::line([60.0, 0.0], [60.0, 40.0]),
        Seg::arc([60.0, 40.0], [0.0, 40.0], 0.2),
        Seg::line([0.0, 40.0], [0.0, 0.0]),
    ];
    close!(ring_area(&ring), 2641.909172253349, 1e-6);
    close!(ring_perimeter(&ring), 60.0 + 40.0 + 40.0 + 61.587414673162804, 1e-6);
    let cs = courses(&ring);
    let mc = mapcheck(&cs, cs[0].from());
    assert!(mc.error_len < 1e-3, "{mc:?}");
    // Quadrant bearings to the whole second (ref.py).
    let az = |dx: f64, dy: f64| dx.atan2(dy).rem_euclid(2.0 * PI);
    assert_eq!(quadrant(az(12.34, -56.78)), "S 12°15'41\" E");
    assert_eq!(quadrant(az(-3.0, 4.0)), "N 36°52'12\" W");
    assert_eq!(quadrant(az(-100.0, -0.0004)), "S 89°59'59\" W");
}

// ───────────────────────────── Hydraulics ─────────────────────────────

use civil_engine::hydraulics::{
    alternate_depths, conjugate_depth, critical_depths, hydraulic_jump, minimum_energy, normal_depth, specific_energy, FrictionAverage, IrregularSection, PrismaticReach, PrismaticSection, Section, Shape, Units,
};

const SI: Units = Units::si();

fn prism(s: Shape, n: f64) -> PrismaticSection {
    PrismaticSection::new(s, n).unwrap()
}

/// Manning normal depth and critical depth (Chow, Open-Channel
/// Hydraulics, ch. 4 and 6), solved by bisection in ref.py.
#[test]
fn h1_h3_normal_and_critical_depth() {
    let r = prism(Shape::Rectangular { b: 2.5 }, 0.014);
    close!(normal_depth(&r, 3.7, 0.0008, &SI).unwrap().depth(), 1.0608427319812357, 1e-6);
    close!(critical_depths(&r, 3.7, &SI).unwrap().primary, 0.6066685402004093, 1e-6);
    close!(specific_energy(&r, 3.7, 1.0608427319812357, &SI), 1.1600451863440335, 1e-9);
    let (yc, emin) = minimum_energy(&r, 3.7, &SI).unwrap();
    close!(yc, 0.6066685402004093, 1e-6);
    close!(emin, 0.9100028103006139, 1e-6);
    let alt = alternate_depths(&r, 3.7, 1.097757390417941, &SI).unwrap();
    close!(alt.supercritical.unwrap(), 0.4, 1e-6);
    close!(alt.subcritical.unwrap(), 0.9819816095427227, 1e-6);
    let t = prism(Shape::trapezoidal(1.2, 1.5), 0.022);
    close!(normal_depth(&t, 4.2, 0.0035, &SI).unwrap().depth(), 0.9246515486878724, 1e-6);
    close!(critical_depths(&t, 4.2, &SI).unwrap().primary, 0.7815547444167592, 1e-6);
    let c = prism(Shape::Circular { d: 0.9 }, 0.013);
    close!(normal_depth(&c, 0.45, 0.004, &SI).unwrap().depth(), 0.39197613318185165, 1e-6);
    close!(critical_depths(&c, 0.45, &SI).unwrap().primary, 0.3897832195969234, 1e-6);
}

/// Hydraulic jump: Bélanger y2 = y1/2(√(1 + 8F1²) − 1), loss (y2 − y1)³/4y1y2
/// (rectangular); trapezoidal by equal momentum function Q²/gA + Aȳ
/// (Chow ch. 15). ref.py.
#[test]
fn h4_h5_hydraulic_jump() {
    let r = prism(Shape::Rectangular { b: 3.0 }, 0.014);
    let j = hydraulic_jump(&r, 12.0, 0.35, &SI).unwrap();
    close!(j.fr1, 6.167702554251169, 1e-9);
    close!(j.y2, 2.8828686900258673, 1e-6);
    close!(j.energy_loss, 4.026105300400418, 1e-5);
    let t = prism(Shape::trapezoidal(2.0, 1.0), 0.014);
    close!(conjugate_depth(&t, 10.0, 0.4, &SI).unwrap(), 2.3451954836426623, 1e-6);
}

/// Compound channel by HEC-RAS conveyance subdivision at the banks (LOB n
/// 0.05, channel 0.03, ROB 0.06; dividers carry no perimeter), Q 60, S
/// 0.001: WS 2.5763 and α = (ΣK³/A²)A²/K³ = 1.9257 (HEC-RAS Hydraulic
/// Reference Manual eqs. 2-6..2-8). ref.py.
#[test]
fn h6_compound_channel() {
    let pts = vec![(0.0, 4.0), (0.0, 1.5), (10.0, 1.5), (11.0, 0.0), (19.0, 0.0), (20.0, 1.5), (40.0, 1.5), (40.0, 4.0)];
    let s = IrregularSection::new(pts, 10.0, 20.0, 0.05, 0.03, 0.06).unwrap();
    let y = normal_depth(&s, 60.0, 0.001, &SI).unwrap().depth();
    close!(y, 2.576297433265202, 1e-5);
    let pr = civil_engine::hydraulics::FlowSection::props(&s, y, &SI);
    close!(pr.alpha, 1.9257204753204773, 1e-4);
}

/// Direct step (Chow §10-2) on a trapezoid b 5, z 2, n 0.025, S0 0.001,
/// Q 30 (yn 2.109): M1 from 3.2 down to 2.6 m in 6 steps, with both the
/// arithmetic and the average-conveyance friction slope. ref.py.
#[test]
fn h7_direct_step() {
    let sec = Section::Prismatic(prism(Shape::trapezoidal(5.0, 2.0), 0.025));
    let mut r = PrismaticReach::new(sec, 30.0, 0.001);
    close!(r.normal_depth().unwrap().unwrap(), 2.1092066080552714, 1e-6);
    let x = r.direct_step(3.2, 2.6, 6, 0.0).unwrap().last().unwrap().station;
    close!(x, -801.0623270596566, 1e-4);
    r.friction = FrictionAverage::Arithmetic;
    let x = r.direct_step(3.2, 2.6, 6, 0.0).unwrap().last().unwrap().station;
    close!(x, -802.4398836080458, 1e-4);
}

/// Weirs: broad-crested Q = CLH^1.5, Rehbock Cd = 0.611 + 0.08H/P (as the
/// module states; Bos, Discharge Measurement Structures, gives 0.602 +
/// 0.083H/P for the Rehbock formula), Francis L' = L − 0.1nH, Villemonte
/// (1 − (H2/H1)^1.5)^0.385.
#[test]
fn h8_weirs() {
    use civil_engine::hydraulics::weir::{Weir, WeirKind};
    let b = Weir::broad(0.0, 4.0, 1.70);
    close!(b.q_free(0.62), 3.3196817196833797, 1e-9);
    close!(b.q(0.62, 0.40), 2.5060981422800968, 1e-9);
    let r = Weir { kind: WeirKind::SharpRehbock, crest: 0.0, length: 2.5, c: None, height: Some(0.8), contractions: 0 };
    close!(r.q_free(0.35), 0.9874902940029334, 1e-9);
    let f = Weir { kind: WeirKind::SharpFrancis, crest: 0.0, length: 3.0, c: None, height: None, contractions: 2 };
    close!(f.q_free(0.5), 1.886560892205709, 1e-9);
}

/// HDS-5 (2012) Appendix A inlet control, concrete pipe, square edge with
/// headwall (form 1: K 0.0098, M 2, c 0.0398, Y 0.67, Ks −0.5), D 1.2, S
/// 0.01: Q 2.4 is in the 3.5–4.0 transition (Ku·Q/AD^0.5 = 3.508), Q 5.5
/// submerged; outlet control H = (1 + Ke + 2gn²L/R^4/3)V²/2g. ref.py.
#[test]
fn h9_h10_culvert() {
    use civil_engine::hydraulics::culvert::{Culvert, InletType};
    use civil_engine::hydraulics::pipenet::PipeShape;
    let c = Culvert { shape: PipeShape::Circular { d: 1.2 }, barrels: 1, length: 30.0, inv_up: 100.3, inv_dn: 100.0, n: 0.013, ke: 0.5, inlet: InletType::ConcreteSquareHeadwall, road: None };
    close!(c.discharge_factor(2.4), 3.508218993843477, 1e-9);
    close!(c.inlet_hw(2.4).0 - 100.3, 1.3891879662175395, 1e-5);
    close!(c.inlet_hw(5.5).0 - 100.3, 3.885028256776371, 1e-6);
    close!(c.outlet_hw(2.4, 101.5) - 101.5, 0.4579620508220526, 1e-9);
    // Two barrels split the flow.
    let c2 = Culvert { barrels: 2, ..c.clone() };
    close!(c2.inlet_hw(11.0).0, c.inlet_hw(5.5).0, 1e-12);
}

/// Rational Q = CiA/360 (i mm/h, A ha → m³/s; HEC-22 eq. 3-1 with Ku
/// 0.00278), Kirpich tc = 0.0195L^0.77S^−0.385 (min, L m), Harmon 1 +
/// 14/(4 + √P), Babbitt 5/P^0.2 (P thousands; Metcalf & Eddy).
#[test]
fn h11_h12_rational_kirpich_peaking() {
    use civil_engine::hydraulics::rational::{kirpich, rational_q};
    use civil_engine::hydraulics::sanitary::{babbitt, harmon};
    close!(rational_q(0.65, 78.0, 3.4), 0.47883333333333333, 1e-12);
    close!(rational_q(0.65, 78.0, 3.4), 0.00278 * 0.65 * 78.0 * 3.4, 1e-3);
    close!(kirpich(300.0, 0.02), 7.104302235259839, 1e-9);
    close!(harmon(12.0), 2.875644347017859, 1e-12);
    close!(babbitt(12.0), 3.0418217094660287, 1e-12);
}

/// Pipe full and partial flow (Manning): full Q = (1/n)A(D/4)^2/3 S^½.
#[test]
fn h13_pipe_full_and_partial() {
    use civil_engine::hydraulics::pipecalc::{critical_depth, normal_depth, q_full};
    use civil_engine::hydraulics::pipenet::PipeShape;
    let s = PipeShape::Circular { d: 0.9 };
    close!(q_full(&s, 0.013, 0.004), 1.1449413024826502, 1e-9);
    close!(normal_depth(&s, 0.013, 0.004, 0.45).unwrap(), 0.39197613318185165, 1e-6);
    close!(critical_depth(&s, 0.45), 0.3897832195969234, 1e-6);
}

/// Hazen-Williams (SI 10.67, Mays) and a three-pipe loop fed from a
/// reservoir solved by Hardy Cross in ref.py (EPANET constants 10.667,
/// 4.871): flows and heads.
#[test]
fn h14_water_loop_hardy_cross() {
    use civil_engine::hydraulics::water::{hw_loss, solve, HeadLoss, Link, Model};
    close!(hw_loss(500.0, 0.2, 120.0, 0.03), 2.884717179602243, 5e-3);
    let mut m = Model::new(HeadLoss::HazenWilliams);
    let r = m.node("R", 0.0, 0.0, Some(100.0));
    let a = m.node("A", 0.0, 0.0, None);
    let b = m.node("B", 0.0, 0.03, None);
    let c = m.node("C", 0.0, 0.05, None);
    m.links.push(Link::pipe("RA", r, a, 300.0, 0.3, 130.0, 0.0));
    m.links.push(Link::pipe("AB", a, b, 400.0, 0.2, 120.0, 0.0));
    m.links.push(Link::pipe("BC", b, c, 300.0, 0.15, 110.0, 0.0));
    m.links.push(Link::pipe("AC", a, c, 500.0, 0.2, 100.0, 0.0));
    let s = solve(&m).unwrap();
    assert!(s.converged);
    close!(s.flows[0], 0.08, 1e-7);
    close!(s.flows[1], 0.042611288456799463, 1e-6);
    close!(s.flows[2], 0.012611288456799463, 1e-6);
    close!(s.flows[3], 0.03738871154320054, 1e-6);
    close!(s.heads[a].unwrap(), 98.72472018577602, 1e-4);
    close!(s.heads[b].unwrap(), 94.29862049023453, 1e-4);
    close!(s.heads[c].unwrap(), 92.63761796463487, 1e-4);
}

// ───────────────────────────── Utilities ─────────────────────────────

/// Clear distance between pipes uses outside radii: two parallel 0.3 m
/// (OD) pipes 1.0 m apart centre to centre clear 0.70 m; a 0.6 m OD pipe
/// crossing 0.9 m above a 0.4 m OD one clears 0.9 − 0.3 − 0.2 = 0.4 m.
#[test]
fn u1_u2_pipe_clearances() {
    use civil_engine::hydraulics::interference::{capsule_clear, cylinder_cylinder};
    let (d, _) = capsule_clear(&[[0.0, 0.0, 10.0], [50.0, 0.0, 10.0]], (0.15, 0.15, true), &[[0.0, 1.0, 10.0], [50.0, 1.0, 10.0]], (0.15, 0.15, true));
    close!(d, 0.70, 1e-12);
    let (d, _) = capsule_clear(&[[0.0, -20.0, 10.9], [0.0, 20.0, 10.9]], (0.3, 0.3, true), &[[-20.0, 0.0, 10.0], [20.0, 0.0, 10.0]], (0.2, 0.2, true));
    close!(d, 0.4, 1e-12);
    // Two manholes, OD 1.2 and 1.5, centres 3 m apart: 3 − 0.6 − 0.75.
    close!(cylinder_cylinder(([0.0, 0.0], 0.6, 0.0, 3.0), ([3.0, 0.0], 0.75, 0.0, 3.0)), 1.65, 1e-12);
}

// ───────────────────────────── Display rounding ─────────────────────────────

/// Displayed values round once, with the carry going through: 999.995 m
/// is 1+000.00 (not 0+1000.00), 59.96" carries to the next minute, and a
/// bearing within 0.05" of a cardinal direction reads 0° or 90°.
#[test]
fn f1_f3_display_rounding() {
    use civil_engine::format::{format_bearing, format_dms, format_station};
    assert_eq!(format_station(999.995, 2), "1+000.00");
    assert_eq!(format_station(1234.5649, 2), "1+234.56");
    assert_eq!(format_station(-12.5, 2), "-0+012.50");
    assert_eq!(format_dms(45.0 + 29.0 / 60.0 + 59.96 / 3600.0), "45°30'00.0\"");
    assert_eq!(format_bearing((89.999_999_f64).to_radians()), "N 90°00'00.0\" E");
    assert_eq!(format_bearing((359.999_999_f64).to_radians()), "N 0°00'00.0\" W");
    assert_eq!(format_bearing((180.0 + 12.0 + 15.0 / 60.0 + 41.04 / 3600.0_f64).to_radians()), "S 12°15'41.0\" W");
}

// ───────────────────────────── Batch 2 ─────────────────────────────

/// Superelevation critical stations of a simple curve (AASHTO 3.3.8):
/// Lr = w·e/Δ, runout Lt = Lr·NC/e, 2/3 of Lr on the tangent. A1 curve
/// (PC 147.2826, PT 559.7994), 80 km/h, e_max 6 %, NC 2 %: e (Method 5)
/// 5.1143 %, Lr 36.823, Lt 14.40. ref.py.
#[test]
fn s5_critical_stations_simple_curve() {
    use civil_engine::superelevation::calculate;
    let a = align(&three([(1000.0, 2000.0), (1350.0, 2120.0), (1500.0, 2610.0)], 437.25));
    let (cs, _) = calculate(&a, &SuperelevationSettings::default());
    assert_eq!(cs.len(), 1);
    close!(cs[0].e_design, 5.114261480465728, 1e-9);
    let want = [107.99794576228838, 122.39794576228839, 136.79794576228838, 159.22062842164163, 547.1890219612627, 569.6117046206159, 584.0117046206159, 598.4117046206159];
    for (g, w) in cs[0].stations().iter().zip(want) {
        close!(*g, w, 1e-6);
    }
}

/// Point on a clothoid at s = 40 of Ls 80, R 300 from the series
/// x = s(1 − θ²/10 + θ⁴/216 …), y = s(θ/3 − θ³/42 …), θ = s²/2RLs,
/// in the TS tangent frame, offset to the right of a right-hand spiral.
#[test]
fn a8_point_on_spiral() {
    let pts = [(1000.0, 2000.0), (1350.0, 2120.0), (1500.0, 2610.0)];
    let mut pis = three(pts, 300.0);
    pis[1].spiral_in = 80.0;
    pis[1].spiral_out = 80.0;
    let a = align(&pis);
    let sp = a.elements.iter().find_map(|e| if let Element::Spiral(s) = e { Some(s) } else { None }).unwrap();
    let (p0, pi) = (p(pts[0].0, pts[0].1), p(pts[1].0, pts[1].1));
    let l = p0.distance(pi);
    let (un, ue) = ((pi.n - p0.n) / l, (pi.e - p0.e) / l);
    let (x, y) = (39.995555784173376, 0.4444091723228519);
    let want = p(sp.start.n + x * un - y * ue, sp.start.e + x * ue + y * un);
    let got = sp.point_at(40.0).unwrap();
    assert!(got.distance(want) < 1e-6, "{got:?} vs {want:?}");
}

/// A left curve is the mirror of a right one: mirroring the A1 PIs about
/// E = 2000 keeps every element, the length and the station/offset (with
/// the offset's sign flipped).
#[test]
fn a9_left_curve_mirror() {
    let r = align(&three([(1000.0, 2000.0), (1350.0, 2120.0), (1500.0, 2610.0)], 437.25));
    let mut pis = three([(1000.0, 2000.0), (1350.0, 1880.0), (1500.0, 1390.0)], 437.25);
    pis[1].spiral_in = 35.0;
    let mut pr = three([(1000.0, 2000.0), (1350.0, 2120.0), (1500.0, 2610.0)], 437.25);
    pr[1].spiral_in = 35.0;
    let (l, r2) = (align(&pis), align(&pr));
    close!(l.length, r2.length, 1e-9);
    let (cl, cr) = (first_curve(&l), first_curve(&r2));
    close!(cl.tangent, cr.tangent, 1e-9);
    close!(cl.length, cr.length, 1e-9);
    let q = p(1300.0, 2160.0);
    let (s1, o1) = r2.station_offset(q).unwrap();
    let (s2, o2) = l.station_offset(p(1300.0, 4000.0 - 2160.0)).unwrap();
    close!(s1, s2, 1e-9);
    close!(o1, -o2, 1e-9);
    let _ = r;
}

/// Free haul on a triangular mass curve (peak 1000 m³ at the middle of
/// 200 m, F 50): chord at 750, free 250, overhaul volume 750 hauled an
/// average 125 m, overhaul 750 × (125 − 50) = 56 250 m³·m; the reach's
/// moment is the triangle, 100 000 m³·m, average haul 100 m.
#[test]
fn c5_free_haul_triangle() {
    let mh = mass_haul(&[(0.0, 0.0, 0.0), (100.0, 1000.0, 0.0), (200.0, 0.0, 1000.0)], 1.0, 1.0, Some(50.0)).unwrap();
    assert_eq!(mh.reaches.len(), 1);
    let r = &mh.reaches[0];
    close!(r.volume, 1000.0, 1e-9);
    close!(r.moment, 100_000.0, 1e-6);
    close!(r.distance, 100.0, 1e-9);
    let f = r.free.unwrap();
    close!(f.level, 750.0, 1e-6);
    close!(f.free_volume, 250.0, 1e-6);
    close!(f.over_volume, 750.0, 1e-6);
    close!(f.over_distance, 125.0, 1e-6);
    close!(f.overhaul, 56_250.0, 1e-3);
}

/// The overlay is exact whatever the triangulations: the pyramid against a
/// base plane triangulated from 37 scattered points (z = 0.1n − 0.05e +
/// 2) gives V = pyramid − ∫plane = 3200 − 1600·(2 + 2 − 1) = −1600 net.
#[test]
fn t4_overlay_with_different_triangulations() {
    let z = |n: f64, e: f64| 0.1 * n - 0.05 * e + 2.0;
    let mut pts = vec![(0.0, 0.0, z(0.0, 0.0)), (40.0, 0.0, z(40.0, 0.0)), (40.0, 40.0, z(40.0, 40.0)), (0.0, 40.0, z(0.0, 40.0))];
    let mut s = 12345_u64;
    for _ in 0..33 {
        s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let n = (s >> 11) as f64 / (1u64 << 53) as f64 * 40.0;
        s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let e = (s >> 11) as f64 / (1u64 << 53) as f64 * 40.0;
        pts.push((n, e, z(n, e)));
    }
    let base = tin(&pts);
    let top = tin(&[(0.0, 0.0, 0.0), (40.0, 0.0, 0.0), (40.0, 40.0, 0.0), (0.0, 40.0, 0.0), (20.0, 20.0, 6.0)]);
    let (cut, fill, area) = tin_volume(&base, &top);
    close!(area, 1600.0, 1e-6);
    close!(fill - cut, 3200.0 - 1600.0 * 3.0, 1e-6);
}

/// Section area between two polylines: a trapezoidal cut, top at 10,
/// bottom 4 m wide at 7 with 2:1 sides → (4 + 16)/2 × 3 = 30 m².
#[test]
fn c6_area_between_polylines() {
    use civil_engine::section::area_between;
    let top = vec![vec![(-20.0, 10.0), (20.0, 10.0)]];
    let bottom = vec![vec![(-20.0, 12.0), (-8.0, 10.0), (-2.0, 7.0), (2.0, 7.0), (8.0, 10.0), (20.0, 12.0)]];
    close!(area_between(&top, &bottom), 30.0, 1e-9);
    // And the fill above the ground the other way round (the two wedges).
    close!(area_between(&bottom, &top), 2.0 * 12.0 * 2.0 / 2.0, 1e-9);
}

/// Standard step (HEC-RAS) and a fine direct step agree on the M1 curve
/// of h7: the depth 2.6 m is reached where the direct step says.
#[test]
fn h15_standard_step_matches_direct_step() {
    let sec = Section::Prismatic(prism(Shape::trapezoidal(5.0, 2.0), 0.025));
    let r = PrismaticReach::new(sec, 30.0, 0.001);
    let x = r.direct_step(3.2, 2.6, 600, 0.0).unwrap().last().unwrap().station;
    let prof = r.profile(0.0, 3.2, 900.0, 1.0).unwrap();
    let at = prof.points.iter().min_by(|a, b| (a.station - x).abs().total_cmp(&(b.station - x).abs())).unwrap();
    close!(at.depth, 2.6, 2e-3);
}

/// Lot layout by area: a 100 × 30 parcel cut square to its 100 m
/// frontage into lots of 600 m² gives five 20 m lots.
#[test]
fn l4_layout_by_area() {
    use civil_engine::parcel::layout::{layout, Method as LMethod, Remainder, Rules};
    let ring = vec![Seg::line([0.0, 0.0], [100.0, 0.0]), Seg::line([100.0, 0.0], [100.0, 30.0]), Seg::line([100.0, 30.0], [0.0, 30.0]), Seg::line([0.0, 30.0], [0.0, 0.0])];
    let front = vec![ring[0]];
    let rules = Rules { area: 600.0, min_area: 0.0, min_frontage: None, setback: 0.0, auto: true, remainder: Remainder::Last };
    let plan = layout(&ring, &front, LMethod::SlideAngle(PI / 2.0), &rules).unwrap();
    let areas: Vec<f64> = plan.pieces.iter().map(|q| q.area).collect();
    assert_eq!(areas.len(), 5, "{areas:?}");
    for a in &areas {
        close!(*a, 600.0, 1e-4);
    }
    for (c, x) in plan.cuts.iter().zip([20.0, 40.0, 60.0, 80.0]) {
        close!(c.a[0].min(c.b[0]), x, 1e-4);
    }
}

// ───────────────────────────── Batch 3: edge cases ─────────────────────────────

/// Cross slopes through the A1 runoff (AASHTO 3.3.8 profile of the outside
/// and inside lanes, pivot on the centreline): normal crown −2/−2, at
/// mid-runout −1 outside, at full super +e/−e, on a right curve the left
/// lane is the outside one. The edge-of-lane gradient is Δ = 0.50 % in
/// every part of the runoff.
#[test]
fn s6_cross_slopes_and_relative_gradient() {
    use civil_engine::superelevation::{calculate, cross_slopes};
    let a = align(&three([(1000.0, 2000.0), (1350.0, 2120.0), (1500.0, 2610.0)], 437.25));
    let s = SuperelevationSettings::default();
    let (cs, _) = calculate(&a, &s);
    let c = &cs[0];
    let e = c.e_design;
    let (l, r) = cross_slopes(&cs, &s, 50.0);
    close!(l, -2.0, 1e-12);
    close!(r, -2.0, 1e-12);
    let (l, r) = cross_slopes(&cs, &s, (c.begin_normal_crown + c.level_crown) / 2.0);
    close!(l, -1.0, 1e-9);
    close!(r, -2.0, 1e-9);
    let (l, r) = cross_slopes(&cs, &s, 300.0);
    close!(l, e, 1e-9);
    close!(r, -e, 1e-9);
    // Edge gradient: lane 3.6 m × slope change / length = 0.50 %.
    let g = |s0: f64, s1: f64, d: f64| 3.6 * d / (s1 - s0);
    close!(g(c.begin_normal_crown, c.level_crown, 2.0), 0.50, 1e-9);
    close!(g(c.level_crown, c.begin_full_super, e), 0.50, 1e-9);
    close!(g(c.reverse_crown, c.begin_full_super, e - 2.0), 0.50, 1e-9);
}

/// Rail equilibrium cant E = G·V²/(g·R): 1500 mm, 120 km/h, R 1000 →
/// 169.95 mm (the usual 11.8·V²/R gives 169.9).
#[test]
fn s7_rail_equilibrium_cant() {
    close!(civil_engine::rail_cant::equilibrium_cant(1500.0, 120.0, 1000.0), 169.9527021629881, 1e-9);
}

/// A 179.43° deflection with R 5 (T = 1000.025, L = 15.658) still builds.
#[test]
fn a10_near_hairpin_curve() {
    let a = align(&three([(0.0, 0.0), (2000.0, 0.0), (0.0, 20.0)], 5.0));
    let c = first_curve(&a);
    close!(c.delta.to_degrees(), 179.4270613023165, 1e-9);
    close!(c.tangent, 1000.0249993749908, 1e-6);
    close!(c.length, 15.657964934515638, 1e-9);
}

/// Normal depth at the extremes: S 1e-6 (10.603 m deep), S 0.5 (0.780 m)
/// and a trickle in a 0.3 m channel (1.78 mm). ref (bisection).
#[test]
fn h16_normal_depth_extremes() {
    for (b, n, s, q, y) in [(4.0, 0.03, 1e-6, 2.0, 10.603131377745349), (4.0, 0.03, 0.5, 50.0, 0.7796745158353325), (0.3, 0.011, 0.02, 1e-4, 0.0017795189813488755)] {
        let r = prism(Shape::Rectangular { b }, n);
        close!(normal_depth(&r, q, s, &SI).unwrap().depth(), y, y * 1e-6);
    }
}

/// The weir's head for a flow inverts Q(H) with Villemonte: broad 4 m,
/// C 1.7, Q 3, tailwater 0.3 m over the crest → H 0.6400.
#[test]
fn h17_weir_head_for_flow() {
    use civil_engine::hydraulics::weir::Weir;
    close!(Weir::broad(0.0, 4.0, 1.70).head_for(3.0, 0.3).unwrap(), 0.6400461947058638, 1e-7);
}

/// TIN elevation on a vertex and on a shared edge (no gap between the two
/// triangles), and nothing outside.
#[test]
fn t5_tin_on_vertex_edge_and_outside() {
    let t = plane(100.0, 0.03, 0.04, 50.0);
    close!(t.elevation_at(p(50.0, 50.0)).unwrap(), 103.5, 1e-12);
    close!(t.elevation_at(p(25.0, 25.0)).unwrap(), 101.75, 1e-12);
    close!(t.elevation_at(p(0.0, 25.0)).unwrap(), 101.0, 1e-12);
    assert!(t.elevation_at(p(50.0001, 25.0)).is_none());
}

/// A traverse angle right of almost 360° (and a near-north course) wraps
/// correctly: an exact square closes with every method.
#[test]
fn g8_angle_wrap_near_north() {
    // A thin quadrilateral whose first course points just west of north.
    let pts = [("A", 0.0, 0.0), ("B", 100.0, -0.001), ("C", 100.0, 50.0), ("D", 0.0, 50.0)];
    let m = pts.len();
    let mut t = Traverse::new("Wrap");
    t.set_control(Control { name: "A".into(), n: 0.0, e: 0.0, z: None, point: None });
    t.backsight = Some(Reference::Azimuth { az: azimuth(0.0, 0.0, 0.0, 50.0), name: "D".into() });
    for i in 0..m {
        let (pp, b, f) = (pts[i], pts[(i + m - 1) % m], pts[(i + 1) % m]);
        let ang = (azimuth(pp.1, pp.2, f.1, f.2) - azimuth(pp.1, pp.2, b.1, b.2)).rem_euclid(2.0 * PI);
        let mut o = Observation::new(f.0, ang, HorizKind::AngleRight);
        o.dist = Some((f.1 - pp.1).hypot(f.2 - pp.2));
        o.dist_kind = DistKind::Horizontal;
        t.setups.push(Setup { station: pp.0.into(), backsight: b.0.into(), bs_reading: 0.0, hi: 0.0, observations: vec![o] });
    }
    t.close_point = Some("A".into());
    for meth in Method::ALL {
        let a = adjust(&t, meth, true).unwrap();
        close!(a.angular.unwrap(), 0.0, 1e-12);
        let b = a.station("B").unwrap();
        close!(b.n, 100.0, 1e-7);
        close!(b.e, -0.001, 1e-7);
    }
}

/// With spirals the runoff is the spiral (AASHTO 3.3.8.7): level crown at
/// the TS, full super at the SC, runout Ls·NC/e before the TS.
#[test]
fn s8_spiral_runoff_stations() {
    use civil_engine::superelevation::calculate;
    let mut pis = three([(1000.0, 2000.0), (1350.0, 2120.0), (1500.0, 2610.0)], 300.0);
    pis[1].spiral_in = 80.0;
    pis[1].spiral_out = 80.0;
    let a = align(&pis);
    let (cs, _) = calculate(&a, &SuperelevationSettings::default());
    let c = &cs[0];
    let ts = (350.0_f64).hypot(120.0) - 193.46795755167403;
    let sc = ts + 80.0;
    let st = ts + 160.0 + 203.03042788738014;
    close!(c.level_crown, ts, 1e-5);
    close!(c.begin_full_super, sc, 1e-5);
    close!(c.begin_normal_crown, ts - 80.0 * 2.0 / c.e_design, 1e-5);
    close!(c.reverse_crown, ts + 80.0 * 2.0 / c.e_design, 1e-5);
    close!(c.end_full_super, st - 80.0, 1e-5);
    close!(c.level_crown_out, st, 1e-5);
}

/// The legal description walks clockwise from the north-west corner; the
/// north arc (R = (c²/4 + s²)/2s = 78 m, Δ = 2·asin(30/78)) is then walked
/// west to east with its centre to the south: a curve to the right.
#[test]
fn l5_arc_course_direction() {
    use civil_engine::parcel::text::Course;
    let ring = vec![
        Seg::line([0.0, 0.0], [60.0, 0.0]),
        Seg::line([60.0, 0.0], [60.0, 40.0]),
        Seg::arc([60.0, 40.0], [0.0, 40.0], 0.2),
        Seg::line([0.0, 40.0], [0.0, 0.0]),
    ];
    let cs = courses(&ring);
    match cs[0] {
        Course::Arc { from, to, radius, delta, right, chord_bearing, .. } => {
            assert_eq!((from, to), ([0.0, 40.0], [60.0, 40.0]));
            close!(radius, 78.0, 1e-9);
            close!(delta, 2.0 * (30.0_f64 / 78.0).asin(), 1e-12);
            assert!(right);
            close!(chord_bearing.to_degrees(), 90.0, 1e-9);
        }
        c => panic!("{c:?}"),
    }
    match cs[1] {
        Course::Line { bearing, distance, .. } => {
            close!(bearing.to_degrees(), 180.0, 1e-9);
            close!(distance, 40.0, 1e-12);
        }
        c => panic!("{c:?}"),
    }
}

/// Jump lengths: USBR L ≈ 6.1·y2 (Peterka, flat part of the curve) and
/// Silvester (1964) L = 9.75·y1·(F1 − 1)^1.01 for the h4 jump.
#[test]
fn h18_jump_lengths() {
    let r = prism(Shape::Rectangular { b: 3.0 }, 0.014);
    let j = hydraulic_jump(&r, 12.0, 0.35, &SI).unwrap();
    close!(j.length_usbr, 6.1 * 2.8828686900258673, 1e-5);
    close!(j.length_silvester.unwrap(), 9.75 * 0.35 * (6.167702554251169_f64 - 1.0).powf(1.01), 1e-9);
}
