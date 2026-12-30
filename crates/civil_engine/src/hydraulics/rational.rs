// SPDX-License-Identifier: GPL-3.0-or-later
//! Rational-method runoff for pipe networks (H5): catchments on inlet
//! structures, IDF curves, time of concentration, and the storm sewer
//! design table that sets each pipe's flow.
//!
//! Not from Road. Metric (the usual storm sewer design table, e.g. ASCE
//! MOP 77 / FHWA HEC-22 ch. 7 in SI):
//! - **Q = C·i·A / 360** (m³/s; i in mm/h, A in ha).
//! - **IDF** (`hydraulics/idf.json`): per return period, the Talbot /
//!   Sherman form i = a / (t + b)^c (mm/h, t in minutes). The curves are
//!   the user's own; [`IdfTable::example`] is an obviously labelled
//!   example, not data for any place.
//! - **Time of concentration** of a catchment: set by hand, or the inlet
//!   time plus Kirpich's travel time tc = 0.0195·L^0.77·S^−0.385 (minutes,
//!   L the flow path in m, S its slope m/m); just the inlet time when the
//!   flow path is not known.
//! - **Runoff C**: per catchment, or area weighted over its parts
//!   (C = Σ Cj·Aj / Σ Aj).
//! - **Downstream**: at each structure ΣA and ΣCA are its own plus those of
//!   every structure draining to it, and Tc is the largest of its own
//!   catchments' Tc and of (upstream Tc + travel time in the pipe from
//!   there); the pipe leaving it carries Q = ΣCA·i(Tc)/360 plus the direct
//!   inflows (base flow) above it. Travel time = length / velocity at
//!   normal depth for that Q (full-pipe velocity when surcharged).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::pipecalc::{design_velocity, q_full};
use super::pipenet::PipeNetwork;

/// One IDF curve: i = a / (t + b)^c (mm/h, t minutes).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdfCurve {
    /// Years.
    pub return_period: f64,
    pub a: f64,
    pub b: f64,
    pub c: f64,
}

impl IdfCurve {
    /// Intensity (mm/h) for duration `t` (minutes).
    pub fn intensity(&self, t: f64) -> f64 {
        self.a / (t.max(0.0) + self.b).powf(self.c)
    }
    pub fn check(&self) -> Result<(), String> {
        let ok = |v: f64| v.is_finite();
        if !(ok(self.return_period) && self.return_period > 0.0 && ok(self.a) && self.a > 0.0 && ok(self.b) && self.b >= 0.0 && ok(self.c) && self.c >= 0.0) {
            return Err("an IDF curve needs a return period and a above 0, b and c of 0 or more".into());
        }
        if self.b == 0.0 && self.c > 0.0 {
            return Err("with b = 0 the intensity is infinite at t = 0: give b above 0".into());
        }
        Ok(())
    }
    pub fn text(&self) -> String {
        format!("{} yr: i = {} / (t + {})^{}", self.return_period, self.a, self.b, self.c)
    }
}

/// The project's IDF table (`hydraulics/idf.json`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IdfTable {
    /// Where the curves come from (shown with every use).
    pub source: String,
    pub curves: Vec<IdfCurve>,
}

/// The note on the shipped example.
pub const EXAMPLE_SOURCE: &str = "EXAMPLE ONLY - made-up numbers, not data for any place. Replace with your local IDF curves (RD_IDF SET).";

impl IdfTable {
    /// An obviously labelled example (made-up numbers).
    pub fn example() -> Self {
        let c = |rp, a| IdfCurve { return_period: rp, a, b: 10.0, c: 0.8 };
        IdfTable { source: EXAMPLE_SOURCE.into(), curves: vec![c(2.0, 1000.0), c(5.0, 1300.0), c(10.0, 1500.0), c(25.0, 1750.0), c(50.0, 1950.0), c(100.0, 2150.0)] }
    }
    pub fn is_example(&self) -> bool {
        self.source.starts_with("EXAMPLE ONLY")
    }
    /// The curve for return period `rp` (years).
    pub fn curve(&self, rp: f64) -> Option<&IdfCurve> {
        self.curves.iter().find(|c| (c.return_period - rp).abs() < 1e-9)
    }
    /// Add or replace the curve of its return period, kept sorted.
    pub fn set(&mut self, c: IdfCurve) -> Result<(), String> {
        c.check()?;
        self.curves.retain(|x| (x.return_period - c.return_period).abs() > 1e-9);
        self.curves.push(c);
        self.curves.sort_by(|a, b| a.return_period.total_cmp(&b.return_period));
        Ok(())
    }
    pub fn check(&self) -> Result<(), String> {
        self.curves.iter().try_for_each(IdfCurve::check)
    }
}

pub fn idf_path(project: &Path) -> PathBuf {
    project.join("hydraulics").join("idf.json")
}

/// The project's IDF table; `None` when it has none.
pub fn load_idf(project: &Path) -> Result<Option<IdfTable>, String> {
    let path = idf_path(project);
    let Ok(text) = std::fs::read_to_string(&path) else { return Ok(None) };
    let t: IdfTable = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    t.check().map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Some(t))
}

pub fn save_idf(project: &Path, t: &IdfTable) -> Result<PathBuf, String> {
    t.check()?;
    let path = idf_path(project);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("Cannot create {}: {e}", d.display()))?;
    }
    let text = serde_json::to_string_pretty(t).map_err(|e| e.to_string())? + "\n";
    crate::project::write_atomic(&path, text).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    Ok(path)
}

/// Kirpich's time of concentration (minutes), L in m, S in m/m.
pub fn kirpich(l: f64, s: f64) -> f64 {
    if !(l > 0.0 && s > 0.0) {
        return 0.0;
    }
    0.0195 * l.powf(0.77) * s.powf(-0.385)
}

/// Q = C·i·A/360 (m³/s), i mm/h, A ha.
pub fn rational_q(c: f64, i: f64, a_ha: f64) -> f64 {
    c * i * a_ha / 360.0
}

/// One catchment draining to an inlet structure.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Catchment {
    pub name: String,
    /// The structure it drains to.
    pub structure: String,
    /// Area, ha.
    pub area: f64,
    /// Runoff coefficient (the composite when `parts` are given).
    pub c: f64,
    /// Composite parts: (C, area ha).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<[f64; 2]>,
    /// Tc set by hand (minutes): replaces inlet time + Kirpich.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tc: Option<f64>,
    /// Flow path length (m) and slope (m/m) for Kirpich.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow_length: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow_slope: Option<f64>,
    /// The plan outline (x = easting, y = northing), when it has one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub outline: Vec<[f64; 2]>,
    /// Where it came from (a polyline handle, a drop point, typed).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
}

impl Catchment {
    /// Composite C over `parts`: Σ C·A / Σ A.
    pub fn composite(parts: &[[f64; 2]]) -> Option<f64> {
        let a: f64 = parts.iter().map(|p| p[1]).sum();
        (a > 0.0).then(|| parts.iter().map(|p| p[0] * p[1]).sum::<f64>() / a)
    }
    /// Tc (minutes) with inlet time `inlet`.
    pub fn time(&self, inlet: f64) -> f64 {
        if let Some(t) = self.tc {
            return t;
        }
        match (self.flow_length, self.flow_slope) {
            (Some(l), Some(s)) => inlet + kirpich(l, s),
            _ => inlet,
        }
    }
    pub fn check(&self) -> Result<(), String> {
        if !(self.area.is_finite() && self.area > 0.0) {
            return Err(format!("catchment '{}': the area must be above 0", self.name));
        }
        if !(self.c.is_finite() && self.c > 0.0 && self.c <= 1.0) {
            return Err(format!("catchment '{}': C must be over 0 and at most 1", self.name));
        }
        if self.tc.is_some_and(|t| !(t.is_finite() && t >= 0.0)) || self.flow_length.is_some_and(|l| !(l.is_finite() && l > 0.0)) || self.flow_slope.is_some_and(|s| !(s.is_finite() && s > 0.0)) {
            return Err(format!("catchment '{}': Tc 0 or more, flow length and slope above 0", self.name));
        }
        Ok(())
    }
}

/// Plan area (m²) of a closed outline.
pub fn outline_area(pts: &[[f64; 2]]) -> f64 {
    let n = pts.len();
    if n < 3 {
        return 0.0;
    }
    (0..n).map(|i| pts[i][0] * pts[(i + 1) % n][1] - pts[(i + 1) % n][0] * pts[i][1]).sum::<f64>().abs() / 2.0
}

/// The network's rational-method setup (`RD_PIPEFLOW RATIONAL`): the
/// return period and its IDF curve (copied from `idf.json` when set),
/// and the inlet time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RationalSetup {
    pub curve: IdfCurve,
    /// Minutes.
    pub inlet_time: f64,
    /// The IDF table's source note.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
}

/// The default inlet time (minutes).
pub const INLET_TIME: f64 = 5.0;

/// One line of the storm sewer design table: a pipe and its upstream
/// structure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StormRow {
    pub structure: String,
    pub pipe: String,
    /// The structure's own catchments: area (ha), composite C, C·A.
    pub area: f64,
    pub c: f64,
    pub ca: f64,
    /// Accumulated area and C·A at the structure.
    pub sum_area: f64,
    pub sum_ca: f64,
    /// Minutes.
    pub tc: f64,
    /// mm/h.
    pub intensity: f64,
    /// Direct inflows above (base flow), m³/s.
    pub base: f64,
    pub q: f64,
    pub size: String,
    pub rise: f64,
    pub length: f64,
    pub slope: f64,
    pub capacity: f64,
    pub velocity: f64,
    /// Minutes.
    pub travel: f64,
}

/// The storm sewer design table of `net` (pipes in flow order). Needs the
/// network's rational setup.
pub fn storm_table(net: &PipeNetwork) -> Result<Vec<StormRow>, String> {
    let setup = net.rational.as_ref().ok_or("the network has no rational-method setup (RD_PIPEFLOW <network> RATIONAL RP=<years>)")?;
    let order = net.order()?;
    let ns = net.structures.len();
    let mut own_a = vec![0.0; ns];
    let mut own_ca = vec![0.0; ns];
    let mut own_tc: Vec<Option<f64>> = vec![None; ns];
    for c in &net.catchments {
        let s = net.struct_index(&c.structure).ok_or_else(|| format!("catchment '{}' drains to {}, which the network does not have", c.name, c.structure))?;
        own_a[s] += c.area;
        own_ca[s] += c.c * c.area;
        let t = c.time(setup.inlet_time);
        own_tc[s] = Some(own_tc[s].map_or(t, |x: f64| x.max(t)));
    }
    let mut acc_a = own_a.clone();
    let mut acc_ca = own_ca.clone();
    let mut acc_tc = own_tc.clone();
    let mut base: Vec<f64> = net.structures.iter().map(|s| s.inflow).collect();
    let mut rows = Vec::with_capacity(order.len());
    for i in order {
        let (a, b) = net.ends(i).ok_or("a pipe names a missing structure")?;
        let p = &net.pipes[i];
        let tc = acc_tc[a].unwrap_or(0.0);
        let inten = if acc_ca[a] > 0.0 { setup.curve.intensity(tc) } else { 0.0 };
        let q = rational_q(1.0, inten, acc_ca[a]) + base[a];
        let s = net.slope(i);
        let len = net.length(i);
        let v = design_velocity(&p.shape, p.n, s, q);
        let travel = if v > 0.0 { len / v / 60.0 } else { 0.0 };
        let c = if own_a[a] > 0.0 { own_ca[a] / own_a[a] } else { 0.0 };
        rows.push(StormRow {
            structure: net.structures[a].id.clone(),
            pipe: p.id.clone(),
            area: own_a[a],
            c,
            ca: own_ca[a],
            sum_area: acc_a[a],
            sum_ca: acc_ca[a],
            tc,
            intensity: inten,
            base: base[a],
            q,
            size: p.shape.label(),
            rise: p.shape.rise(),
            length: len,
            slope: s,
            capacity: q_full(&p.shape, p.n, s),
            velocity: v,
            travel,
        });
        // Down to the next structure.
        acc_a[b] += acc_a[a];
        acc_ca[b] += acc_ca[a];
        base[b] += base[a];
        if acc_ca[a] > 0.0 || acc_tc[a].is_some() {
            let t = tc + travel;
            acc_tc[b] = Some(acc_tc[b].map_or(t, |x| x.max(t)));
        }
    }
    Ok(rows)
}
