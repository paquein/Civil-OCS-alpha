// SPDX-License-Identifier: GPL-3.0-or-later
//! Civil 3D's Parcel Layout tools on one parcel: slide line and swing line
//! by area, free form, the frontage rule and automatic layout.
//!
//! A lot line is attached to the parcel's **frontage** (the run of
//! boundary along the road, in the boundary's counter-clockwise order) at
//! a distance `s` along it:
//! - **Slide line**: the line through the frontage point at a fixed
//!   bearing, or at an angle to the frontage there (90°: square to it).
//! - **Swing line**: the line from the frontage point to a fixed pivot.
//!
//! The lot is the part of the parcel on the frontage-start side of the
//! line (the parcel clipped to that half-plane, arcs exact), so its area
//! grows with `s`; `s` is found by bisection to the target area (well
//! under 0.01 m²). Lots should be roughly convex: on a parcel the line
//! crosses more than twice the half-plane counts the far pieces too.
//!
//! **Frontage rule**: a lot's frontage measured on the frontage offset
//! into the parcel by the setback is at least the minimum; where the area
//! alone would give less, the line slides on until it is met.
//!
//! **Automatic layout** makes lots one after another from the frontage
//! start until what is left can't make another. The remainder then: joins
//! the last lot (`Last`, Civil 3D's "place remainder in last parcel"),
//! is a parcel of its own (`New`; joined to the last lot when it is under
//! the minimum area), or is shared out evenly (`Even`: as many lots as
//! fit, each the whole area over their number).

use super::geom::*;

/// How a lot line is placed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Method {
    /// At azimuth `bearing` (radians).
    SlideBearing(f64),
    /// At `angle` (radians, counter-clockwise from the frontage direction:
    /// π/2 is square into the parcel).
    SlideAngle(f64),
    /// From the frontage point to `pivot`.
    Swing(P2),
}

/// What is done with the area left after the last full lot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Remainder {
    #[default]
    Last,
    New,
    Even,
}

impl Remainder {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_uppercase().as_str() {
            "LAST" => Some(Self::Last),
            "NEW" | "CREATE" => Some(Self::New),
            "EVEN" | "REDISTRIBUTE" => Some(Self::Even),
            _ => None,
        }
    }
}

/// The layout rules.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rules {
    /// Each lot's area (m²).
    pub area: f64,
    /// No lot under this (m²).
    pub min_area: f64,
    /// Minimum frontage at the setback (m).
    pub min_frontage: Option<f64>,
    /// Setback of the frontage line (m).
    pub setback: f64,
    /// Lots one after another (else one lot and the rest).
    pub auto: bool,
    pub remainder: Remainder,
}

/// One piece of a laid-out parcel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Piece {
    pub seed: P2,
    pub area: f64,
    /// Frontage at the setback (m).
    pub frontage: f64,
}

/// A layout: the lot lines to add and the pieces in frontage order (the
/// last is the rest of the parcel).
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub cuts: Vec<Seg>,
    pub pieces: Vec<Piece>,
}

/// The frontage as a path measured from its start.
pub struct Chain {
    segs: Vec<Seg>,
    cum: Vec<f64>,
}

impl Chain {
    pub fn new(segs: &[Seg]) -> Result<Self, String> {
        if segs.is_empty() {
            return Err("the parcel has no frontage: none of its boundary runs along a right of way of its site. Make the right of way beside it (RD_PARCEL ROW ALIGN=<alignment> on the same SITE=), or give ALIGN=<alignment> to front on that alignment".into());
        }
        let mut cum = vec![0.0];
        for s in segs {
            cum.push(cum.last().expect("one") + s.length());
        }
        Ok(Self { segs: segs.to_vec(), cum })
    }
    pub fn length(&self) -> f64 {
        *self.cum.last().expect("one")
    }
    fn locate(&self, s: f64) -> (usize, f64) {
        let s = s.clamp(0.0, self.length());
        let i = (0..self.segs.len()).rev().find(|&i| s >= self.cum[i]).unwrap_or(0);
        let len = self.segs[i].length();
        (i, if len > 0.0 { ((s - self.cum[i]) / len).clamp(0.0, 1.0) } else { 0.0 })
    }
    pub fn point(&self, s: f64) -> P2 {
        let (i, t) = self.locate(s);
        self.segs[i].point_at(t)
    }
    /// Direction of the frontage at `s` (unit).
    pub fn tangent(&self, s: f64) -> P2 {
        let (i, t) = self.locate(s);
        let g = &self.segs[i];
        if g.is_arc() {
            let c = g.center();
            let r = sub(g.point_at(t), c);
            let l = left(r);
            unit(if g.sweep() > 0.0 { l } else { scale(l, -1.0) })
        } else {
            unit(sub(g.b, g.a))
        }
    }
    /// The frontage offset `d` m to its left (into the parcel), as a
    /// polyline.
    pub fn offset(&self, d: f64) -> Vec<P2> {
        let mut pts: Vec<(P2, P2)> = Vec::new();
        for s in &self.segs {
            let n = if s.is_arc() { s.densify(0.01).len() } else { 1 };
            for k in 0..n {
                let t = k as f64 / n as f64;
                pts.push((s.point_at(t), s.part(t, (t + 1.0 / n as f64).min(1.0)).dir_start()));
            }
        }
        let last = self.segs.last().expect("one");
        pts.push((last.b, last.dir_end()));
        pts.iter().map(|(p, dir)| add(*p, scale(left(*dir), d))).collect()
    }
}

/// The lot line at `s`: its point on the frontage, its direction into the
/// parcel, and the normal pointing ahead along the frontage.
fn line_at(chain: &Chain, m: Method, s: f64) -> (P2, P2, P2) {
    let f = chain.point(s);
    let t = chain.tangent(s);
    let mut d = match m {
        Method::SlideBearing(az) => from_azimuth(az),
        Method::SlideAngle(a) => rotate(t, a),
        Method::Swing(p) => unit(sub(p, f)),
    };
    if dot(d, left(t)) < 0.0 {
        d = scale(d, -1.0);
    }
    let mut n = [d[1], -d[0]];
    if dot(n, t) < 0.0 {
        n = scale(n, -1.0);
    }
    (f, d, n)
}

/// The lot before the line at `s`.
fn before(ring: &[Seg], chain: &Chain, m: Method, s: f64) -> Vec<Seg> {
    let (f, _, n) = line_at(chain, m, s);
    clip_half(ring, f, n)
}

fn area_before(ring: &[Seg], chain: &Chain, m: Method, s: f64) -> f64 {
    ring_area(&before(ring, chain, m, s))
}

/// Length of polyline `pl` inside polygon `poly`.
fn length_inside(pl: &[P2], poly: &[P2]) -> f64 {
    let mut total = 0.0;
    for w in pl.windows(2) {
        let (p, q) = (w[0], w[1]);
        let d = sub(q, p);
        let len = d[0].hypot(d[1]);
        if len <= 0.0 {
            continue;
        }
        let mut ts = vec![0.0, 1.0];
        let n = poly.len();
        for i in 0..n {
            let (a, b) = (poly[i], poly[(i + 1) % n]);
            let e = sub(b, a);
            let den = cross(d, e);
            if den.abs() < 1e-15 {
                continue;
            }
            let t = cross(sub(a, p), e) / den;
            let u = cross(sub(a, p), d) / den;
            if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
                ts.push(t);
            }
        }
        ts.sort_by(f64::total_cmp);
        for k in ts.windows(2) {
            if k[1] - k[0] > 1e-12 && in_polygon(poly, add(p, scale(d, (k[0] + k[1]) / 2.0))) {
                total += (k[1] - k[0]) * len;
            }
        }
    }
    total
}

/// Frontage at the setback of the lot before the line at `s`.
fn width_before(ring: &[Seg], chain: &Chain, m: Method, s: f64, off: &[P2]) -> f64 {
    length_inside(off, &ring_polygon(&before(ring, chain, m, s)))
}

/// The `s` in `lo..hi` where increasing `f` reaches `target`; `None` when
/// it never does.
fn solve(f: &dyn Fn(f64) -> f64, target: f64, lo: f64, hi: f64) -> Option<f64> {
    if f(hi) < target - 1e-9 {
        return None;
    }
    let at_lo = f(lo);
    if at_lo > target + 1e-3 {
        // Already past it where the line starts (a line leaning over the
        // lot cuts off more than the target at once).
        return None;
    }
    if at_lo >= target {
        return Some(lo);
    }
    let (mut a, mut b) = (lo, hi);
    for _ in 0..200 {
        let m = 0.5 * (a + b);
        if f(m) < target { a = m } else { b = m }
        if b - a < 1e-12 {
            break;
        }
    }
    Some(b)
}

/// The lot line at `s`, from the frontage across the parcel.
fn cut_at(ring: &[Seg], chain: &Chain, m: Method, s: f64) -> Result<Seg, String> {
    let (f, d, _) = line_at(chain, m, s);
    let poly = ring_polygon(ring);
    let lams = line_crossings(ring, f, d);
    let far = lams.iter().copied().filter(|l| *l > 1e-6).find(|l| in_polygon(&poly, add(f, scale(d, l / 2.0))));
    match far {
        Some(l) => Ok(Seg::line(f, add(f, scale(d, l)))),
        None => Err(format!("the lot line at {s:.3} m along the frontage does not cross the parcel")),
    }
}

/// Lay out `ring` (counter-clockwise) along `frontage` by `m` and `rules`.
pub fn layout(ring: &[Seg], frontage: &[Seg], m: Method, rules: &Rules) -> Result<Plan, String> {
    if !(rules.area.is_finite() && rules.area > 0.0) {
        return Err("AREA= needs an area above 0 (m²)".into());
    }
    if rules.area + 1e-9 < rules.min_area {
        return Err(format!("AREA={} is under MINAREA={}", rules.area, rules.min_area));
    }
    let chain = Chain::new(frontage)?;
    let total = ring_area(ring);
    let len = chain.length();
    // With no setback the frontage line would lie on the lot's own edge,
    // where the inside test flickers (hunt: lots of 2339 m² among 1500s);
    // measure 1 mm in.
    let off = chain.offset(rules.setback.max(0.001));
    let area = |s: f64| area_before(ring, &chain, m, s);
    let width = |s: f64| width_before(ring, &chain, m, s, &off);
    // Lot lines one after another for lots of `each` m².
    let run = |each: f64, max_lots: usize| -> Vec<f64> {
        let mut cuts = Vec::new();
        // The first lot is everything before its line (a slanted side may
        // put some area before the frontage start).
        let (mut s0, mut a0, mut w0) = (0.0, 0.0, 0.0);
        while cuts.len() < max_lots {
            let Some(mut s) = solve(&area, a0 + each - 1e-7, s0, len) else { break };
            if let Some(fmin) = rules.min_frontage {
                let Some(sf) = solve(&width, w0 + fmin, s0, len) else { break };
                s = s.max(sf);
            }
            if total - area(s) <= 1e-6 || s >= len - 1e-9 {
                break;
            }
            cuts.push(s);
            s0 = s;
            a0 = area(s);
            if rules.min_frontage.is_some() {
                w0 = width(s);
            }
        }
        cuts
    };
    let mut cuts = run(rules.area, if rules.auto { usize::MAX } else { 1 });
    if cuts.is_empty() {
        return Err(format!("the parcel ({total:.2} m²) can't make a lot of {:.2} m²{}", rules.area, if rules.min_frontage.is_some() { " with that frontage" } else { "" }));
    }
    let rest = |cuts: &[f64]| total - area(*cuts.last().expect("one"));
    // Whether what is left after `cuts` is a whole lot itself.
    let rest_full = |cuts: &[f64]| {
        let s = *cuts.last().expect("one");
        rest(cuts) >= rules.area - 1e-6 && rules.min_frontage.is_none_or(|f| length_inside(&off, &ring_polygon(&clip_half(ring, line_at(&chain, m, s).0, scale(line_at(&chain, m, s).2, -1.0)))) >= f - 1e-6)
    };
    if !rules.auto {
        if rest(&cuts) < rules.min_area - 1e-6 {
            return Err(format!("the rest of the parcel ({:.2} m²) would be under the minimum area {:.2} m²", rest(&cuts), rules.min_area));
        }
    } else {
        match rules.remainder {
            Remainder::Last => {
                // The full lots, the last one taking what is left.
                if !rest_full(&cuts) {
                    cuts.pop();
                }
            }
            Remainder::New => {
                if rest(&cuts) < rules.min_area - 1e-6 {
                    cuts.pop();
                }
            }
            Remainder::Even => {
                let full = cuts.len() + usize::from(rest_full(&cuts));
                let mut n = full.max(1);
                loop {
                    let even = run(total / n as f64, n - 1);
                    if even.len() == n - 1 || n == 1 {
                        cuts = even;
                        break;
                    }
                    n -= 1;
                }
            }
        }
    }
    let mut segs = Vec::new();
    for &s in &cuts {
        segs.push(cut_at(ring, &chain, m, s)?);
    }
    let mut pieces = Vec::new();
    let mut prev: Option<f64> = None;
    let mut bounds: Vec<Option<f64>> = cuts.iter().map(|s| Some(*s)).collect();
    bounds.push(None);
    for b in bounds {
        let mut piece = ring.to_vec();
        if let Some(s) = b {
            piece = before(&piece, &chain, m, s);
        }
        if let Some(s) = prev {
            let (f, _, n) = line_at(&chain, m, s);
            piece = clip_half(&piece, f, scale(n, -1.0));
        }
        let w = length_inside(&off, &ring_polygon(&piece));
        pieces.push(Piece { seed: interior_point(&piece), area: ring_area(&piece), frontage: w });
        prev = b;
    }
    Ok(Plan { cuts: segs, pieces })
}

/// A free-form lot line: the line through `a` along `d`, from where it
/// meets the parcel's boundary across to the other side (the run holding
/// `a`, or starting at `a` when `a` is on the boundary).
pub fn free_cut(ring: &[Seg], a: P2, d: P2) -> Result<Seg, String> {
    let d = unit(d);
    if d == [0.0, 0.0] {
        return Err("the line needs a direction (B= away from A=, or BEARING=)".into());
    }
    let poly = ring_polygon(ring);
    let lams = line_crossings(ring, a, d);
    let inside = |l0: f64, l1: f64| in_polygon(&poly, add(a, scale(d, (l0 + l1) / 2.0)));
    for w in lams.windows(2) {
        let (l0, l1) = (w[0], w[1]);
        if l0 <= 1e-6 && l1 >= -1e-6 && l1 - l0 > 1e-6 && inside(l0, l1) && (l1 > 1e-6 || l0 < -1e-6) {
            // A on the boundary: both runs touch it; prefer the one ahead.
            if l0.abs() <= 1e-6 || l1.abs() <= 1e-6 {
                let ahead = lams.iter().copied().filter(|l| *l > 1e-6).find(|l| inside(0.0, *l));
                if let Some(l) = ahead {
                    return Ok(Seg::line(a, add(a, scale(d, l))));
                }
            }
            return Ok(Seg::line(add(a, scale(d, l0)), add(a, scale(d, l1))));
        }
    }
    Err(format!("the line through {:.3}, {:.3} does not cross the parcel", a[0], a[1]))
}
