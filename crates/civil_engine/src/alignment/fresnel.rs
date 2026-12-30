// SPDX-License-Identifier: LGPL-2.1-or-later
//! Fresnel integrals S(t) = ∫₀ᵗ sin(πu²/2) du and C(t) = ∫₀ᵗ cos(πu²/2) du,
//! the same normalisation as scipy's `fresnel`, which Road uses for
//! clothoids. Power series below t = 1.5, a continued fraction for the
//! complementary error function above (modified Lentz).

use std::f64::consts::{FRAC_PI_2, PI};

const EPS: f64 = 1e-16;
const MAX_ITER: usize = 200;
const FP_MIN: f64 = 1e-300;
const SERIES_MAX: f64 = 1.5;

/// `(S(t), C(t))`, in scipy's order.
pub fn fresnel(t: f64) -> (f64, f64) {
    let x = t.abs();
    let (s, c) = if x < 1e-150 {
        (0.0, x)
    } else if x <= SERIES_MAX {
        series(x)
    } else {
        continued_fraction(x)
    };
    if t < 0.0 { (-s, -c) } else { (s, c) }
}

/// Alternating series; odd terms build S, even terms build C.
fn series(x: f64) -> (f64, f64) {
    let fact = FRAC_PI_2 * x * x;
    let (mut sum_s, mut sum_c) = (0.0, x);
    let mut term = x;
    let mut sign = 1.0;
    let mut n = 3.0;
    let mut odd = true;
    for k in 1..MAX_ITER {
        term *= fact / k as f64;
        let add = sign * term / n;
        if odd {
            sum_s += add;
            sign = -sign;
        } else {
            sum_c += add;
        }
        let total = if odd { sum_s } else { sum_c };
        if term < total.abs() * EPS {
            break;
        }
        odd = !odd;
        n += 2.0;
    }
    (sum_s, sum_c)
}

#[derive(Clone, Copy)]
struct Cx(f64, f64);

impl Cx {
    fn add(self, o: Cx) -> Cx {
        Cx(self.0 + o.0, self.1 + o.1)
    }
    fn mul(self, o: Cx) -> Cx {
        Cx(self.0 * o.0 - self.1 * o.1, self.0 * o.1 + self.1 * o.0)
    }
    fn scale(self, k: f64) -> Cx {
        Cx(self.0 * k, self.1 * k)
    }
    fn inv(self) -> Cx {
        let d = self.0 * self.0 + self.1 * self.1;
        Cx(self.0 / d, -self.1 / d)
    }
}

fn continued_fraction(x: f64) -> (f64, f64) {
    let pix2 = PI * x * x;
    let mut b = Cx(1.0, -pix2);
    let mut cc = Cx(1.0 / FP_MIN, 0.0);
    let mut d = b.inv();
    let mut h = d;
    let mut n = -1.0;
    for _ in 2..MAX_ITER {
        n += 2.0;
        let a = -n * (n + 1.0);
        b = b.add(Cx(4.0, 0.0));
        d = d.scale(a).add(b).inv();
        cc = b.add(cc.inv().scale(a));
        let del = cc.mul(d);
        h = h.mul(del);
        if (del.0 - 1.0).abs() + del.1.abs() < EPS {
            break;
        }
    }
    let h = Cx(x, -x).mul(h);
    let half = 0.5 * pix2;
    let one_minus = Cx(1.0, 0.0).add(Cx(half.cos(), half.sin()).mul(h).scale(-1.0));
    let cs = Cx(0.5, 0.5).mul(one_minus);
    (cs.1, cs.0)
}

#[cfg(test)]
mod tests {
    use super::fresnel;

    #[test]
    fn limits_and_symmetry() {
        assert_eq!(fresnel(0.0), (0.0, 0.0));
        let (s, c) = fresnel(1e6);
        assert!((s - 0.5).abs() < 1e-6 && (c - 0.5).abs() < 1e-6);
        let (s1, c1) = fresnel(0.7);
        let (s2, c2) = fresnel(-0.7);
        assert_eq!((s1, c1), (-s2, -c2));
    }
}
