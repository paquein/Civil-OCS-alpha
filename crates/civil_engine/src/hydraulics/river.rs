// SPDX-License-Identifier: GPL-3.0-or-later
//! HEC-RAS-style steady 1D water surface profiles on project data (H3).
//!
//! A [`RiverModel`] is saved in the project as `hydraulics/rivers/<name>.json`.
//! It is one reach on an alignment (the river centreline). Its cross
//! sections are the lines of a sample line group on that alignment, cut on
//! a surface ([`crate::section::SampleLine::section`]). Each section may
//! carry its own bank stations, Manning n values (LOB / channel / ROB, or
//! n change points), reach lengths, coefficients, ineffective flow areas
//! and levees ([`XsSetting`]); whatever it does not set comes from the
//! model. The flow data is a list of profiles ([`FlowProfile`]), each with
//! a discharge, flow change points and optional boundary conditions.
//!
//! **Stations and offsets.** Every station is the alignment's displayed
//! station. `stationing` says which way the alignment runs: `downstream`
//! (the default: stations grow downstream) or `upstream` (they grow
//! upstream, as HEC-RAS river stations do). Every lateral position (bank
//! stations, n change points, ineffective areas, levees) is a sample line
//! offset from the alignment, negative to the alignment's left. *Left* and
//! *right* (LOB, ROB, the left levee...) are the river's, looking
//! downstream (HEC-RAS): with downstream stationing they are the
//! alignment's left and right, with upstream stationing the other way
//! round. The cross section is turned so that its stations grow from the
//! river's left to its right, as HEC-RAS wants.
//!
//! [`run`] builds the [`super::steady::SteadyRun`] of each profile and
//! returns [`RiverResults`], saved as `hydraulics/rivers/<name>.results.json`
//! with the hash of every input ([`inputs_hash`]): a later hash that
//! differs marks the results out of date. [`floodplain`] intersects the
//! water surface (linear in station between the sections) with the
//! surface into a plan polygon.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::section::{FlowSection, IrregularSection, Limit, Section};
use super::steady::{standard_step, Boundary, FlowRegime, FrictionAverage, ReachLengths, SteadyRun, XsNode};
use super::Units;
use crate::alignment::{Alignment, Side};
use crate::project::Project;
use crate::section::{line_at, SampleLine, SampleLines};
use crate::surface::TinIndex;
use crate::Point;

// ── Model ───────────────────────────────────────────────────────────────

/// Which way the alignment's stations run along the river.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Stationing {
    /// Stations grow downstream.
    #[default]
    Downstream,
    /// Stations grow upstream (HEC-RAS river stations).
    Upstream,
}

impl Stationing {
    pub fn label(self) -> &'static str {
        match self {
            Stationing::Downstream => "downstream",
            Stationing::Upstream => "upstream",
        }
    }
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "down" | "downstream" | "dn" => Ok(Stationing::Downstream),
            "up" | "upstream" => Ok(Stationing::Upstream),
            _ => Err(format!("'{s}': stationing is DOWN (stations grow downstream) or UP")),
        }
    }
    /// The XS station (river left to right) of an alignment offset.
    fn sign(self) -> f64 {
        match self {
            Stationing::Downstream => 1.0,
            Stationing::Upstream => -1.0,
        }
    }
}

/// The flow regime of a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RiverRegime {
    #[default]
    Subcritical,
    Supercritical,
    Mixed,
}

impl RiverRegime {
    pub const ALL: [RiverRegime; 3] = [RiverRegime::Subcritical, RiverRegime::Supercritical, RiverRegime::Mixed];
    pub fn label(self) -> &'static str {
        match self {
            RiverRegime::Subcritical => "subcritical",
            RiverRegime::Supercritical => "supercritical",
            RiverRegime::Mixed => "mixed",
        }
    }
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "sub" | "subcritical" => Ok(RiverRegime::Subcritical),
            "super" | "supercritical" => Ok(RiverRegime::Supercritical),
            "mixed" | "mix" => Ok(RiverRegime::Mixed),
            _ => Err(format!("'{s}': the regime is SUB, SUPER or MIXED")),
        }
    }
    fn flow(self) -> FlowRegime {
        match self {
            RiverRegime::Subcritical => FlowRegime::Subcritical,
            RiverRegime::Supercritical => FlowRegime::Supercritical,
            RiverRegime::Mixed => FlowRegime::Mixed,
        }
    }
}

/// A boundary condition.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Bc {
    /// A known water surface elevation.
    KnownWs { ws: f64 },
    /// Normal depth on an energy slope; with no slope, the bed slope
    /// between the two end sections at that end (the whole reach's when
    /// that pair does not fall, [`bed_slope`]).
    Normal {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slope: Option<f64>,
    },
    Critical,
}

impl Bc {
    /// `WS=<elev>`, `NORMAL`, `NORMAL:<slope>`, `CRITICAL`.
    pub fn parse(s: &str) -> Result<Self, String> {
        let t = s.trim();
        let low = t.to_ascii_lowercase();
        let num = |v: &str| v.trim().parse::<f64>().ok().filter(|x| x.is_finite());
        if low == "critical" || low == "crit" || low == "c" {
            return Ok(Bc::Critical);
        }
        if low == "normal" || low == "n" {
            return Ok(Bc::Normal { slope: None });
        }
        for p in ["normal:", "normal=", "n:"] {
            if let Some(v) = low.strip_prefix(p) {
                let s = num(v).filter(|x| *x > 0.0).ok_or_else(|| format!("'{t}': the normal depth slope must be a number above 0"))?;
                return Ok(Bc::Normal { slope: Some(s) });
            }
        }
        for p in ["ws:", "ws=", "known:"] {
            if let Some(v) = low.strip_prefix(p) {
                return num(v).map(|ws| Bc::KnownWs { ws }).ok_or_else(|| format!("'{t}': the known water surface must be an elevation"));
            }
        }
        if let Some(ws) = num(t) {
            return Ok(Bc::KnownWs { ws });
        }
        Err(format!("'{t}': a boundary is WS:<elevation>, NORMAL, NORMAL:<slope> or CRITICAL"))
    }

    /// The typed form [`Bc::parse`] reads back.
    pub fn text(&self) -> String {
        match self {
            Bc::KnownWs { ws } => format!("WS:{ws}"),
            Bc::Normal { slope: None } => "NORMAL".into(),
            Bc::Normal { slope: Some(s) } => format!("NORMAL:{s}"),
            Bc::Critical => "CRITICAL".into(),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Bc::KnownWs { ws } => format!("known WS {ws:.3} m"),
            Bc::Normal { slope: None } => "normal depth (bed slope)".into(),
            Bc::Normal { slope: Some(s) } => format!("normal depth, S = {s}"),
            Bc::Critical => "critical depth".into(),
        }
    }
}

/// A flow change point: from this station downstream the discharge is `q`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowChange {
    pub station: f64,
    pub q: f64,
}

/// One steady flow profile (for example the 100-year flood).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowProfile {
    pub name: String,
    /// The discharge at the upstream end, m³/s.
    pub q: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<FlowChange>,
    /// This profile's boundaries; the model's when not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<Bc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downstream: Option<Bc>,
}

impl FlowProfile {
    pub fn new(name: &str, q: f64) -> Self {
        FlowProfile { name: name.into(), q, changes: Vec::new(), upstream: None, downstream: None }
    }
}

/// One cross section's own settings, by its station. Positions are
/// alignment offsets (see the module notes); `[left, right]` are the
/// river's.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct XsSetting {
    pub station: f64,
    /// Bank stations (two offsets, either order); guessed when not set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub banks: Option<[f64; 2]>,
    /// LOB, channel, ROB n.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub n: Option<[f64; 3]>,
    /// Horizontal variation of n: (offset, n), each n from its offset
    /// towards the river's right. Replaces `n` when set.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub n_changes: Vec<[f64; 2]>,
    /// Downstream reach lengths LOB, channel, ROB; along the centreline
    /// when not set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lengths: Option<[f64; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contraction: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expansion: Option<f64>,
    /// Ineffective flow areas `[left, right]`, each (offset, elevation).
    #[serde(skip_serializing_if = "is_none_pair")]
    pub ineffective: [Option<[f64; 2]>; 2],
    /// Levees `[left, right]`, each (offset, elevation).
    #[serde(skip_serializing_if = "is_none_pair")]
    pub levees: [Option<[f64; 2]>; 2],
}

fn is_none_pair(p: &[Option<[f64; 2]>; 2]) -> bool {
    p[0].is_none() && p[1].is_none()
}

impl XsSetting {
    pub fn at(station: f64) -> Self {
        XsSetting { station, ..Default::default() }
    }
    /// Nothing set besides the station.
    pub fn is_empty(&self) -> bool {
        *self == XsSetting::at(self.station)
    }
}

// ── Structures (H5) ─────────────────────────────────────────────────────

/// The road over a culvert (overtopping weir).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoadCrest {
    pub crest: f64,
    /// Weir length; `None`: the upstream section's width.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<f64>,
    /// Weir C (SI).
    #[serde(default = "road_c")]
    pub c: f64,
}

fn road_c() -> f64 {
    super::culvert::C_ROAD
}
fn one() -> u32 {
    1
}
fn culvert_n() -> f64 {
    0.013
}

/// A culvert in a river model; what it leaves `None` comes from the two
/// cross sections around it when the model runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RiverCulvert {
    pub shape: super::pipenet::PipeShape,
    #[serde(default = "one")]
    pub barrels: u32,
    /// `None`: the channel reach length between the two sections.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<f64>,
    /// Upstream and downstream inverts; `None`: the two sections' lowest points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inv: Option<[f64; 2]>,
    #[serde(default = "culvert_n")]
    pub n: f64,
    /// `None`: the inlet type's Ke (HDS-5 Table C.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ke: Option<f64>,
    #[serde(default)]
    pub inlet: super::culvert::InletType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub road: Option<RoadCrest>,
}

impl RiverCulvert {
    pub fn new(shape: super::pipenet::PipeShape) -> Self {
        RiverCulvert { shape, barrels: 1, length: None, inv: None, n: culvert_n(), ke: None, inlet: Default::default(), road: None }
    }
    /// One line on its size.
    pub fn text(&self) -> String {
        let mut t = format!("{} x {}, {}", self.barrels, self.shape.label(), self.inlet.label());
        if let Some(r) = &self.road {
            t.push_str(&format!(", road crest {:.3}", r.crest));
        }
        t
    }
}

/// What a river structure is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum StructureKind {
    Culvert(RiverCulvert),
    Weir(super::weir::Weir),
}

/// A culvert or an inline weir between two cross sections.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RiverStructure {
    pub name: String,
    /// Alignment station; it must fall between two cross sections.
    pub station: f64,
    pub kind: StructureKind,
}

impl RiverStructure {
    pub fn kind_label(&self) -> &'static str {
        match self.kind {
            StructureKind::Culvert(_) => "Culvert",
            StructureKind::Weir(_) => "Weir",
        }
    }
    pub fn text(&self) -> String {
        match &self.kind {
            StructureKind::Culvert(c) => c.text(),
            StructureKind::Weir(w) => format!("{}, crest {:.3}, length {}", w.kind.label(), w.crest, w.length),
        }
    }
    pub fn check(&self) -> Result<(), String> {
        let at = || format!("{} '{}'", self.kind_label(), self.name);
        if !self.station.is_finite() {
            return Err(format!("{}: needs a station", at()));
        }
        match &self.kind {
            StructureKind::Culvert(c) => {
                let probe = super::culvert::Culvert {
                    shape: c.shape,
                    barrels: c.barrels,
                    length: c.length.unwrap_or(1.0),
                    inv_up: c.inv.map_or(0.0, |i| i[0]),
                    inv_dn: c.inv.map_or(0.0, |i| i[1]),
                    n: c.n,
                    ke: c.ke.unwrap_or(0.0),
                    inlet: c.inlet,
                    road: None,
                };
                probe.check().map_err(|e| format!("{}: {e}", at()))?;
                if let Some(r) = &c.road {
                    if !(r.crest.is_finite() && r.c.is_finite() && r.c > 0.0 && r.length.is_none_or(|l| l.is_finite() && l > 0.0)) {
                        return Err(format!("{}: the road needs a crest, a C above 0 and a length above 0", at()));
                    }
                    if c.inv.is_some_and(|i| r.crest <= i[0]) {
                        return Err(format!("{}: the road crest must be above the upstream invert", at()));
                    }
                }
            }
            StructureKind::Weir(w) => w.check().map_err(|e| format!("{}: {e}", at()))?,
        }
        Ok(())
    }
}

/// A river model (`hydraulics/rivers/<name>.json`). A missing field reads
/// as its default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RiverModel {
    pub alignment: String,
    pub group: String,
    pub surface: String,
    pub stationing: Stationing,
    pub regime: RiverRegime,
    /// Default LOB, channel, ROB n.
    pub n: [f64; 3],
    pub contraction: f64,
    pub expansion: f64,
    pub upstream: Bc,
    pub downstream: Bc,
    pub profiles: Vec<FlowProfile>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub xs: Vec<XsSetting>,
    /// Floodplain sampling step along the alignment between sections, m.
    pub flood_step: f64,
    /// Label the floodplain with WS elevations.
    pub flood_labels: bool,
    /// Culverts and inline weirs (H5).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub structures: Vec<RiverStructure>,
}

impl Default for RiverModel {
    fn default() -> Self {
        RiverModel {
            alignment: String::new(),
            group: String::new(),
            surface: String::new(),
            stationing: Stationing::Downstream,
            regime: RiverRegime::Subcritical,
            n: [0.06, 0.035, 0.06],
            contraction: 0.1,
            expansion: 0.3,
            upstream: Bc::Critical,
            downstream: Bc::Normal { slope: None },
            profiles: vec![FlowProfile::new("PF 1", 10.0)],
            xs: Vec::new(),
            flood_step: 5.0,
            flood_labels: false,
            structures: Vec::new(),
        }
    }
}

/// Station match tolerance for a setting.
const STA_TOL: f64 = 1e-3;

impl RiverModel {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }
    pub fn from_json(text: &str) -> Result<Self, String> {
        let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if !v.is_object() || v.get("alignment").is_none() {
            return Err("not a river model".into());
        }
        serde_json::from_value(v).map_err(|e| e.to_string())
    }

    /// The settings of the section at `station`, if it has any.
    pub fn setting(&self, station: f64) -> Option<&XsSetting> {
        self.xs.iter().find(|s| (s.station - station).abs() < STA_TOL)
    }
    /// The settings at `station`, added when missing.
    pub fn setting_mut(&mut self, station: f64) -> &mut XsSetting {
        let i = match self.xs.iter().position(|s| (s.station - station).abs() < STA_TOL) {
            Some(i) => i,
            None => {
                self.xs.push(XsSetting::at(station));
                self.xs.sort_by(|a, b| a.station.total_cmp(&b.station));
                self.xs.iter().position(|s| (s.station - station).abs() < STA_TOL).expect("just added")
            }
        };
        &mut self.xs[i]
    }
    /// Drop settings that hold nothing.
    pub fn tidy(&mut self) {
        self.xs.retain(|s| !s.is_empty());
    }

    /// The profile named `name` (case ignored, `_` as a space).
    pub fn profile(&self, name: &str) -> Option<&FlowProfile> {
        let names: Vec<&str> = self.profiles.iter().map(|p| p.name.as_str()).collect();
        crate::names::find_named(&names, name).map(|i| &self.profiles[i])
    }

    /// Checks that need no project data.
    pub fn check(&self) -> Result<(), String> {
        if self.alignment.trim().is_empty() {
            return Err("the river model needs an alignment (ALIGN=)".into());
        }
        if self.group.trim().is_empty() {
            return Err("the river model needs a sample line group (GROUP=)".into());
        }
        if self.surface.trim().is_empty() {
            return Err("the river model needs a surface (SURF=)".into());
        }
        check_n(&self.n, "the model's n")?;
        for (c, what) in [(self.contraction, "contraction"), (self.expansion, "expansion")] {
            if !(c.is_finite() && (0.0..=1.0).contains(&c)) {
                return Err(format!("the {what} coefficient must be between 0 and 1"));
            }
        }
        if self.profiles.is_empty() {
            return Err("the river model needs at least one flow profile (FLOW=)".into());
        }
        for p in &self.profiles {
            if !(p.q.is_finite() && p.q > 0.0) {
                return Err(format!("profile '{}': the discharge must be above 0", p.name));
            }
            if p.changes.iter().any(|c| !(c.q.is_finite() && c.q > 0.0 && c.station.is_finite())) {
                return Err(format!("profile '{}': a flow change needs a station and a discharge above 0", p.name));
            }
        }
        for s in &self.xs {
            if let Some(n) = &s.n {
                check_n(n, &format!("the n at {}", sta_text(s.station)))?;
            }
            if s.n_changes.iter().any(|v| !(v[0].is_finite() && v[1].is_finite() && v[1] > 0.0 && v[1] < 1.0)) {
                return Err(format!("the n change points at {} need offsets and n values between 0 and 1", sta_text(s.station)));
            }
            if let Some(l) = &s.lengths {
                if l.iter().any(|x| !(x.is_finite() && *x >= 0.0)) {
                    return Err(format!("the reach lengths at {} must be 0 or more", sta_text(s.station)));
                }
            }
        }
        let mut names: Vec<String> = Vec::new();
        for st in &self.structures {
            st.check()?;
            let k = st.name.trim().to_ascii_uppercase();
            if k.is_empty() || names.contains(&k) {
                return Err(format!("every structure needs its own name ('{}')", st.name));
            }
            names.push(k);
        }
        if !(self.flood_step.is_finite() && self.flood_step > 0.0) {
            return Err("the floodplain step must be above 0".into());
        }
        Ok(())
    }
}

fn check_n(n: &[f64; 3], what: &str) -> Result<(), String> {
    if n.iter().all(|v| v.is_finite() && *v > 0.0 && *v < 1.0) {
        Ok(())
    } else {
        Err(format!("{what}: Manning n must be between 0 and 1"))
    }
}

fn sta_text(s: f64) -> String {
    crate::format::format_station(s, 2)
}

// ── Files ───────────────────────────────────────────────────────────────

/// `<project>/hydraulics/rivers`.
pub fn rivers_dir(project: &Path) -> PathBuf {
    project.join("hydraulics").join("rivers")
}

pub fn model_path(project: &Path, name: &str) -> PathBuf {
    rivers_dir(project).join(format!("{}.json", crate::names::file_stem(name.trim())))
}

pub fn results_path(project: &Path, name: &str) -> PathBuf {
    rivers_dir(project).join(format!("{}.results.json", crate::names::file_stem(name.trim())))
}

/// The saved river models' names, sorted ignoring case.
pub fn river_names(project: &Path) -> Vec<String> {
    let mut out: Vec<String> = crate::names::sorted_paths(&rivers_dir(project))
        .into_iter()
        .filter(|p| p.is_file())
        .filter_map(|p| p.file_name()?.to_str().map(str::to_owned))
        .filter(|f| f.ends_with(".json") && !f.ends_with(".results.json"))
        .map(|f| f.trim_end_matches(".json").to_owned())
        .collect();
    out.sort_by_key(|n| n.to_lowercase());
    out
}

/// A name a river file can take.
pub fn check_river_name(name: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("Give the river model a name".into());
    }
    if crate::names::file_stem(n) != n || n.to_ascii_lowercase().ends_with(".results") {
        return Err(format!("'{n}': a river name may hold {}", crate::names::STEM_RULE));
    }
    Ok(n.to_owned())
}

/// The real name of river `name` (case ignored, `_` as a space).
pub fn find_river(project: &Path, name: &str) -> Option<String> {
    let names = river_names(project);
    crate::names::find_named(&names, name.trim()).map(|i| names[i].clone())
}

/// River `name` with its real name.
pub fn load_river(project: &Path, name: &str) -> Result<(String, RiverModel), String> {
    let real = find_river(project, name).ok_or_else(|| {
        let names = river_names(project);
        if names.is_empty() {
            format!("No river model '{}': the project has none yet (RD_RIVER makes them)", name.trim())
        } else {
            format!("No river model '{}' ({})", name.trim(), names.join(", "))
        }
    })?;
    let path = model_path(project, &real);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let m = RiverModel::from_json(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((real, m))
}

pub fn save_river(project: &Path, name: &str, m: &RiverModel) -> Result<PathBuf, String> {
    let n = check_river_name(name)?;
    let dir = rivers_dir(project);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    let path = model_path(project, &n);
    crate::project::write_atomic(&path, m.to_json()).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    Ok(path)
}

/// Move river `name` and its results to `hydraulics/rivers/deleted/`.
pub fn delete_river(project: &Path, name: &str) -> Result<PathBuf, String> {
    let bin = rivers_dir(project).join("deleted");
    std::fs::create_dir_all(&bin).map_err(|e| format!("Cannot create {}: {e}", bin.display()))?;
    let src = model_path(project, name);
    let dst = bin.join(src.file_name().unwrap_or_default());
    crate::history::rename(&src, &dst).map_err(|e| format!("Cannot move {}: {e}", src.display()))?;
    let r = results_path(project, name);
    if r.is_file() {
        let _ = crate::history::rename(&r, bin.join(r.file_name().unwrap_or_default()));
    }
    Ok(dst)
}

pub fn save_results(project: &Path, name: &str, r: &RiverResults) -> Result<PathBuf, String> {
    let path = results_path(project, name);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("Cannot create {}: {e}", d.display()))?;
    }
    let text = serde_json::to_string_pretty(r).map_err(|e| e.to_string())?;
    crate::project::write_atomic(&path, text).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    Ok(path)
}

/// The saved results of river `name`, if any and readable.
pub fn load_results(project: &Path, name: &str) -> Option<RiverResults> {
    let text = std::fs::read_to_string(results_path(project, name)).ok()?;
    serde_json::from_str(&text).ok()
}

// ── Project data ────────────────────────────────────────────────────────

/// What a model reads from the project.
pub struct RiverData {
    pub alignment: Alignment,
    pub alignment_name: String,
    pub group: SampleLines,
    pub surface: crate::surface::SurfaceData,
    /// Hash of every input (the model and the project data it reads).
    pub hash: String,
}

/// Load what `m` reads, or why not.
pub fn river_data(p: &Project, m: &RiverModel) -> Result<RiverData, String> {
    let (data, real, group) = resolve(p, m)?;
    let a = Alignment::new(&data).map_err(|e| format!("{real}: {e}"))?;
    let surfaces = p.surfaces();
    let snames: Vec<&str> = surfaces.iter().map(|s| s.name.as_str()).collect();
    let si = crate::names::find_named(&snames, &m.surface).ok_or_else(|| format!("No surface '{}' in the project ({})", m.surface, snames.join(", ")))?;
    let surface = surfaces.into_iter().nth(si).expect("found");
    let hash = hash_of(m, &data, &group, &surface_print(p, &surface.name, Some(&surface)));
    Ok(RiverData { alignment: a, alignment_name: real, group, surface, hash })
}

/// The model's alignment (data and real name) and sample line group.
fn resolve(p: &Project, m: &RiverModel) -> Result<(crate::alignment::AlignmentData, String, SampleLines), String> {
    m.check()?;
    let data = p.alignment(&m.alignment)?;
    let real = data.name.clone().unwrap_or_else(|| m.alignment.clone());
    let groups = p.sample_groups(&real);
    let names: Vec<&str> = groups.iter().map(|g| g.name.as_str()).collect();
    let gi = crate::names::find_named(&names, &m.group).ok_or_else(|| {
        format!("'{real}' has no sample line group '{}' ({})", m.group, if names.is_empty() { "none: RD_SAMPLELINES makes them".into() } else { names.join(", ") })
    })?;
    let group = groups[gi].clone();
    Ok((data, real, group))
}

/// A surface's fingerprint: the hash of its file in this project, or (a
/// referenced surface) of its data, loaded when not given.
pub(crate) fn surface_print(p: &Project, name: &str, loaded: Option<&crate::surface::SurfaceData>) -> Option<String> {
    if let Ok(bytes) = std::fs::read(p.surface_path(name)) {
        return Some(crate::datarefs::file_hash(&bytes));
    }
    let of = |s: &crate::surface::SurfaceData| crate::datarefs::file_hash(&serde_json::to_vec(s).unwrap_or_default());
    match loaded {
        Some(s) => Some(of(s)),
        None => p.surfaces().iter().find(|s| s.name.eq_ignore_ascii_case(name)).map(of),
    }
}

fn hash_of(m: &RiverModel, a: &crate::alignment::AlignmentData, g: &SampleLines, surface: &Option<String>) -> String {
    let parts = serde_json::json!([
        serde_json::to_value(m).unwrap_or_default(),
        serde_json::to_value(a).unwrap_or_default(),
        serde_json::to_value(g).unwrap_or_default(),
        surface,
    ]);
    crate::datarefs::file_hash(parts.to_string().as_bytes())
}

/// The hash of `m`'s inputs as the project has them now. Reads the
/// surface's file, not its triangles.
pub fn inputs_hash(p: &Project, m: &RiverModel) -> Result<String, String> {
    let (data, _, group) = resolve(p, m)?;
    let print = surface_print(p, &m.surface, None).ok_or_else(|| format!("No surface '{}' in the project", m.surface))?;
    Ok(hash_of(m, &data, &group, &Some(print)))
}

/// Whether river `name`'s saved results are missing or out of date
/// (`None`: no results; `Some(true)`: out of date).
pub fn out_of_date(p: &Project, name: &str) -> Option<bool> {
    let (real, m) = load_river(&p.dir, name).ok()?;
    let r = load_results(&p.dir, &real)?;
    Some(inputs_hash(p, &m).map_or(true, |h| h != r.inputs_hash))
}

// ── Cross sections ──────────────────────────────────────────────────────

/// One cross section as built from the project.
#[derive(Debug, Clone)]
pub struct BuiltXs {
    pub station: f64,
    pub line: SampleLine,
    /// Ground (offset, elevation), offsets growing to the alignment's right.
    pub ground: Vec<(f64, f64)>,
    /// Bank offsets, river left then river right.
    pub banks: [f64; 2],
    pub banks_guessed: bool,
    pub section: IrregularSection,
    pub lengths: [f64; 3],
    pub contraction: f64,
    pub expansion: f64,
}

/// The bank stations HEC-RAS users pick by eye, guessed from the lowest
/// point: walking out each way, the bank is the last point before the
/// ground flattens (its outward slope falls under a quarter of the
/// steepest one so far) or turns down. Offsets, (left, right) of the
/// alignment.
pub fn guess_banks(ground: &[(f64, f64)]) -> (f64, f64) {
    let n = ground.len();
    if n < 2 {
        let o = ground.first().map_or(0.0, |p| p.0);
        return (o, o);
    }
    let i0 = (0..n).min_by(|&a, &b| ground[a].1.total_cmp(&ground[b].1)).expect("points");
    let walk = |step: isize| -> usize {
        let mut i = i0 as isize;
        let mut steepest: f64 = 0.0;
        loop {
            let j = i + step;
            if j < 0 || j >= n as isize {
                return i as usize;
            }
            let (a, b) = (ground[i as usize], ground[j as usize]);
            let run = (b.0 - a.0).abs();
            let rise = b.1 - a.1;
            if rise < -1e-6 {
                return i as usize;
            }
            let slope = if rise.abs() <= 1e-6 {
                0.0
            } else if run <= 1e-12 {
                f64::INFINITY
            } else {
                rise / run
            };
            if steepest > 1e-6 && slope < 0.25 * steepest {
                return i as usize;
            }
            steepest = steepest.max(slope);
            i = j;
        }
    };
    (ground[walk(-1)].0, ground[walk(1)].0)
}

/// The sections of `m` from the project data, upstream first. Lines the
/// surface does not cover (fewer than three points) are left out and
/// named in the warnings.
pub fn build_sections(m: &RiverModel, d: &RiverData) -> Result<(Vec<BuiltXs>, Vec<String>), String> {
    let lines = d.group.lines(&d.alignment).map_err(|e| e.to_string())?;
    let idx = TinIndex::new(&d.surface.tin);
    let sgn = m.stationing.sign();
    let mut warnings = Vec::new();
    let mut raw: Vec<(SampleLine, Vec<(f64, f64)>)> = Vec::new();
    for line in lines {
        let runs = line.section(&idx);
        match runs.into_iter().max_by_key(|r| r.len()).filter(|r| r.len() >= 3) {
            Some(run) => raw.push((line, run)),
            None => warnings.push(format!("{}: the surface '{}' does not cover the sample line; the section is left out.", sta_text(line.station), d.surface.name)),
        }
    }
    if m.stationing == Stationing::Upstream {
        raw.reverse();
    }
    if raw.len() < 2 {
        return Err(format!("River needs at least two cross sections on the surface; sample line group '{}' gives {}", d.group.name, raw.len()));
    }
    let mut out = Vec::with_capacity(raw.len());
    for (k, (line, ground)) in raw.iter().enumerate() {
        let set = m.setting(line.station).cloned().unwrap_or_else(|| XsSetting::at(line.station));
        let (banks, guessed) = match set.banks {
            Some(b) => {
                let (lo, hi) = (b[0].min(b[1]), b[0].max(b[1]));
                (if sgn > 0.0 { [lo, hi] } else { [hi, lo] }, false)
            }
            None => {
                let (l, r) = guess_banks(ground);
                (if sgn > 0.0 { [l, r] } else { [r, l] }, true)
            }
        };
        // XS stations from the river's left to its right.
        let mut pts: Vec<(f64, f64)> = ground.iter().map(|&(o, z)| (sgn * o, z)).collect();
        if sgn < 0.0 {
            pts.reverse();
        }
        let (x0, x1) = (pts[0].0, pts[pts.len() - 1].0);
        let clamp = |x: f64| x.clamp(x0, x1);
        let (lb, rb) = (clamp(sgn * banks[0]), clamp(sgn * banks[1]));
        let (lb, rb) = (lb.min(rb), lb.max(rb));
        let nvals: Vec<(f64, f64)> = if set.n_changes.is_empty() {
            let n = set.n.unwrap_or(m.n);
            vec![(x0, n[0]), (lb, n[1]), (rb, n[2])]
        } else {
            let mut v: Vec<(f64, f64)> = set.n_changes.iter().map(|c| (sgn * c[0], c[1])).collect();
            v.sort_by(|a, b| a.0.total_cmp(&b.0));
            v
        };
        let at = |s: &str| format!("{} ({s})", sta_text(line.station));
        let lim = |v: Option<[f64; 2]>| v.map(|l| Limit { station: clamp(sgn * l[0]), elevation: l[1] });
        let sec = IrregularSection::with_n_values(pts, lb, rb, nvals)
            .and_then(|s| s.with_limits([lim(set.ineffective[0]), lim(set.ineffective[1])], [lim(set.levees[0]), lim(set.levees[1])]))
            .map_err(|e| at(&e.to_string()))?;
        let lengths = match (set.lengths, raw.get(k + 1)) {
            (Some(l), _) => l,
            (None, Some((next, _))) => [(next.station - line.station).abs(); 3],
            (None, None) => [0.0; 3],
        };
        out.push(BuiltXs {
            station: line.station,
            line: *line,
            ground: ground.clone(),
            banks,
            banks_guessed: guessed,
            section: sec,
            lengths,
            contraction: set.contraction.unwrap_or(m.contraction),
            expansion: set.expansion.unwrap_or(m.expansion),
        });
    }
    Ok((out, warnings))
}

/// The discharge at `station` for profile `pf` (flow changes apply from
/// their station downstream).
pub fn discharge_at(m: &RiverModel, pf: &FlowProfile, station: f64) -> f64 {
    let downstream_of = |s: f64| match m.stationing {
        Stationing::Downstream => station >= s - STA_TOL,
        Stationing::Upstream => station <= s + STA_TOL,
    };
    let mut ch: Vec<&FlowChange> = pf.changes.iter().filter(|c| downstream_of(c.station)).collect();
    // The change nearest upstream of the station wins.
    ch.sort_by(|a, b| (a.station - station).abs().total_cmp(&(b.station - station).abs()));
    ch.first().map_or(pf.q, |c| c.q)
}

fn boundary(bc: Bc, xs: &[BuiltXs], upstream: bool) -> Result<Boundary, String> {
    Ok(match bc {
        Bc::KnownWs { ws } => Boundary::KnownWs(ws),
        Bc::Critical => Boundary::Critical,
        Bc::Normal { slope: Some(s) } => Boundary::NormalDepth { slope: s },
        Bc::Normal { slope: None } => Boundary::NormalDepth { slope: bed_slope(xs, upstream)?.0 },
    })
}

/// The bed slope a `NORMAL` boundary without a slope takes: the fall of
/// the lowest ground between the two end sections at that end, or, when
/// that pair is flat or rises (a pool, or a sample line on a bump), the
/// fall over the whole reach, with a note saying so. Before, a rising end
/// pair was clamped to a slope of 0.00001, so normal depth came out metres
/// deep and the whole reach ponded behind it with no word (a real reach:
/// 19.36 m then 19.46 m at the last two sections, WS 6 m over the bed).
/// A reach whose bed does not fall at all is refused: the slope must be
/// typed (`NORMAL:<slope>`).
pub fn bed_slope(xs: &[BuiltXs], upstream: bool) -> Result<(f64, Option<String>), String> {
    let inv = |x: &BuiltXs| x.ground.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let n = xs.len();
    let (a, b) = if upstream { (&xs[0], &xs[1]) } else { (&xs[n - 2], &xs[n - 1]) };
    let end = (inv(a) - inv(b)) / (b.station - a.station).abs().max(1e-9);
    if end > MIN_BED_SLOPE {
        return Ok((end, None));
    }
    let (first, last) = (&xs[0], &xs[n - 1]);
    let reach = (inv(first) - inv(last)) / (last.station - first.station).abs().max(1e-9);
    let side = if upstream { "upstream" } else { "downstream" };
    if reach > MIN_BED_SLOPE {
        return Ok((
            reach,
            Some(format!(
                "The bed does not fall between the two {side} sections ({} at {:.3} m, {} at {:.3} m): the {side} normal depth boundary uses the reach's bed slope {:.5} instead; type NORMAL:<slope> to set it.",
                sta_text(a.station),
                inv(a),
                sta_text(b.station),
                inv(b),
                reach
            )),
        ));
    }
    Err(format!(
        "The {side} boundary is normal depth on the bed slope, but the bed does not fall ({:.3} m at {} to {:.3} m at {}): type the slope as NORMAL:<slope>, or use CRITICAL or WS:<elevation>.",
        inv(first),
        sta_text(first.station),
        inv(last),
        sta_text(last.station)
    ))
}

/// Below this a bed counts as flat for a normal depth boundary.
const MIN_BED_SLOPE: f64 = 1e-5;

// ── Results ─────────────────────────────────────────────────────────────

/// One cross section's results for one profile (HEC-RAS's standard table
/// columns, SI).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XsResult {
    pub station: f64,
    pub q: f64,
    pub min_el: f64,
    pub ws: f64,
    pub crit_ws: f64,
    pub egl: f64,
    pub eg_slope: f64,
    pub velocity_head: f64,
    pub velocity: f64,
    /// LOB, channel, ROB.
    pub v_split: [f64; 3],
    pub q_split: [f64; 3],
    pub area_split: [f64; 3],
    pub top_width_split: [f64; 3],
    pub area: f64,
    pub top_width: f64,
    pub froude: f64,
    pub alpha: f64,
    pub conveyance: f64,
    /// To the next section downstream.
    pub friction_loss: f64,
    pub ce_loss: f64,
    pub reach_length: f64,
    pub supercritical: bool,
    /// The wet edges, as alignment offsets (left, right of the alignment).
    pub edges: [f64; 2],
    /// Bank offsets, river left and right.
    pub banks: [f64; 2],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JumpResult {
    pub station: f64,
    pub from_station: f64,
    pub to_station: f64,
    pub ws_before: f64,
    pub ws_after: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileResult {
    pub name: String,
    /// Upstream first.
    pub xs: Vec<XsResult>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jumps: Vec<JumpResult>,
    /// Why the profile has no results.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Culverts and weirs (H5).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub structures: Vec<StructureResult>,
}

/// One structure's answer for one profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructureResult {
    pub name: String,
    /// `Culvert` or `Weir`.
    pub kind: String,
    pub station: f64,
    /// The cross sections either side (upstream, downstream).
    pub from_station: f64,
    pub to_station: f64,
    pub q: f64,
    /// Through the barrels or over the weir.
    pub q_structure: f64,
    /// Over the road (culverts).
    pub q_road: f64,
    /// Upstream energy elevation (the headwater).
    pub hw: f64,
    pub ws_up: f64,
    /// Tailwater: the downstream section's WS.
    pub tw: f64,
    /// `inlet`, `outlet` (culverts; `+ road` when overtopped), `weir`.
    pub control: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hw_inlet: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hw_outlet: Option<f64>,
    /// Full-barrel velocity (culverts).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub velocity: Option<f64>,
    /// Villemonte factor (weirs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submergence: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// `hydraulics/rivers/<name>.results.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RiverResults {
    pub river: String,
    pub alignment: String,
    pub group: String,
    pub surface: String,
    pub regime: RiverRegime,
    pub inputs_hash: String,
    pub date: String,
    pub profiles: Vec<ProfileResult>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

impl RiverResults {
    pub fn profile(&self, name: &str) -> Option<&ProfileResult> {
        let names: Vec<&str> = self.profiles.iter().map(|p| p.name.as_str()).collect();
        crate::names::find_named(&names, name).map(|i| &self.profiles[i])
    }
}

/// The wet edges at `ws` on the ground (offset, elevation): walking out
/// from the lowest point until the ground rises above the water. At an
/// end of the section the edge is the end (the water is then held by a
/// vertical wall).
pub fn wet_edges(ground: &[(f64, f64)], ws: f64) -> Option<[f64; 2]> {
    if ground.len() < 2 {
        return None;
    }
    let i0 = (0..ground.len()).min_by(|&a, &b| ground[a].1.total_cmp(&ground[b].1))?;
    if ground[i0].1 >= ws {
        return Some([ground[i0].0, ground[i0].0]);
    }
    let cross = |a: (f64, f64), b: (f64, f64)| a.0 + (b.0 - a.0) * (ws - a.1) / (b.1 - a.1);
    let mut left = ground[0].0;
    for i in (0..i0).rev() {
        if ground[i].1 >= ws {
            left = cross(ground[i + 1], ground[i]);
            break;
        }
    }
    let mut right = ground[ground.len() - 1].0;
    for i in i0 + 1..ground.len() {
        if ground[i].1 >= ws {
            right = cross(ground[i - 1], ground[i]);
            break;
        }
    }
    Some([left, right])
}

/// Wet edges (offsets) held in by levees the water does not overtop.
fn levee_edges(edges: [f64; 2], sec: &IrregularSection, sgn: f64, ws: f64) -> [f64; 2] {
    let (mut a, mut b) = ((sgn * edges[0]).min(sgn * edges[1]), (sgn * edges[0]).max(sgn * edges[1]));
    let [l, r] = sec.levees();
    if let Some(l) = l.filter(|l| ws <= l.elevation) {
        a = a.max(l.station).min(b);
    }
    if let Some(r) = r.filter(|r| ws <= r.elevation) {
        b = b.min(r.station).max(a);
    }
    let (x, y) = (sgn * a, sgn * b);
    [x.min(y), x.max(y)]
}

fn warnings_of(n: &super::steady::NodeResult, next: Option<&super::steady::NodeResult>) -> Vec<String> {
    let mut w = Vec::new();
    if n.defaulted_to_critical {
        w.push("The energy equation could not be balanced within the regime: the water surface defaulted to critical depth.".to_owned());
    }
    if n.extended {
        w.push("The water surface rose above an end of the cross section: the end was extended vertically (WS extended vertically).".to_owned());
    }
    if n.critical_count > 1 {
        w.push(format!("Multiple critical depths were found ({}); the one with the lowest energy was used.", n.critical_count));
    }
    if let Some(d) = next {
        if d.conveyance > 0.0 {
            let r = n.conveyance / d.conveyance;
            if !(0.7..=1.4).contains(&r) {
                w.push(format!("The conveyance ratio to the next section downstream is {r:.2} (outside 0.7 to 1.4): more cross sections may be needed."));
            }
        }
        if (n.velocity_head - d.velocity_head).abs() > 0.15 {
            w.push("The velocity head changed by more than 0.15 m to the next section: more cross sections may be needed.".to_owned());
        }
    }
    w
}

/// Where each structure sits: the index `u` of the cross section just
/// upstream of it (the one downstream is `u + 1`), sorted by `u`.
pub fn place_structures<'a>(m: &'a RiverModel, xs: &[BuiltXs]) -> Result<Vec<(usize, &'a RiverStructure)>, String> {
    let mut out: Vec<(usize, &RiverStructure)> = Vec::new();
    for st in &m.structures {
        let u = (0..xs.len().saturating_sub(1))
            .find(|&u| {
                let (a, b) = (xs[u].station, xs[u + 1].station);
                st.station > a.min(b) + STA_TOL && st.station < a.max(b) - STA_TOL
            })
            .ok_or_else(|| format!("{} '{}' at {}: it must lie between two cross sections (strictly)", st.kind_label(), st.name, sta_text(st.station)))?;
        if let Some((_, other)) = out.iter().find(|(k, _)| *k == u) {
            return Err(format!("'{}' and '{}' lie between the same two cross sections: put a cross section between them", other.name, st.name));
        }
        out.push((u, st));
    }
    out.sort_by_key(|(u, _)| *u);
    Ok(out)
}

/// The HEC-RAS coefficients around a structure: contraction 0.3 and
/// expansion 0.5 on the reach approaching it and the reach leaving it,
/// unless the cross section sets its own.
pub const STRUCTURE_CC: f64 = 0.3;
pub const STRUCTURE_CE: f64 = 0.5;

/// The water surface at `node` whose energy is `e` (subcritical root);
/// critical depth when `e` is below the critical energy. Also says
/// whether critical depth was taken.
fn ws_for_energy(node: &XsNode, e: f64, u: &Units) -> Result<(f64, bool), String> {
    let z = node.min_elevation();
    let yc = super::critical_depth(&node.section, node.q, u).map_err(|e| e.to_string())?;
    let energy = |ws: f64| z + super::energy_of(&node.section.props(ws - z, u), node.q, u);
    let wsc = z + yc;
    if energy(wsc) >= e {
        return Ok((wsc, true));
    }
    let ws = super::solve::brent(&mut |ws| energy(ws) - e, wsc, e, 1e-10).ok_or("no water surface matches the structure's headwater")?;
    Ok((ws, false))
}

/// The culvert of `c` with what it leaves open taken from the sections.
pub fn resolve_culvert(c: &RiverCulvert, up: &BuiltXs, dn: &BuiltXs) -> super::culvert::Culvert {
    let thalweg = |x: &BuiltXs| x.ground.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let width = up.ground.last().map_or(0.0, |l| l.0) - up.ground.first().map_or(0.0, |f| f.0);
    super::culvert::Culvert {
        shape: c.shape,
        barrels: c.barrels,
        length: c.length.unwrap_or(up.lengths[1]).max(1e-3),
        inv_up: c.inv.map_or(thalweg(up), |i| i[0]),
        inv_dn: c.inv.map_or(thalweg(dn), |i| i[1]),
        n: c.n,
        ke: c.ke.unwrap_or(c.inlet.coef().ke),
        inlet: c.inlet,
        road: c.road.map(|r| super::weir::Weir::broad(r.crest, r.length.unwrap_or(width.abs()).max(1e-3), r.c)),
    }
}

/// One structure's headwater (an energy elevation) and its result, less
/// the upstream WS.
fn structure_hw(st: &RiverStructure, up: &BuiltXs, dn: &BuiltXs, q: f64, tw: f64) -> Result<(f64, StructureResult), String> {
    let mut r = StructureResult {
        name: st.name.clone(),
        kind: st.kind_label().into(),
        station: st.station,
        from_station: up.station,
        to_station: dn.station,
        q,
        q_structure: q,
        q_road: 0.0,
        hw: 0.0,
        ws_up: 0.0,
        tw,
        control: String::new(),
        hw_inlet: None,
        hw_outlet: None,
        velocity: None,
        submergence: None,
        warnings: Vec::new(),
    };
    let hw = match &st.kind {
        StructureKind::Culvert(c) => {
            let cv = resolve_culvert(c, up, dn);
            let f = cv.flow(q, tw)?;
            r.q_structure = f.q_culvert;
            r.q_road = f.q_weir;
            r.hw_inlet = Some(f.barrels.inlet);
            r.hw_outlet = Some(f.barrels.outlet);
            r.velocity = Some(f.barrels.velocity);
            r.control = format!("{}{}", f.barrels.control.label(), if f.q_weir > 0.0 { " + road" } else { "" });
            if tw > cv.inv_dn + cv.shape.rise() {
                r.warnings.push("The outlet is submerged by the tailwater.".into());
            }
            f.hw
        }
        StructureKind::Weir(w) => {
            let mut w = w.clone();
            let thalweg = up.ground.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
            // A crest below the bed on both sides holds no water back: the
            // weir equations then need heads of hundreds of metres to pass
            // a submerged flow (a typed elevation of 0 for a crest at
            // about 20 m gave EG 2252 m). Refuse it with the numbers.
            let bed_dn = dn.ground.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
            if w.crest < thalweg.min(bed_dn) - 1e-6 {
                return Err(format!(
                    "Weir '{}': its crest {:.3} m is below the channel bed ({:.3} m upstream, {:.3} m downstream); CREST= is an elevation and must be at or above the bed",
                    st.name, w.crest, thalweg, bed_dn
                ));
            }
            if w.height.is_none() && w.crest > thalweg {
                w.height = Some(w.crest - thalweg);
            }
            let h2 = tw - w.crest;
            let h1 = w.head_for(q, h2)?;
            let sub = super::weir::villemonte(h1, h2);
            r.submergence = Some(sub);
            r.control = "weir".into();
            if sub < 1.0 {
                r.warnings.push(format!("The weir is submerged (Villemonte factor {sub:.3})."));
            }
            w.crest + h1
        }
    };
    r.hw = hw;
    Ok((hw, r))
}

/// One profile's nodes, jumps, structures and the indices of the
/// sections just upstream of a structure.
type ProfileSolve = (Vec<super::steady::NodeResult>, Vec<JumpResult>, Vec<StructureResult>, Vec<usize>);

/// One profile's steady run, split at the structures: each part is run
/// from its downstream end, and a structure turns the water surface just
/// downstream of it (its tailwater) into the headwater, and so the known
/// water surface, of the part upstream.
fn solve_profile(m: &RiverModel, xs: &[BuiltXs], pf: &FlowProfile, placed: &[(usize, &RiverStructure)]) -> Result<ProfileSolve, String> {
    let n = xs.len();
    let u = Units::si();
    let mut nodes = Vec::with_capacity(n);
    for x in xs {
        let mut node = XsNode::new(x.station, Section::Irregular(x.section.clone()), 0.0, discharge_at(m, pf, x.station), 0.0);
        node.lengths = ReachLengths { lob: x.lengths[0], channel: x.lengths[1], rob: x.lengths[2] };
        node.contraction = x.contraction;
        node.expansion = x.expansion;
        nodes.push(node);
    }
    if !placed.is_empty() && m.regime == RiverRegime::Supercritical {
        return Err("culverts and weirs need a subcritical or mixed flow regime".into());
    }
    // HEC-RAS: 0.3 / 0.5 on the reaches approaching and leaving a structure.
    for &(k, _) in placed {
        for i in [k.checked_sub(1), Some(k + 1).filter(|&i| i + 1 < n)].into_iter().flatten() {
            let own = m.setting(xs[i].station);
            if own.and_then(|s| s.contraction).is_none() {
                nodes[i].contraction = STRUCTURE_CC;
            }
            if own.and_then(|s| s.expansion).is_none() {
                nodes[i].expansion = STRUCTURE_CE;
            }
        }
    }
    let mut bounds = vec![0];
    bounds.extend(placed.iter().map(|(k, _)| k + 1));
    bounds.push(n);
    let need_up = m.regime != RiverRegime::Subcritical;
    let need_dn = m.regime != RiverRegime::Supercritical;
    let mut parts: Vec<Option<super::steady::SteadyResult>> = vec![None; bounds.len() - 1];
    let mut structs = Vec::new();
    let mut known_ws: Option<f64> = None;
    for k in (0..bounds.len() - 1).rev() {
        let (a, b) = (bounds[k], bounds[k + 1]);
        let down = match known_ws {
            Some(ws) => Some(Boundary::KnownWs(ws)),
            None => need_dn.then(|| boundary(pf.downstream.unwrap_or(m.downstream), xs, false)).transpose()?,
        };
        let up = if k == 0 { need_up.then(|| boundary(pf.upstream.unwrap_or(m.upstream), xs, true)).transpose()? } else { need_up.then_some(Boundary::Critical) };
        let run = SteadyRun { nodes: nodes[a..b].to_vec(), regime: m.regime.flow(), upstream: up, downstream: down, friction: FrictionAverage::AverageConveyance, units: u };
        let res = standard_step(&run).map_err(|e| e.to_string())?;
        if k > 0 {
            let (iu, st) = placed[k - 1];
            let tw = res.nodes[0].ws;
            let q = nodes[iu].q;
            let (hw, mut r) = structure_hw(st, &xs[iu], &xs[iu + 1], q, tw)?;
            let (ws, crit) = ws_for_energy(&nodes[iu], hw, &u)?;
            if crit {
                r.warnings.push(format!("The structure's headwater {hw:.3} m is below the critical energy of the section upstream: critical depth taken there."));
                // The upstream energy is then that of critical depth; the
                // structure's own lower figure read as WS above EG.
                let z = nodes[iu].min_elevation();
                r.hw = z + super::energy_of(&nodes[iu].section.props(ws - z, &u), q, &u);
            }
            r.ws_up = ws;
            known_ws = Some(ws);
            structs.push(r);
        }
        parts[k] = Some(res);
    }
    structs.reverse();
    let mut all = Vec::with_capacity(n);
    let mut jumps = Vec::new();
    for (k, part) in parts.into_iter().enumerate() {
        let part = part.expect("every part ran");
        let off = bounds[k];
        jumps.extend(part.jump_at.iter().map(|j| JumpResult {
            station: j.station,
            from_station: xs[off + j.upstream].station,
            to_station: xs[off + j.downstream].station,
            ws_before: j.ws_before,
            ws_after: j.ws_after,
        }));
        all.extend(part.nodes);
    }
    let ends: Vec<usize> = placed.iter().map(|(k, _)| *k).collect();
    Ok((all, jumps, structs, ends))
}

/// Run every profile of `m`. A profile that cannot be computed carries
/// its error and no sections.
pub fn run(name: &str, m: &RiverModel, d: &RiverData) -> Result<RiverResults, String> {
    let (xs, mut warnings) = build_sections(m, d)?;
    let placed = place_structures(m, &xs)?;
    // Notes from normal-depth boundaries that fell back to the reach slope.
    let need_up = m.regime != RiverRegime::Subcritical;
    let need_dn = m.regime != RiverRegime::Supercritical;
    for pf in &m.profiles {
        for (bc, up, need) in [(pf.upstream.unwrap_or(m.upstream), true, need_up), (pf.downstream.unwrap_or(m.downstream), false, need_dn)] {
            if let (true, Bc::Normal { slope: None }) = (need, bc) {
                if let Ok((_, Some(note))) = bed_slope(&xs, up) {
                    if !warnings.contains(&note) {
                        warnings.push(note);
                    }
                }
            }
        }
    }
    let mut profiles = Vec::new();
    for pf in &m.profiles {
        match solve_profile(m, &xs, pf, &placed) {
            Ok((nodes, jumps, structures, ends)) => {
                let out: Vec<XsResult> = nodes
                    .iter()
                    .enumerate()
                    .map(|(i, n)| {
                        let x = &xs[i];
                        let edges = levee_edges(wet_edges(&x.ground, n.ws).unwrap_or([0.0, 0.0]), &x.section, m.stationing.sign(), n.ws);
                        // No reach runs through a structure.
                        let next = if ends.contains(&i) { None } else { nodes.get(i + 1) };
                        let mut warnings = warnings_of(n, next);
                        if let Some((_, st)) = placed.iter().find(|(k, _)| *k == i) {
                            warnings.push(format!("{} '{}' lies downstream of this section.", st.kind_label(), st.name));
                        }
                        XsResult {
                            station: n.station,
                            q: n.q,
                            min_el: n.min_elevation,
                            ws: n.ws,
                            crit_ws: n.critical_ws,
                            egl: n.egl,
                            eg_slope: n.friction_slope,
                            velocity_head: n.velocity_head,
                            velocity: n.velocity,
                            v_split: n.velocity_split,
                            q_split: n.q_split,
                            area_split: n.area_split,
                            top_width_split: n.top_width_split,
                            area: n.area,
                            top_width: n.top_width,
                            froude: n.froude,
                            alpha: n.alpha,
                            conveyance: n.conveyance,
                            friction_loss: n.friction_loss,
                            ce_loss: n.ce_loss,
                            reach_length: n.reach_length,
                            supercritical: n.supercritical,
                            edges,
                            banks: x.banks,
                            warnings,
                        }
                    })
                    .collect();
                profiles.push(ProfileResult { name: pf.name.clone(), xs: out, jumps, error: None, structures });
            }
            Err(e) => profiles.push(ProfileResult { name: pf.name.clone(), xs: Vec::new(), jumps: Vec::new(), error: Some(e), structures: Vec::new() }),
        }
    }
    Ok(RiverResults {
        river: name.to_owned(),
        alignment: d.alignment_name.clone(),
        group: d.group.name.clone(),
        surface: d.surface.name.clone(),
        regime: m.regime,
        inputs_hash: d.hash.clone(),
        date: crate::report::today(),
        profiles,
        warnings,
    })
}

// ── Floodplain ──────────────────────────────────────────────────────────

/// The plan point at `offset` (right positive) at displayed `station`.
fn plan_at(a: &Alignment, station: f64, offset: f64) -> Option<Point> {
    let (c, v) = a.orthogonal_at_station(station, Side::Left).ok()?;
    Some(Point::new(c.n - v.n * offset, c.e - v.e * offset))
}

/// One floodplain cut: the station, the water surface, and the wet edges
/// (offsets, right positive) with their plan points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FloodCut {
    pub station: f64,
    pub ws: f64,
    pub edges: [f64; 2],
    pub left: Point,
    pub right: Point,
}

/// The floodplain of one profile: the water surface, linear in station
/// between consecutive sections (`xs`: (station, WS), in flow order), cut
/// with the surface across the alignment every `step` metres and at every
/// section, `width` = (left, right) of the sample lines. Each cut's wet
/// edges are walked out from its lowest point ([`wet_edges`]). Returns the
/// cuts in flow order; [`flood_polygon`] makes the outline.
pub fn floodplain(a: &Alignment, idx: &TinIndex, width: (f64, f64), xs: &[(f64, f64)], step: f64) -> Vec<FloodCut> {
    let mut out: Vec<FloodCut> = Vec::new();
    let step = if step.is_finite() && step > 0.0 { step } else { 5.0 };
    for (k, w) in xs.windows(2).enumerate() {
        let ((s0, z0), (s1, z1)) = (w[0], w[1]);
        let n = ((s1 - s0).abs() / step).ceil().max(1.0) as usize;
        for i in 0..=n {
            if i == 0 && k > 0 {
                continue;
            }
            let t = i as f64 / n as f64;
            let s = s0 + t * (s1 - s0);
            let ws = z0 + t * (z1 - z0);
            let Ok(line) = line_at(a, s, width.0, width.1) else { continue };
            let runs = line.section(idx);
            let Some(run) = runs.into_iter().max_by_key(|r| r.len()).filter(|r| r.len() >= 2) else { continue };
            let Some(edges) = wet_edges(&run, ws) else { continue };
            let (Some(l), Some(r)) = (plan_at(a, s, edges[0]), plan_at(a, s, edges[1])) else { continue };
            out.push(FloodCut { station: s, ws, edges, left: l, right: r });
        }
    }
    out
}

/// The closed outline of the cuts: left edges in order, then the right
/// edges back.
pub fn flood_polygon(cuts: &[FloodCut]) -> Vec<Point> {
    let mut p: Vec<Point> = cuts.iter().map(|c| c.left).collect();
    p.extend(cuts.iter().rev().map(|c| c.right));
    p
}

/// Shoelace area of a plan polygon.
pub fn polygon_area(p: &[Point]) -> f64 {
    let n = p.len();
    if n < 3 {
        return 0.0;
    }
    let mut s = 0.0;
    for i in 0..n {
        let (a, b) = (p[i], p[(i + 1) % n]);
        s += a.e * b.n - b.e * a.n;
    }
    s.abs() / 2.0
}

/// The floodplain cuts of profile `pf` of saved results, from the project
/// data `d`.
pub fn profile_floodplain(m: &RiverModel, d: &RiverData, pf: &ProfileResult) -> Vec<FloodCut> {
    let idx = TinIndex::new(&d.surface.tin);
    let xs: Vec<(f64, f64)> = pf.xs.iter().map(|x| (x.station, x.ws)).collect();
    floodplain(&d.alignment, &idx, (d.group.left, d.group.right), &xs, m.flood_step)
}
