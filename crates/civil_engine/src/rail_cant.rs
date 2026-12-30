// SPDX-License-Identifier: GPL-3.0-or-later
//! Rail cant: the superelevation of a rail alignment, like Civil 3D's rail
//! (cant) model. Road has no such feature; written from the standard
//! relations of railway track design (metric, millimetres).
//!
//! - Equilibrium cant `E = G·V² / (g·R)` (G the track width in mm, V in m/s,
//!   R the curve radius in m, g = 9.80665 m/s²).
//! - Applied cant `D = E − deficiency`, kept between 0 and `max_cant`. The
//!   deficiency is `max_deficiency` (the most the passengers are allowed to
//!   feel); when the cant limit stops D short, the deficiency left is
//!   `E − D` and over `max_deficiency` it is a warning. A curve whose D
//!   would be 0 or less has no cant.
//! - Run-off is linear. A curve with an entry (exit) spiral reaches full
//!   cant at its SC (CS), from 0 at the TS (ST). Without a spiral the run-off
//!   length is `D / max_gradient`, `ramp_on_tangent` of it before the PC (after
//!   the PT) and the rest on the curve. A spiral steeper than
//!   `max_gradient` is a warning (it is kept).
//!
//! Stations are internal (continuous). Cant is signed: positive when the
//! left rail is the high one, which is a curve turning right.

use serde::{Deserialize, Serialize};

use crate::alignment::{Alignment, Side};
use crate::superelevation::groups;

/// Standard gravity, m/s².
pub const GRAVITY: f64 = 9.80665;

/// Project-wide defaults for rail cant (the `rail` part of `criteria.json`).
/// The values depend on the railway, so they are not fixed in the code.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RailCriteria {
    /// Track width G (rail centres) in the cant formula, mm.
    pub gauge_mm: f64,
    /// Greatest applied cant, mm.
    pub max_cant_mm: f64,
    /// Greatest cant deficiency, mm; the cant is `E` less this.
    pub max_deficiency_mm: f64,
    /// Steepest cant ramp, mm of cant per m of track.
    pub max_gradient: f64,
    /// Share of a spiral-less ramp before the PC and after the PT (0 to 1).
    pub ramp_on_tangent: f64,
}

impl Default for RailCriteria {
    fn default() -> Self {
        Self { gauge_mm: 1500.0, max_cant_mm: 150.0, max_deficiency_mm: 100.0, max_gradient: 2.0, ramp_on_tangent: 0.5 }
    }
}

impl RailCriteria {
    /// Whether every value can be used.
    pub fn check(&self) -> Result<(), String> {
        let pos = |v: f64, what: &str| if v.is_finite() && v > 0.0 { Ok(()) } else { Err(format!("{what} must be more than 0")) };
        pos(self.gauge_mm, "the gauge")?;
        pos(self.max_cant_mm, "the maximum cant")?;
        pos(self.max_gradient, "the maximum cant gradient")?;
        if !(self.max_deficiency_mm.is_finite() && self.max_deficiency_mm >= 0.0) {
            return Err("the maximum cant deficiency must be 0 or more".into());
        }
        if !(0.0..=1.0).contains(&self.ramp_on_tangent) {
            return Err("the share of the ramp on the tangent must be 0 to 1".into());
        }
        Ok(())
    }
}

/// An alignment's rail cant settings (`rail/<alignment>.json`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RailSettings {
    pub design_speed_kmh: f64,
    #[serde(flatten)]
    pub criteria: RailCriteria,
}

impl Default for RailSettings {
    fn default() -> Self {
        Self { design_speed_kmh: 100.0, criteria: RailCriteria::default() }
    }
}

impl RailSettings {
    /// Whether every value can be used.
    pub fn check(&self) -> Result<(), String> {
        if !(self.design_speed_kmh.is_finite() && self.design_speed_kmh > 0.0 && self.design_speed_kmh <= 500.0) {
            return Err("the design speed must be 0 to 500 km/h".into());
        }
        self.criteria.check()
    }
}

/// Equilibrium cant (mm) on radius `r` m at `speed_kmh`, for track width `gauge_mm`.
pub fn equilibrium_cant(gauge_mm: f64, speed_kmh: f64, r: f64) -> f64 {
    let v = speed_kmh / 3.6;
    gauge_mm * v * v / (GRAVITY * r)
}

/// The cant of one curve: the run-off stations and the values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CantCurve {
    /// PC or TS.
    pub start: f64,
    /// PT or ST.
    pub end: f64,
    pub side: Side,
    /// Smallest radius in the curve.
    pub radius: f64,
    /// Equilibrium cant at the design speed, mm.
    pub equilibrium: f64,
    /// Applied cant, mm (positive; the sign is the side's).
    pub cant: f64,
    /// Cant deficiency, mm: `equilibrium − cant`.
    pub deficiency: f64,
    /// Where the cant starts to rise (0), reaches full, leaves full, and is
    /// 0 again.
    pub ramp_in_start: f64,
    pub full_start: f64,
    pub full_end: f64,
    pub ramp_out_end: f64,
}

/// Cant for every curve of `a`, with warnings. Warnings name curves by
/// their displayed start station. A curve whose ramps overlap a neighbour's
/// or run off the alignment is clamped (with a warning), not refused.
pub fn calculate(a: &Alignment, s: &RailSettings) -> (Vec<CantCurve>, Vec<String>) {
    let c = &s.criteria;
    let mut warnings = Vec::new();
    let mut out: Vec<CantCurve> = Vec::new();
    let show = |x: f64| format!("{:.3}", a.internal_to_station(x));
    for g in groups(a) {
        let e = equilibrium_cant(c.gauge_mm, s.design_speed_kmh, g.radius);
        let cant = (e - c.max_deficiency_mm).min(c.max_cant_mm);
        if cant <= 0.0 {
            continue;
        }
        let deficiency = e - cant;
        if deficiency > c.max_deficiency_mm + 1e-9 {
            warnings.push(format!(
                "curve at {}: radius {:.3} m needs {:.1} mm of cant at {} km/h; the {:.0} mm limit leaves a deficiency of {:.1} mm (over {:.0} mm)",
                show(g.start), g.radius, e - c.max_deficiency_mm, s.design_speed_kmh, c.max_cant_mm, deficiency, c.max_deficiency_mm
            ));
        }
        let ramp = cant / c.max_gradient;
        let p = c.ramp_on_tangent;
        let (ramp_in_start, full_start) = match g.spiral_in {
            Some(ls) => {
                if cant / ls > c.max_gradient + 1e-9 {
                    warnings.push(format!("curve at {}: its entry spiral ({ls:.3} m) ramps the cant at {:.2} mm/m, over {} mm/m", show(g.start), cant / ls, c.max_gradient));
                }
                (g.start, g.start + ls)
            }
            None => (g.start - p * ramp, g.start + (1.0 - p) * ramp),
        };
        let (full_end, ramp_out_end) = match g.spiral_out {
            Some(ls) => {
                if cant / ls > c.max_gradient + 1e-9 {
                    warnings.push(format!("curve at {}: its exit spiral ({ls:.3} m) ramps the cant at {:.2} mm/m, over {} mm/m", show(g.start), cant / ls, c.max_gradient));
                }
                (g.end - ls, g.end)
            }
            None => (g.end - (1.0 - p) * ramp, g.end + p * ramp),
        };
        let mut k = CantCurve { start: g.start, end: g.end, side: g.side, radius: g.radius, equilibrium: e, cant, deficiency, ramp_in_start, full_start, full_end, ramp_out_end };
        if k.full_start > k.full_end {
            warnings.push(format!("curve at {}: too short to reach full cant", show(g.start)));
            let mid = (k.full_start + k.full_end) / 2.0;
            k.full_start = mid;
            k.full_end = mid;
            k.ramp_in_start = k.ramp_in_start.min(mid);
            k.ramp_out_end = k.ramp_out_end.max(mid);
        }
        if let Some(prev) = out.last_mut() {
            if prev.ramp_out_end > k.ramp_in_start {
                warnings.push(format!("curves at {} and {}: cant ramps overlap", show(prev.start), show(k.start)));
                let m = (prev.end + k.start) / 2.0;
                prev.ramp_out_end = prev.ramp_out_end.min(m);
                prev.full_end = prev.full_end.min(prev.ramp_out_end);
                k.ramp_in_start = k.ramp_in_start.max(m);
                k.full_start = k.full_start.max(k.ramp_in_start);
            }
        }
        out.push(k);
    }
    let (lo, hi) = (a.internal_start(), a.internal_start() + a.length);
    for k in &mut out {
        if k.ramp_in_start < lo - 1e-9 || k.ramp_out_end > hi + 1e-9 {
            warnings.push(format!("curve at {}: cant ramps run off the alignment", show(k.start)));
            for x in [&mut k.ramp_in_start, &mut k.full_start, &mut k.full_end, &mut k.ramp_out_end] {
                *x = x.clamp(lo, hi);
            }
        }
    }
    (out, warnings)
}

/// The cant (mm, signed) at an internal station: 0 outside the ramps, linear
/// on them, full between. Positive for a curve to the right.
pub fn cant_at(curves: &[CantCurve], station: f64) -> f64 {
    for k in curves {
        if station < k.ramp_in_start - 1e-9 || station > k.ramp_out_end + 1e-9 {
            continue;
        }
        let up = |x0: f64, x1: f64| if x1 > x0 { ((station - x0) / (x1 - x0)).clamp(0.0, 1.0) } else { 1.0 };
        let f = if station < k.full_start {
            up(k.ramp_in_start, k.full_start)
        } else if station <= k.full_end {
            1.0
        } else {
            1.0 - up(k.full_end, k.ramp_out_end)
        };
        let sign = if k.side == Side::Right { 1.0 } else { -1.0 };
        return sign * k.cant * f;
    }
    0.0
}

/// One row of the per-station table.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CantRow {
    /// Internal station.
    pub station: f64,
    /// Signed cant, mm.
    pub cant: f64,
    /// Signed cant deficiency at this station, mm: the equilibrium cant of
    /// the curve here (full value times the cant's share of its full value,
    /// since the radius is the curve's own) less the cant; 0 on tangent.
    pub deficiency: f64,
    /// The curve's 1-based number (0 on tangent or where no curve has cant).
    pub curve: usize,
}

/// The table at every `step` m of the alignment's length, from its start to
/// its end (the end always included), plus every curve's ramp and full-cant
/// stations, sorted. `step` must be above 0.
pub fn table(a: &Alignment, curves: &[CantCurve], step: f64) -> Vec<CantRow> {
    let (lo, hi) = (a.internal_start(), a.internal_start() + a.length);
    let mut stations = Vec::new();
    let n = ((hi - lo) / step).floor() as usize;
    for i in 0..=n {
        stations.push(lo + i as f64 * step);
    }
    stations.push(hi);
    for k in curves {
        for x in [k.ramp_in_start, k.full_start, k.full_end, k.ramp_out_end] {
            stations.push(x);
        }
    }
    stations.sort_by(|p, q| p.total_cmp(q));
    stations.dedup_by(|p, q| (*p - *q).abs() < 1e-6);
    stations
        .into_iter()
        .map(|x| {
            let cant = cant_at(curves, x);
            let idx = curves.iter().position(|k| x >= k.ramp_in_start - 1e-9 && x <= k.ramp_out_end + 1e-9);
            // On a ramp the radius is the curve's, so the deficiency is only
            // a figure for the full-cant stretch; show it there, 0 elsewhere.
            let deficiency = match idx {
                Some(i) if x >= curves[i].full_start - 1e-9 && x <= curves[i].full_end + 1e-9 => curves[i].deficiency * cant.signum(),
                _ => 0.0,
            };
            CantRow { station: x, cant, deficiency, curve: idx.map_or(0, |i| i + 1) }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alignment::build::{from_pis, Pi};
    use crate::alignment::AlignmentData;
    use crate::Point;

    fn close(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() <= tol, "{a} != {b}");
    }

    fn alignment(pis: &[Pi]) -> Alignment {
        Alignment::new(&AlignmentData { coord_geom: from_pis(pis).unwrap(), ..Default::default() }).unwrap()
    }

    /// North 500 m, then a curve of `radius` turning right (`east` > 0) or
    /// left, then 500 m on.
    fn one_curve(radius: f64, east: f64, spiral: f64) -> Alignment {
        let mut mid = Pi::new(Point::new(500.0, 0.0), Some(radius));
        mid.spiral_in = spiral;
        mid.spiral_out = spiral;
        alignment(&[Pi::new(Point::new(0.0, 0.0), None), mid, Pi::new(Point::new(1000.0, 500.0 * east), None)])
    }

    /// Hand figures: G 1500 mm, V 120 km/h = 33.333 m/s, R 1000 m:
    /// E = 1500 × 1111.11 / (9.80665 × 1000) = 169.95 mm.
    fn settings() -> RailSettings {
        RailSettings { design_speed_kmh: 120.0, criteria: RailCriteria { gauge_mm: 1500.0, max_cant_mm: 160.0, ..RailCriteria::default() } }
    }

    #[test]
    fn equilibrium_matches_the_hand_figure() {
        close(equilibrium_cant(1500.0, 120.0, 1000.0), 169.95, 0.01);
        // Doubling the radius halves it; doubling the speed quadruples it.
        close(equilibrium_cant(1500.0, 120.0, 2000.0), 84.97, 0.01);
        close(equilibrium_cant(1500.0, 240.0, 1000.0), 4.0 * 169.95, 0.05);
        // The familiar 11.8·V²/R for 1500 mm.
        close(equilibrium_cant(1500.0, 100.0, 800.0), 11.8 * 10000.0 / 800.0, 0.2);
    }

    #[test]
    fn applied_cant_is_equilibrium_less_the_deficiency() {
        let a = one_curve(1000.0, 1.0, 0.0);
        let (c, w) = calculate(&a, &settings());
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(c.len(), 1);
        close(c[0].cant, 69.95, 0.01);
        close(c[0].deficiency, 100.0, 1e-9);
    }

    #[test]
    fn simple_curve_ramps_half_on_the_tangent() {
        let a = one_curve(1000.0, 1.0, 0.0);
        let (c, _) = calculate(&a, &settings());
        let k = &c[0];
        // Ramp 69.95 / 2 = 34.97 m, half before the PC.
        close(k.full_start - k.ramp_in_start, 34.975, 0.01);
        close(k.start - k.ramp_in_start, 17.49, 0.01);
        close(k.ramp_out_end - k.end, 17.49, 0.01);
        close(cant_at(&c, k.ramp_in_start), 0.0, 1e-9);
        close(cant_at(&c, k.start), 34.975, 0.01);
        close(cant_at(&c, (k.start + k.end) / 2.0), 69.95, 0.01);
        close(cant_at(&c, k.ramp_out_end + 1.0), 0.0, 1e-9);
    }

    #[test]
    fn left_curve_is_negative() {
        let (c, _) = calculate(&one_curve(1000.0, -1.0, 0.0), &settings());
        close(cant_at(&c, (c[0].start + c[0].end) / 2.0), -69.95, 0.01);
    }

    #[test]
    fn spirals_are_the_ramps() {
        let a = one_curve(1000.0, 1.0, 40.0);
        let (c, w) = calculate(&a, &settings());
        let k = &c[0];
        assert!(w.is_empty(), "{w:?}");
        close(k.ramp_in_start, k.start, 1e-9);
        close(k.full_start - k.start, 40.0, 1e-9);
        close(k.end - k.full_end, 40.0, 1e-9);
        // Half way along the entry spiral: half the cant.
        close(cant_at(&c, k.start + 20.0), 34.975, 0.01);
        close(cant_at(&c, k.start), 0.0, 1e-9);
    }

    #[test]
    fn a_steep_spiral_warns_and_is_kept() {
        let a = one_curve(1000.0, 1.0, 20.0);
        let (c, w) = calculate(&a, &settings());
        assert!(w.iter().any(|m| m.contains("entry spiral") && m.contains("3.50 mm/m")), "{w:?}");
        close(c[0].full_start - c[0].start, 20.0, 1e-9);
    }

    #[test]
    fn the_cant_limit_leaves_a_deficiency_and_warns() {
        // R 500: E = 339.9; wanted 239.9, limit 160 -> deficiency 179.9.
        let a = one_curve(500.0, 1.0, 0.0);
        let (c, w) = calculate(&a, &settings());
        close(c[0].cant, 160.0, 1e-9);
        close(c[0].deficiency, 179.90, 0.02);
        assert!(w.iter().any(|m| m.contains("deficiency of 179.9 mm")), "{w:?}");
    }

    #[test]
    fn a_flat_curve_has_no_cant() {
        // R 1000 at 80 km/h: E = 1500 x 493.8 / 9806.65 = 75.5 <= 100.
        let (c, w) = calculate(&one_curve(1000.0, 1.0, 0.0), &RailSettings { design_speed_kmh: 80.0, ..settings() });
        assert!(c.is_empty() && w.is_empty());
        close(cant_at(&c, 500.0), 0.0, 1e-9);
    }

    #[test]
    fn table_has_the_ramp_stations_and_the_end() {
        let a = one_curve(1000.0, 1.0, 40.0);
        let (c, _) = calculate(&a, &settings());
        let t = table(&a, &c, 100.0);
        close(t[0].station, a.internal_start(), 1e-9);
        close(t.last().unwrap().station, a.internal_start() + a.length, 1e-9);
        assert!(t.iter().any(|r| (r.station - c[0].full_start).abs() < 1e-9 && (r.cant - 69.95).abs() < 0.01 && r.curve == 1));
        assert!(t.windows(2).all(|w| w[0].station < w[1].station));
        // On the full-cant stretch the deficiency shows; on the tangent it is 0.
        assert_eq!(t[0].deficiency, 0.0);
        close(t.iter().find(|r| (r.station - c[0].full_start).abs() < 1e-9).unwrap().deficiency, 100.0, 1e-9);
    }

    #[test]
    fn criteria_are_checked() {
        assert!(RailSettings::default().check().is_ok());
        assert!(RailCriteria { gauge_mm: 0.0, ..Default::default() }.check().is_err());
        assert!(RailCriteria { ramp_on_tangent: 1.5, ..Default::default() }.check().is_err());
        assert!(RailSettings { design_speed_kmh: f64::NAN, ..Default::default() }.check().is_err());
    }
}
