// SPDX-License-Identifier: GPL-3.0-or-later
//! Mass haul (Civil 3D's Mass Haul Diagram), from the earthwork volumes of
//! `RD_VOLUMES` (`section::average_end_area`). Not from Road: Road has no
//! mass haul.
//!
//! **Mass ordinate.** Each volume row holds the cut and fill between the
//! previous sample line and this one. Civil 3D's factors are applied as it
//! applies them: the cut is multiplied by the cut (expansion, swell) factor
//! and the fill by the fill (shrinkage) factor, so
//! `adjusted = cut × swell − fill × shrink`, and the mass ordinate at a
//! station is the sum of the adjusted volumes up to it, zero at the first
//! sample line. A rising curve is surplus cut, a falling one fill demand.
//! Between sample lines the curve is drawn and integrated as a straight
//! line (as Civil 3D draws it).
//!
//! **Balance points** are the stations where the curve crosses zero
//! (interpolated on the straight line), and a last station whose ordinate
//! is exactly zero. They split the curve into reaches: each closed reach
//! (from the start or a balance point to the next balance point) balances
//! its own cut and fill against the zero line. After the last balance point
//! the curve ends off zero: that final ordinate is **waste** (positive,
//! surplus cut) or **borrow** (negative), and the open end reach is
//! balanced against a horizontal line at its final ordinate (each part of
//! it beyond that line is one reach, not closed).
//!
//! **Haul of a reach** (the centroid method): its volume is the greatest
//! distance of the curve from its balance line, its haul moment the area
//! between the curve and the line (m³·m), and its average haul distance the
//! moment over the volume, which is the distance between the centroids of
//! its cut and its fill.
//!
//! **Free haul.** With a free-haul distance `F`, a horizontal chord of
//! length `F` is fitted across each reach (its two ends on the curve, the
//! outermost crossings at that level). The volume beyond the chord (from it
//! to the peak) is hauled free; the volume between the balance line and the
//! chord is overhaul, carried an average of `over_distance` (the area of the
//! band below the chord over its volume). Overhaul is
//! `over_volume × (over_distance − F)` in m³·m (station-m³). A reach no
//! wider than `F` is all free haul.

use serde::{Deserialize, Serialize};

/// One station of the mass curve. Volumes are those between the previous
/// station and this one (zero at the first).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MassRow {
    /// Internal station (distance along the alignment).
    pub station: f64,
    pub cut: f64,
    pub fill: f64,
    /// `cut × swell`.
    pub adj_cut: f64,
    /// `fill × shrink`.
    pub adj_fill: f64,
    /// The cumulative mass ordinate, `Σ (adj_cut − adj_fill)`.
    pub mass: f64,
}

/// The free-haul chord of a reach and what it splits.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FreeHaul {
    /// Mass ordinate of the chord.
    pub level: f64,
    /// The chord's ends (internal stations).
    pub from: f64,
    pub to: f64,
    /// Volume hauled within the free-haul distance.
    pub free_volume: f64,
    /// Volume hauled beyond it.
    pub over_volume: f64,
    /// Average haul distance of the overhaul volume, m.
    pub over_distance: f64,
    /// `over_volume × (over_distance − F)`, m³·m.
    pub overhaul: f64,
}

/// One balanced reach of the curve.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reach {
    /// Internal stations where it meets its balance line.
    pub from: f64,
    pub to: f64,
    /// The balance line's ordinate (0 for a closed reach).
    pub level: f64,
    /// Cut before fill (the curve rises above its line): material is hauled
    /// ahead (up station); otherwise back.
    pub ahead: bool,
    /// Between two balance points (true), or in the open end reach.
    pub closed: bool,
    /// Volume balanced in the reach, m³ (adjusted).
    pub volume: f64,
    /// Area between the curve and the balance line, m³·m.
    pub moment: f64,
    /// `moment / volume`, m.
    pub distance: f64,
    /// With a free-haul distance.
    pub free: Option<FreeHaul>,
}

/// The whole mass haul analysis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MassHaul {
    pub rows: Vec<MassRow>,
    /// Balance points (internal stations), in order; the first station is
    /// not one.
    pub balance: Vec<f64>,
    pub reaches: Vec<Reach>,
    /// The final mass ordinate: waste when positive, borrow when negative.
    pub end: f64,
    pub freehaul: Option<f64>,
}

/// Totals over the reaches.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Totals {
    pub volume: f64,
    pub moment: f64,
    pub free_volume: f64,
    pub over_volume: f64,
    pub overhaul: f64,
}

impl MassHaul {
    pub fn totals(&self) -> Totals {
        let mut t = Totals::default();
        for r in &self.reaches {
            t.volume += r.volume;
            t.moment += r.moment;
            if let Some(f) = &r.free {
                t.free_volume += f.free_volume;
                t.over_volume += f.over_volume;
                t.overhaul += f.overhaul;
            }
        }
        t
    }
    pub fn waste(&self) -> f64 {
        self.end.max(0.0)
    }
    pub fn borrow(&self) -> f64 {
        (-self.end).max(0.0)
    }
    /// The curve between internal stations `a` and `b` (inside the rows),
    /// as `(station, mass)` with interpolated ends.
    pub fn curve(&self, a: f64, b: f64) -> Vec<(f64, f64)> {
        let pts: Vec<(f64, f64)> = self.rows.iter().map(|r| (r.station, r.mass)).collect();
        clip(&pts, a, b)
    }
}

/// The mass haul of `rows`: `(internal station, cut, fill)`, the volumes
/// between the previous row and this one (the first row's are ignored),
/// stations increasing. `swell` multiplies the cut, `shrink` the fill;
/// `freehaul` is the free-haul distance in metres.
pub fn mass_haul(rows: &[(f64, f64, f64)], swell: f64, shrink: f64, freehaul: Option<f64>) -> Result<MassHaul, String> {
    if !(swell.is_finite() && swell > 0.0) {
        return Err(format!("SWELL={swell}: needs a positive number"));
    }
    if !(shrink.is_finite() && shrink > 0.0) {
        return Err(format!("SHRINK={shrink}: needs a positive number"));
    }
    if let Some(f) = freehaul {
        if !(f.is_finite() && f >= 0.0) {
            return Err(format!("FREEHAUL={f}: needs a number of metres, 0 or more"));
        }
    }
    if rows.len() < 2 {
        return Err("A mass haul needs at least two stations with volumes.".into());
    }
    if rows.iter().any(|r| !(r.0.is_finite() && r.1.is_finite() && r.2.is_finite())) {
        return Err("The volumes hold a value that is not a number.".into());
    }
    if rows.windows(2).any(|w| w[1].0 <= w[0].0) {
        return Err("The stations of the volumes do not increase.".into());
    }
    let mut out = Vec::with_capacity(rows.len());
    let mut mass = 0.0;
    for (i, &(station, cut, fill)) in rows.iter().enumerate() {
        let (cut, fill) = if i == 0 { (0.0, 0.0) } else { (cut, fill) };
        let (adj_cut, adj_fill) = (cut * swell, fill * shrink);
        mass += adj_cut - adj_fill;
        out.push(MassRow { station, cut, fill, adj_cut, adj_fill, mass });
    }
    let pts: Vec<(f64, f64)> = out.iter().map(|r| (r.station, r.mass)).collect();
    let mut balance = Vec::new();
    let mut reaches = Vec::new();
    let mut start = pts[0].0;
    for w in pts.windows(2) {
        let ((xa, ma), (xb, mb)) = (w[0], w[1]);
        if ma * mb < 0.0 {
            let xc = xa + (xb - xa) * ma / (ma - mb);
            reaches.extend(reach(&clip(&pts, start, xc), 0.0, ma.signum(), true, freehaul));
            balance.push(xc);
            start = xc;
        } else if mb == 0.0 && ma != 0.0 {
            reaches.extend(reach(&clip(&pts, start, xb), 0.0, ma.signum(), true, freehaul));
            balance.push(xb);
            start = xb;
        } else if mb == 0.0 {
            // Flat on zero: the next reach starts at its end.
            start = xb;
        }
    }
    let end = pts.last().unwrap().1;
    let x_end = pts.last().unwrap().0;
    if end != 0.0 && start < x_end {
        // The open end reach, balanced against its final ordinate: each
        // part beyond that line is one reach.
        let sigma = end.signum();
        let poly = clip(&pts, start, x_end);
        for part in loops(&poly, end, sigma) {
            reaches.extend(reach(&part, end, sigma, false, freehaul));
        }
    }
    Ok(MassHaul { rows: out, balance, reaches, end, freehaul })
}

/// The curve between stations `a` and `b`, ends interpolated.
fn clip(pts: &[(f64, f64)], a: f64, b: f64) -> Vec<(f64, f64)> {
    let at = |x: f64| -> f64 {
        let i = pts.partition_point(|p| p.0 < x).clamp(1, pts.len() - 1);
        let ((xa, ma), (xb, mb)) = (pts[i - 1], pts[i]);
        if xb == xa {
            mb
        } else {
            ma + (mb - ma) * (x - xa) / (xb - xa)
        }
    };
    let mut out = vec![(a, at(a))];
    out.extend(pts.iter().copied().filter(|p| p.0 > a && p.0 < b));
    out.push((b, at(b)));
    out
}

/// The parts of `poly` where `sigma × (m − level) > 0`, each with its ends
/// on the level.
fn loops(poly: &[(f64, f64)], level: f64, sigma: f64) -> Vec<Vec<(f64, f64)>> {
    let d = |m: f64| sigma * (m - level);
    let mut out = Vec::new();
    let mut cur: Vec<(f64, f64)> = Vec::new();
    if d(poly[0].1) > 0.0 {
        cur.push(poly[0]);
    }
    for w in poly.windows(2) {
        let ((xa, ma), (xb, mb)) = (w[0], w[1]);
        let (da, db) = (d(ma), d(mb));
        if da <= 0.0 && db > 0.0 {
            let x = if da == 0.0 { xa } else { xa + (xb - xa) * da / (da - db) };
            cur = vec![(x, level)];
        }
        if da > 0.0 && db <= 0.0 {
            let x = if db == 0.0 { xb } else { xa + (xb - xa) * da / (da - db) };
            cur.push((x, level));
            out.push(std::mem::take(&mut cur));
            continue;
        }
        if db > 0.0 {
            cur.push((xb, mb));
        }
    }
    if cur.len() >= 2 {
        out.push(cur);
    }
    out
}

/// `∫ max(σ(m − y), 0) dx` over `poly` (exact on straight segments).
fn area_beyond(poly: &[(f64, f64)], y: f64, sigma: f64) -> f64 {
    let mut a = 0.0;
    for w in poly.windows(2) {
        let ((xa, ma), (xb, mb)) = (w[0], w[1]);
        let (da, db, dx) = (sigma * (ma - y), sigma * (mb - y), xb - xa);
        if da >= 0.0 && db >= 0.0 {
            a += (da + db) / 2.0 * dx;
        } else if da > 0.0 {
            a += da * (da / (da - db)) * dx / 2.0;
        } else if db > 0.0 {
            a += db * (db / (db - da)) * dx / 2.0;
        }
    }
    a
}

/// The outermost stations where `poly` reaches level `y` (beyond it on
/// `sigma`'s side), or `None` if it never does.
fn chord(poly: &[(f64, f64)], y: f64, sigma: f64) -> Option<(f64, f64)> {
    let d = |m: f64| sigma * (m - y);
    let cross = |(xa, ma): (f64, f64), (xb, mb): (f64, f64)| {
        let (da, db) = (d(ma), d(mb));
        if da == db {
            xa
        } else {
            xa + (xb - xa) * da / (da - db)
        }
    };
    let first = if d(poly[0].1) >= 0.0 { poly[0].0 } else { poly.windows(2).find(|w| d(w[1].1) >= 0.0).map(|w| cross(w[0], w[1]))? };
    let n = poly.len();
    let last = if d(poly[n - 1].1) >= 0.0 { poly[n - 1].0 } else { poly.windows(2).rev().find(|w| d(w[0].1) >= 0.0).map(|w| cross(w[0], w[1]))? };
    Some((first, last))
}

/// One reach from its part of the curve (ends on `level`), or `None` when
/// it holds no volume.
fn reach(poly: &[(f64, f64)], level: f64, sigma: f64, closed: bool, freehaul: Option<f64>) -> Option<Reach> {
    let volume = poly.iter().map(|p| sigma * (p.1 - level)).fold(0.0, f64::max);
    let moment = area_beyond(poly, level, sigma);
    if volume <= 0.0 || moment <= 0.0 {
        return None;
    }
    let (from, to) = (poly[0].0, poly[poly.len() - 1].0);
    let free = freehaul.map(|f| {
        if to - from <= f {
            return FreeHaul { level, from, to, free_volume: volume, over_volume: 0.0, over_distance: 0.0, overhaul: 0.0 };
        }
        // The chord's width falls as its level rises: bisect on the volume
        // below it.
        let width = |t: f64| chord(poly, level + sigma * t, sigma).map_or(0.0, |(a, b)| b - a);
        let (mut lo, mut hi) = (0.0, volume);
        for _ in 0..200 {
            let mid = 0.5 * (lo + hi);
            if width(mid) > f {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let t = 0.5 * (lo + hi);
        let y = level + sigma * t;
        let (a, b) = chord(poly, y, sigma).unwrap_or((from, to));
        let below = moment - area_beyond(poly, y, sigma);
        let over_distance = if t > 0.0 { below / t } else { 0.0 };
        FreeHaul { level: y, from: a, to: b, free_volume: volume - t, over_volume: t, over_distance, overhaul: (below - t * f).max(0.0) }
    });
    Some(Reach { from, to, level, ahead: sigma > 0.0, closed, volume, moment, distance: moment / volume, free })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6 * b.abs().max(1.0), "{a} != {b}");
    }

    /// Cut 1000 over the first 100 m, fill 1000 over the next: a triangle
    /// 0 → 1000 → 0, balanced at the end. Moment = ½·200·1000 = 100 000,
    /// average haul 100 m.
    #[test]
    fn triangle_balances_at_the_end() {
        let m = mass_haul(&[(0.0, 0.0, 0.0), (100.0, 1000.0, 0.0), (200.0, 0.0, 1000.0)], 1.0, 1.0, None).unwrap();
        assert_eq!(m.rows.iter().map(|r| r.mass).collect::<Vec<_>>(), vec![0.0, 1000.0, 0.0]);
        assert_eq!(m.balance, vec![200.0]);
        assert_eq!(m.reaches.len(), 1);
        let r = &m.reaches[0];
        assert!(r.closed && r.ahead);
        close(r.volume, 1000.0);
        close(r.moment, 100_000.0);
        close(r.distance, 100.0);
        assert_eq!(m.end, 0.0);
        assert_eq!((m.waste(), m.borrow()), (0.0, 0.0));
    }

    /// The same triangle with 50 m free haul: the chord of width 50 sits
    /// where 200·(1 − y/1000) = 50, y = 750. Free 250 m³, overhaul volume
    /// 750; the band below the chord has area 100 000 − ½·50·250 = 93 750,
    /// so the overhaul is carried 93 750 / 750 = 125 m and the overhaul is
    /// 750 × (125 − 50) = 56 250 m³·m.
    #[test]
    fn free_haul_on_the_triangle() {
        let m = mass_haul(&[(0.0, 0.0, 0.0), (100.0, 1000.0, 0.0), (200.0, 0.0, 1000.0)], 1.0, 1.0, Some(50.0)).unwrap();
        let f = m.reaches[0].free.unwrap();
        close(f.level, 750.0);
        close(f.from, 75.0);
        close(f.to, 125.0);
        close(f.free_volume, 250.0);
        close(f.over_volume, 750.0);
        close(f.over_distance, 125.0);
        close(f.overhaul, 56_250.0);
        let t = m.totals();
        close(t.overhaul, 56_250.0);
        close(t.free_volume, 250.0);
    }

    /// A reach narrower than the free haul is all free.
    #[test]
    fn short_reach_is_all_free() {
        let m = mass_haul(&[(0.0, 0.0, 0.0), (100.0, 1000.0, 0.0), (200.0, 0.0, 1000.0)], 1.0, 1.0, Some(300.0)).unwrap();
        let f = m.reaches[0].free.unwrap();
        assert_eq!((f.free_volume, f.over_volume, f.overhaul), (1000.0, 0.0, 0.0));
    }

    /// Mass 0, 600, −400, 0: a crossing at 100 + 100·600/1000 = 160 and a
    /// balance at the end. Reach 1: 600 m³ ahead, ½·160·600 = 48 000,
    /// 80 m. Reach 2: 400 m³ back, ½·140·400 = 28 000, 70 m.
    #[test]
    fn crossing_is_interpolated() {
        let m = mass_haul(&[(0.0, 0.0, 0.0), (100.0, 600.0, 0.0), (200.0, 0.0, 1000.0), (300.0, 400.0, 0.0)], 1.0, 1.0, None).unwrap();
        assert_eq!(m.balance.len(), 2);
        close(m.balance[0], 160.0);
        close(m.balance[1], 300.0);
        let (a, b) = (&m.reaches[0], &m.reaches[1]);
        assert!(a.ahead && !b.ahead);
        close(a.volume, 600.0);
        close(a.moment, 48_000.0);
        close(a.distance, 80.0);
        close(b.volume, 400.0);
        close(b.moment, 28_000.0);
        close(b.distance, 70.0);
        close(m.totals().volume, 1000.0);
    }

    /// Swell 1.2 on 1000 m³ of cut against 1000 m³ of fill: mass 0, 1200,
    /// 200, so 200 m³ is wasted. The end reach is balanced against 200: it
    /// meets that line at 100·200/1200 = 16.667 and at the end; 1000 m³,
    /// moment ½·183.333·1000 = 91 666.67, 91.667 m.
    #[test]
    fn swell_leaves_waste() {
        let m = mass_haul(&[(0.0, 0.0, 0.0), (100.0, 1000.0, 0.0), (200.0, 0.0, 1000.0)], 1.2, 1.0, None).unwrap();
        close(m.rows[1].adj_cut, 1200.0);
        close(m.end, 200.0);
        close(m.waste(), 200.0);
        assert!(m.balance.is_empty());
        assert_eq!(m.reaches.len(), 1);
        let r = &m.reaches[0];
        assert!(!r.closed && r.ahead);
        close(r.level, 200.0);
        close(r.from, 100.0 / 6.0);
        close(r.volume, 1000.0);
        close(r.moment, 0.5 * (200.0 - 100.0 / 6.0) * 1000.0);
    }

    /// Shrink multiplies the fill: fill 1000 at shrink 1.25 needs 1250, so
    /// 1000 of cut leaves 250 to borrow.
    #[test]
    fn shrink_leaves_borrow() {
        let m = mass_haul(&[(0.0, 0.0, 0.0), (100.0, 1000.0, 0.0), (200.0, 0.0, 1000.0)], 1.0, 1.25, None).unwrap();
        close(m.rows[2].adj_fill, 1250.0);
        close(m.end, -250.0);
        close(m.borrow(), 250.0);
        // Zero at 100 + 100·1000/1250 = 180: one closed reach ahead; the
        // end reach (0 down to −250) never passes beyond its own line.
        assert_eq!(m.balance.len(), 1);
        close(m.balance[0], 180.0);
        assert_eq!(m.reaches.len(), 1);
        close(m.reaches[0].volume, 1000.0);
    }

    #[test]
    fn bad_input_is_refused() {
        let rows = [(0.0, 0.0, 0.0), (10.0, 1.0, 0.0)];
        assert!(mass_haul(&rows, 0.0, 1.0, None).is_err());
        assert!(mass_haul(&rows, 1.0, f64::NAN, None).is_err());
        assert!(mass_haul(&rows, 1.0, 1.0, Some(-1.0)).is_err());
        assert!(mass_haul(&rows[..1], 1.0, 1.0, None).is_err());
        assert!(mass_haul(&[(0.0, 0.0, 0.0), (0.0, 1.0, 0.0)], 1.0, 1.0, None).is_err());
    }

    /// All zero: no reach, no balance point, nothing wasted.
    #[test]
    fn flat_curve_has_no_reaches() {
        let m = mass_haul(&[(0.0, 0.0, 0.0), (10.0, 5.0, 5.0), (20.0, 0.0, 0.0)], 1.0, 1.0, Some(10.0)).unwrap();
        assert!(m.reaches.is_empty() && m.balance.is_empty());
        assert_eq!(m.end, 0.0);
    }
}
