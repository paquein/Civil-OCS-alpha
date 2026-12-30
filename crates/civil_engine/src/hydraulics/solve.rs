// SPDX-License-Identifier: GPL-3.0-or-later
//! Scalar solvers shared by the hydraulics module: Brent's root finder on a
//! bracket, golden-section minimum search, and a scan that brackets every
//! sign change (or every local minimum) of a function on an interval.

/// Brent's method on `[a, b]` where `f(a)` and `f(b)` have opposite signs
/// (or one is zero). Returns `None` when the interval does not bracket.
pub(crate) fn brent(f: &mut dyn FnMut(f64) -> f64, a: f64, b: f64, xtol: f64) -> Option<f64> {
    let (mut a, mut b) = (a, b);
    let (mut fa, mut fb) = (f(a), f(b));
    if !fa.is_finite() || !fb.is_finite() {
        return None;
    }
    if fa == 0.0 {
        return Some(a);
    }
    if fb == 0.0 {
        return Some(b);
    }
    if fa.signum() == fb.signum() {
        return None;
    }
    if fa.abs() < fb.abs() {
        std::mem::swap(&mut a, &mut b);
        std::mem::swap(&mut fa, &mut fb);
    }
    let (mut c, mut fc) = (a, fa);
    let mut d = b - a;
    let mut mflag = true;
    for _ in 0..200 {
        if fb == 0.0 || (b - a).abs() <= xtol {
            return Some(b);
        }
        let mut s = if fa != fc && fb != fc {
            a * fb * fc / ((fa - fb) * (fa - fc))
                + b * fa * fc / ((fb - fa) * (fb - fc))
                + c * fa * fb / ((fc - fa) * (fc - fb))
        } else {
            b - fb * (b - a) / (fb - fa)
        };
        let lo = (3.0 * a + b) / 4.0;
        let between = if lo < b { s > lo && s < b } else { s > b && s < lo };
        if !between
            || (mflag && (s - b).abs() >= (b - c).abs() / 2.0)
            || (!mflag && (s - b).abs() >= (c - d).abs() / 2.0)
            || (mflag && (b - c).abs() < xtol)
            || (!mflag && (c - d).abs() < xtol)
        {
            s = (a + b) / 2.0;
            mflag = true;
        } else {
            mflag = false;
        }
        let fs = f(s);
        d = c;
        c = b;
        fc = fb;
        if fa.signum() == fs.signum() {
            a = s;
            fa = fs;
        } else {
            b = s;
            fb = fs;
        }
        if fa.abs() < fb.abs() {
            std::mem::swap(&mut a, &mut b);
            std::mem::swap(&mut fa, &mut fb);
        }
    }
    Some(b)
}

/// Golden-section search for the minimum of a unimodal `f` on `[a, b]`.
pub(crate) fn golden_min(f: &mut dyn FnMut(f64) -> f64, a: f64, b: f64) -> f64 {
    let r = (5f64.sqrt() - 1.0) / 2.0;
    let (mut a, mut b) = (a, b);
    let mut c = b - r * (b - a);
    let mut d = a + r * (b - a);
    let (mut fc, mut fd) = (f(c), f(d));
    for _ in 0..200 {
        if (b - a).abs() <= 1e-13 * (a.abs() + b.abs()).max(1e-12) {
            break;
        }
        if fc < fd {
            b = d;
            d = c;
            fd = fc;
            c = b - r * (b - a);
            fc = f(c);
        } else {
            a = c;
            c = d;
            fc = fd;
            d = a + r * (b - a);
            fd = f(d);
        }
    }
    (a + b) / 2.0
}

/// Every root of `f` on `[a, b]`, found by sampling `n` intervals and
/// refining each sign change with Brent. Ascending.
pub(crate) fn roots_by_scan(f: &mut dyn FnMut(f64) -> f64, a: f64, b: f64, n: usize) -> Vec<f64> {
    let mut out: Vec<f64> = Vec::new();
    let h = (b - a) / n as f64;
    let mut x0 = a;
    let mut f0 = f(x0);
    let tol = 1e-12 * (a.abs() + b.abs()).max(1e-9);
    for i in 1..=n {
        let x1 = if i == n { b } else { a + h * i as f64 };
        let f1 = f(x1);
        if f0 == 0.0 {
            if out.last().is_none_or(|&l| (l - x0).abs() > tol) {
                out.push(x0);
            }
        } else if f0.is_finite() && f1.is_finite() && f0.signum() != f1.signum() && f1 != 0.0 {
            if let Some(r) = brent(f, x0, x1, tol) {
                out.push(r);
            }
        }
        x0 = x1;
        f0 = f1;
    }
    if f0 == 0.0 && out.last().is_none_or(|&l| (l - x0).abs() > tol) {
        out.push(x0);
    }
    out
}

/// Every interior local minimum of `f` sampled on `xs` (ascending), each
/// refined by golden section between its neighbours. A minimum at the
/// first sample counts when `left_open` (f rises to infinity towards the
/// left end, as specific energy does at zero depth): it is refined between
/// `left_limit` and the second sample.
pub(crate) fn local_minima(
    f: &mut dyn FnMut(f64) -> f64,
    xs: &[f64],
    left_open: bool,
    left_limit: f64,
) -> Vec<f64> {
    let ys: Vec<f64> = xs.iter().map(|&x| f(x)).collect();
    let mut out = Vec::new();
    if xs.len() < 3 {
        return out;
    }
    if left_open && ys[0] < ys[1] {
        out.push(golden_min(f, left_limit, xs[1]));
    }
    for i in 1..xs.len() - 1 {
        if ys[i] <= ys[i - 1] && ys[i] < ys[i + 1] {
            out.push(golden_min(f, xs[i - 1], xs[i + 1]));
        }
    }
    out
}
