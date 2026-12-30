// SPDX-License-Identifier: GPL-3.0-or-later
// Part of the TIN surface module; see mod.rs.
//! Ordinary kriging of a surface's points, for Civil 3D's Smooth Surface
//! (kriging method). Road has no such command. See `docs/kriging.md`.
//!
//! The experimental variogram is taken from the surface points, a
//! spherical, exponential or gaussian model is fitted to it by weighted
//! least squares, and each new point is estimated from its nearest
//! [`KRIGE_NEIGHBOURS`] surface points.

use super::*;

/// How many of the nearest surface points estimate each new point.
pub const KRIGE_NEIGHBOURS: usize = 16;
/// The experimental variogram uses at most this many points (every k-th
/// vertex of a larger surface), so its pair count stays bounded.
pub const VARIOGRAM_SAMPLE: usize = 1500;
/// Lag classes of the experimental variogram.
pub const VARIOGRAM_LAGS: usize = 15;

/// A variogram model shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VariogramModel {
    Spherical,
    Exponential,
    Gaussian,
}

impl VariogramModel {
    pub const ALL: [Self; 3] = [Self::Spherical, Self::Exponential, Self::Gaussian];

    /// The model's rise from 0 to 1 at distance `h` for range `a`. The
    /// exponential and gaussian ranges are practical ranges (95 % of the
    /// sill is reached there).
    pub fn rise(self, h: f64, a: f64) -> f64 {
        let r = h / a;
        match self {
            Self::Spherical => {
                if r >= 1.0 {
                    1.0
                } else {
                    1.5 * r - 0.5 * r * r * r
                }
            }
            Self::Exponential => 1.0 - (-3.0 * r).exp(),
            Self::Gaussian => 1.0 - (-3.0 * r * r).exp(),
        }
    }

    /// SPHERICAL, EXPONENTIAL or GAUSSIAN (or a prefix of at least three
    /// letters), any case.
    pub fn parse(s: &str) -> Option<Self> {
        let u = s.to_ascii_uppercase();
        if u.len() < 3 {
            return None;
        }
        [("SPHERICAL", Self::Spherical), ("EXPONENTIAL", Self::Exponential), ("GAUSSIAN", Self::Gaussian)].into_iter().find(|(n, _)| n.starts_with(&u)).map(|(_, m)| m)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Spherical => "spherical",
            Self::Exponential => "exponential",
            Self::Gaussian => "gaussian",
        }
    }
}

/// A variogram: `gamma(0) = 0`, and for h > 0
/// `gamma(h) = nugget + (sill - nugget) * model.rise(h, range)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Variogram {
    pub model: VariogramModel,
    /// m².
    pub nugget: f64,
    /// The total sill (nugget included), m².
    pub sill: f64,
    /// m.
    pub range: f64,
}

impl Variogram {
    pub fn gamma(&self, h: f64) -> f64 {
        if h <= 0.0 {
            0.0
        } else {
            self.nugget + (self.sill - self.nugget) * self.model.rise(h, self.range)
        }
    }
}

impl std::fmt::Display for Variogram {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} variogram, range {:.3} m, sill {:.6} m², nugget {:.6} m²", self.model.name(), self.range, self.sill, self.nugget)
    }
}

/// What the user fixed of the variogram; the rest is fitted.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct KrigeOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<VariogramModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<f64>,
    /// The total sill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sill: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nugget: Option<f64>,
}

impl KrigeOptions {
    pub fn is_auto(&self) -> bool {
        *self == Self::default()
    }

    /// The given values make sense on their own.
    pub fn check(&self) -> Result<()> {
        let pos = |v: Option<f64>| v.is_none_or(|x| x.is_finite() && x > 0.0);
        if !pos(self.range) {
            return err("the variogram range must be above 0");
        }
        if !pos(self.sill) {
            return err("the variogram sill must be above 0");
        }
        if !self.nugget.is_none_or(|x| x.is_finite() && x >= 0.0) {
            return err("the variogram nugget must be 0 or more");
        }
        if let (Some(s), Some(n)) = (self.sill, self.nugget) {
            if n >= s {
                return err("the variogram nugget must be below the sill (the sill includes the nugget)");
            }
        }
        Ok(())
    }
}

/// One lag class of an experimental variogram.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lag {
    /// Mean pair distance (m).
    pub h: f64,
    /// Half the mean squared elevation difference (m²).
    pub gamma: f64,
    /// Pairs in the class.
    pub pairs: usize,
}

/// The experimental (omnidirectional) variogram of [n, e, z] points:
/// [`VARIOGRAM_LAGS`] equal classes up to a third of the diagonal of the
/// points' extent, empty classes left out. At most [`VARIOGRAM_SAMPLE`]
/// points are used (every k-th).
pub fn experimental_variogram(pts: &[[f64; 3]]) -> Vec<Lag> {
    let step = pts.len().div_ceil(VARIOGRAM_SAMPLE).max(1);
    let s: Vec<[f64; 3]> = pts.iter().step_by(step).copied().collect();
    let (mut n0, mut e0, mut n1, mut e1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for v in &s {
        (n0, e0, n1, e1) = (n0.min(v[0]), e0.min(v[1]), n1.max(v[0]), e1.max(v[1]));
    }
    let max = (n1 - n0).hypot(e1 - e0) / 3.0;
    if !(max.is_finite() && max > 0.0) {
        return Vec::new();
    }
    let width = max / VARIOGRAM_LAGS as f64;
    let mut acc = [(0.0f64, 0.0f64, 0usize); VARIOGRAM_LAGS];
    for (i, a) in s.iter().enumerate() {
        for b in &s[i + 1..] {
            let h = (a[0] - b[0]).hypot(a[1] - b[1]);
            if h > 0.0 && h < max {
                let k = ((h / width) as usize).min(VARIOGRAM_LAGS - 1);
                let d = a[2] - b[2];
                acc[k] = (acc[k].0 + h, acc[k].1 + 0.5 * d * d, acc[k].2 + 1);
            }
        }
    }
    acc.iter().filter(|c| c.2 > 0).map(|c| Lag { h: c.0 / c.2 as f64, gamma: c.1 / c.2 as f64, pairs: c.2 }).collect()
}

/// Fit a variogram to `lags` by weighted least squares (weights: pairs /
/// h², so the short lags, which decide the interpolation, count most).
/// For each model and trial range the nugget and sill follow in closed
/// form (kept at 0 or more); the model and range with the least weighted
/// squared error win (the first of equals, in the order spherical,
/// exponential, gaussian). Values given in `opts` are kept as given.
pub fn fit_variogram(lags: &[Lag], opts: &KrigeOptions) -> Result<Variogram> {
    opts.check()?;
    // Nothing left to fit.
    if let (Some(model), Some(range), Some(sill)) = (opts.model, opts.range, opts.sill) {
        return Ok(Variogram { model, range, sill, nugget: opts.nugget.unwrap_or(0.0) });
    }
    if lags.len() < 2 {
        return err("too few points, or too close together, for an experimental variogram; give MODEL, RANGE and SILL");
    }
    let w: Vec<f64> = lags.iter().map(|l| l.pairs as f64 / (l.h * l.h)).collect();
    // (nugget, partial sill, error) for one model and range.
    let solve = |model: VariogramModel, a: f64| -> (f64, f64, f64) {
        let f: Vec<f64> = lags.iter().map(|l| model.rise(l.h, a)).collect();
        let sum = |g: &dyn Fn(usize) -> f64| (0..lags.len()).map(|k| w[k] * g(k)).sum::<f64>();
        let g = |k: usize| lags[k].gamma;
        let p_for = |n: f64| {
            let d = sum(&|k| f[k] * f[k]);
            if d > 0.0 {
                (sum(&|k| f[k] * (g(k) - n)) / d).max(0.0)
            } else {
                0.0
            }
        };
        let (n, p) = match (opts.nugget, opts.sill) {
            (Some(n), Some(s)) => (n, s - n),
            (Some(n), None) => (n, p_for(n)),
            (None, Some(s)) => {
                // gamma = s f + n (1 - f)
                let d = sum(&|k| (1.0 - f[k]) * (1.0 - f[k]));
                let n = if d > 0.0 { (sum(&|k| (1.0 - f[k]) * (g(k) - s * f[k])) / d).clamp(0.0, s * (1.0 - 1e-9)) } else { 0.0 };
                (n, s - n)
            }
            (None, None) => {
                let (s1, sf, sff, sg, sfg) = (sum(&|_| 1.0), sum(&|k| f[k]), sum(&|k| f[k] * f[k]), sum(&g), sum(&|k| f[k] * g(k)));
                let det = s1 * sff - sf * sf;
                let (n, p) = if det.abs() > 1e-12 * s1 * sff { ((sg * sff - sf * sfg) / det, (s1 * sfg - sf * sg) / det) } else { (-1.0, 0.0) };
                if n < 0.0 {
                    (0.0, p_for(0.0))
                } else if p < 0.0 {
                    ((sg / s1).max(0.0), 0.0)
                } else {
                    (n, p)
                }
            }
        };
        (n, p, sum(&|k| (g(k) - n - p * f[k]).powi(2)))
    };
    let (lo, hi) = (lags[0].h / 2.0, lags[lags.len() - 1].h * 2.0);
    let mut best: Option<(f64, Variogram)> = None;
    let models: Vec<VariogramModel> = opts.model.map_or(VariogramModel::ALL.to_vec(), |m| vec![m]);
    for model in models {
        let consider = |a: f64, best: &mut Option<(f64, Variogram)>| {
            let (n, p, e) = solve(model, a);
            if e.is_finite() && best.is_none_or(|(be, _)| e < be) {
                *best = Some((e, Variogram { model, nugget: n, sill: n + p, range: a }));
            }
            e
        };
        match opts.range {
            Some(a) => {
                consider(a, &mut best);
            }
            None => {
                // A geometric sweep, then a finer one around its best.
                const STEPS: usize = 48;
                let at = |k: f64| lo * (hi / lo).powf(k / STEPS as f64);
                let (mut k_best, mut e_best) = (0usize, f64::INFINITY);
                for k in 0..=STEPS {
                    let e = consider(at(k as f64), &mut best);
                    if e < e_best {
                        (k_best, e_best) = (k, e);
                    }
                }
                for j in 1..20 {
                    let k = (k_best as f64 - 1.0 + j as f64 / 10.0).clamp(0.0, STEPS as f64);
                    consider(at(k), &mut best);
                }
            }
        }
    }
    best.map(|(_, v)| v).ok_or_else(|| crate::Error("no variogram fits the surface's points; give MODEL, RANGE and SILL".into()))
}

/// A bucket grid of points, to find the nearest few.
struct PointIndex {
    n0: f64,
    e0: f64,
    cell: f64,
    rows: usize,
    cols: usize,
    cells: Vec<Vec<u32>>,
}

impl PointIndex {
    fn new(pts: &[[f64; 3]]) -> Self {
        let (mut n0, mut e0, mut n1, mut e1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for v in pts {
            (n0, e0, n1, e1) = (n0.min(v[0]), e0.min(v[1]), n1.max(v[0]), e1.max(v[1]));
        }
        let span = (n1 - n0).max(e1 - e0).max(1e-9);
        // About two points a cell.
        let cell = (2.0 * (n1 - n0).max(1e-9) * (e1 - e0).max(1e-9) / pts.len().max(1) as f64).sqrt().max(span / 2048.0);
        let (rows, cols) = (((n1 - n0) / cell) as usize + 1, ((e1 - e0) / cell) as usize + 1);
        let mut cells = vec![Vec::new(); rows * cols];
        for (i, v) in pts.iter().enumerate() {
            let (r, c) = ((((v[0] - n0) / cell) as usize).min(rows - 1), (((v[1] - e0) / cell) as usize).min(cols - 1));
            cells[r * cols + c].push(i as u32);
        }
        Self { n0, e0, cell, rows, cols, cells }
    }

    /// The `k` points nearest p as (distance, index), nearest first
    /// (equal distances by index).
    fn nearest(&self, pts: &[[f64; 3]], p: Point, k: usize) -> Vec<(f64, u32)> {
        let clamp = |x: f64, m: usize| (x.floor().max(0.0) as usize).min(m - 1) as i64;
        let (r0, c0) = (clamp((p.n - self.n0) / self.cell, self.rows), clamp((p.e - self.e0) / self.cell, self.cols));
        let by_distance = |a: &(f64, u32), b: &(f64, u32)| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1));
        let mut found: Vec<(f64, u32)> = Vec::new();
        let last = self.rows.max(self.cols) as i64;
        for ring in 0..=last {
            for r in (r0 - ring).max(0)..=(r0 + ring).min(self.rows as i64 - 1) {
                // The ring's top and bottom rows whole; of the rows
                // between, the two end columns.
                let whole = (r - r0).abs() == ring;
                let mut c = c0 - ring;
                while c <= c0 + ring {
                    if c >= 0 && c < self.cols as i64 {
                        for &i in &self.cells[r as usize * self.cols + c as usize] {
                            let v = pts[i as usize];
                            found.push(((v[0] - p.n).hypot(v[1] - p.e), i));
                        }
                    }
                    c += if whole { 1 } else { 2 * ring };
                }
            }
            if found.len() >= k {
                found.sort_by(by_distance);
                // Anything not yet seen is at least `ring` cells away.
                if found[k - 1].0 <= ring as f64 * self.cell {
                    break;
                }
            }
        }
        found.sort_by(by_distance);
        found.truncate(k);
        found
    }
}

/// Solve the n × n system `a x = b` (row-major `a`) by Gaussian
/// elimination with partial pivoting; `None` when singular.
fn solve(mut a: Vec<f64>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let n = b.len();
    let scale = a.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    for col in 0..n {
        let piv = (col..n).max_by(|&i, &j| a[i * n + col].abs().total_cmp(&a[j * n + col].abs()))?;
        if !(a[piv * n + col].abs() > 1e-13 * scale) {
            return None;
        }
        if piv != col {
            for j in 0..n {
                a.swap(piv * n + j, col * n + j);
            }
            b.swap(piv, col);
        }
        for i in col + 1..n {
            let f = a[i * n + col] / a[col * n + col];
            if f != 0.0 {
                for j in col..n {
                    a[i * n + j] -= f * a[col * n + j];
                }
                b[i] -= f * b[col];
            }
        }
    }
    for col in (0..n).rev() {
        let s: f64 = (col + 1..n).map(|j| a[col * n + j] * b[j]).sum();
        b[col] = (b[col] - s) / a[col * n + col];
    }
    b.iter().all(|v| v.is_finite()).then_some(b)
}

/// Ordinary kriging of [n, e, z] points with one variogram, each estimate
/// from the nearest `neighbours` points. Honours the data at the data
/// points, and reproduces a level surface exactly; a tilted plane is
/// reproduced exactly only where the neighbours lie symmetrically about
/// the spot (ordinary kriging assumes a constant local mean).
pub struct Kriging {
    pts: Vec<[f64; 3]>,
    index: PointIndex,
    variogram: Variogram,
    /// The variogram the equations use (see `new`).
    used: Variogram,
    neighbours: usize,
}

impl Kriging {
    /// Krige `pts` with `variogram`, from the nearest `neighbours` points
    /// (at least 1).
    ///
    /// The equations use the variogram as given, but for two cases that
    /// would make them singular: a zero sill (level data) becomes a unit
    /// sill, which gives the same weights as any other; and a gaussian
    /// model gets a nugget of at least a millionth of its sill.
    pub fn new(pts: Vec<[f64; 3]>, variogram: Variogram, neighbours: usize) -> Result<Self> {
        if pts.is_empty() {
            return err("no points to krige");
        }
        if pts.iter().any(|v| v.iter().any(|x| !x.is_finite())) {
            return err("a point to krige is not finite");
        }
        let v = variogram;
        if !(v.range.is_finite() && v.range > 0.0 && v.sill.is_finite() && v.nugget.is_finite() && v.nugget >= 0.0 && v.sill >= v.nugget) {
            return err("the variogram needs a range above 0 and a sill of at least its nugget (0 or more)");
        }
        let mut used = variogram;
        if used.sill <= 0.0 {
            used.sill = 1.0;
        }
        if used.model == VariogramModel::Gaussian {
            used.nugget = used.nugget.max(1e-6 * used.sill);
        }
        let index = PointIndex::new(&pts);
        Ok(Self { pts, index, variogram, used, neighbours: neighbours.max(1) })
    }

    /// Krige the vertices of `tin`: the variogram is fitted to them
    /// ([`experimental_variogram`], [`fit_variogram`]), with `opts` kept.
    pub fn of_tin(tin: &Tin, opts: &KrigeOptions) -> Result<Self> {
        let v = fit_variogram(&experimental_variogram(&tin.vertices), opts)?;
        Self::new(tin.vertices.clone(), v, KRIGE_NEIGHBOURS)
    }

    pub fn variogram(&self) -> Variogram {
        self.variogram
    }

    /// The kriging weights at p as (point index, weight), nearest point
    /// first; they sum to 1. At a data point: that point alone. `None`
    /// when the equations cannot be solved.
    pub fn weights(&self, p: Point) -> Option<Vec<(usize, f64)>> {
        let near = self.index.nearest(&self.pts, p, self.neighbours);
        let (d0, i0) = *near.first()?;
        if d0 < 1e-9 {
            return Some(vec![(i0 as usize, 1.0)]);
        }
        let n = near.len();
        let m = n + 1;
        let build = |v: &Variogram| {
            let mut a = vec![0.0; m * m];
            let mut b = vec![0.0; m];
            for i in 0..n {
                let pi = self.pts[near[i].1 as usize];
                for j in i + 1..n {
                    let pj = self.pts[near[j].1 as usize];
                    let g = v.gamma((pi[0] - pj[0]).hypot(pi[1] - pj[1]));
                    a[i * m + j] = g;
                    a[j * m + i] = g;
                }
                a[i * m + n] = 1.0;
                a[n * m + i] = 1.0;
                b[i] = v.gamma(near[i].0);
            }
            b[n] = 1.0;
            (a, b)
        };
        let (a, b) = build(&self.used);
        let x = solve(a, b).or_else(|| {
            // Nearly coincident neighbours: a small nugget steadies it.
            let mut v = self.used;
            v.nugget = v.nugget.max(1e-6 * v.sill);
            let (a, b) = build(&v);
            solve(a, b)
        })?;
        Some(near.iter().zip(&x).map(|(&(_, i), &w)| (i as usize, w)).collect())
    }

    /// The kriged elevation at p (anywhere: beyond the points it tends to
    /// the mean of the nearest ones).
    pub fn z(&self, p: Point) -> Option<f64> {
        let z: f64 = self.weights(p)?.iter().map(|&(i, w)| w * self.pts[i][2]).sum();
        z.is_finite().then_some(z)
    }
}

impl Tin {
    /// Civil 3D's Smooth Surface by kriging: as [`Tin::smooth_natural`]
    /// (same spots, same clearances, same rebuild keeping the border and
    /// the edges along `lines`), with the new elevations by ordinary
    /// kriging of this TIN's points ([`Kriging::of_tin`]). Returns how
    /// many points were added, and the variogram used.
    pub fn smooth_krige(&mut self, method: SmoothMethod, region: Option<&[Point]>, lines: &[Vec<Point>], opts: &KrigeOptions) -> Result<(usize, Variogram)> {
        opts.check()?;
        let mut used = None;
        let n = self.smooth_adding(method, region, lines, |tin| {
            let k = Kriging::of_tin(tin, opts)?;
            used = Some(k.variogram());
            Ok(move |p| k.z(p))
        })?;
        match used {
            Some(v) => Ok((n, v)),
            None => err("the surface has no points to krige"),
        }
    }
}
