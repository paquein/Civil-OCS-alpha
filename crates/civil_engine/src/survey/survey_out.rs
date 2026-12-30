// SPDX-License-Identifier: GPL-3.0-or-later
//! Traverse reports (RD_TRAVREPORT): the raw observations, the reduced
//! courses, the adjustment table with the misclosures and precision, the
//! adjusted stations, the least squares residuals and the sideshots.

use super::adjust::{Adjusted, Method};
use super::angles::{format_angle, format_bearing, format_small};
use super::reduce::{reduce_obs, Reduced};
use super::*;
use crate::report::{Cell, ColKind, Report};

fn base(title: &str, project: &str, t: &Traverse) -> Report {
    Report::new(title).header("Project", project).header("Traverse", t.name.clone()).header("Date", crate::report::today())
}

fn opt(v: Option<f64>) -> Cell {
    v.into()
}

/// What an observation is in the traverse: `course`, `closing` or
/// `sideshot`.
pub fn role(t: &Traverse, setup: usize, obs: usize) -> &'static str {
    if t.leg(setup) == Some(obs) && !(setup + 1 == t.setups.len() && t.close_point.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(&t.setups[setup].station))) {
        "course"
    } else if setup + 1 == t.setups.len() && t.closing_obs() == Some(obs) {
        "closing"
    } else {
        "sideshot"
    }
}

/// Every observation as read.
pub fn observations(project: &str, t: &Traverse) -> Report {
    let u = t.options.unit;
    let mut r = base("Traverse Observations", project, t)
        .col("Setup", ColKind::Text)
        .col("Backsight", ColKind::Text)
        .col("HI", ColKind::metres())
        .col("Target", ColKind::Text)
        .col("Role", ColKind::Text)
        .col("Horizontal", ColKind::Text)
        .col("Reading", ColKind::Text)
        .col("Vertical", ColKind::Text)
        .col("Distance", ColKind::metres())
        .col("Distance kind", ColKind::Text)
        .col("HT", ColKind::metres())
        .col("HD", ColKind::metres())
        .col("ΔZ", ColKind::metres())
        .col("Description", ColKind::Text);
    for (i, s) in t.setups.iter().enumerate() {
        for (k, o) in s.observations.iter().enumerate() {
            let (hd, dz) = reduce_obs(o, s.hi, &t.options);
            let vert = o.vert.map(|v| format!("{} {}", if o.vert_kind == VertKind::Zenith { "ZA" } else { "VA" }, format_angle(v, u))).unwrap_or_default();
            r.row(vec![
                s.station.clone().into(),
                s.backsight.clone().into(),
                s.hi.into(),
                o.target.clone().into(),
                role(t, i, k).into(),
                o.horiz_kind.label().into(),
                format_angle(o.horiz, u).into(),
                vert.into(),
                opt(o.dist),
                (if o.dist.is_none() { "" } else if o.dist_kind == DistKind::Slope { "slope" } else { "horizontal" }).into(),
                o.ht.into(),
                opt(hd),
                opt(dz),
                o.desc.clone().into(),
            ]);
        }
        if s.bs_reading != 0.0 {
            r.note(format!("{}: backsight reading {} taken off its angles.", s.station, format_angle(s.bs_reading, u)));
        }
    }
    if t.options.curvature {
        r.note(format!("ΔZ includes curvature and refraction (k = {}).", t.options.k));
    }
    r
}

/// The reduced courses: angle, its balance, azimuth, distance and ΔZ.
pub fn courses(project: &str, t: &Traverse, red: &Reduced) -> Report {
    let u = t.options.unit;
    let mut r = base("Traverse Reduced Courses", project, t)
        .col("From", ColKind::Text)
        .col("To", ColKind::Text)
        .col("Kind", ColKind::Text)
        .col("Angle", ColKind::Text)
        .col("Correction", ColKind::Text)
        .col("Azimuth", ColKind::Text)
        .col("Bearing", ColKind::Text)
        .col_total("Horizontal distance", ColKind::metres())
        .col("ΔZ", ColKind::metres());
    for c in &red.courses {
        r.row(vec![
            c.from.clone().into(),
            c.to.clone().into(),
            c.kind.label().into(),
            format_angle(c.angle, u).into(),
            format_small(c.correction, u).into(),
            format_angle(c.az, u).into(),
            format_bearing(c.az, u).into(),
            c.hd.into(),
            opt(c.dz),
        ]);
    }
    misclosure_notes(&mut r, t, red.angular, red.angles, red.balanced, red.closing_az);
    r
}

fn misclosure_notes(r: &mut Report, t: &Traverse, angular: Option<f64>, angles: usize, balanced: bool, closing: Option<(f64, f64)>) {
    let u = t.options.unit;
    match angular {
        Some(w) => r.note(format!(
            "Angular misclosure {} over {}{}{}.",
            format_small(w, u),
            crate::format::plural(angles, "angle"),
            closing.map(|(c, k)| format!(" (closing azimuth computed {}, known {})", format_angle(c, u), format_angle(k, u))).unwrap_or_default(),
            if balanced { format!("; balanced {} per angle", format_small(-w / angles as f64, u)) } else { "; not balanced".into() }
        )),
        None => r.note("No closing azimuth: the angles are not checked."),
    }
}

/// The adjustment table: per course its bearing, distance, latitude and
/// departure, their corrections, the adjusted values and the adjusted
/// coordinates of the station it ends on.
pub fn adjustment(project: &str, t: &Traverse, a: &Adjusted) -> Report {
    let u = t.options.unit;
    let mut r = base("Traverse Adjustment", project, t)
        .header("Method", a.method.label())
        .header("Angular misclosure", a.angular.map_or("none".into(), |w| format!("{} over {}{}", format_small(w, u), crate::format::plural(a.angles, "angle"), if a.balanced { ", balanced" } else { ", not balanced" })))
        .header("Linear misclosure", a.linear.map_or("not closed".into(), |f| format!("{f:.4} m (N {:+.4}, E {:+.4})", a.f_n.unwrap_or(0.0), a.f_e.unwrap_or(0.0))))
        .header("Length", format!("{:.3} m", a.length))
        .header("Precision", a.precision_text())
        .col("Course", ColKind::Text)
        .col("Bearing", ColKind::Text)
        .col_total("Distance", ColKind::metres())
        .col("Latitude", ColKind::num(4, "m"))
        .col("Departure", ColKind::num(4, "m"))
        .col("Corr. latitude", ColKind::num(4, "m"))
        .col("Corr. departure", ColKind::num(4, "m"))
        .col("Adj. latitude", ColKind::num(4, "m"))
        .col("Adj. departure", ColKind::num(4, "m"))
        .col("Adj. bearing", ColKind::Text)
        .col("Adj. distance", ColKind::metres())
        .col("Station", ColKind::Text)
        .col("Northing", ColKind::metres())
        .col("Easting", ColKind::metres())
        .col("Elevation", ColKind::metres());
    if let Some(fz) = a.f_z {
        r = r.header("Elevation misclosure", format!("{fz:+.4} m"));
    }
    if let Some(s) = a.stations.first() {
        r.row(vec![Cell::Empty, Cell::Empty, Cell::Empty, Cell::Empty, Cell::Empty, Cell::Empty, Cell::Empty, Cell::Empty, Cell::Empty, Cell::Empty, Cell::Empty, s.name.clone().into(), s.n.into(), s.e.into(), opt(s.z)]);
    }
    for (k, c) in a.courses.iter().enumerate() {
        let s = &a.stations[k + 1];
        r.row(vec![
            format!("{}–{}", c.from, c.to).into(),
            format_bearing(c.az, u).into(),
            c.hd.into(),
            c.lat.into(),
            c.dep.into(),
            c.c_lat.into(),
            c.c_dep.into(),
            c.adj_lat().into(),
            c.adj_dep().into(),
            format_bearing(c.adj_az, u).into(),
            c.adj_hd.into(),
            s.name.clone().into(),
            s.n.into(),
            s.e.into(),
            opt(s.z),
        ]);
    }
    if let Some(s0) = a.sigma0 {
        r.note(format!("Least squares: reference standard deviation σ0 = {s0:.3} with {} of freedom, {}.", crate::format::plural(a.redundancy, "degree"), crate::format::plural(a.iterations, "iteration")));
    } else if a.method == Method::Lsq {
        r.note(format!("Least squares: no redundancy ({} iteration(s)).", a.iterations));
    }
    for n in &a.notes {
        r.note(n.clone());
    }
    r
}

/// The adjusted stations, with the unadjusted coordinates and, for least
/// squares, the standard deviations.
pub fn stations(project: &str, t: &Traverse, a: &Adjusted) -> Report {
    let mut r = base("Traverse Adjusted Stations", project, t)
        .header("Method", a.method.label())
        .col("Station", ColKind::Text)
        .col("Control", ColKind::Text)
        .col("Northing", ColKind::metres())
        .col("Easting", ColKind::metres())
        .col("Elevation", ColKind::metres())
        .col("Unadj. northing", ColKind::metres())
        .col("Unadj. easting", ColKind::metres())
        .col("Unadj. elevation", ColKind::metres())
        .col("σN", ColKind::num(4, "m"))
        .col("σE", ColKind::num(4, "m"));
    for s in &a.stations {
        r.row(vec![s.name.clone().into(), (if s.control { "yes" } else { "" }).into(), s.n.into(), s.e.into(), opt(s.z), s.raw_n.into(), s.raw_e.into(), opt(s.raw_z), opt(s.sn), opt(s.se)]);
    }
    r
}

/// The least squares residuals (adjusted − observed).
pub fn residuals(project: &str, t: &Traverse, a: &Adjusted) -> Report {
    let u = t.options.unit;
    let mut r = base("Traverse Least Squares Residuals", project, t)
        .header("σ0", a.sigma0.map_or("—".into(), |s| format!("{s:.3}")))
        .header("Degrees of freedom", a.redundancy.to_string())
        .col("Kind", ColKind::Text)
        .col("Observation", ColKind::Text)
        .col("Observed", ColKind::Text)
        .col("Adjusted", ColKind::Text)
        .col("Residual", ColKind::Text)
        .col("σ", ColKind::Text)
        .col("v/σ", ColKind::num(2, ""));
    for v in &a.residuals {
        let dist = v.kind == "distance";
        let f = |x: f64| if dist { format!("{x:.4}") } else { format_angle(x, u) };
        let g = |x: f64| if dist { format!("{x:.4} m") } else { format_small(x, u) };
        r.row(vec![v.kind.clone().into(), v.text.clone().into(), f(v.observed).into(), f(v.adjusted).into(), g(v.residual).into(), g(v.sigma).into(), (v.residual / v.sigma).into()]);
    }
    r
}

/// The sideshots from the adjusted setups.
pub fn sideshots(project: &str, t: &Traverse, a: &Adjusted) -> Report {
    let u = t.options.unit;
    let mut r = base("Traverse Sideshots", project, t)
        .col("Setup", ColKind::Text)
        .col("Point", ColKind::Text)
        .col("Description", ColKind::Text)
        .col("Bearing", ColKind::Text)
        .col("Distance", ColKind::metres())
        .col("Northing", ColKind::metres())
        .col("Easting", ColKind::metres())
        .col("Elevation", ColKind::metres());
    for s in &a.sideshots {
        r.row(vec![s.setup.clone().into(), s.target.clone().into(), s.desc.clone().into(), format_bearing(s.az, u).into(), s.hd.into(), s.n.into(), s.e.into(), opt(s.z)]);
    }
    if a.sideshots.is_empty() {
        r.note("The traverse has no sideshots.");
    }
    r
}
