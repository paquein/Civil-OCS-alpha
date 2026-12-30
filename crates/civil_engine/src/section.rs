// SPDX-License-Identifier: LGPL-2.1-or-later
//! Sample lines and surface sections. Ported from Road
//! `freecad/road/objects/region.py` (© Hakan Seven): a region's stations
//! come from the alignment's station generator, and each guide line runs
//! from `left` metres left of the alignment to `right` metres right of it.
//! Civil 3D calls the set a sample line group and samples surfaces along
//! each line into sections; Road draws the lines only.

use serde::{Deserialize, Serialize};

use crate::alignment::{fmt_station, Alignment, Increments, Side};
use crate::surface::{sample_chords, Tin, TinIndex};
use crate::{err, Point, Result};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SampleLines {
    pub name: String,
    pub alignment: String,
    /// Displayed start and end stations; the alignment's ends when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<f64>,
    pub inc_tangent: f64,
    pub inc_curve: f64,
    pub inc_spiral: f64,
    pub at_geometry: bool,
    pub left: f64,
    pub right: f64,
    /// Stations added by hand (Civil 3D's "at a station").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra: Vec<f64>,
}

impl SampleLines {
    /// Road's region defaults: every 10 m, at geometry points, 20 m each side.
    pub fn new(name: &str, alignment: &str) -> Self {
        Self {
            name: name.into(),
            alignment: alignment.into(),
            start: None,
            end: None,
            inc_tangent: 10.0,
            inc_curve: 10.0,
            inc_spiral: 10.0,
            at_geometry: true,
            left: 20.0,
            right: 20.0,
            extra: Vec::new(),
        }
    }

    /// Sorted displayed stations of the lines.
    pub fn stations(&self, a: &Alignment) -> Result<Vec<f64>> {
        if !(self.left >= 0.0 && self.right >= 0.0 && self.left + self.right > 0.0) {
            return err("Sample line widths must be positive");
        }
        let inc = Increments { line: self.inc_tangent, curve: self.inc_curve, spiral: self.inc_spiral };
        // A stored FROM/TO that an equation added later puts in a gap names
        // the group and what to change (generate_stations refuses it too).
        for (opt, s) in [("FROM", self.start), ("TO", self.end)].into_iter().filter_map(|(k, s)| Some((k, s?))) {
            if let Some(e) = a.equation_gap(s) {
                return err(format!(
                    "Sample line group '{}': its {opt} station {} is in the gap of a station equation ({} to {}); change {opt}= (RD_SAMPLELINES) or the equation (RD_ALIGNSTATION)",
                    self.name,
                    fmt_station(s),
                    fmt_station(e.sta_back),
                    fmt_station(e.sta_ahead)
                ));
            }
        }
        let mut out = a.generate_stations(self.start, self.end, inc, self.at_geometry)?;
        let (s0, s1) = (a.sta_start, a.built_sta_end());
        for &s in &self.extra {
            if !s.is_finite() {
                return err(format!("Station {s} is not a number"));
            }
            if s < s0 - 1e-9 || s > s1 + 1e-9 {
                return err(format!("Station {s} is outside the alignment ({s0} to {s1})"));
            }
            if let Some(e) = a.equation_gap(s) {
                return err(format!(
                    "Sample line group '{}': ADD station {} is in the gap of a station equation ({} to {}); change ADD= (RD_SAMPLELINES) or the equation (RD_ALIGNSTATION)",
                    self.name,
                    fmt_station(s),
                    fmt_station(e.sta_back),
                    fmt_station(e.sta_ahead)
                ));
            }
            out.push(s);
        }
        out.sort_by(f64::total_cmp);
        out.dedup_by(|x, y| (*x - *y).abs() < 1e-6);
        Ok(out)
    }

    /// One line per station: (station, left end, centre, right end).
    pub fn lines(&self, a: &Alignment) -> Result<Vec<SampleLine>> {
        self.stations(a)?.into_iter().map(|station| line_at(a, station, self.left, self.right)).collect()
    }
}

/// The guide line at displayed `station`, `left` metres left of the
/// alignment to `right` metres right of it.
pub fn line_at(a: &Alignment, station: f64, left: f64, right: f64) -> Result<SampleLine> {
    // Road nudges the end station 1 µm inside the alignment;
    // station lookups here accept the exact end.
    let (c, v) = a.orthogonal_at_station(station, Side::Left)?;
    let l = Point::new(c.n + v.n * left, c.e + v.e * left);
    let r = Point::new(c.n - v.n * right, c.e - v.e * right);
    Ok(SampleLine { station, left: l, center: c, right: r })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SampleLine {
    pub station: f64,
    pub left: Point,
    pub center: Point,
    pub right: Point,
}

impl SampleLine {
    /// Section of a surface: runs of (offset, elevation), right positive.
    pub fn section(&self, idx: &TinIndex) -> Vec<Vec<(f64, f64)>> {
        let (l, r) = (self.center.distance(self.left), self.center.distance(self.right));
        let chords = [(-l, self.left), (0.0, self.center), (r, self.right)];
        let mut runs = sample_chords(idx, &chords);
        // The centre vertex can repeat a crossing on a triangle edge.
        for run in &mut runs {
            run.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-9);
        }
        runs
    }
}

/// Elevation of a section at `offset`, interpolated; `None` off the surface.
pub fn elevation_at(runs: &[Vec<(f64, f64)>], offset: f64) -> Option<f64> {
    for run in runs {
        for w in run.windows(2) {
            let ((o0, z0), (o1, z1)) = (w[0], w[1]);
            if offset >= o0 - 1e-9 && offset <= o1 + 1e-9 {
                let t = if o1 > o0 { (offset - o0) / (o1 - o0) } else { 0.0 };
                return Some(z0 + t * (z1 - z0));
            }
        }
    }
    None
}

/// Sections of every surface along every line.
pub fn sections<'a>(lines: &[SampleLine], surfaces: &[(&'a str, &Tin)]) -> Vec<Vec<(&'a str, Vec<Vec<(f64, f64)>>)>> {
    let idx: Vec<_> = surfaces.iter().map(|(n, t)| (*n, TinIndex::new(t))).collect();
    lines.iter().map(|l| idx.iter().map(|(n, i)| (*n, l.section(i))).collect()).collect()
}

/// Area below `top` and above `bottom` where both exist (Road's
/// `area_between` for one top and one bottom, done exactly on polylines).
/// Each is a list of runs of (offset, elevation) with increasing offsets.
pub fn area_between(top: &[Vec<(f64, f64)>], bottom: &[Vec<(f64, f64)>]) -> f64 {
    let mut xs: Vec<f64> = top.iter().chain(bottom).flatten().map(|p| p.0).collect();
    xs.sort_by(f64::total_cmp);
    xs.dedup_by(|a, b| (*a - *b).abs() < 1e-12);
    let mut area = 0.0;
    for w in xs.windows(2) {
        let (x0, x1) = (w[0], w[1]);
        let m = (x0 + x1) / 2.0;
        if elevation_at(top, m).is_none() || elevation_at(bottom, m).is_none() {
            continue;
        }
        // Both are straight between consecutive breakpoints.
        let d = |x: f64| elevation_at(top, x).unwrap_or(f64::NAN) - elevation_at(bottom, x).unwrap_or(f64::NAN);
        let (d0, d1) = (d(x0), d(x1));
        let h = x1 - x0;
        area += if d0 >= 0.0 && d1 >= 0.0 {
            (d0 + d1) / 2.0 * h
        } else if d0 > 0.0 {
            d0 * d0 / (d0 - d1) * h / 2.0
        } else if d1 > 0.0 {
            d1 * d1 / (d1 - d0) * h / 2.0
        } else {
            0.0
        };
    }
    area
}

/// The net of a cut and a fill volume, the one rule for every net the
/// project prints (user, 2026-12-02): **fill − cut**, fill positive, so
/// a site that needs material brought in reads `+` and one with material
/// left over reads `−`. Surface volumes and gradings always read this
/// way; Earthwork, the volume table and the reports read cut − fill and
/// did not say so. A balanced pair is `0`, never `-0`.
pub fn net(cut: f64, fill: f64) -> f64 {
    let n = fill - cut;
    if n == 0.0 { 0.0 } else { n }
}

/// One row of an earthwork table (Civil 3D's average end area method).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolumeRow {
    pub station: f64,
    pub cut_area: f64,
    pub fill_area: f64,
    pub cut: f64,
    pub fill: f64,
    pub cum_cut: f64,
    pub cum_fill: f64,
}

/// Volumes between consecutive (station, cut area, fill area) rows.
pub fn average_end_area(areas: &[(f64, f64, f64)]) -> Vec<VolumeRow> {
    let mut out: Vec<VolumeRow> = Vec::new();
    for &(station, cut_area, fill_area) in areas {
        let (cut, fill) = match out.last() {
            Some(p) => {
                let l = station - p.station;
                ((p.cut_area + cut_area) / 2.0 * l, (p.fill_area + fill_area) / 2.0 * l)
            }
            None => (0.0, 0.0),
        };
        let (cc, cf) = out.last().map_or((0.0, 0.0), |p| (p.cum_cut, p.cum_fill));
        out.push(VolumeRow { station, cut_area, fill_area, cut, fill, cum_cut: cc + cut, cum_fill: cf + fill });
    }
    out
}
