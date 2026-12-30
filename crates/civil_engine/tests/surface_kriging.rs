// SPDX-License-Identifier: GPL-3.0-or-later
//! Ordinary kriging and Smooth Surface by kriging (Civil 3D's Edits >
//! Smooth Surface, kriging). Road has no such command, so these are
//! independent checks; the hand example's weights come from
//! `tools/krige_ref.py` (numpy).

use civil_engine::points::{parse_points, PointFormat, PointStore};
use civil_engine::surface::{
    experimental_variogram, fit_variogram, Breakline, Definition, KrigeOptions, Kriging, Lag, SmoothMethod, SurfaceData, SurfaceEdit, Tin, Variogram, VariogramModel,
    KRIGE_NEIGHBOURS,
};
use civil_engine::Point;

/// A size × size grid 10 m apart, jittered inside when `jitter`, with z
/// from `f(n, e)`.
fn grid(size: usize, jitter: bool, f: impl Fn(f64, f64) -> f64) -> Vec<(Point, f64)> {
    let mut v = Vec::new();
    for i in 0..size {
        for j in 0..size {
            let jit = if !jitter || i == 0 || j == 0 || i == size - 1 || j == size - 1 { 0.0 } else { ((i * 7 + j * 13) % 5) as f64 * 0.37 };
            let (n, e) = (i as f64 * 10.0 + jit, j as f64 * 10.0 - jit / 2.0);
            v.push((Point::new(n, e), f(n, e)));
        }
    }
    v
}

fn plane(n: f64, e: f64) -> f64 {
    100.0 + n / 10.0 + e / 5.0
}

fn bumpy(n: f64, e: f64) -> f64 {
    100.0 + (n / 7.0).sin() * 2.0 + (e / 11.0).cos() * 1.5 + n * e / 2000.0
}

fn tin(pts: &[(Point, f64)]) -> Tin {
    Tin::build(pts, &[], 500.0, 180.0).unwrap().0
}

fn spots(span: f64) -> Vec<Point> {
    (0..400).map(|k| Point::new((k * 37 % 101) as f64 / 101.0 * span, (k * 61 % 103) as f64 / 103.0 * span)).collect()
}

const AUTO: KrigeOptions = KrigeOptions { model: None, range: None, sill: None, nugget: None };

/// tools/krige_ref.py: five points, the spot (3, 4), three variograms.
#[test]
fn hand_example_matches_numpy() {
    let pts = vec![[0.0, 0.0, 10.0], [10.0, 0.0, 12.0], [0.0, 10.0, 11.0], [10.0, 10.0, 15.0], [4.0, 7.0, 13.0]];
    let cases = [
        (
            Variogram { model: VariogramModel::Spherical, nugget: 0.0, sill: 10.0, range: 12.0 },
            [0.3430953581065498, 0.11006357325716246, 0.01855003547189959, -0.05498933116002799, 0.5832803643244162],
            11.713571619159334,
        ),
        (
            Variogram { model: VariogramModel::Exponential, nugget: 0.5, sill: 4.0, range: 15.0 },
            [0.2807849650802571, 0.13394213698775048, 0.11194868116755427, 0.06387653402100948, 0.4094476827434287],
            11.927558673478389,
        ),
        (
            Variogram { model: VariogramModel::Gaussian, nugget: 0.2, sill: 3.0, range: 20.0 },
            [0.34036700145913057, 0.11006645450277776, 0.002094421739170643, -0.08825994559138263, 0.6357320678903037],
            11.688123806458725,
        ),
    ];
    for (v, want, z) in cases {
        let k = Kriging::new(pts.clone(), v, KRIGE_NEIGHBOURS).unwrap();
        let p = Point::new(3.0, 4.0);
        let w = k.weights(p).unwrap();
        assert_eq!(w.len(), 5);
        assert!((w.iter().map(|x| x.1).sum::<f64>() - 1.0).abs() < 1e-12);
        for (i, wi) in w {
            assert!((wi - want[i]).abs() < 1e-10, "{v}: weight {i}: {wi} vs {}", want[i]);
        }
        assert!((k.z(p).unwrap() - z).abs() < 1e-10, "{v}");
    }
}

#[test]
fn data_points_are_reproduced_exactly() {
    let pts = grid(9, true, bumpy);
    let t = tin(&pts);
    // Zero nugget, each model; and with a nugget too (gamma(0) = 0).
    for model in VariogramModel::ALL {
        for nugget in [0.0, 0.3] {
            let k = Kriging::new(t.vertices.clone(), Variogram { model, nugget, sill: 3.0, range: 40.0 }, KRIGE_NEIGHBOURS).unwrap();
            for (p, z) in &pts {
                assert_eq!(k.z(*p).unwrap(), *z, "{model:?} {nugget} {p:?}");
            }
        }
    }
    // The fitted one.
    let k = Kriging::of_tin(&t, &AUTO).unwrap();
    for (p, z) in &pts {
        assert_eq!(k.z(*p).unwrap(), *z);
    }
    // A hair off a data point stays close to it with zero nugget.
    let k = Kriging::new(t.vertices.clone(), Variogram { model: VariogramModel::Spherical, nugget: 0.0, sill: 3.0, range: 40.0 }, KRIGE_NEIGHBOURS).unwrap();
    for (p, z) in &pts {
        let near = k.z(Point::new(p.n + 1e-4, p.e - 1e-4)).unwrap();
        assert!((near - z).abs() < 1e-3, "{p:?}: {near} vs {z}");
    }
}

#[test]
fn level_plane_is_reproduced_exactly() {
    let t = tin(&grid(8, true, |_, _| 123.456));
    let k = Kriging::of_tin(&t, &AUTO).unwrap();
    assert_eq!(k.variogram().sill, 0.0);
    for p in spots(70.0) {
        assert!((k.z(p).unwrap() - 123.456).abs() < 1e-9, "{p:?}");
    }
}

#[test]
fn tilted_plane_is_reproduced() {
    // Exactly, where the 16 neighbours lie symmetrically about the spot:
    // the cell centres of a regular grid, away from its edge.
    let t = tin(&grid(10, false, plane));
    for opts in [AUTO, KrigeOptions { model: Some(VariogramModel::Exponential), range: Some(60.0), sill: Some(50.0), nugget: Some(1.0) }] {
        let k = Kriging::of_tin(&t, &opts).unwrap();
        for i in 2..7 {
            for j in 2..7 {
                let p = Point::new(i as f64 * 10.0 + 5.0, j as f64 * 10.0 + 5.0);
                assert!((k.z(p).unwrap() - plane(p.n, p.e)).abs() < 1e-9, "{p:?}: {}", k.z(p).unwrap());
            }
        }
    }
    // Elsewhere inside closely (ordinary kriging assumes a constant
    // local mean): within 2 % of the plane's 21 m relief here.
    let t = tin(&grid(8, true, plane));
    let k = Kriging::of_tin(&t, &AUTO).unwrap();
    let worst = spots(70.0).iter().map(|&p| (k.z(p).unwrap() - plane(p.n, p.e)).abs()).fold(0.0, f64::max);
    assert!(worst < 0.4, "{worst}");
}

#[test]
fn nearest_neighbours_are_the_nearest() {
    let pts = grid(12, true, bumpy);
    let t = tin(&pts);
    let k = Kriging::new(t.vertices.clone(), Variogram { model: VariogramModel::Spherical, nugget: 0.0, sill: 3.0, range: 40.0 }, 7).unwrap();
    for p in spots(140.0).into_iter().chain([Point::new(-30.0, 55.0), Point::new(200.0, 200.0)]) {
        let mut d: Vec<(f64, usize)> = t.vertices.iter().enumerate().map(|(i, v)| ((v[0] - p.n).hypot(v[1] - p.e), i)).collect();
        d.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        if d[0].0 < 1e-9 {
            continue;
        }
        let got: Vec<usize> = k.weights(p).unwrap().iter().map(|w| w.0).collect();
        assert_eq!(got, d[..7].iter().map(|x| x.1).collect::<Vec<_>>(), "{p:?}");
    }
}

#[test]
fn fit_recovers_a_known_model() {
    for (truth, tol) in [
        (Variogram { model: VariogramModel::Spherical, nugget: 0.4, sill: 5.0, range: 60.0 }, 0.02),
        (Variogram { model: VariogramModel::Exponential, nugget: 0.0, sill: 2.0, range: 45.0 }, 0.02),
        (Variogram { model: VariogramModel::Gaussian, nugget: 0.1, sill: 3.0, range: 80.0 }, 0.02),
    ] {
        let lags: Vec<Lag> = (1..=15).map(|k| { let h = k as f64 * 8.0 - 3.0; Lag { h, gamma: truth.gamma(h), pairs: 100 + 10 * k } }).collect();
        let v = fit_variogram(&lags, &AUTO).unwrap();
        assert_eq!(v.model, truth.model);
        assert!((v.range / truth.range - 1.0).abs() < tol, "{truth}: {v}");
        assert!((v.sill / truth.sill - 1.0).abs() < tol, "{truth}: {v}");
        assert!((v.nugget - truth.nugget).abs() < tol * truth.sill, "{truth}: {v}");
        // Overrides are kept as given, the rest still fitted.
        let o = fit_variogram(&lags, &KrigeOptions { model: Some(VariogramModel::Exponential), range: Some(33.0), sill: None, nugget: Some(0.05) }).unwrap();
        assert_eq!((o.model, o.range, o.nugget), (VariogramModel::Exponential, 33.0, 0.05));
        assert!(o.sill > 0.05);
        let o = fit_variogram(&lags, &KrigeOptions { model: None, range: None, sill: Some(7.0), nugget: None }).unwrap();
        assert_eq!(o.sill, 7.0);
        assert!(o.nugget >= 0.0 && o.nugget < 7.0);
        // All given: nothing is fitted, even with no lags.
        let all = KrigeOptions { model: Some(VariogramModel::Gaussian), range: Some(10.0), sill: Some(2.0), nugget: None };
        assert_eq!(fit_variogram(&[], &all).unwrap(), Variogram { model: VariogramModel::Gaussian, nugget: 0.0, sill: 2.0, range: 10.0 });
    }
    assert!(fit_variogram(&[], &AUTO).is_err());
}

#[test]
fn experimental_variogram_by_hand() {
    // Four points on a line 3 m apart: extent 9 m, so lags up to 3 m
    // (exclusive) in 15 classes: no pair is closer than 3 m.
    let line = [[0.0, 0.0, 1.0], [0.0, 3.0, 2.0], [0.0, 6.0, 4.0], [0.0, 9.0, 7.0]];
    assert!(experimental_variogram(&line).is_empty());
    // A unit square with one raised corner: diagonal 1.414, lags below
    // 0.471: none either.
    assert!(experimental_variogram(&[[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 1.0]]).is_empty());
    // Two close pairs far apart: one class, by hand.
    // Pairs under max = hypot(0.5, 30) / 3 = 10.0014: (a, b) h 0.5 dz 1
    // and (c, d) h 0.5 dz 3: gamma = (0.5 + 4.5) / 2 = 2.5.
    let v = experimental_variogram(&[[0.0, 0.0, 0.0], [0.5, 0.0, 1.0], [0.0, 30.0, 5.0], [0.5, 30.0, 2.0]]);
    assert_eq!(v, vec![Lag { h: 0.5, gamma: 2.5, pairs: 2 }]);
    // A real one rises with distance.
    let v = experimental_variogram(&tin(&grid(9, true, bumpy)).vertices);
    assert!(v.len() >= 10);
    assert!(v[0].gamma < v[v.len() - 1].gamma);
}

#[test]
fn smooth_adds_the_same_spots_as_natural_neighbour() {
    let pts = grid(6, true, bumpy);
    let (lo, hi) = pts.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), (_, z)| (a.min(*z), b.max(*z)));
    let region = vec![Point::new(12.0, 12.0), Point::new(12.0, 38.0), Point::new(38.0, 38.0), Point::new(38.0, 12.0)];
    for (method, region) in [(SmoothMethod::Grid { dx: 7.0, dy: 7.0 }, None), (SmoothMethod::Centroids, None), (SmoothMethod::Grid { dx: 2.0, dy: 2.0 }, Some(region))] {
        let (mut a, mut b) = (tin(&pts), tin(&pts));
        let area = a.area();
        let n = a.smooth_natural(method, region.as_deref(), &[]).unwrap();
        let (k, v) = b.smooth_krige(method, region.as_deref(), &[], &AUTO).unwrap();
        assert_eq!(n, k);
        assert!(n > 0 && v.sill > 0.0 && v.range > 0.0);
        assert_eq!(a.triangles, b.triangles);
        assert!((b.area() - area).abs() < 1e-6);
        let mut differs = 0;
        for (va, vb) in a.vertices.iter().zip(&b.vertices) {
            assert_eq!((va[0], va[1]), (vb[0], vb[1]));
            // Kriging may pass the data's range a little, not wildly.
            assert!(vb[2] > lo - 1.0 && vb[2] < hi + 1.0, "{vb:?}");
            differs += usize::from((va[2] - vb[2]).abs() > 1e-6);
        }
        assert!(differs > 0);
        // The original points keep their elevations.
        assert_eq!(&b.vertices[..36], &tin(&pts).vertices[..]);
    }
    // A plane stays (nearly) a plane.
    let mut t = tin(&grid(6, true, plane));
    t.smooth_krige(SmoothMethod::Grid { dx: 7.0, dy: 7.0 }, None, &[], &AUTO).unwrap();
    assert!(t.vertices.iter().all(|v| (v[2] - plane(v[0], v[1])).abs() < 0.5));
}

#[test]
fn breaklines_stay_and_edit_replays() {
    let pts = grid(6, true, bumpy);
    let mut text = String::new();
    for (k, (p, z)) in pts.iter().enumerate() {
        text += &format!("{},{},{},{}\n", k + 1, p.n, p.e, z);
    }
    let mut store = PointStore::default();
    store.add(parse_points(&text, &PointFormat::parse("PNEZ").unwrap()).unwrap().0, None);
    let line = vec![[25.0, 5.0, 101.0], [26.0, 25.0, 102.0], [24.0, 45.0, 101.5]];
    let def = Definition::Points { groups: vec!["*".into()], breaklines: vec![Breakline::Standard(line.clone())], contours: vec![], objects: vec![], max_length: 500.0, max_angle: 180.0 };
    let (mut s, _, _) = SurfaceData::build("EG", def.clone(), &store).unwrap();
    let before = s.tin.vertices.len();
    let edit = SurfaceEdit::KrigeSmooth { method: SmoothMethod::Grid { dx: 2.5, dy: 2.5 }, region: None, variogram: KrigeOptions { model: Some(VariogramModel::Spherical), ..AUTO } };
    s.edit(edit).unwrap();
    assert!(s.tin.vertices.len() > before + 100);
    let idx = |v: &[f64; 3]| s.tin.vertices.iter().position(|w| (w[0] - v[0]).abs() < 1e-9 && (w[1] - v[1]).abs() < 1e-9).unwrap() as u32;
    for w in line.windows(2) {
        let (a, b) = (idx(&w[0]), idx(&w[1]));
        assert!(s.tin.triangles.iter().any(|t| t.contains(&a) && t.contains(&b)), "{w:?}");
    }
    // A rebuild fits the same variogram again: the same surface.
    let (mut r, _, _) = SurfaceData::build("EG", def, &store).unwrap();
    assert!(r.replay(s.edits.clone()).is_empty());
    assert_eq!(r.tin, s.tin);
}

#[test]
fn bad_input_is_refused() {
    let mut t = tin(&grid(4, true, plane));
    let before = t.clone();
    let g = SmoothMethod::Grid { dx: 3.0, dy: 3.0 };
    assert!(t.smooth_krige(SmoothMethod::Grid { dx: 0.0, dy: 1.0 }, None, &[], &AUTO).is_err());
    assert!(t.smooth_krige(SmoothMethod::Centroids, Some(&[Point::new(0.0, 0.0), Point::new(1.0, 1.0)]), &[], &AUTO).is_err());
    for bad in [
        KrigeOptions { range: Some(0.0), ..AUTO },
        KrigeOptions { range: Some(f64::NAN), ..AUTO },
        KrigeOptions { sill: Some(-1.0), ..AUTO },
        KrigeOptions { nugget: Some(-0.1), ..AUTO },
        KrigeOptions { sill: Some(1.0), nugget: Some(1.0), ..AUTO },
    ] {
        let e = t.smooth_krige(g, None, &[], &bad).unwrap_err();
        assert!(e.to_string().contains("variogram"), "{e}");
    }
    assert_eq!(t, before);
    assert!(Kriging::new(vec![], Variogram { model: VariogramModel::Spherical, nugget: 0.0, sill: 1.0, range: 1.0 }, 16).is_err());
}

#[test]
fn serde_and_text() {
    let tri = vec![Point::new(0.0, 0.0), Point::new(0.0, 2.0), Point::new(1.0, 2.0)];
    let cases = [
        (
            SurfaceEdit::KrigeSmooth { method: SmoothMethod::Grid { dx: 2.0, dy: 3.0 }, region: None, variogram: AUTO },
            r#"{"type":"KrigeSmooth","method":{"type":"Grid","dx":2.0,"dy":3.0}}"#,
            "smooth (kriging, grid 2 × 3 m, fitted variogram)",
        ),
        (
            SurfaceEdit::KrigeSmooth {
                method: SmoothMethod::Centroids,
                region: Some(tri),
                variogram: KrigeOptions { model: Some(VariogramModel::Gaussian), range: Some(40.0), sill: None, nugget: Some(0.5) },
            },
            r#"{"type":"KrigeSmooth","method":{"type":"Centroids"},"region":[[0.0,0.0],[0.0,2.0],[1.0,2.0]],"variogram":{"model":"Gaussian","range":40.0,"nugget":0.5}}"#,
            "smooth (kriging, triangle centroids, inside a 3-vertex polygon, gaussian variogram, range 40 m, nugget 0.5 m²)",
        ),
    ];
    for (e, json, text) in cases {
        assert_eq!(serde_json::to_string(&e).unwrap(), json);
        assert_eq!(serde_json::from_str::<SurfaceEdit>(json).unwrap(), e);
        assert_eq!(e.to_string(), text);
    }
    assert_eq!(VariogramModel::parse("sph"), Some(VariogramModel::Spherical));
    assert_eq!(VariogramModel::parse("Exponential"), Some(VariogramModel::Exponential));
    assert_eq!(VariogramModel::parse("GAUSS"), Some(VariogramModel::Gaussian));
    assert_eq!(VariogramModel::parse("S"), None);
    assert_eq!(VariogramModel::parse("linear"), None);
}
