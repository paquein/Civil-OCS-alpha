// SPDX-License-Identifier: GPL-3.0-or-later
//! Sanitary sewer flows and rules (U1).
//!
//! Loads sit on the structures (population, units) or come from the
//! catchments (`RD_PIPECATCH`) at a population density. Down the tree each
//! pipe carries everything above its upstream structure:
//!
//! - average flow Qavg = P·q·R / 86 400 + U·qu / 86 400 (l/s), P the
//!   population (structures' plus density × catchment area), q the per
//!   capita flow (l/person/day), R the return factor (the share of the
//!   water used that reaches the sewer), U the units and qu the unit flow
//!   (l/unit/day; its R is taken as already applied);
//! - peaking factor M of the equivalent population Pe = P + U·qu/q
//!   (thousands): **Harmon** M = 1 + 14 / (4 + √Pe), **Babbitt**
//!   M = 5 / Pe^0.2 (Metcalf & Eddy, *Wastewater Engineering*; Ten States
//!   Standards §33.2 accepts Harmon), or a fixed factor; capped at
//!   `peak_max` when set (small populations give large factors: Babbitt is
//!   5.0 at 1 000 people and 7.9 at 100);
//! - Qpeak = M·Qavg; minimum flow Qmin = `min_factor`·Qavg (reported);
//! - infiltration per length (l/s/km of pipe above and in the pipe) and
//!   per area (l/s/ha of catchment), and illicit inflow per area (l/s/ha)
//!   and as a share of Qpeak;
//! - Qdesign = Qpeak + infiltration + inflow + direct inflows (the
//!   structures' Q, m³/s), at least `min_design` (l/s).
//!
//! The rules ([`sanitary_rules`]): least slope by diameter (Ten States
//! Standards 2014 §33.41, metric: an editable table), self-cleansing
//! velocity 0.6 m/s at the design flow, at most 5 m/s, normal depth at most
//! 0.75·D, least diameter 200 mm, outlet matching the inlets' crowns
//! (`DROP=0.8D` matches the 0.8·D levels instead). DESIGN takes the
//! smallest size within d/D, then steepens a pipe that is too slow until
//! it reaches the self-cleansing velocity (upsizing would slow it).
//!
//! Not from Road.

use serde::{Deserialize, Serialize};

use super::pipecalc::{design_velocity, normal_depth};
use super::pipenet::{DropRule, PipeNetwork, Rules};

/// How the peaking factor is found.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "camelCase")]
pub enum Peaking {
    Harmon,
    Babbitt,
    Fixed { factor: f64 },
}

impl Peaking {
    /// `HARMON`, `BABBITT` or a factor.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "harmon" => Some(Peaking::Harmon),
            "babbitt" | "babbit" => Some(Peaking::Babbitt),
            v => v.parse::<f64>().ok().filter(|f| f.is_finite() && *f >= 1.0).map(|factor| Peaking::Fixed { factor }),
        }
    }
    pub fn label(self) -> String {
        match self {
            Peaking::Harmon => "Harmon".into(),
            Peaking::Babbitt => "Babbitt".into(),
            Peaking::Fixed { factor } => format!("fixed {factor}"),
        }
    }
    /// The factor for an equivalent population of `people` (0 people: 1).
    pub fn factor(self, people: f64) -> f64 {
        let p = people / 1000.0;
        match self {
            Peaking::Fixed { factor } => factor,
            _ if p <= 0.0 => 1.0,
            Peaking::Harmon => harmon(p),
            Peaking::Babbitt => babbitt(p),
        }
    }
}

/// Harmon's peaking factor, `p` in thousands: 1 + 14 / (4 + √p).
pub fn harmon(p: f64) -> f64 {
    1.0 + 14.0 / (4.0 + p.max(0.0).sqrt())
}

/// Babbitt's peaking factor, `p` in thousands: 5 / p^0.2.
pub fn babbitt(p: f64) -> f64 {
    5.0 / p.powf(0.2)
}

fn one() -> f64 {
    1.0
}

/// A sanitary network's flow setup (`RD_PIPEFLOW <network> SANITARY`).
/// The defaults are typical values to edit: 200 l/person/day, return 0.8,
/// Harmon, minimum flow factor 0.5, no infiltration or inflow, least
/// design flow 1.5 l/s.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SanitarySetup {
    /// Per capita water use, l/person/day.
    pub lpcd: f64,
    /// The share of it reaching the sewer.
    #[serde(default = "one")]
    pub return_factor: f64,
    pub peaking: Peaking,
    /// The largest peaking factor (`None`: no cap).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peak_max: Option<f64>,
    /// Qmin / Qavg.
    pub min_factor: f64,
    /// Infiltration, l/s per km of pipe.
    pub infil_km: f64,
    /// Infiltration, l/s per ha of catchment.
    pub infil_ha: f64,
    /// Illicit inflow, l/s per ha of catchment.
    pub illicit_ha: f64,
    /// Illicit inflow as a share of Qpeak (0.1 = 10 %).
    pub illicit_share: f64,
    /// People per ha of the catchments (0: catchments add no people).
    pub density: f64,
    /// Wastewater per unit, l/unit/day.
    pub unit_flow: f64,
    /// The least design flow, l/s.
    pub min_design: f64,
}

impl Default for SanitarySetup {
    fn default() -> Self {
        SanitarySetup {
            lpcd: 200.0,
            return_factor: 0.8,
            peaking: Peaking::Harmon,
            peak_max: None,
            min_factor: 0.5,
            infil_km: 0.0,
            infil_ha: 0.0,
            illicit_ha: 0.0,
            illicit_share: 0.0,
            density: 0.0,
            unit_flow: 0.0,
            min_design: 1.5,
        }
    }
}

impl SanitarySetup {
    pub fn check(&self) -> Result<(), String> {
        let ok = |x: f64| x.is_finite() && x >= 0.0;
        if !(self.lpcd.is_finite() && self.lpcd > 0.0) {
            return Err("the per capita flow (LPCD=) must be above 0".into());
        }
        if !(ok(self.return_factor) && self.return_factor <= 1.0) {
            return Err("the return factor (RETURN=) is 0 to 1".into());
        }
        if ![self.min_factor, self.infil_km, self.infil_ha, self.illicit_ha, self.illicit_share, self.density, self.unit_flow, self.min_design].into_iter().all(ok) {
            return Err("sanitary flow values must be 0 or more".into());
        }
        if let Peaking::Fixed { factor } = self.peaking {
            if !(factor.is_finite() && factor >= 1.0) {
                return Err("a fixed peaking factor is 1 or more".into());
            }
        }
        if self.peak_max.is_some_and(|m| !(m.is_finite() && m >= 1.0)) {
            return Err("PEAKMAX= is 1 or more".into());
        }
        Ok(())
    }

    /// One line of what it is.
    pub fn text(&self) -> String {
        let mut s = format!("{} l/person/day × return {}, peaking {}", self.lpcd, self.return_factor, self.peaking.label());
        if let Some(m) = self.peak_max {
            s.push_str(&format!(" (at most {m})"));
        }
        s.push_str(&format!(", Qmin {}·Qavg", self.min_factor));
        if self.infil_km > 0.0 {
            s.push_str(&format!(", infiltration {} l/s/km", self.infil_km));
        }
        if self.infil_ha > 0.0 {
            s.push_str(&format!(", infiltration {} l/s/ha", self.infil_ha));
        }
        if self.illicit_ha > 0.0 {
            s.push_str(&format!(", illicit inflow {} l/s/ha", self.illicit_ha));
        }
        if self.illicit_share > 0.0 {
            s.push_str(&format!(", illicit inflow {}% of Qpeak", self.illicit_share * 100.0));
        }
        if self.density > 0.0 {
            s.push_str(&format!(", {} people/ha on the catchments", self.density));
        }
        if self.unit_flow > 0.0 {
            s.push_str(&format!(", {} l/unit/day", self.unit_flow));
        }
        s.push_str(&format!(", least design flow {} l/s", self.min_design));
        s
    }

    /// The peaking factor for `people`, capped.
    pub fn peak(&self, people: f64) -> f64 {
        let m = self.peaking.factor(people);
        self.peak_max.map_or(m, |c| m.min(c))
    }
}

/// Ten States Standards (2014) §33.41 least slopes, metric (m, m/m).
pub const TEN_STATES_SLOPES: [[f64; 2]; 11] = [
    [0.200, 0.0040],
    [0.250, 0.0028],
    [0.300, 0.0022],
    [0.375, 0.0015],
    [0.450, 0.0012],
    [0.525, 0.0010],
    [0.600, 0.0008],
    [0.675, 0.00067],
    [0.750, 0.00058],
    [0.825, 0.00052],
    [0.900, 0.00046],
];

/// The rules a new sanitary network starts with (see the module notes).
pub fn sanitary_rules() -> Rules {
    Rules {
        min_slope: 0.0,
        min_velocity: 0.6,
        max_velocity: 5.0,
        max_fill: 0.75,
        drop: DropRule::MatchCrowns,
        min_slope_by_d: TEN_STATES_SLOPES.to_vec(),
        min_diameter: 0.2,
        ..Rules::default()
    }
}

/// One line of the sanitary design table: a pipe and its upstream
/// structure. Flows in l/s.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SanitaryRow {
    pub structure: String,
    pub pipe: String,
    /// People at the structure itself (its own and its catchments').
    pub population: f64,
    /// Accumulated people and units above the pipe.
    pub sum_population: f64,
    pub sum_units: f64,
    /// Equivalent population for the peaking factor.
    pub equivalent: f64,
    /// Accumulated pipe length (m, this pipe included) and area (ha).
    pub sum_length: f64,
    pub sum_area: f64,
    pub q_avg: f64,
    pub peak: f64,
    pub q_peak: f64,
    pub q_min: f64,
    pub q_infil: f64,
    pub q_illicit: f64,
    /// Direct inflows above (structures' Q), l/s.
    pub q_direct: f64,
    pub q_design: f64,
    pub size: String,
    pub rise: f64,
    pub length: f64,
    pub slope: f64,
    /// At normal depth under the design flow.
    pub velocity: f64,
    /// Normal depth / rise (`None`: surcharged).
    pub fill: Option<f64>,
}

/// The sanitary design table of `net` (pipes in flow order). Needs the
/// network's sanitary setup.
pub fn sanitary_table(net: &PipeNetwork) -> Result<Vec<SanitaryRow>, String> {
    let setup = net.sanitary.as_ref().ok_or("the network has no sanitary setup (RD_PIPEFLOW <network> SANITARY)")?;
    let order = net.order()?;
    let ns = net.structures.len();
    let mut own_area = vec![0.0; ns];
    for c in &net.catchments {
        let s = net.struct_index(&c.structure).ok_or_else(|| format!("catchment '{}' drains to {}, which the network does not have", c.name, c.structure))?;
        own_area[s] += c.area;
    }
    let own_pop: Vec<f64> = (0..ns).map(|s| net.structures[s].population + setup.density * own_area[s]).collect();
    let mut pop = own_pop.clone();
    let mut units: Vec<f64> = net.structures.iter().map(|s| s.units).collect();
    let mut area = own_area.clone();
    let mut length = vec![0.0; ns];
    let mut direct: Vec<f64> = net.structures.iter().map(|s| s.inflow * 1000.0).collect();
    let mut rows = Vec::with_capacity(order.len());
    for i in order {
        let (a, b) = net.ends(i).ok_or("a pipe names a missing structure")?;
        let p = &net.pipes[i];
        let len = net.length(i);
        let sum_len = length[a] + len;
        let eq = pop[a] + if setup.lpcd > 0.0 { units[a] * setup.unit_flow / setup.lpcd } else { 0.0 };
        let q_avg = (pop[a] * setup.lpcd * setup.return_factor + units[a] * setup.unit_flow) / 86_400.0;
        let peak = if q_avg > 0.0 { setup.peak(eq) } else { 1.0 };
        let q_peak = peak * q_avg;
        let q_infil = setup.infil_km * sum_len / 1000.0 + setup.infil_ha * area[a];
        let q_illicit = setup.illicit_ha * area[a] + setup.illicit_share * q_peak;
        let q_design = (q_peak + q_infil + q_illicit + direct[a]).max(setup.min_design);
        let s = net.slope(i);
        let q = q_design / 1000.0;
        rows.push(SanitaryRow {
            structure: net.structures[a].id.clone(),
            pipe: p.id.clone(),
            population: own_pop[a],
            sum_population: pop[a],
            sum_units: units[a],
            equivalent: eq,
            sum_length: sum_len,
            sum_area: area[a],
            q_avg,
            peak,
            q_peak,
            q_min: setup.min_factor * q_avg,
            q_infil,
            q_illicit,
            q_direct: direct[a],
            q_design,
            size: p.size_label(),
            rise: p.shape.rise(),
            length: len,
            slope: s,
            velocity: design_velocity(&p.shape, p.n, s, q),
            fill: normal_depth(&p.shape, p.n, s, q).map(|y| y / p.shape.rise()),
        });
        pop[b] += pop[a];
        units[b] += units[a];
        area[b] += area[a];
        length[b] += sum_len;
        direct[b] += direct[a];
    }
    Ok(rows)
}
