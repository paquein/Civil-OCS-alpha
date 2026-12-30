// SPDX-License-Identifier: GPL-3.0-or-later
//! Survey traverses (Civil 3D's Survey: traverse editor, analysis and
//! adjustment). Not from Road.
//!
//! A traverse is kept in `<project>/survey/<name>.json`: its control
//! points (fixed N, E, Z, possibly taken from COGO points), the setups in
//! traverse order with their observations (horizontal angle as angle
//! right, deflection or azimuth; zenith or vertical angle; slope or
//! horizontal distance; instrument and target heights), the starting
//! backsight, and how it closes (on a known point and/or a known closing
//! azimuth). [`reduce`] turns the observations into horizontal courses with
//! the angular misclosure and its balance; [`adjust`] adjusts them by the
//! Compass (Bowditch), Transit or Crandall rule or by least squares, and
//! computes the sideshots from the adjusted setups. [`fieldbook`] reads the
//! field book and course table CSVs, [`survey_out`] writes the reports.
//!
//! Coordinates are northing/easting as elsewhere in the engine.

pub mod adjust;
pub mod angles;
pub mod fieldbook;
pub mod reduce;
pub mod survey_out;

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub use angles::AngleUnit;

/// A fixed point: a control the traverse starts from, closes on or
/// sights.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Control {
    pub name: String,
    pub n: f64,
    pub e: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z: Option<f64>,
    /// The COGO point it was taken from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<u32>,
}

/// What a horizontal angle reading is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HorizKind {
    /// Clockwise from the backsight.
    #[default]
    AngleRight,
    /// From the prolongation of the back line, right positive.
    Deflection,
    /// A grid azimuth (no angle to balance).
    Azimuth,
}

impl HorizKind {
    pub const ALL: [HorizKind; 3] = [HorizKind::AngleRight, HorizKind::Deflection, HorizKind::Azimuth];
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_uppercase().as_str() {
            "ANGLE" | "AR" | "ANGLERIGHT" | "RIGHT" => Some(Self::AngleRight),
            "DEFLECTION" | "DEFL" | "DF" => Some(Self::Deflection),
            "AZIMUTH" | "AZ" => Some(Self::Azimuth),
            _ => None,
        }
    }
    pub fn token(self) -> &'static str {
        match self {
            Self::AngleRight => "ANGLE",
            Self::Deflection => "DEFLECTION",
            Self::Azimuth => "AZIMUTH",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::AngleRight => "Angle right",
            Self::Deflection => "Deflection",
            Self::Azimuth => "Azimuth",
        }
    }
}

/// What a vertical angle reading is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VertKind {
    /// From the zenith (90° is level).
    #[default]
    Zenith,
    /// From the horizontal, up positive.
    Vertical,
}

/// What a distance reading is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DistKind {
    #[default]
    Slope,
    Horizontal,
}

/// One observation from a setup.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation {
    pub target: String,
    /// Radians, as read (the setup's backsight reading is taken off an
    /// angle right).
    pub horiz: f64,
    #[serde(default)]
    pub horiz_kind: HorizKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vert: Option<f64>,
    #[serde(default)]
    pub vert_kind: VertKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dist: Option<f64>,
    #[serde(default)]
    pub dist_kind: DistKind,
    /// Target height.
    #[serde(default)]
    pub ht: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub desc: String,
}

impl Observation {
    pub fn new(target: &str, horiz: f64, kind: HorizKind) -> Self {
        Self { target: target.into(), horiz, horiz_kind: kind, vert: None, vert_kind: VertKind::Zenith, dist: None, dist_kind: DistKind::Slope, ht: 0.0, desc: String::new() }
    }
}

/// An instrument setup.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Setup {
    pub station: String,
    /// The backsight's name (the previous station after the first).
    #[serde(default)]
    pub backsight: String,
    /// The horizontal circle reading on the backsight.
    #[serde(default)]
    pub bs_reading: f64,
    /// Instrument height.
    #[serde(default)]
    pub hi: f64,
    #[serde(default)]
    pub observations: Vec<Observation>,
}

/// A direction reference: a fixed point, or an azimuth.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Reference {
    Point { name: String },
    /// A known azimuth (radians) of the line to `name` (the target the
    /// setup sights; for a loop's start, its last station).
    Azimuth {
        az: f64,
        #[serde(default)]
        name: String,
    },
}

impl Reference {
    /// The target sighted along the reference.
    pub fn name(&self) -> &str {
        match self {
            Reference::Point { name } | Reference::Azimuth { name, .. } => name,
        }
    }
}

/// Reduction and adjustment settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Options {
    pub unit: AngleUnit,
    /// Curvature and refraction on trigonometric levelling.
    pub curvature: bool,
    /// Refraction coefficient.
    pub k: f64,
    /// Angle standard deviation (arc seconds), for least squares.
    pub sigma_angle: f64,
    /// Distance standard deviation: constant (mm) and ppm.
    pub sigma_dist_mm: f64,
    pub sigma_dist_ppm: f64,
}

impl Default for Options {
    fn default() -> Self {
        Self { unit: AngleUnit::Dms, curvature: false, k: 0.13, sigma_angle: 5.0, sigma_dist_mm: 5.0, sigma_dist_ppm: 5.0 }
    }
}

/// A traverse as the project keeps it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Traverse {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub controls: Vec<Control>,
    /// The starting station's backsight: a control, or an azimuth (to
    /// the first setup's backsight).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backsight: Option<Reference>,
    /// In traverse order: setup i's forward station is setup i + 1's.
    #[serde(default)]
    pub setups: Vec<Setup>,
    /// The station the traverse ends on, when it is not the last setup
    /// (or is, and is known): a control closes it, any other name ends an
    /// open traverse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_point: Option<String>,
    /// The closing azimuth: the last station sights this reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_reference: Option<Reference>,
    #[serde(default)]
    pub options: Options,
    /// The last adjustment (RD_TRAVADJUST).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<adjust::Adjusted>,
    /// The COGO point numbers RD_TRAVPOINTS wrote (rewritten on a rerun).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub written: Vec<u32>,
}

impl Traverse {
    pub fn new(name: &str) -> Self {
        Self { name: name.into(), ..Default::default() }
    }

    pub fn control(&self, name: &str) -> Option<&Control> {
        self.controls.iter().find(|c| c.name.eq_ignore_ascii_case(name))
    }

    /// Add or replace a control.
    pub fn set_control(&mut self, c: Control) {
        match self.controls.iter_mut().find(|x| x.name.eq_ignore_ascii_case(&c.name)) {
            Some(x) => *x = c,
            None => self.controls.push(c),
        }
    }

    /// The traverse stations in order: each setup, then the closing point
    /// when the last setup sights it and it is not a setup.
    pub fn stations(&self) -> Vec<String> {
        let mut v: Vec<String> = self.setups.iter().map(|s| s.station.clone()).collect();
        if let Some(c) = &self.close_point {
            if self.setups.last().is_some_and(|s| s.observations.iter().any(|o| o.target.eq_ignore_ascii_case(c))) {
                v.push(c.clone());
            }
        }
        v
    }

    /// The forward observation of setup `i` (to the next station), if any.
    pub fn leg(&self, i: usize) -> Option<usize> {
        let to = match self.setups.get(i + 1) {
            Some(s) => s.station.clone(),
            None => self.close_point.clone()?,
        };
        self.setups[i].observations.iter().position(|o| o.target.eq_ignore_ascii_case(&to))
    }

    /// The closing azimuth observation at the last setup (to the closing
    /// reference's target), if any.
    pub fn closing_obs(&self) -> Option<usize> {
        let name = self.close_reference.as_ref()?.name();
        if name.is_empty() {
            return None;
        }
        let last = self.setups.last()?;
        last.observations.iter().position(|o| o.target.eq_ignore_ascii_case(name))
    }

    /// Is a loop: it ends on its start and the start's backsight is the
    /// last traverse station.
    pub fn is_loop(&self) -> bool {
        let (Some(first), Some(last)) = (self.setups.first(), self.setups.last()) else { return false };
        self.close_point.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(&first.station)) && first.backsight.eq_ignore_ascii_case(&last.station) && self.setups.len() >= 2
    }

    /// The traverse's own checks.
    pub fn check(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("A traverse needs a name".into());
        }
        let first = self.setups.first().ok_or("The traverse has no setups")?;
        if self.control(&first.station).is_none() {
            return Err(format!("The first station '{}' must be a control point (CONTROL={}:x,y[,z], easting first)", first.station, first.station));
        }
        if self.backsight.is_none() {
            return Err(format!("The start '{}' needs a backsight: BS=<control> or BSAZ=<azimuth>", first.station));
        }
        if let Some(Reference::Point { name }) = &self.backsight {
            if self.control(name).is_none() {
                return Err(format!("The backsight '{name}' is not a control point"));
            }
        }
        if let Some(Reference::Point { name }) = &self.close_reference {
            if self.control(name).is_none() {
                return Err(format!("The closing backsight '{name}' is not a control point"));
            }
        }
        for c in &self.controls {
            if !(c.n.is_finite() && c.e.is_finite() && c.z.is_none_or(f64::is_finite)) {
                return Err(format!("Control '{}' has a coordinate that is not a number", c.name));
            }
        }
        for s in &self.setups {
            for o in &s.observations {
                if !o.horiz.is_finite() || o.vert.is_some_and(|v| !v.is_finite()) || o.dist.is_some_and(|d| !(d.is_finite() && d >= 0.0)) || !o.ht.is_finite() {
                    return Err(format!("{} → {}: a reading is not a number (or a negative distance)", s.station, o.target));
                }
            }
            if !s.hi.is_finite() {
                return Err(format!("{}: HI is not a number", s.station));
            }
        }
        Ok(())
    }

    /// How many observations it holds, and of them sideshots.
    pub fn counts(&self) -> (usize, usize) {
        let all: usize = self.setups.iter().map(|s| s.observations.len()).sum();
        let mut side = 0;
        for (i, s) in self.setups.iter().enumerate() {
            let leg = self.leg(i);
            let close = (i + 1 == self.setups.len()).then(|| self.closing_obs()).flatten();
            side += (0..s.observations.len()).filter(|k| Some(*k) != leg && Some(*k) != close).count();
        }
        (all, side)
    }
}

// ── Files ───────────────────────────────────────────────────────────────

/// `<project>/survey`.
pub fn root(dir: &Path) -> PathBuf {
    dir.join("survey")
}

pub fn path(dir: &Path, name: &str) -> PathBuf {
    root(dir).join(format!("{}.json", crate::names::file_stem(name.trim())))
}

/// Every traverse of the project by name; unreadable files are skipped.
pub fn all(dir: &Path) -> Vec<Traverse> {
    let mut out: Vec<Traverse> = crate::names::sorted_paths(&root(dir))
        .into_iter()
        .filter(|f| f.is_file() && f.extension().is_some_and(|e| e == "json"))
        .filter_map(|f| std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str::<Traverse>(&t).ok()))
        .collect();
    out.sort_by_key(|t| t.name.to_lowercase());
    out
}

pub fn names(dir: &Path) -> Vec<String> {
    all(dir).into_iter().map(|t| t.name).collect()
}

/// The traverse `name` means (`_` for a space).
pub fn find(dir: &Path, name: &str) -> Result<Traverse, String> {
    let mut list = all(dir);
    let names: Vec<&str> = list.iter().map(|t| t.name.as_str()).collect();
    let typed = name.trim();
    let i = crate::names::find_named(&names, typed).or_else(|| crate::names::find_named(&names, &typed.replace('_', " ")));
    match i {
        Some(i) => Ok(list.swap_remove(i)),
        None if list.is_empty() => Err(format!("No traverse named '{typed}' (the project has none; make one with RD_TRAVERSE)")),
        None => Err(format!("No traverse named '{typed}' (traverses: {})", names.join(", "))),
    }
}

pub fn save(dir: &Path, t: &Traverse) -> Result<PathBuf, String> {
    let p = path(dir, &t.name);
    crate::names::check_file_free(&p, &t.name, "traverse")?;
    crate::project::write_json(&p, t)?;
    Ok(p)
}

/// Delete traverse `name`: its file moves to `survey/deleted/`.
pub fn delete(dir: &Path, name: &str) -> Result<(), String> {
    let from = path(dir, name);
    let bin = root(dir).join("deleted");
    std::fs::create_dir_all(&bin).map_err(|e| format!("Cannot create {}: {e}", bin.display()))?;
    let to = bin.join(format!("{}.json", crate::names::file_stem(name)));
    crate::history::rename(&from, &to).map_err(|e| format!("Cannot move {}: {e}", from.display()))
}

#[cfg(test)]
mod tests;
