// SPDX-License-Identifier: LGPL-2.1-or-later
//! Grading projections and daylight against closed-form answers (Road leaves
//! this geometry to FreeCAD, so there are no Road golden values).

use civil_engine::grading::{daylight, grade, rays, Criteria, Outcome, Ray, Side};
use civil_engine::Point;

const EPS: f64 = 1e-6;

/// A 20 × 20 square pad at elevation z, north-east of the origin
/// (clockwise in plan; `same_answer_either_way_round` checks the other way).
fn square(z: f64) -> Vec<[f64; 3]> {
    vec![[20.0, 0.0, z], [20.0, 20.0, z], [0.0, 20.0, z], [0.0, 0.0, z]]
}

fn flat(z: f64) -> impl Fn(Point) -> Option<f64> {
    move |_| Some(z)
}

/// Plan distance from a ray's start to its end.
fn plan(p: &civil_engine::grading::Projection) -> f64 {
    (p.end[0] - p.ray.start[0]).hypot(p.end[1] - p.ray.start[1])
}

#[test]
fn flat_ground_daylights_at_dz_times_ratio() {
    let c = Criteria { cut: 2.0, fill: 3.0, ..Default::default() };
    // Fill: pad 5 m above the ground at 3:1 → 15 m out.
    let ps = grade(&square(105.0), &c, &flat(100.0)).unwrap();
    assert!(ps.len() > 4 * 4);
    for p in &ps {
        assert_eq!((p.side, p.outcome), (Some(Side::Fill), Outcome::Daylight));
        assert!((p.length - 15.0).abs() < EPS && (plan(p) - 15.0).abs() < EPS, "{}", p.length);
        assert!((p.end[2] - 100.0).abs() < EPS);
    }
    // Cut: pad 4 m below at 2:1 → 8 m out.
    for p in grade(&square(96.0), &c, &flat(100.0)).unwrap() {
        assert_eq!(p.side, Some(Side::Cut));
        assert!((p.length - 8.0).abs() < EPS);
        assert!((p.end[2] - 100.0).abs() < EPS);
    }
    // On the ground: no length.
    for p in grade(&square(100.0), &c, &flat(100.0)).unwrap() {
        assert_eq!((p.length, p.outcome), (0.0, Outcome::Daylight));
    }
}

#[test]
fn same_answer_either_way_round() {
    let c = Criteria::default();
    let ccw = grade(&square(105.0), &c, &flat(100.0)).unwrap();
    let mut cw_pts = square(105.0);
    cw_pts.reverse();
    let cw = grade(&cw_pts, &c, &flat(100.0)).unwrap();
    assert_eq!(ccw.len(), cw.len());
    // Every ray points away from the pad centre.
    for p in ccw.iter().chain(&cw) {
        let (dn, de) = (p.ray.start[0] - 10.0, p.ray.start[1] - 10.0);
        assert!(dn * p.ray.dir[0] + de * p.ray.dir[1] > 0.0);
    }
}

#[test]
fn tilted_plane_closed_form() {
    // Ground z = 100 + 0.05·e (rising east). Pad edge point at e = 20 going east.
    let g = 0.05;
    let ground = move |p: Point| Some(100.0 + g * p.e);
    let c = Criteria { cut: 2.0, fill: 3.0, ..Default::default() };
    let ray = |z: f64| Ray { start: [10.0, 20.0, z], dir: [0.0, 1.0], rate: 1.0, vertex: None, inside_corner: false };
    // Cut from z = 99 (ground there 101): 99 + d/2 = 101 + 0.05 d → d = 2 / 0.45.
    let p = daylight(&ray(99.0), &c, &ground);
    assert_eq!(p.side, Some(Side::Cut));
    assert!((p.length - 2.0 / 0.45).abs() < EPS, "{}", p.length);
    assert!((p.end[2] - ground(Point::new(10.0, 20.0 + p.length)).unwrap()).abs() < EPS);
    // Fill from z = 104: 104 − d/3 = 101 + 0.05 d → d = 3 / (1/3 + 0.05).
    let p = daylight(&ray(104.0), &c, &ground);
    assert_eq!(p.side, Some(Side::Fill));
    assert!((p.length - 3.0 / (1.0 / 3.0 + 0.05)).abs() < EPS, "{}", p.length);
    // Going west (down the plane) the fill daylights sooner: 104 − d/3 = 101 − 0.05 d.
    let west = Ray { dir: [0.0, -1.0], ..ray(104.0) };
    let p = daylight(&west, &c, &ground);
    assert!((p.length - 3.0 / (1.0 / 3.0 - 0.05)).abs() < EPS, "{}", p.length);
}

#[test]
fn sloped_footprint_uses_each_points_elevation() {
    // The north-east corner is at z 108, the others at 104; flat ground at 100, 2:1.
    let pts = vec![[0.0, 0.0, 104.0], [0.0, 20.0, 104.0], [20.0, 20.0, 108.0], [20.0, 0.0, 104.0]];
    let ps = grade(&pts, &Criteria::default(), &flat(100.0)).unwrap();
    for p in ps {
        assert!((p.length - 2.0 * (p.ray.start[2] - 100.0)).abs() < EPS, "z {} length {}", p.ray.start[2], p.length);
    }
}

#[test]
fn outside_corner_fan() {
    let c = Criteria { fan_angle: 15.0, ..Default::default() };
    let rs = rays(&square(105.0), &c).unwrap();
    // 90° in 15° steps: 7 rays per corner, normals of both sides included.
    for v in 0..4 {
        let fan: Vec<&Ray> = rs.iter().filter(|r| r.vertex == Some(v)).collect();
        assert_eq!(fan.len(), 7);
        for w in fan.windows(2) {
            let cos = w[0].dir[0] * w[1].dir[0] + w[0].dir[1] * w[1].dir[1];
            assert!((cos - 15f64.to_radians().cos()).abs() < 1e-12);
        }
        for r in &fan {
            assert!((r.dir[0].hypot(r.dir[1]) - 1.0).abs() < 1e-12);
            assert_eq!(r.rate, 1.0);
        }
    }
    // On flat ground the fan's ends lie on a quarter circle round the corner (a cone).
    let ps = grade(&square(105.0), &c, &flat(100.0)).unwrap();
    for p in ps.iter().filter(|p| p.ray.vertex.is_some()) {
        let r = (p.end[0] - p.ray.start[0]).hypot(p.end[1] - p.ray.start[1]);
        assert!((r - 10.0).abs() < EPS);
    }
    // Each 20 m side at step 5 gets 3 projections between its corners.
    let side_rays = rs.iter().filter(|r| r.vertex.is_none()).count();
    assert_eq!(side_rays, 4 * 3);
}

/// An L: the inside corner is at (n 10, e 10).
fn ell(z: f64) -> Vec<[f64; 3]> {
    // Counter-clockwise in plan (x = e, y = n).
    vec![[0.0, 0.0, z], [0.0, 20.0, z], [10.0, 20.0, z], [10.0, 10.0, z], [20.0, 10.0, z], [20.0, 0.0, z]]
}

#[test]
fn inside_corner_bisector_and_trim() {
    let c = Criteria { fill: 2.0, step: 2.0, ..Default::default() };
    let ps = grade(&ell(105.0), &c, &flat(100.0)).unwrap();
    let b: Vec<_> = ps.iter().filter(|p| p.ray.inside_corner).collect();
    assert_eq!(b.len(), 1);
    let b = b[0];
    assert_eq!(b.ray.vertex, Some(3));
    // Bisector of a 90° inside corner points north-east; the two slopes meet
    // along it, falling at cos 45° of their rate: 5 m drop → 10 / cos 45° out.
    let s = 0.5f64.sqrt();
    assert!((b.ray.dir[0] - s).abs() < 1e-12 && (b.ray.dir[1] - s).abs() < 1e-12);
    assert!((b.ray.rate - s).abs() < 1e-12);
    assert!((b.length - 10.0 / s).abs() < EPS && (b.end[2] - 100.0).abs() < EPS);
    // Side projections near the corner are cut where they meet the bisector:
    // a point 2 m from the corner along a side meets it 2 m out, at 105 − 2/2.
    let near: Vec<_> = ps.iter().filter(|p| p.ray.vertex.is_none() && ((p.ray.start[0] - 10.0).abs() + (p.ray.start[1] - 10.0).abs() - 2.0).abs() < 1e-9).collect();
    assert_eq!(near.len(), 2, "one on each side of the corner");
    for p in near {
        assert_eq!(p.outcome, Outcome::Trimmed);
        assert!((p.length - 2.0).abs() < EPS, "{}", p.length);
        assert!((p.end[2] - 104.0).abs() < EPS);
        // Its end is on the bisector.
        assert!(((p.end[0] - 10.0) - (p.end[1] - 10.0)).abs() < EPS);
    }
    // Projections far from the corner reach the ground.
    let far = ps.iter().filter(|p| p.outcome == Outcome::Daylight).count();
    assert!(far > 10);
    assert!(ps.iter().all(|p| p.outcome == Outcome::Daylight || p.outcome == Outcome::Trimmed));
}

#[test]
fn never_daylights_within_max_dist() {
    // Cut at 2:1 (rising 0.5 per m) into ground rising 0.6 per m: never meets.
    let ground = |p: Point| Some(100.0 + 0.6 * p.e);
    let c = Criteria { max_dist: 50.0, ..Default::default() };
    let ray = Ray { start: [0.0, 0.0, 99.0], dir: [0.0, 1.0], rate: 1.0, vertex: None, inside_corner: false };
    let p = daylight(&ray, &c, &ground);
    assert_eq!((p.side, p.outcome), (Some(Side::Cut), Outcome::NoDaylight));
    assert!((p.length - 50.0).abs() < 1e-12);
    assert!((p.end[2] - (99.0 + 25.0)).abs() < 1e-9, "ends on its slope at max_dist");
}

#[test]
fn off_the_surface() {
    // The surface stops at e = 30; a 2:1 fill from 110 to ground at 100 needs 20 m.
    let ground = |p: Point| (p.e <= 30.0).then_some(100.0);
    let c = Criteria::default();
    let ray = |e: f64| Ray { start: [0.0, e, 110.0], dir: [0.0, 1.0], rate: 1.0, vertex: None, inside_corner: false };
    let p = daylight(&ray(20.0), &c, &ground);
    assert_eq!(p.outcome, Outcome::OffSurface);
    assert!((p.length - 10.0).abs() < 1e-9 && (p.end[2] - 105.0).abs() < 1e-9);
    let p = daylight(&ray(5.0), &c, &ground);
    assert_eq!(p.outcome, Outcome::Daylight);
    let p = daylight(&ray(40.0), &c, &ground);
    assert_eq!((p.outcome, p.length, p.side), (Outcome::StartOffSurface, 0.0, None));
}

#[test]
fn bad_input_is_refused() {
    let c = Criteria::default();
    assert!(rays(&square(1.0)[..2], &c).is_err());
    assert!(rays(&[[0.0, 0.0, 0.0], [0.0, 10.0, 0.0], [0.0, 20.0, 0.0]], &c).unwrap_err().0.contains("no area"));
    for bad in [Criteria { cut: 0.0, ..c }, Criteria { fill: -1.0, ..c }, Criteria { step: 0.0, ..c }, Criteria { max_dist: f64::NAN, ..c }, Criteria { fan_angle: 0.5, ..c }] {
        assert!(rays(&square(1.0), &bad).is_err());
    }
    // A closing point equal to the first is dropped.
    let mut closed = square(1.0);
    closed.push(closed[0]);
    assert_eq!(rays(&closed, &c).unwrap(), rays(&square(1.0), &c).unwrap());
}

// ── Step 2: grading surface and volumes ────────────────────────────────

use civil_engine::grading::{build, volumes, Grading};
use civil_engine::surface::{grid_volume, Tin};

/// Flat ground at z over [-200, 300]² (two triangles).
fn flat_tin(z: f64) -> Tin {
    Tin { vertices: vec![[-200.0, -200.0, z], [-200.0, 300.0, z], [300.0, 300.0, z], [300.0, -200.0, z]], triangles: vec![[0, 1, 2], [0, 2, 3]] }
}

/// Volume of the slopes round one outside corner of `angle` radians,
/// fanned at `fan` degrees: pyramids of height h on the fan's triangles.
fn fan_volume(angle: f64, fan: f64, d: f64, h: f64) -> f64 {
    let m = (angle / fan.to_radians()).ceil();
    m * 0.5 * d * d * (angle / m).sin() * h / 3.0
}

fn plan_area(t: &Tin) -> f64 {
    t.triangles.iter().map(|tr| {
        let [a, b, c] = tr.map(|i| t.vertices[i as usize]);
        ((b[1] - a[1]) * (c[0] - a[0]) - (c[1] - a[1]) * (b[0] - a[0])).abs() / 2.0
    }).sum()
}

#[test]
fn square_pad_on_flat_ground_is_the_exact_frustum() {
    let quarter = std::f64::consts::FRAC_PI_2;
    for (z, side) in [(105.0, Side::Fill), (96.0, Side::Cut)] {
        let c = Criteria::default(); // 2:1, fan 15°
        let g = build(&square(z), &c, &flat_tin(100.0)).unwrap();
        assert!(g.warnings.is_empty());
        let (h, d, a) = ((z - 100.0f64).abs(), 2.0 * (z - 100.0f64).abs(), 20.0);
        // Pad top + four side strips + four fanned corners. Every face is planar, so exact.
        let want = a * a * h + 4.0 * a * d * h / 2.0 + 4.0 * fan_volume(quarter, 15.0, d, h);
        let (cut, fill, area) = volumes(&g, &flat_tin(100.0));
        let (got, other) = if side == Side::Fill { (fill, cut) } else { (cut, fill) };
        assert!((got - want).abs() < 1e-6 * want, "{side:?}: {got} vs {want}");
        assert!(other.abs() < 1e-9);
        // With round corners (true cones) the four corners hold π·d²·h/3. The 15° fans
        // (6 chords per corner) hold 12·sin 15°·d²·h/3, so they leave out
        // (π − 12·sin 15°)·d²·h/3: the tolerance against the round answer, 0.13 % here.
        let round = a * a * h + 4.0 * a * d * h / 2.0 + std::f64::consts::PI * d * d * h / 3.0;
        let chord_error = (std::f64::consts::PI - 12.0 * 15f64.to_radians().sin()) * d * d * h / 3.0;
        assert!((round - got - chord_error).abs() < 1e-6 * want);
        assert!(chord_error / round < 0.0014, "the fan is within 0.14 % of a round corner");
        // Area compared = the daylight polygon.
        assert!((area - plan_area(&g.tin)).abs() < 1e-6);
    }
}

/// Plan distance from (n, e) to the footprint polygon's edges.
fn dist_to(poly: &[[f64; 3]], n: f64, e: f64) -> f64 {
    (0..poly.len()).map(|i| {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        let (dn, de) = (b[0] - a[0], b[1] - a[1]);
        let t = (((n - a[0]) * dn + (e - a[1]) * de) / (dn * dn + de * de)).clamp(0.0, 1.0);
        (n - a[0] - t * dn).hypot(e - a[1] - t * de)
    }).fold(f64::MAX, f64::min)
}

#[test]
fn l_pad_keeps_its_notch_and_its_volume() {
    // 40 × 40 with a 20 × 20 notch cut out of the north-east; inside corner at (20, 20).
    let l: Vec<[f64; 3]> = [[0.0, 0.0], [0.0, 40.0], [20.0, 40.0], [20.0, 20.0], [40.0, 20.0], [40.0, 0.0]].iter().map(|p| [p[0], p[1], 102.5]).collect();
    let c = Criteria { step: 2.0, ..Default::default() };
    let g = build(&l, &c, &flat_tin(100.0)).unwrap();
    let (h, d) = (2.5, 5.0);
    // Nothing in the notch beyond the slopes: every triangle is on the pad or within d of it.
    let idx_inside = |n: f64, e: f64| !(n > 20.0 && e > 20.0) && n > 0.0 && e > 0.0 && n < 40.0 && e < 40.0;
    for t in &g.tin.triangles {
        let [a, b, cc] = t.map(|i| g.tin.vertices[i as usize]);
        let (n, e) = ((a[0] + b[0] + cc[0]) / 3.0, (a[1] + b[1] + cc[1]) / 3.0);
        assert!(idx_inside(n, e) || dist_to(&l, n, e) <= d + 1e-6, "triangle at ({n}, {e}) is outside the grading");
    }
    assert_eq!(g.tin.elevation_at(Point::new(35.0, 35.0)), None, "the notch stays open");
    assert!((g.tin.elevation_at(Point::new(22.0, 30.0)).unwrap() - (102.5 - 1.0)).abs() < 1e-9, "the notch's slope, 2 m out");
    // Exact volume: pad + strips along the 160 m perimeter + five fanned outside
    // corners. At the inside corner the two strips overlap in a d × d square; there each
    // point takes the slope of the side whose projection reaches it (cut at the bisector),
    // z = h·(1 − min(u, v)/d), which holds 2·h·d²/3, where the two strips counted h·d².
    let area = 40.0 * 40.0 - 20.0 * 20.0;
    let want = area * h + 160.0 * d * h / 2.0 - h * d * d / 3.0 + 5.0 * fan_volume(std::f64::consts::FRAC_PI_2, 15.0, d, h);
    let (_, fill, _) = volumes(&g, &flat_tin(100.0));
    assert!((fill - want).abs() < 1e-6 * want, "{fill} vs {want}");
}

#[test]
fn sloped_footprint_surface() {
    // A 30 × 20 pad rising 0.1 per m to the north (z 103 to 106), over flat ground at 100.
    let pts: Vec<[f64; 3]> = [[0.0, 0.0], [0.0, 30.0], [20.0, 30.0], [20.0, 0.0]].iter().map(|p| [p[0], p[1], 103.0 + 0.1 * p[0] * 1.5]).collect();
    let c = Criteria::default();
    let g = build(&pts, &c, &flat_tin(100.0)).unwrap();
    // The footprint and every projection line are triangle edges, so the surface
    // follows them exactly: half way out each line is half way down its slope.
    for p in &g.projections {
        assert_eq!(p.outcome, Outcome::Daylight);
        assert!((p.length - 2.0 * (p.ray.start[2] - 100.0)).abs() < EPS);
        let mid = Point::new((p.ray.start[0] + p.end[0]) / 2.0, (p.ray.start[1] + p.end[1]) / 2.0);
        let z = g.tin.elevation_at(mid).unwrap();
        assert!((z - (p.ray.start[2] + 100.0) / 2.0).abs() < 1e-9, "{z}");
    }
    // The pad top is the footprint's plane.
    assert!((g.tin.elevation_at(Point::new(10.0, 15.0)).unwrap() - 104.5).abs() < 1e-9);
    // Exact TIN volume against a fine grid estimate.
    let (_, fill, _) = volumes(&g, &flat_tin(100.0));
    let (_, gfill, _) = grid_volume(&flat_tin(100.0), &g.tin, 0.1).unwrap();
    assert!((fill - gfill).abs() < 0.002 * fill, "{fill} vs grid {gfill}");
}

#[test]
fn projections_off_the_surface_still_bound_it_with_warnings() {
    // The ground stops at e = 25; the pad's east slopes need 10 m and run off at e 25.
    let ground = Tin { vertices: vec![[-50.0, -50.0, 100.0], [-50.0, 25.0, 100.0], [70.0, 25.0, 100.0], [70.0, -50.0, 100.0]], triangles: vec![[0, 1, 2], [0, 2, 3]] };
    let g: Grading = build(&square(105.0), &Criteria::default(), &ground).unwrap();
    assert!(!g.warnings.is_empty());
    assert!(g.warnings.iter().all(|w| w.outcome == Outcome::OffSurface && w.text.contains("runs off the surface")));
    for w in &g.warnings {
        // Ends at the surface's edge, on its own 2:1 slope.
        let p = g.projections.iter().find(|p| p.end == w.at).unwrap();
        assert!((w.at[1] - 25.0).abs() < 1e-6, "{:?}", w.at);
        assert!((w.at[2] - (105.0 - p.length / 2.0)).abs() < 1e-9);
        assert!(p.length < 10.0);
    }
    // The east side's own projections run off 5 m out, at 102.5.
    assert!(g.warnings.iter().any(|w| (w.at[2] - 102.5).abs() < 1e-6));
    assert!(g.tin.elevation_at(Point::new(10.0, 24.0)).is_some());
    assert!(g.tin.elevation_at(Point::new(10.0, 26.0)).is_none());
}

#[test]
fn a_notch_narrower_than_its_slopes_is_refused() {
    // A U with a 2 m wide, 20 m deep slot; its slopes need 10 m each side.
    let u: Vec<[f64; 3]> = [[0.0, 0.0], [0.0, 30.0], [30.0, 30.0], [30.0, 16.0], [10.0, 16.0], [10.0, 14.0], [30.0, 14.0], [30.0, 0.0]].iter().map(|p| [p[0], p[1], 105.0]).collect();
    let e = build(&u, &Criteria::default(), &flat_tin(100.0)).unwrap_err();
    assert!(e.0.contains("cross each other"), "{e}");
}

// ── Step 4: raise and balance ──────────────────────────────────────────

use civil_engine::grading::{balance, offset_footprint};

/// The plane z = 100 + 0.05·e over [-200, 300]², exactly (two triangles).
fn tilted_tin() -> Tin {
    let z = |e: f64| 100.0 + 0.05 * e;
    Tin { vertices: vec![[-200.0, -200.0, z(-200.0)], [-200.0, 300.0, z(300.0)], [300.0, 300.0, z(300.0)], [300.0, -200.0, z(-200.0)]], triangles: vec![[0, 1, 2], [0, 2, 3]] }
}

#[test]
fn raising_a_pad_changes_its_volume_as_a_frustum() {
    let c = Criteria::default();
    let quarter = std::f64::consts::FRAC_PI_2;
    let frustum = |h: f64| {
        let d = 2.0 * h;
        400.0 * h + 4.0 * 20.0 * d * h / 2.0 + 4.0 * fan_volume(quarter, 15.0, d, h)
    };
    for dz in [1.0, -2.0, 0.5] {
        let g = build(&offset_footprint(&square(105.0), dz), &c, &flat_tin(100.0)).unwrap();
        let (_, fill, _) = volumes(&g, &flat_tin(100.0));
        assert!((fill - frustum(5.0 + dz)).abs() < 1e-6 * fill, "dz {dz}: {fill}");
    }
    // The footprint keeps its shape: every point moves by dz.
    let pts = vec![[0.0, 0.0, 101.0], [0.0, 30.0, 102.0], [10.0, 30.0, 103.0]];
    assert_eq!(offset_footprint(&pts, -0.5), [[0.0, 0.0, 100.5], [0.0, 30.0, 101.5], [10.0, 30.0, 102.5]]);
}

#[test]
fn balance_on_the_plane_through_the_pad_centre_is_zero() {
    // square() is centred at e = 10, where the plane is at 100.5: half the pad is cut,
    // half fill, and the slopes mirror each other, so it balances where it is.
    let c = Criteria::default();
    let b = balance(&square(100.5), &c, &tilted_tin(), 1.0, 50.0).unwrap();
    assert_eq!(b.dz, 0.0);
    assert!((b.cut - b.fill).abs() < 1e-9 * b.cut, "{} vs {}", b.cut, b.fill);
    // Start 1 m too high: it comes back down 1 m.
    let b = balance(&square(101.5), &c, &tilted_tin(), 1.0, 50.0).unwrap();
    assert!((b.dz + 1.0).abs() < 1e-4, "{}", b.dz);
    // Start 3 m too low.
    let b = balance(&square(97.5), &c, &tilted_tin(), 1.0, 50.0).unwrap();
    assert!((b.dz - 3.0).abs() < 1e-4, "{}", b.dz);
}

#[test]
fn balance_with_a_factor() {
    // Fill shrinks: cut must be 1.25 × fill, so the pad sits lower than the centre plane.
    let c = Criteria::default();
    let b = balance(&square(100.5), &c, &tilted_tin(), 1.25, 50.0).unwrap();
    assert!(b.dz < 0.0);
    assert!((b.cut - 1.25 * b.fill).abs() < 1e-3 * b.cut, "cut {} fill {}", b.cut, b.fill);
}

#[test]
fn balance_refusals() {
    let c = Criteria::default();
    // Flat ground: a pad above it is all fill at any offset that keeps it above,
    // and within ±2 m of 105 it never gets to the ground.
    let e = balance(&square(105.0), &c, &flat_tin(100.0), 1.0, 2.0).unwrap_err();
    assert!(e.0.contains("no balance within ±2 m"), "{e}");
    // The ground ends just east of the pad: at the balance the east slopes run off it.
    let z = |e: f64| 100.0 + 0.05 * e;
    let short = Tin { vertices: vec![[-200.0, -200.0, z(-200.0)], [-200.0, 21.0, z(21.0)], [300.0, 21.0, z(21.0)], [300.0, -200.0, z(-200.0)]], triangles: vec![[0, 1, 2], [0, 2, 3]] };
    let e = balance(&square(101.5), &c, &short, 1.0, 50.0).unwrap_err();
    assert!(e.0.contains("cut short"), "{e}");
    assert!(balance(&square(100.5), &c, &tilted_tin(), 0.0, 50.0).is_err());
}

/// A projection spacing small enough to make billions of rays (a typo in
/// STEP= or a damaged grading file) is refused, not built until memory runs
/// out.
#[test]
fn a_tiny_step_is_an_error_not_a_hang() {
    for step in [1e-9, 1e-300] {
        let c = Criteria { step, ..Default::default() };
        let e = rays(&square(100.0), &c).unwrap_err();
        assert!(e.to_string().contains("too small"), "{e}");
    }
}
