// SPDX-License-Identifier: GPL-3.0-or-later
//! Traverse reduction: each observation to a horizontal distance and a
//! ground-to-ground height difference (trigonometric levelling with HI and
//! HT, curvature and refraction as an option), the azimuths carried from
//! the starting backsight, the angular misclosure against the closing
//! azimuth (or, for a loop, the start's backsight line) and its balance in
//! equal parts per angle.
//!
//! - Slope distance SD and zenith z: HD = SD·sin z, ΔV = SD·cos z
//!   (a vertical angle α is z = 90° − α); a horizontal distance with z
//!   gives ΔV = HD·cot z.
//! - Height difference ground to ground: ΔZ = ΔV + HI − HT + c&r, with
//!   c&r = (1 − k)·HD² / 2R (R = 6 371 000 m, k = 0.13 by default).
//! - Forward azimuth: angle right Az = Az_bs + (HA − HA_bs); deflection
//!   Az = Az_bs + 180° + δ (right positive); an azimuth reading is taken
//!   as is and starts the angle chain again.
//! - Angular misclosure w = computed − known closing azimuth; balanced by
//!   −w/m on each of the m angles of the chain, so the j-th course of the
//!   chain moves by −w·j/m.

use super::angles::{norm, norm_pm};
use super::*;
use std::f64::consts::PI;

/// The mean earth radius used for curvature (m).
pub const EARTH_R: f64 = 6_371_000.0;

/// Curvature and refraction for a sight of horizontal length `hd`.
pub fn curvature_refraction(hd: f64, k: f64) -> f64 {
    (1.0 - k) * hd * hd / (2.0 * EARTH_R)
}

fn zenith(v: f64, kind: VertKind) -> f64 {
    match kind {
        VertKind::Zenith => v,
        VertKind::Vertical => PI / 2.0 - v,
    }
}

/// The horizontal distance and the ground-to-ground height difference
/// of `o` from a setup with instrument height `hi` (`None` where the
/// readings do not give them).
pub fn reduce_obs(o: &Observation, hi: f64, opts: &Options) -> (Option<f64>, Option<f64>) {
    let Some(d) = o.dist else { return (None, None) };
    let (hd, dv) = match (o.dist_kind, o.vert) {
        (DistKind::Slope, Some(v)) => {
            let z = zenith(v, o.vert_kind);
            (d * z.sin().abs(), Some(d * z.cos()))
        }
        (DistKind::Horizontal, Some(v)) => {
            let z = zenith(v, o.vert_kind);
            (d, (z.sin().abs() > 1e-12).then(|| d * z.cos() / z.sin()))
        }
        (_, None) => (d, None),
    };
    let dz = dv.map(|dv| dv + hi - o.ht + if opts.curvature { curvature_refraction(hd, opts.k) } else { 0.0 });
    (Some(hd), dz)
}

/// The azimuth of `o` read at setup `s` whose backsight lies at azimuth
/// `az_bs`.
pub fn forward(o: &Observation, s: &Setup, az_bs: f64) -> f64 {
    match o.horiz_kind {
        HorizKind::AngleRight => norm(az_bs + o.horiz - s.bs_reading),
        HorizKind::Deflection => norm(az_bs + PI + o.horiz),
        HorizKind::Azimuth => norm(o.horiz),
    }
}

/// The angle as reduced for the reports and least squares: an angle
/// right off the backsight reading in [0, 2π), a deflection as read, an
/// azimuth as read.
pub fn angle_of(o: &Observation, s: &Setup) -> f64 {
    match o.horiz_kind {
        HorizKind::AngleRight => norm(o.horiz - s.bs_reading),
        HorizKind::Deflection => o.horiz,
        HorizKind::Azimuth => norm(o.horiz),
    }
}

/// The angle right equivalent (from back to forward, clockwise) of an
/// angle or deflection.
pub fn angle_right(o: &Observation, s: &Setup) -> f64 {
    match o.horiz_kind {
        HorizKind::Deflection => norm(PI + o.horiz),
        _ => norm(o.horiz - s.bs_reading),
    }
}

/// The azimuth from `(n0, e0)` to `(n1, e1)`.
pub fn azimuth(n0: f64, e0: f64, n1: f64, e1: f64) -> f64 {
    norm((e1 - e0).atan2(n1 - n0))
}

/// One traverse course as reduced.
#[derive(Debug, Clone, PartialEq)]
pub struct Course {
    /// Setup index and the observation's index in it.
    pub setup: usize,
    pub obs: usize,
    pub from: String,
    pub to: String,
    pub kind: HorizKind,
    /// As reduced ([`angle_of`]).
    pub angle: f64,
    pub hd: f64,
    pub dz: Option<f64>,
    /// The azimuth carried from the readings.
    pub az_raw: f64,
    /// After the angular balance.
    pub az: f64,
    /// Its angular correction.
    pub correction: f64,
}

/// A reduced traverse.
#[derive(Debug, Clone, PartialEq)]
pub struct Reduced {
    pub courses: Vec<Course>,
    pub start: Control,
    /// The known closing point.
    pub end: Option<Control>,
    /// The start's backsight azimuth.
    pub ref_az: f64,
    /// Computed and known closing azimuth.
    pub closing_az: Option<(f64, f64)>,
    /// The angular misclosure (computed − known), when there is a closing
    /// azimuth.
    pub angular: Option<f64>,
    /// The angles it is spread over.
    pub angles: usize,
    /// It was balanced.
    pub balanced: bool,
    pub notes: Vec<String>,
}

/// Reduce traverse `t`; `balance` spreads the angular misclosure.
pub fn reduce(t: &Traverse, balance: bool) -> Result<Reduced, String> {
    t.check()?;
    let first = &t.setups[0];
    let start = t.control(&first.station).expect("checked").clone();
    let ref_az = match t.backsight.as_ref().expect("checked") {
        Reference::Point { name } => {
            let c = t.control(name).expect("checked");
            if (c.n - start.n).hypot(c.e - start.e) < 1e-9 {
                return Err(format!("The backsight '{name}' is on the start '{}'", start.name));
            }
            azimuth(start.n, start.e, c.n, c.e)
        }
        Reference::Azimuth { az, .. } => norm(*az),
    };
    let n = t.setups.len();
    let end_is_last_setup = t.close_point.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(&t.setups[n - 1].station)) && n > 1;
    let mut courses: Vec<Course> = Vec::new();
    for (i, s) in t.setups.iter().enumerate() {
        let az_bs = if i == 0 { ref_az } else { norm(courses[i - 1].az_raw + PI) };
        let last = i + 1 == n;
        let leg = if last && end_is_last_setup { None } else { t.leg(i) };
        let Some(k) = leg else {
            if !last {
                return Err(format!("Setup {} has no observation to the next station '{}'", s.station, t.setups[i + 1].station));
            }
            if let Some(c) = t.close_point.as_ref().filter(|_| !end_is_last_setup) {
                return Err(format!("The last setup {} has no observation to the closing point '{c}'", s.station));
            }
            break;
        };
        let o = &s.observations[k];
        let (hd, dz) = reduce_obs(o, s.hi, &t.options);
        let hd = hd.ok_or_else(|| format!("{} → {}: the course has no distance", s.station, o.target))?;
        if hd <= 0.0 {
            return Err(format!("{} → {}: the course has no length", s.station, o.target));
        }
        let az_raw = forward(o, s, az_bs);
        courses.push(Course { setup: i, obs: k, from: s.station.clone(), to: o.target.clone(), kind: o.horiz_kind, angle: angle_of(o, s), hd, dz, az_raw, az: az_raw, correction: 0.0 });
    }
    if courses.is_empty() {
        return Err("The traverse has no courses (each setup needs an observation to the next station)".into());
    }
    let end = t.close_point.as_ref().and_then(|c| t.control(c)).cloned();
    let mut notes = Vec::new();
    // The closing azimuth: a closing observation at the end station, or a
    // loop's return onto its start's backsight line.
    let mut chain: Vec<HorizKind> = courses.iter().map(|c| c.kind).collect();
    let mut closing_az = None;
    if let Some(k) = t.closing_obs() {
        let last = &t.setups[n - 1];
        if !end_is_last_setup {
            return Err(format!("The closing azimuth is read at the end station: make the closing point '{}' the last setup", t.close_point.clone().unwrap_or_else(|| last.station.clone())));
        }
        let o = &last.observations[k];
        let az_bs = norm(courses.last().expect("one at least").az_raw + PI);
        let computed = forward(o, last, az_bs);
        let known = match t.close_reference.as_ref().expect("has an obs") {
            Reference::Point { name } => {
                let c = t.control(name).expect("checked");
                let e = end.as_ref().ok_or_else(|| format!("The closing azimuth to '{name}' needs the end station '{}' to be a control point", last.station))?;
                azimuth(e.n, e.e, c.n, c.e)
            }
            Reference::Azimuth { az, .. } => norm(*az),
        };
        chain.push(o.horiz_kind);
        closing_az = Some((computed, known));
    } else if t.close_reference.is_some() {
        notes.push(format!("The closing reference '{}' is not observed at the last setup: no angular check", t.close_reference.as_ref().map(|r| r.name().to_owned()).unwrap_or_default()));
    } else if t.is_loop() {
        if let Some(Reference::Azimuth { az, .. }) = &t.backsight {
            closing_az = Some((courses.last().expect("one").az_raw, norm(az + PI)));
        }
    }
    let mut angular = None;
    let mut angles = 0;
    let mut balanced = false;
    if let Some((computed, known)) = closing_az {
        let reset = chain.iter().rposition(|k| *k == HorizKind::Azimuth);
        let from = reset.map_or(0, |r| r + 1);
        angles = chain.len() - from;
        if angles == 0 {
            notes.push("The closing azimuth is read as an azimuth: no angles to balance".into());
        } else {
            let w = norm_pm(computed - known);
            angular = Some(w);
            if balance {
                balanced = true;
                let per = -w / angles as f64;
                for (j, c) in courses.iter_mut().enumerate().skip(from) {
                    c.correction = per * (j - from + 1) as f64;
                    c.az = norm(c.az_raw + c.correction);
                }
            }
        }
    }
    Ok(Reduced { courses, start, end, ref_az, closing_az, angular, angles, balanced, notes })
}
