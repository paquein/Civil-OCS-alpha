// SPDX-License-Identifier: LGPL-2.1-or-later
//! Vertical profiles: PVIs with optional vertical curves, elevation and
//! grade at a station.
//! Ported from Road `freecad/road/geometry/profile/` (© Hakan Seven).
//!
//! Differences from Road:
//! - Unsymmetrical parabolas use the standard formula (two parabolas
//!   meeting at the PVI with the mid-ordinate e = Lin·Lout·Δg / 2L). Road's
//!   formula gives two different elevations at the PVI.
//! - Overlapping vertical curves are an error; Road builds a tangent of
//!   negative length between them.

use serde::{Deserialize, Serialize};

use crate::{err, Result};

/// A vertical curve at a PVI, as LandXML describes it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum VCurve {
    /// Symmetric parabola, by length or K (length per % of grade change).
    #[serde(rename = "ParaCurve")]
    Parabola {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        k: Option<f64>,
    },
    /// Unsymmetrical parabola: lengths before and after the PVI.
    #[serde(rename = "UnsymParaCurve", rename_all = "camelCase")]
    Unsymmetric { length_in: f64, length_out: f64 },
    /// Circular curve, by length or radius. Elevations use the parabola
    /// through the same tangent points, as Road does (within a millimetre
    /// of the circle at road grades).
    #[serde(rename = "CircCurve")]
    Circular {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        radius: Option<f64>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Pvi {
    pub station: f64,
    pub elevation: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curve: Option<VCurve>,
}

impl Pvi {
    pub fn new(station: f64, elevation: f64) -> Self {
        Self { station, elevation, curve: None }
    }
}

/// Where a profile's PVIs came from.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Source {
    /// Laid out or imported (LandXML `ProfAlign`): a design profile.
    #[default]
    Layout,
    /// Sampled from a surface (LandXML `ProfSurf`, or `RD_PROFILESURF`),
    /// at an offset from the alignment (Civil 3D's offset profiles).
    Surface {
        surface: String,
        #[serde(default)]
        offset: f64,
    },
}

/// An offset profile's link to the profile it follows (Civil 3D's
/// dynamic offset profiles): the parent's PVIs and curves, `dz` higher.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProfileLink {
    pub parent: String,
    pub dz: f64,
}

/// A superimposed profile's link (Civil 3D's Superimpose Profile): the
/// source `profile` of alignment `alignment`, carried square across to this
/// profile's alignment and rebuilt when either changes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SuperimposeLink {
    pub profile: String,
    pub alignment: String,
}

/// A profile as stored in the project (`profile/<alignment>/<name>.json`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProfileData {
    pub name: String,
    pub alignment: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desc: Option<String>,
    #[serde(default)]
    pub source: Source,
    pub pvis: Vec<Pvi>,
    /// Station ranges with no elevation (a surface profile off the surface).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<[f64; 2]>,
    /// Set when it follows another profile of the alignment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset_of: Option<ProfileLink>,
    /// Set when it is another alignment's profile superimposed on this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superimposed_of: Option<SuperimposeLink>,
}

impl ProfileData {
    /// A surface profile from sampled runs; the gaps lie between them.
    pub fn from_runs(name: &str, alignment: &str, source: Source, runs: &[Vec<(f64, f64)>]) -> Result<Self> {
        // A run with no samples is no run: it has no ends to leave a gap between.
        let runs: Vec<&Vec<(f64, f64)>> = runs.iter().filter(|r| !r.is_empty()).collect();
        if runs.is_empty() {
            return err("The alignment does not cross the surface");
        }
        let pvis = runs.iter().copied().flatten().map(|&(s, z)| Pvi::new(s, z)).collect();
        let gaps = runs.windows(2).map(|w| [w[0][w[0].len() - 1].0, w[1][0].0]).collect();
        let data = Self { name: name.to_owned(), alignment: alignment.to_owned(), desc: None, source, pvis, gaps, ..Default::default() };
        // Runs from a corrupt surface can carry non-finite elevations, and
        // two runs that touch repeat a station: a profile that cannot be
        // drawn is not saved as one.
        data.profile()?;
        Ok(data)
    }

    pub fn profile(&self) -> Result<Profile> {
        let mut p = Profile::new(&self.pvis)?;
        p.gaps = self.gaps.clone();
        Ok(p)
    }
}

/// One piece of a profile between two stations.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Element {
    Tangent { s0: f64, z0: f64, s1: f64, z1: f64 },
    /// A parabola from s0 to s1 with grades g1 → g2. `pvi` is the PVI
    /// station and elevation; `lin`/`lout` the lengths either side (equal
    /// for a symmetric curve).
    Parabola { pvi: (f64, f64), g1: f64, g2: f64, lin: f64, lout: f64 },
}

impl Element {
    pub fn range(&self) -> (f64, f64) {
        match *self {
            Self::Tangent { s0, s1, .. } => (s0, s1),
            Self::Parabola { pvi, lin, lout, .. } => (pvi.0 - lin, pvi.0 + lout),
        }
    }

    /// Elevation and grade at a station inside the element.
    pub fn at(&self, s: f64) -> (f64, f64) {
        match *self {
            Self::Tangent { s0, z0, s1, z1 } => {
                let g = if s1 > s0 { (z1 - z0) / (s1 - s0) } else { 0.0 };
                (z0 + g * (s - s0), g)
            }
            Self::Parabola { pvi, g1, g2, lin, lout } => {
                let l = lin + lout;
                let dg = g2 - g1;
                let bvc = pvi.0 - lin;
                if (lin - lout).abs() < 1e-12 {
                    let x = s - bvc;
                    (pvi.1 - lin * g1 + g1 * x + dg * x * x / (2.0 * l), g1 + dg * x / l)
                } else {
                    let e = lin * lout * dg / (2.0 * l);
                    // A side of zero length (a LandXML UnsymParaCurve may
                    // state one): that side is the straight tangent, not a
                    // division by zero.
                    if s <= pvi.0 {
                        if lin <= 0.0 {
                            return (pvi.1 + g1 * (s - pvi.0), g1);
                        }
                        let x = s - bvc;
                        (pvi.1 + g1 * (s - pvi.0) + e * (x / lin).powi(2), g1 + 2.0 * e * x / (lin * lin))
                    } else {
                        if lout <= 0.0 {
                            return (pvi.1 + g2 * (s - pvi.0), g2);
                        }
                        let x = pvi.0 + lout - s;
                        (pvi.1 + g2 * (s - pvi.0) + e * (x / lout).powi(2), g2 - 2.0 * e * x / (lout * lout))
                    }
                }
            }
        }
    }
}

/// A profile ready to query.
#[derive(Debug, Clone)]
pub struct Profile {
    pub elements: Vec<Element>,
    /// Open station ranges with no elevation.
    pub gaps: Vec<[f64; 2]>,
}

/// Why a PVI list doesn't make a profile, with its (internal) stations, so
/// a caller can name them as displayed stations.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ProfileIssue {
    TooFew,
    /// A PVI station that is not a finite number (a corrupt file).
    BadStation(f64),
    /// A PVI elevation that is not a finite number: every elevation drawn
    /// from the profile would be NaN.
    BadElevation(f64),
    NotIncreasing(f64, f64),
    NoLengthOrK(f64),
    NoLengthOrRadius(f64),
    BadLength(f64),
    Overlap(f64),
}

impl ProfileIssue {
    /// The message, with stations written by `show`.
    pub fn message(&self, show: &dyn Fn(f64) -> String) -> String {
        match *self {
            Self::TooFew => "A profile needs at least 2 PVIs".into(),
            Self::BadStation(s) => format!("The PVI at station {} has a station that is not a finite number", show(s)),
            Self::BadElevation(s) => format!("The PVI at station {} has an elevation that is not a finite number", show(s)),
            Self::NotIncreasing(a, b) => format!("PVI stations must increase ({} then {})", show(a), show(b)),
            Self::NoLengthOrK(s) => format!("The curve at station {} has no length or K", show(s)),
            Self::NoLengthOrRadius(s) => format!("The curve at station {} has no length or radius", show(s)),
            Self::BadLength(s) => format!("The curve at station {} has a bad length", show(s)),
            Self::Overlap(s) => format!("The vertical curve at station {} overlaps the next or previous one", show(s)),
        }
    }
}

/// Stations as plain numbers, 3 decimals (for messages with no alignment).
pub fn plain_station(s: f64) -> String {
    format!("{s:.3}")
}

/// How far (m) past its first or last PVI a profile still gives an
/// elevation, along its end grade.
pub const END_TOLERANCE: f64 = 0.001;

impl Profile {
    /// Build the elements: tangents between curves, as Road does.
    pub fn new(pvis: &[Pvi]) -> Result<Self> {
        Self::build(pvis).map_err(|e| crate::Error(e.message(&plain_station)))
    }

    /// As `new`, with the reason as a `ProfileIssue`.
    pub fn build(pvis: &[Pvi]) -> std::result::Result<Self, ProfileIssue> {
        if pvis.len() < 2 {
            return Err(ProfileIssue::TooFew);
        }
        // A non-finite station or elevation (a corrupt file, or an
        // overflowing exponent) would make NaN grades and elevations, or an
        // endless polyline between infinite stations: refuse it, as the
        // LandXML import does.
        if let Some(q) = pvis.iter().find(|q| !q.station.is_finite()) {
            return Err(ProfileIssue::BadStation(q.station));
        }
        if let Some(q) = pvis.iter().find(|q| !q.elevation.is_finite()) {
            return Err(ProfileIssue::BadElevation(q.station));
        }
        for w in pvis.windows(2) {
            if !(w[1].station > w[0].station) {
                return Err(ProfileIssue::NotIncreasing(w[0].station, w[1].station));
            }
        }
        let grade = |a: &Pvi, b: &Pvi| (b.elevation - a.elevation) / (b.station - a.station);
        let mut elements = Vec::new();
        let mut last = (pvis[0].station, pvis[0].elevation);
        for i in 1..pvis.len() - 1 {
            let p = pvis[i];
            let (g1, g2) = (grade(&pvis[i - 1], &p), grade(&p, &pvis[i + 1]));
            let dg = g2 - g1;
            let (lin, lout) = match p.curve {
                None => {
                    elements.push(Element::Tangent { s0: last.0, z0: last.1, s1: p.station, z1: p.elevation });
                    last = (p.station, p.elevation);
                    continue;
                }
                Some(VCurve::Parabola { length: Some(l), .. }) => (l / 2.0, l / 2.0),
                Some(VCurve::Parabola { k: Some(k), .. }) => {
                    let l = k * (dg * 100.0).abs();
                    (l / 2.0, l / 2.0)
                }
                Some(VCurve::Parabola { .. }) => return Err(ProfileIssue::NoLengthOrK(p.station)),
                Some(VCurve::Unsymmetric { length_in, length_out }) => (length_in, length_out),
                Some(VCurve::Circular { length: Some(l), .. }) => (l / 2.0, l / 2.0),
                Some(VCurve::Circular { radius: Some(r), .. }) => {
                    let l = r * (g2.atan() - g1.atan()).abs();
                    (l / 2.0, l / 2.0)
                }
                Some(VCurve::Circular { .. }) => return Err(ProfileIssue::NoLengthOrRadius(p.station)),
            };
            if !(lin >= 0.0 && lout >= 0.0 && lin.is_finite() && lout.is_finite()) {
                return Err(ProfileIssue::BadLength(p.station));
            }
            if lin + lout < 1e-9 {
                elements.push(Element::Tangent { s0: last.0, z0: last.1, s1: p.station, z1: p.elevation });
                last = (p.station, p.elevation);
                continue;
            }
            let curve = Element::Parabola { pvi: (p.station, p.elevation), g1, g2, lin, lout };
            let (s0, s1) = curve.range();
            if s0 < last.0 - 1e-9 || s1 > pvis[i + 1].station + 1e-9 {
                return Err(ProfileIssue::Overlap(p.station));
            }
            elements.push(Element::Tangent { s0: last.0, z0: last.1, s1: s0, z1: curve.at(s0).0 });
            elements.push(curve);
            last = (s1, curve.at(s1).0);
        }
        let end = pvis[pvis.len() - 1];
        elements.push(Element::Tangent { s0: last.0, z0: last.1, s1: end.station, z1: end.elevation });
        Ok(Self { elements, gaps: Vec::new() })
    }

    pub fn start(&self) -> f64 {
        self.elements[0].range().0
    }

    pub fn end(&self) -> f64 {
        self.elements[self.elements.len() - 1].range().1
    }

    fn find(&self, s: f64) -> Option<&Element> {
        if self.gaps.iter().any(|g| g[0] < s && s < g[1]) {
            return None;
        }
        self.elements.iter().find(|e| {
            let (a, b) = e.range();
            a - 1e-9 <= s && s <= b + 1e-9
        })
    }

    /// Elevation at internal station `s`. Up to `END_TOLERANCE` beyond the
    /// first or last PVI (rounding in LandXML or typed stations leaves a
    /// profile a fraction of a millimetre short of its alignment), the end
    /// grade is extended.
    pub fn elevation_at(&self, s: f64) -> Option<f64> {
        self.at_extended(s).map(|v| v.0)
    }

    pub fn grade_at(&self, s: f64) -> Option<f64> {
        self.at_extended(s).map(|v| v.1)
    }

    fn at_extended(&self, s: f64) -> Option<(f64, f64)> {
        if let Some(e) = self.find(s) {
            return Some(e.at(s));
        }
        let (first, last) = (self.elements.first()?, self.elements.last()?);
        let (a, b) = (first.range().0, last.range().1);
        let (e, end) = if s < a && a - s <= END_TOLERANCE {
            (first, a)
        } else if s > b && s - b <= END_TOLERANCE {
            (last, b)
        } else {
            return None;
        };
        let (z, g) = e.at(end);
        Some((z + g * (s - end), g))
    }

    /// The profile as polylines of (station, elevation), one per run
    /// between gaps; curves in pieces of at most `step`.
    pub fn polylines(&self, step: f64) -> Vec<Vec<(f64, f64)>> {
        let mut out: Vec<Vec<(f64, f64)>> = vec![Vec::new()];
        for e in &self.elements {
            let (a, b) = e.range();
            let n = match e {
                Element::Tangent { .. } => 1,
                Element::Parabola { .. } => ((b - a) / step).ceil().max(1.0).min(crate::alignment::MAX_STROKE_PIECES) as usize,
            };
            for k in 0..=n {
                let s = a + (b - a) * k as f64 / n as f64;
                let run = out.last_mut().unwrap();
                if run.last().is_some_and(|l| s - l.0 < 1e-9) {
                    continue;
                }
                if run.last().is_some_and(|l| self.gaps.iter().any(|g| l.0 <= g[0] + 1e-9 && s >= g[1] - 1e-9)) {
                    out.push(Vec::new());
                }
                out.last_mut().unwrap().push((s, e.at(s).0));
            }
        }
        out.retain(|r| r.len() >= 2);
        out
    }
}

/// One PVI of a profile with its vertical curve figures (Civil 3D's PVI
/// table / profile report).
#[derive(Debug, Clone, PartialEq)]
pub struct PviRow {
    pub station: f64,
    pub elevation: f64,
    /// Grades in and out (as fractions); `None` at the ends.
    pub grade_in: Option<f64>,
    pub grade_out: Option<f64>,
    pub curve: Option<CurveRow>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CurveRow {
    pub kind: &'static str,
    pub length: f64,
    /// Lengths before and after the PVI (equal unless unsymmetric).
    pub lin: f64,
    pub lout: f64,
    /// A circular curve's radius (given, or from its length).
    pub radius: Option<f64>,
    /// Length per percent of grade change; infinite with no change.
    pub k: f64,
    pub bvc: (f64, f64),
    pub evc: (f64, f64),
    /// Where the grade is zero on the curve (crest or sag point).
    pub high_low: Option<(f64, f64)>,
}

/// The PVI table of a profile.
pub fn pvi_report(pvis: &[Pvi]) -> Result<Vec<PviRow>> {
    let prof = Profile::new(pvis)?;
    let n = pvis.len();
    let grade = |a: &Pvi, b: &Pvi| (b.elevation - a.elevation) / (b.station - a.station);
    Ok(pvis
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let grade_in = (i > 0).then(|| grade(&pvis[i - 1], p));
            let grade_out = (i + 1 < n).then(|| grade(p, &pvis[i + 1]));
            let curve = prof.elements.iter().find_map(|e| match *e {
                Element::Parabola { pvi, g1, g2, lin, lout } if (pvi.0 - p.station).abs() < 1e-9 => {
                    let (s0, s1) = e.range();
                    let dg = g2 - g1;
                    let kind = match p.curve {
                        Some(VCurve::Unsymmetric { .. }) => "Unsymmetric parabola",
                        Some(VCurve::Circular { .. }) => "Circular",
                        _ => "Parabola",
                    };
                    // Zero grade: solve on each half (one formula when symmetric).
                    let high_low = if dg.abs() < 1e-12 {
                        None
                    } else if (lin - lout).abs() < 1e-12 {
                        let x = -g1 * (lin + lout) / dg;
                        (0.0..=lin + lout).contains(&x).then(|| (s0 + x, e.at(s0 + x).0))
                    } else {
                        let ee = lin * lout * dg / (2.0 * (lin + lout));
                        let left = -g1 * lin * lin / (2.0 * ee);
                        let right = g2 * lout * lout / (2.0 * ee);
                        if (0.0..=lin).contains(&left) {
                            Some((s0 + left, e.at(s0 + left).0))
                        } else if (0.0..=lout).contains(&right) {
                            Some((s1 - right, e.at(s1 - right).0))
                        } else {
                            None
                        }
                    };
                    let radius = match p.curve {
                        Some(VCurve::Circular { radius: Some(r), .. }) => Some(r),
                        Some(VCurve::Circular { .. }) => Some((lin + lout) / (g2.atan() - g1.atan()).abs()),
                        _ => None,
                    };
                    Some(CurveRow {
                        kind,
                        length: lin + lout,
                        lin,
                        lout,
                        radius,
                        k: if dg.abs() < 1e-12 { f64::INFINITY } else { (lin + lout) / (dg * 100.0).abs() },
                        bvc: (s0, e.at(s0).0),
                        evc: (s1, e.at(s1).0),
                        high_low,
                    })
                }
                _ => None,
            });
            PviRow { station: p.station, elevation: p.elevation, grade_in, grade_out, curve }
        })
        .collect())
}
