// SPDX-License-Identifier: LGPL-2.1-or-later
//! Station equations and station lists.
//! Ported from Road `freecad/road/geometry/alignment/alignment.py` (© Hakan Seven).

use super::data::{AlignmentData, StaEquationData};
use super::{fmt_station, Alignment};
use crate::{err, Result};

/// A station equation: at internal station `sta_internal`, the displayed
/// station jumps from `sta_back` to `sta_ahead`.
#[derive(Debug, Clone, PartialEq)]
pub struct StaEquation {
    pub sta_back: f64,
    pub sta_ahead: f64,
    pub sta_internal: f64,
    pub desc: Option<String>,
}

impl StaEquation {
    pub fn adjustment(&self) -> f64 {
        self.sta_ahead - self.sta_back
    }
}

pub(super) fn parse_equations(list: &[StaEquationData]) -> Result<Vec<StaEquation>> {
    // A hand-edited file can carry anything; a non-finite equation would
    // make every station through it NaN and sort unpredictably.
    for (i, d) in list.iter().enumerate() {
        let internal = d.sta_internal.unwrap_or(d.sta_back);
        if !(d.sta_back.is_finite() && d.sta_ahead.is_finite() && internal.is_finite()) {
            return err(format!(
                "Station equation {} ({} to {}, internal {}) needs finite numbers",
                i + 1,
                d.sta_back,
                d.sta_ahead,
                internal
            ));
        }
    }
    let mut eqs: Vec<StaEquation> = list
        .iter()
        .map(|d| StaEquation {
            sta_back: d.sta_back,
            sta_ahead: d.sta_ahead,
            sta_internal: d.sta_internal.unwrap_or(d.sta_back),
            desc: d.desc.clone(),
        })
        .collect();
    eqs.sort_by(|a, b| a.sta_internal.total_cmp(&b.sta_internal));
    for w in eqs.windows(2) {
        if w[0].sta_internal >= w[1].sta_internal {
            return err(format!(
                "Station equations must be in ascending order: {} >= {}",
                w[0].sta_internal, w[1].sta_internal
            ));
        }
    }
    Ok(eqs)
}

/// Station increments per element type (Road's `increments` dict).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Increments {
    pub line: f64,
    pub curve: f64,
    pub spiral: f64,
}

impl Increments {
    pub const fn all(step: f64) -> Self {
        Self { line: step, curve: step, spiral: step }
    }

    fn for_type(&self, type_name: &str) -> f64 {
        match type_name {
            "Line" => self.line,
            "Curve" => self.curve,
            "Spiral" => self.spiral,
            _ => 10.0,
        }
    }
}

impl Default for Increments {
    fn default() -> Self {
        Self::all(10.0)
    }
}

impl Alignment {
    /// Displayed station → internal (continuous) station.
    pub fn station_to_internal(&self, station: f64) -> f64 {
        let mut internal = station;
        for eq in &self.station_equations {
            if station < eq.sta_back {
                break;
            } else if station >= eq.sta_ahead {
                internal = eq.sta_internal + (station - eq.sta_ahead);
            } else {
                // Inside the gap of an equation: Road maps it to the equation point.
                internal = eq.sta_internal;
                break;
            }
        }
        internal
    }

    /// The station equation whose gap `station` falls in: displayed stations
    /// between its back and ahead values. Such a station does not exist on
    /// the alignment (it maps to the equation point), so it is not a place
    /// for a sample line, a corridor section or a label.
    pub fn equation_gap(&self, station: f64) -> Option<&StaEquation> {
        self.station_equations.iter().find(|e| station > e.sta_back + 1e-9 && station < e.sta_ahead - 1e-9)
    }

    /// Whether displayed `station` falls in the gap of a station equation
    /// (see [`Self::equation_gap`]).
    pub fn in_equation_gap(&self, station: f64) -> bool {
        self.equation_gap(station).is_some()
    }

    /// Internal (continuous) station → displayed station.
    pub fn internal_to_station(&self, internal: f64) -> f64 {
        let mut station = internal;
        for eq in &self.station_equations {
            if internal < eq.sta_internal {
                break;
            }
            station = eq.sta_ahead + (internal - eq.sta_internal);
        }
        station
    }

    /// Sorted, unique displayed stations from `start` to `end` (default: the
    /// whole alignment, ending where the geometry does): both ends, every element start/end when
    /// `at_geometry_points`, and multiples of each element type's increment.
    pub fn generate_stations(
        &self,
        start: Option<f64>,
        end: Option<f64>,
        inc: Increments,
        at_geometry_points: bool,
    ) -> Result<Vec<f64>> {
        let (align_start, align_end) = (self.sta_start, self.sta_end());
        let start = start.unwrap_or(align_start);
        // The stated end can lie past the geometry (LandXML length="220.05"
        // on a 220.044 line): no point exists there, so the whole alignment,
        // or an end typed between the two, stops where the geometry does.
        // Road reads past it and fails; equal ends, Road's case, are unchanged.
        let built = self.built_sta_end();
        let i = |s: f64| self.station_to_internal(s);
        let end = match end {
            Some(e) if !(i(e) > i(built) + 1e-9 && i(e) <= i(align_end) + 1e-9) => e,
            _ => built,
        };
        if !start.is_finite() || !end.is_finite() {
            return err(format!("Station range ({start} to {end}) needs finite stations"));
        }
        for s in [start, end] {
            if self.in_equation_gap(s) {
                return err(format!("Station {} is in the gap of a station equation", fmt_station(s)));
            }
        }
        if start > end {
            return err(format!("start_station ({start}) must be <= end_station ({end})"));
        }
        if start < align_start || end > align_end {
            return err(format!(
                "Station range ({} to {}) outside alignment range ({} to {})",
                fmt_station(start),
                fmt_station(end),
                fmt_station(align_start),
                fmt_station(align_end)
            ));
        }
        for (name, v) in [("Line", inc.line), ("Curve", inc.curve), ("Spiral", inc.spiral)] {
            if !(v.is_finite() && v > 0.0) {
                return err(format!("Increment for {name} must be positive, got {v}"));
            }
        }
        // An increment small enough to make billions of stations (a typo,
        // or a damaged sample-line file) is refused before the loop builds
        // them until the process dies.
        const MAX_STATIONS: f64 = 1e6;
        for (name, v) in [("Line", inc.line), ("Curve", inc.curve), ("Spiral", inc.spiral)] {
            if (end - start) / v > MAX_STATIONS {
                return err(format!("Increment for {name} ({v} m) is too small: more than {MAX_STATIONS} stations"));
            }
        }

        let mut out = vec![start, end];
        for e in &self.elements {
            let e_start = e.sta_start();
            let e_start_int = self.station_to_internal(e_start);
            let e_end_int = e_start_int + e.length();
            let e_end = self.internal_to_station(e_end_int);

            if at_geometry_points {
                out.extend([e_start, e_end].into_iter().filter(|s| (start..=end).contains(s)));
            }
            if e_end < start || e_start > end {
                continue;
            }
            let step = inc.for_type(e.type_name());
            // Accumulated like Road's `current_station += increment`, so the
            // floating-point values match.
            let mut s = (start / step).ceil() * step;
            while s <= end {
                let s_int = self.station_to_internal(s);
                if e_start_int <= s_int && s_int <= e_end_int {
                    out.push(s);
                }
                s += step;
            }
        }
        // Road keeps the multiples that land in an equation's gap (they map
        // to the equation point); the golden station lists have them, so
        // they stay (see docs/volumes-hunt.md).
        out.sort_by(f64::total_cmp);
        out.dedup();
        Ok(out)
    }
}

/// A station equation by where it is: `at` metres from the start of the
/// alignment, where the station becomes `ahead`.
#[derive(Debug, Clone, PartialEq)]
pub struct EquationAt {
    pub at: f64,
    pub ahead: f64,
    pub desc: Option<String>,
}

impl Alignment {
    /// The equations as distances from the start.
    pub fn equations_at(&self) -> Vec<EquationAt> {
        let s0 = self.station_to_internal(self.sta_start);
        self.station_equations
            .iter()
            .map(|e| EquationAt { at: e.sta_internal - s0, ahead: e.sta_ahead, desc: e.desc.clone() })
            .collect()
    }
}

/// `d` with a new start station and equations (Civil 3D's Station Control).
/// Equations stay where they are along the alignment; each one's back
/// station is what the stationing before it gives there. Element stations
/// are recomputed.
pub fn restation(d: &AlignmentData, sta_start: f64, eqs: &[EquationAt]) -> Result<AlignmentData> {
    let old = Alignment::new(d)?;
    let length = old.length;
    let mut eqs = eqs.to_vec();
    eqs.sort_by(|a, b| a.at.total_cmp(&b.at));
    let mut out = Vec::new();
    // Station and internal station where the current stationing started.
    let (mut sta, mut at) = (sta_start, 0.0);
    for (i, e) in eqs.iter().enumerate() {
        if !(e.at > 1e-9 && e.at < length - 1e-9) {
            return err(format!("Station equation {} is {:.3} m along, outside the alignment (0 to {length:.3} m)", i + 1, e.at));
        }
        if i > 0 && e.at - eqs[i - 1].at < 1e-6 {
            return err(format!("Two station equations at {:.3} m", e.at));
        }
        out.push(StaEquationData {
            sta_back: sta + (e.at - at),
            sta_ahead: e.ahead,
            sta_internal: Some(sta_start + e.at),
            desc: e.desc.clone(),
        });
        (sta, at) = (e.ahead, e.at);
    }
    let mut new = AlignmentData { sta_start: Some(sta_start), sta_equations: out, length: None, ..d.clone() };
    for el in &mut new.coord_geom {
        match el {
            super::ElementData::Line(l) => l.sta_start = None,
            super::ElementData::Curve(c) => c.sta_start = None,
            super::ElementData::Spiral(s) => s.sta_start = None,
        }
    }
    // Design speeds stay where they are along the alignment, as equations do.
    let b = Alignment::new(&AlignmentData { design_speeds: Vec::new(), ..new.clone() })?;
    new.design_speeds = old
        .speeds_along()
        .into_iter()
        .map(|(at, v)| super::DesignSpeed { station: b.internal_to_station(b.internal_start() + at), speed_kmh: v })
        .collect();
    Alignment::new(&new)?;
    Ok(new)
}
