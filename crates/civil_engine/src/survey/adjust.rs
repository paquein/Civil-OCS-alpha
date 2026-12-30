// SPDX-License-Identifier: GPL-3.0-or-later
//! Traverse adjustment: latitudes and departures of the reduced courses,
//! the linear misclosure and precision, and the corrections by
//!
//! - **Compass (Bowditch)**: c_lat = −f_N·D/ΣD, c_dep = −f_E·D/ΣD.
//! - **Transit**: c_lat = −f_N·|lat|/Σ|lat|, c_dep = −f_E·|dep|/Σ|dep|.
//! - **Crandall**: the azimuths held, only the distances corrected, by
//!   least squares with weights 1/D: c_lat = (a·lat + b·dep)·lat/D,
//!   c_dep = (a·lat + b·dep)·dep/D, a and b from
//!   a·Σlat²/D + b·Σlat·dep/D = −f_N and a·Σlat·dep/D + b·Σdep²/D = −f_E.
//! - **Least squares** (2D, parametric): the unknown stations' N and E
//!   from the angles (or azimuths) and horizontal distances, weighted by
//!   1/σ² (σ_angle in seconds, σ_D = mm + ppm·D), solved by Gauss–Newton
//!   from the unadjusted coordinates; residuals v = adjusted − observed,
//!   the reference variance σ0² = Σw·v²/r and each station's standard
//!   deviations.
//!
//! with f_N = Σlat − (N_end − N_start) and f_E likewise; precision
//! 1 : ΣD / √(f_N² + f_E²). Elevations are adjusted in proportion to
//! distance: c_z = −f_Z·D/ΣD. The sideshots are then computed from the
//! adjusted setups, oriented on their adjusted backsights.

use super::angles::{norm, norm_pm, seconds};
use super::reduce::{self, angle_right, azimuth, reduce_obs, Reduced};
use super::*;
use std::collections::HashMap;

/// The adjustment method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Method {
    #[default]
    Compass,
    Transit,
    Crandall,
    Lsq,
}

impl Method {
    pub const ALL: [Method; 4] = [Method::Compass, Method::Transit, Method::Crandall, Method::Lsq];
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_uppercase().as_str() {
            "COMPASS" | "BOWDITCH" => Some(Self::Compass),
            "TRANSIT" => Some(Self::Transit),
            "CRANDALL" => Some(Self::Crandall),
            "LSQ" | "LEASTSQUARES" | "LS" => Some(Self::Lsq),
            _ => None,
        }
    }
    pub fn token(self) -> &'static str {
        match self {
            Self::Compass => "COMPASS",
            Self::Transit => "TRANSIT",
            Self::Crandall => "CRANDALL",
            Self::Lsq => "LSQ",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Compass => "Compass (Bowditch) rule",
            Self::Transit => "Transit rule",
            Self::Crandall => "Crandall rule",
            Self::Lsq => "Least squares",
        }
    }
}

/// One adjusted course.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CourseRow {
    pub from: String,
    pub to: String,
    pub kind: HorizKind,
    /// The angle as reduced (angle right, deflection or azimuth).
    pub angle: f64,
    /// Its angular balance.
    pub angle_correction: f64,
    /// The balanced azimuth and the horizontal distance.
    pub az: f64,
    pub hd: f64,
    pub lat: f64,
    pub dep: f64,
    pub c_lat: f64,
    pub c_dep: f64,
    pub adj_az: f64,
    pub adj_hd: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dz: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c_z: Option<f64>,
}

impl CourseRow {
    pub fn adj_lat(&self) -> f64 {
        self.lat + self.c_lat
    }
    pub fn adj_dep(&self) -> f64 {
        self.dep + self.c_dep
    }
}

/// One traverse station, adjusted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StationRow {
    pub name: String,
    pub n: f64,
    pub e: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z: Option<f64>,
    pub raw_n: f64,
    pub raw_e: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_z: Option<f64>,
    pub control: bool,
    /// Least squares standard deviations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sn: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub se: Option<f64>,
}

/// A sideshot computed from its adjusted setup.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SideshotRow {
    pub setup: String,
    pub target: String,
    #[serde(default)]
    pub desc: String,
    pub az: f64,
    pub hd: f64,
    pub n: f64,
    pub e: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z: Option<f64>,
}

/// A least squares residual.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResidualRow {
    /// `angle`, `azimuth` or `distance`.
    pub kind: String,
    /// `B: A→C` (angle at B from A to C) or `B→C`.
    pub text: String,
    /// Radians or metres.
    pub observed: f64,
    pub adjusted: f64,
    pub residual: f64,
    /// Its a priori standard deviation.
    pub sigma: f64,
}

/// An adjusted traverse, kept in its file.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Adjusted {
    pub method: Method,
    pub balanced: bool,
    pub date: String,
    /// Angular misclosure (radians) and the angles it is over.
    pub angular: Option<f64>,
    pub angles: usize,
    pub f_n: Option<f64>,
    pub f_e: Option<f64>,
    pub linear: Option<f64>,
    /// ΣD.
    pub length: f64,
    /// N in 1 : N (none when the closure is exact or not known).
    pub precision: Option<f64>,
    pub f_z: Option<f64>,
    pub courses: Vec<CourseRow>,
    pub stations: Vec<StationRow>,
    pub sideshots: Vec<SideshotRow>,
    pub residuals: Vec<ResidualRow>,
    pub sigma0: Option<f64>,
    pub redundancy: usize,
    pub iterations: usize,
    pub notes: Vec<String>,
}

impl Adjusted {
    pub fn station(&self, name: &str) -> Option<&StationRow> {
        self.stations.iter().find(|s| s.name.eq_ignore_ascii_case(name))
    }
    /// Precision as `1:N` text.
    pub fn precision_text(&self) -> String {
        match (self.precision, self.linear) {
            (Some(p), _) => format!("1:{:.0}", p),
            (None, Some(_)) => "exact".into(),
            (None, None) => "not closed".into(),
        }
    }
}

/// Adjust traverse `t` by `method`; `balance` spreads the angular
/// misclosure first.
pub fn adjust(t: &Traverse, method: Method, balance: bool) -> Result<Adjusted, String> {
    let r = reduce::reduce(t, balance)?;
    let mut out = Adjusted { method, balanced: r.balanced, date: crate::report::today(), angular: r.angular, angles: r.angles, notes: r.notes.clone(), ..Default::default() };
    let mut rows: Vec<CourseRow> = r
        .courses
        .iter()
        .map(|c| CourseRow {
            from: c.from.clone(),
            to: c.to.clone(),
            kind: c.kind,
            angle: c.angle,
            angle_correction: c.correction,
            az: c.az,
            hd: c.hd,
            lat: c.hd * c.az.cos(),
            dep: c.hd * c.az.sin(),
            c_lat: 0.0,
            c_dep: 0.0,
            adj_az: c.az,
            adj_hd: c.hd,
            dz: c.dz,
            c_z: None,
        })
        .collect();
    out.length = rows.iter().map(|c| c.hd).sum();
    // Unadjusted coordinates.
    let mut raw = vec![(r.start.n, r.start.e)];
    for c in &rows {
        let (n, e) = *raw.last().expect("start");
        raw.push((n + c.lat, e + c.dep));
    }
    if let Some(end) = &r.end {
        let (n, e) = *raw.last().expect("start");
        let (f_n, f_e) = (n - end.n, e - end.e);
        let f = f_n.hypot(f_e);
        out.f_n = Some(f_n);
        out.f_e = Some(f_e);
        out.linear = Some(f);
        out.precision = (f > 1e-9).then(|| out.length / f);
        match method {
            Method::Compass => {
                for c in &mut rows {
                    c.c_lat = -f_n * c.hd / out.length;
                    c.c_dep = -f_e * c.hd / out.length;
                }
            }
            Method::Transit => {
                let (sl, sd): (f64, f64) = (rows.iter().map(|c| c.lat.abs()).sum(), rows.iter().map(|c| c.dep.abs()).sum());
                for c in &mut rows {
                    c.c_lat = if sl > 1e-12 { -f_n * c.lat.abs() / sl } else { -f_n / rows_len(&raw) };
                    c.c_dep = if sd > 1e-12 { -f_e * c.dep.abs() / sd } else { -f_e / rows_len(&raw) };
                }
            }
            Method::Crandall => {
                let (mut a11, mut a12, mut a22) = (0.0, 0.0, 0.0);
                for c in &rows {
                    a11 += c.lat * c.lat / c.hd;
                    a12 += c.lat * c.dep / c.hd;
                    a22 += c.dep * c.dep / c.hd;
                }
                let det = a11 * a22 - a12 * a12;
                if det.abs() <= 1e-9 * (a11 * a22).abs().max(1e-12) {
                    out.notes.push("Crandall: the courses all run one way, so the distances alone cannot close it; Compass rule used".into());
                    for c in &mut rows {
                        c.c_lat = -f_n * c.hd / out.length;
                        c.c_dep = -f_e * c.hd / out.length;
                    }
                } else {
                    let a = (-f_n * a22 + f_e * a12) / det;
                    let b = (-f_e * a11 + f_n * a12) / det;
                    for c in &mut rows {
                        let k = (a * c.lat + b * c.dep) / c.hd;
                        c.c_lat = k * c.lat;
                        c.c_dep = k * c.dep;
                    }
                }
            }
            Method::Lsq => {}
        }
    } else {
        out.notes.push("Open traverse (no closing point): the coordinates are not adjusted".into());
    }
    // Adjusted coordinates.
    let mut adj: Vec<(f64, f64)> = vec![(r.start.n, r.start.e)];
    for c in &rows {
        let (n, e) = *adj.last().expect("start");
        adj.push((n + c.adj_lat(), e + c.adj_dep()));
    }
    let mut std: Vec<Option<(f64, f64)>> = vec![None; adj.len()];
    if method == Method::Lsq {
        let l = lsq(t, &r, &raw)?;
        adj = l.coords;
        std = l.std;
        out.residuals = l.residuals;
        out.sigma0 = l.sigma0;
        out.redundancy = l.redundancy;
        out.iterations = l.iterations;
        for (k, c) in rows.iter_mut().enumerate() {
            c.c_lat = (adj[k + 1].0 - adj[k].0) - c.lat;
            c.c_dep = (adj[k + 1].1 - adj[k].1) - c.dep;
        }
    }
    if let Some(end) = &r.end {
        // Exactly on the control (rounding).
        *adj.last_mut().expect("start") = (end.n, end.e);
    }
    for c in &mut rows {
        c.adj_hd = c.adj_lat().hypot(c.adj_dep());
        c.adj_az = norm(c.adj_dep().atan2(c.adj_lat()));
    }
    // Elevations, in proportion to distance.
    let zs = elevations(&r, &rows, &mut out);
    for (k, c) in rows.iter_mut().enumerate() {
        if let (Some(z), Some(dz)) = (zs.as_ref().map(|z| z.1[k + 1] - z.1[k]), c.dz) {
            c.c_z = Some(z - dz);
        }
    }
    let names: Vec<String> = std::iter::once(r.start.name.clone()).chain(rows.iter().map(|c| c.to.clone())).collect();
    for (k, name) in names.iter().enumerate() {
        let control = t.control(name);
        let (z, raw_z) = match &zs {
            Some((raw_z, z)) => (Some(z[k]), Some(raw_z[k])),
            None => (control.and_then(|c| c.z).filter(|_| k == 0), None),
        };
        out.stations.push(StationRow {
            name: name.clone(),
            n: adj[k].0,
            e: adj[k].1,
            z,
            raw_n: raw[k].0,
            raw_e: raw[k].1,
            raw_z,
            control: control.is_some(),
            sn: std[k].map(|s| s.0),
            se: std[k].map(|s| s.1),
        });
    }
    out.courses = rows;
    out.sideshots = sideshots(t, &r, &out);
    Ok(out)
}

fn rows_len(raw: &[(f64, f64)]) -> f64 {
    (raw.len().max(2) - 1) as f64
}

/// The (unadjusted, adjusted) elevations of the stations, or `None` with a
/// note when the start has no elevation or a course no height difference.
fn elevations(r: &Reduced, rows: &[CourseRow], out: &mut Adjusted) -> Option<(Vec<f64>, Vec<f64>)> {
    let z0 = r.start.z?;
    if rows.iter().any(|c| c.dz.is_none()) {
        out.notes.push("Elevations not carried: a course has no vertical angle".into());
        return None;
    }
    let mut raw = vec![z0];
    for c in rows {
        raw.push(raw.last().expect("start") + c.dz.expect("checked"));
    }
    let mut adj = raw.clone();
    if let Some(ze) = r.end.as_ref().and_then(|e| e.z) {
        let f_z = raw.last().expect("start") - ze;
        out.f_z = Some(f_z);
        let mut along = 0.0;
        for (k, c) in rows.iter().enumerate() {
            along += c.hd;
            adj[k + 1] = raw[k + 1] - f_z * along / out.length;
        }
    }
    Some((raw, adj))
}

/// The sideshots of every setup, from the adjusted coordinates.
fn sideshots(t: &Traverse, r: &Reduced, a: &Adjusted) -> Vec<SideshotRow> {
    let mut out = Vec::new();
    let n = t.setups.len();
    for (i, s) in t.setups.iter().enumerate() {
        let Some(st) = a.station(&s.station) else { continue };
        let leg = r.courses.iter().find(|c| c.setup == i).map(|c| c.obs);
        let close = (i + 1 == n).then(|| t.closing_obs()).flatten();
        // The backsight's direction from the adjusted coordinates.
        let az_bs = if i == 0 {
            match t.backsight.as_ref() {
                Some(Reference::Point { name }) => t.control(name).map(|c| azimuth(st.n, st.e, c.n, c.e)),
                Some(Reference::Azimuth { az, name }) => Some(match a.station(name).filter(|b| !b.name.eq_ignore_ascii_case(&st.name)) {
                    Some(b) if t.is_loop() => azimuth(st.n, st.e, b.n, b.e),
                    _ => norm(*az),
                }),
                None => None,
            }
        } else {
            a.station(&t.setups[i - 1].station).map(|b| azimuth(st.n, st.e, b.n, b.e))
        };
        let Some(az_bs) = az_bs else { continue };
        for (k, o) in s.observations.iter().enumerate() {
            // Not the course, the closing sight, the backsight or a check
            // shot to a station or control.
            let known = o.target.eq_ignore_ascii_case(&s.backsight) || t.control(&o.target).is_some() || a.station(&o.target).is_some();
            if Some(k) == leg || Some(k) == close || known {
                continue;
            }
            let (hd, dz) = reduce_obs(o, s.hi, &t.options);
            let Some(hd) = hd else { continue };
            let az = reduce::forward(o, s, az_bs);
            out.push(SideshotRow {
                setup: s.station.clone(),
                target: o.target.clone(),
                desc: o.desc.clone(),
                az,
                hd,
                n: st.n + hd * az.cos(),
                e: st.e + hd * az.sin(),
                z: st.z.zip(dz).map(|(z, d)| z + d),
            });
        }
    }
    out
}

// ── Least squares ───────────────────────────────────────────────────────

/// A direction from a station: to a point (fixed or unknown) or a fixed
/// azimuth.
#[derive(Debug, Clone)]
enum Dir {
    To(String),
    Fixed(f64),
}

#[derive(Debug, Clone)]
enum Obs {
    /// Angle at `at` from `back` to `fore`, clockwise.
    Angle { at: String, back: Dir, fore: String, value: f64 },
    Azimuth { from: String, to: String, value: f64 },
    Distance { from: String, to: String, value: f64 },
}

struct Lsq {
    coords: Vec<(f64, f64)>,
    std: Vec<Option<(f64, f64)>>,
    residuals: Vec<ResidualRow>,
    sigma0: Option<f64>,
    redundancy: usize,
    iterations: usize,
}

/// Solve the symmetric positive definite `a·x = b` (Cholesky); `None`
/// when singular.
pub(crate) fn cholesky_solve(a: &[Vec<f64>], b: &[f64]) -> Option<Vec<f64>> {
    let n = b.len();
    let mut l = vec![vec![0.0; n]; n];
    let scale = (0..n).map(|i| a[i][i].abs()).fold(0.0, f64::max).max(1e-300);
    for i in 0..n {
        for j in 0..=i {
            let mut s = a[i][j];
            for k in 0..j {
                s -= l[i][k] * l[j][k];
            }
            if i == j {
                if s <= 1e-12 * scale {
                    return None;
                }
                l[i][i] = s.sqrt();
            } else {
                l[i][j] = s / l[j][j];
            }
        }
    }
    let mut y = vec![0.0; n];
    for i in 0..n {
        let mut s = b[i];
        for k in 0..i {
            s -= l[i][k] * y[k];
        }
        y[i] = s / l[i][i];
    }
    let mut x = vec![0.0; n];
    for i in (0..n).rev() {
        let mut s = y[i];
        for k in i + 1..n {
            s -= l[k][i] * x[k];
        }
        x[i] = s / l[i][i];
    }
    Some(x)
}

fn lsq(t: &Traverse, r: &Reduced, x0: &[(f64, f64)]) -> Result<Lsq, String> {
    let names: Vec<String> = std::iter::once(r.start.name.clone()).chain(r.courses.iter().map(|c| c.to.clone())).collect();
    // Unknowns: the stations that are not controls (once each).
    let mut unknown: HashMap<String, usize> = HashMap::new();
    let mut guess: Vec<(f64, f64)> = Vec::new();
    for (k, nm) in names.iter().enumerate() {
        let key = nm.to_lowercase();
        if t.control(nm).is_none() && !unknown.contains_key(&key) {
            unknown.insert(key, guess.len());
            guess.push(x0[k]);
        }
    }
    let mut obs: Vec<Obs> = Vec::new();
    let in_net = |n: &str| names.iter().any(|x| x.eq_ignore_ascii_case(n));
    for c in &r.courses {
        let s = &t.setups[c.setup];
        let o = &s.observations[c.obs];
        match c.kind {
            HorizKind::Azimuth => obs.push(Obs::Azimuth { from: c.from.clone(), to: c.to.clone(), value: norm(o.horiz) }),
            _ => {
                let back = if c.setup == 0 {
                    match t.backsight.as_ref().expect("checked") {
                        Reference::Point { name } => Dir::To(name.clone()),
                        Reference::Azimuth { az, name } if !name.is_empty() && in_net(name) && !name.eq_ignore_ascii_case(&c.from) => {
                            // The given azimuth fixes the line's direction (the datum).
                            obs.push(Obs::Azimuth { from: c.from.clone(), to: name.clone(), value: norm(*az) });
                            Dir::To(name.clone())
                        }
                        Reference::Azimuth { az, .. } => Dir::Fixed(norm(*az)),
                    }
                } else {
                    Dir::To(t.setups[c.setup - 1].station.clone())
                };
                obs.push(Obs::Angle { at: c.from.clone(), back, fore: c.to.clone(), value: angle_right(o, s) });
            }
        }
        obs.push(Obs::Distance { from: c.from.clone(), to: c.to.clone(), value: c.hd });
    }
    if let (Some(k), Some(last)) = (t.closing_obs(), t.setups.last()) {
        let o = &last.observations[k];
        let prev = r.courses.last().expect("one").from.clone();
        let fore = match t.close_reference.as_ref().expect("has obs") {
            Reference::Point { name } => Some(Dir::To(name.clone())),
            Reference::Azimuth { az, .. } => Some(Dir::Fixed(norm(*az))),
        };
        match (o.horiz_kind, fore) {
            (HorizKind::Azimuth, _) => {}
            (_, Some(Dir::To(name))) => obs.push(Obs::Angle { at: last.station.clone(), back: Dir::To(prev), fore: name, value: angle_right(o, last) }),
            (_, Some(Dir::Fixed(az))) => {
                // An angle to a fixed azimuth reads the back line's azimuth.
                obs.push(Obs::Azimuth { from: last.station.clone(), to: prev, value: norm(az - angle_right(o, last)) });
            }
            (_, None) => {}
        }
    }
    let u = 2 * guess.len();
    let sa = seconds(t.options.sigma_angle.max(1e-3));
    let sd = |d: f64| (t.options.sigma_dist_mm / 1000.0 + t.options.sigma_dist_ppm * 1e-6 * d).max(1e-6);
    let mut x = guess.clone();
    let coord = |x: &[(f64, f64)], name: &str| -> (f64, f64, Option<usize>) {
        match unknown.get(&name.to_lowercase()) {
            Some(&i) => (x[i].0, x[i].1, Some(i)),
            None => {
                let c = t.control(name).expect("a control");
                (c.n, c.e, None)
            }
        }
    };
    // Value, the gradient rows (index, d/dN, d/dE) and sigma of each obs.
    let eval = |x: &[(f64, f64)], o: &Obs| -> (f64, Vec<(usize, f64)>, f64) {
        let dir = |from: &str, to: &str| -> (f64, Vec<(usize, f64)>, f64) {
            let (n0, e0, i0) = coord(x, from);
            let (n1, e1, i1) = coord(x, to);
            let (dn, de) = (n1 - n0, e1 - e0);
            let d2 = (dn * dn + de * de).max(1e-18);
            let mut g = Vec::new();
            if let Some(i) = i1 {
                g.push((2 * i, -de / d2));
                g.push((2 * i + 1, dn / d2));
            }
            if let Some(i) = i0 {
                g.push((2 * i, de / d2));
                g.push((2 * i + 1, -dn / d2));
            }
            (norm(de.atan2(dn)), g, d2.sqrt())
        };
        match o {
            Obs::Angle { at, back, fore, .. } => {
                let (af, gf, _) = dir(at, fore);
                let (ab, gb) = match back {
                    Dir::To(b) => {
                        let (a, g, _) = dir(at, b);
                        (a, g)
                    }
                    Dir::Fixed(a) => (*a, Vec::new()),
                };
                let mut g = gf;
                g.extend(gb.into_iter().map(|(i, v)| (i, -v)));
                (norm(af - ab), g, sa)
            }
            Obs::Azimuth { from, to, .. } => {
                let (a, g, _) = dir(from, to);
                (a, g, sa)
            }
            Obs::Distance { from, to, .. } => {
                let (n0, e0, i0) = coord(x, from);
                let (n1, e1, i1) = coord(x, to);
                let (dn, de) = (n1 - n0, e1 - e0);
                let d = dn.hypot(de).max(1e-12);
                let mut g = Vec::new();
                if let Some(i) = i1 {
                    g.push((2 * i, dn / d));
                    g.push((2 * i + 1, de / d));
                }
                if let Some(i) = i0 {
                    g.push((2 * i, -dn / d));
                    g.push((2 * i + 1, -de / d));
                }
                (d, g, sd(d))
            }
        }
    };
    let observed = |o: &Obs| match o {
        Obs::Angle { value, .. } | Obs::Azimuth { value, .. } | Obs::Distance { value, .. } => *value,
    };
    let is_dir = |o: &Obs| !matches!(o, Obs::Distance { .. });
    let misfit = |o: &Obs, v: f64| if is_dir(o) { norm_pm(observed(o) - v) } else { observed(o) - v };
    let mut iterations = 0;
    let mut qxx: Option<Vec<Vec<f64>>> = None;
    if u > 0 {
        for it in 0..25 {
            iterations = it + 1;
            let mut nm = vec![vec![0.0; u]; u];
            let mut b = vec![0.0; u];
            for o in &obs {
                let (v, g, s) = eval(&x, o);
                let w = 1.0 / (s * s);
                let l = misfit(o, v);
                for &(i, gi) in &g {
                    b[i] += w * gi * l;
                    for &(j, gj) in &g {
                        nm[i][j] += w * gi * gj;
                    }
                }
            }
            let dx = cholesky_solve(&nm, &b).ok_or("Least squares: the network does not fix every station (each needs a distance and an angle or azimuth)")?;
            for (k, p) in x.iter_mut().enumerate() {
                p.0 += dx[2 * k];
                p.1 += dx[2 * k + 1];
            }
            let big = dx.iter().fold(0.0_f64, |m, v| m.max(v.abs()));
            if big < 1e-9 {
                // The cofactors at the solution.
                let mut q = vec![vec![0.0; u]; u];
                for (j, col) in (0..u).map(|j| (j, (0..u).map(|i| if i == j { 1.0 } else { 0.0 }).collect::<Vec<_>>())) {
                    if let Some(sol) = cholesky_solve(&nm, &col) {
                        for i in 0..u {
                            q[i][j] = sol[i];
                        }
                    }
                }
                qxx = Some(q);
                break;
            }
            if !x.iter().all(|p| p.0.is_finite() && p.1.is_finite()) {
                return Err("Least squares did not converge (the observations disagree too much)".into());
            }
        }
        if qxx.is_none() {
            return Err("Least squares did not converge in 25 iterations".into());
        }
    }
    let redundancy = obs.len().saturating_sub(u);
    let mut residuals = Vec::new();
    let mut vpv = 0.0;
    let text_of = |o: &Obs| match o {
        Obs::Angle { at, back, fore, .. } => format!("{at}: {}→{fore}", match back {
            Dir::To(b) => b.clone(),
            Dir::Fixed(a) => format!("az {}", crate::format::format_dms(a.to_degrees())),
        }),
        Obs::Azimuth { from, to, .. } | Obs::Distance { from, to, .. } => format!("{from}→{to}"),
    };
    for o in &obs {
        let (v, _, s) = eval(&x, o);
        let res = -misfit(o, v);
        vpv += res * res / (s * s);
        residuals.push(ResidualRow {
            kind: match o {
                Obs::Angle { .. } => "angle",
                Obs::Azimuth { .. } => "azimuth",
                Obs::Distance { .. } => "distance",
            }
            .into(),
            text: text_of(o),
            observed: observed(o),
            adjusted: v,
            residual: res,
            sigma: s,
        });
    }
    let sigma0 = (redundancy > 0).then(|| (vpv / redundancy as f64).sqrt());
    let var = sigma0.map_or(1.0, |s| s * s);
    let coords: Vec<(f64, f64)> = names.iter().map(|nm| {
        let (n, e, _) = coord(&x, nm);
        (n, e)
    }).collect();
    let std = names
        .iter()
        .map(|nm| {
            let i = *unknown.get(&nm.to_lowercase())?;
            let q = qxx.as_ref()?;
            Some(((var * q[2 * i][2 * i]).max(0.0).sqrt(), (var * q[2 * i + 1][2 * i + 1]).max(0.0).sqrt()))
        })
        .collect();
    Ok(Lsq { coords, std, residuals, sigma0, redundancy, iterations })
}
