// SPDX-License-Identifier: GPL-3.0-or-later
//! Corridor quantities for RME (SPEC F5, decisions 9 and 13): the shapes,
//! links and points of a subassembly that carry an RME code (`CON-19`) are
//! measured at every corridor station and integrated per corridor region.
//! Export to RME sends one line per region × element × code with every
//! measure the element has; RME picks what its item's unit needs.
//!
//! Not a port of Road: Road has no estimator link. How a region is added up
//! between two consecutive stations `ds` apart along the alignment:
//!
//! - **volume** (shape): average end area, `(A0 + A1) / 2 × ds`, along the
//!   centreline as Civil 3D's material volumes are (no curve correction);
//! - **length**: `ds`, along the alignment. Internal stations, so a station
//!   equation's displayed jump is no distance;
//! - **plan area** (shape, link): mean plan width × the length of the
//!   element's own offset line. A line at offset `x` (right positive)
//!   beside an alignment that turns `dφ` (clockwise positive) is
//!   `ds − x·dφ` long, exactly, on tangents, arcs and spirals alike;
//! - **feature line length** (point): that same offset length, with the
//!   point's change of offset (`hypot`);
//! - an element **absent at one end** of the interval (a condition, a
//!   cut/fill mark) counts as zero there, as average end area does: half the
//!   interval at the present end's size. Absent at both ends: nothing.
//!
//! **Earthwork** is cut and fill between the corridor's daylight surface and
//! its datum line (as RD_VOLUMES measures it), by average end area. Bank
//! volumes, no factors.
//!
//! The results are kept in `<project>/rme/corridors/<name>.json` and
//! refreshed with every rebuild.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::alignment::Alignment;
use crate::corridor::{CorridorData, CorridorSection, GroundAt, PlacedRme, RmeKind, Side};
use crate::corridor_inputs::CorridorInputs;
use crate::names::file_stem;
use crate::project::Project;
use crate::rme::{Line, Measure, FOLDER};
use crate::subassembly::ParameterValue;

/// `version` of a capture file.
pub const VERSION: u32 = 1;
/// The captures' folder inside `rme/`.
pub const CORRIDORS_FOLDER: &str = "corridors";
/// The fixed element names of the earthwork lines.
pub const EARTHWORK_CUT: &str = "EARTHWORK-CUT";
pub const EARTHWORK_FILL: &str = "EARTHWORK-FILL";

/// One coded element over one region.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElementQuantity {
    /// The piece (component) it belongs to: `Lane #1`, `Lane #1 mirrored`.
    pub piece: String,
    pub side: Side,
    pub kind: RmeKind,
    /// The shape's or point's name, a link as `P1-P2`.
    pub name: String,
    pub codes: Vec<String>,
    /// Displayed stations of the first and last section that has it.
    pub from: f64,
    pub to: f64,
    /// Length along the alignment where it is present (m).
    pub length: f64,
    /// Shape: volume (m³). 0 otherwise.
    #[serde(default)]
    pub volume: f64,
    /// Shape, link: plan area along its own offset (m²). 0 for a point.
    #[serde(default)]
    pub plan_area: f64,
    /// Shape, link: plan width × length along the alignment (m²); the mean
    /// width is this over `length`.
    #[serde(default)]
    pub width_length: f64,
    /// Link: area along its slope (m²). A shape's is its plan area.
    #[serde(default)]
    pub slope_area: f64,
    /// Length of its own offset line in plan (m): a point's feature line,
    /// a shape's or a link's centre line. Sent as `own_length_m`.
    #[serde(default)]
    pub line_length: f64,
}

impl ElementQuantity {
    /// Mean plan width (m).
    pub fn avg_width(&self) -> f64 {
        if self.length > 1e-9 { self.width_length / self.length } else { 0.0 }
    }

    /// A shape's mean section area (m²).
    pub fn avg_area(&self) -> f64 {
        if self.length > 1e-9 { self.volume / self.length } else { 0.0 }
    }

    /// A shape's mean thickness (m): volume over plan width × length.
    pub fn avg_thickness(&self) -> f64 {
        if self.width_length > 1e-9 { self.volume / self.width_length } else { 0.0 }
    }

    /// The measure sent as the line's `quantity`: a shape's volume, a
    /// link's plan area, a point's feature-line length.
    pub fn primary(&self) -> (Measure, f64) {
        match self.kind {
            RmeKind::Shape => (Measure::Volume, self.volume),
            RmeKind::Link => (Measure::Area, self.plan_area),
            RmeKind::Point => (Measure::Length, self.line_length),
        }
    }

    /// Every measure the element has, as a line's `measures`.
    pub fn measures(&self) -> Map<String, Value> {
        let mut m = Map::new();
        match self.kind {
            RmeKind::Shape => {
                m.insert("volume_m3".into(), json!(self.volume));
                m.insert("length_m".into(), json!(self.length));
                m.insert("avg_width_m".into(), json!(self.avg_width()));
                m.insert("plan_area_m2".into(), json!(self.plan_area));
                m.insert("avg_thickness_m".into(), json!(self.avg_thickness()));
                self.own_length_into(&mut m);
            }
            RmeKind::Link => {
                m.insert("length_m".into(), json!(self.length));
                m.insert("avg_width_m".into(), json!(self.avg_width()));
                m.insert("plan_area_m2".into(), json!(self.plan_area));
                m.insert("slope_area_m2".into(), json!(self.slope_area));
                self.own_length_into(&mut m);
            }
            RmeKind::Point => {
                m.insert("length_m".into(), json!(self.line_length));
                self.own_length_into(&mut m);
            }
        }
        m
    }

    /// `own_length_m`: the length of the element's own line in plan (a
    /// shape's and a link's centre line, a point's feature line), where
    /// `length_m` of a shape or a link runs along the alignment. On the
    /// outside of a curve the element is longer than the alignment; RME
    /// pays a curb by this. Left out of a capture older than the measure
    /// (it reads back 0 there), so RME falls back on `length_m`.
    fn own_length_into(&self, m: &mut Map<String, Value>) {
        if self.line_length > 0.0 {
            m.insert("own_length_m".into(), json!(self.line_length));
        }
    }

    /// `71.50 m³ · 220.00 m · 6.50 m wide · 1,430.00 m² · 0.050 m thick`.
    pub fn text(&self) -> String {
        let t = crate::rme::thousands;
        match self.kind {
            RmeKind::Shape => format!("{} m³ · {} m · {:.2} m wide · {} m² · {:.3} m thick", t(self.volume), t(self.length), self.avg_width(), t(self.plan_area), self.avg_thickness()),
            RmeKind::Link => format!("{} m² · {} m · {:.2} m wide", t(self.plan_area), t(self.length), self.avg_width()),
            RmeKind::Point => format!("{} m", t(self.line_length)),
        }
    }
}

/// A region's earthwork against the daylight surface.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Earthwork {
    /// m³, bank.
    pub cut: f64,
    pub fill: f64,
}

/// One corridor region's quantities.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegionQuantities {
    /// The region, counted from 1 along the corridor.
    pub region: usize,
    /// Displayed stations.
    pub start: f64,
    pub end: f64,
    pub assembly: String,
    /// Length along the alignment between its first and last section (m).
    pub length: f64,
    /// Displayed stations of its first and last section: where it was
    /// built, which is inside `start..end` when the profile is shorter than
    /// the region (hunt 2: the earthwork line said the region's limits,
    /// `0+000 to 0+294.68`, for 254.68 m measured from 0+040). `None` in a
    /// file written before this, and for a region with no section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub built: Option<(f64, f64)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elements: Vec<ElementQuantity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earthwork: Option<Earthwork>,
    /// Per piece (component name): its Subassembly Parameter values in
    /// this region, overrides applied.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, Map<String, Value>>,
}

/// A corridor's captured quantities (`rme/corridors/<name>.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CorridorQuantities {
    pub version: u32,
    pub corridor: String,
    pub alignment: String,
    /// The daylight surface the earthwork was measured against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    pub regions: Vec<RegionQuantities>,
}

/// One station of a region, as the integration reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    /// Distance along the alignment (internal station).
    pub s: f64,
    /// The displayed station.
    pub station: f64,
    /// The alignment's azimuth here (radians, clockwise from north).
    pub azimuth: f64,
    pub elements: Vec<PlacedRme>,
    /// Cut and fill areas (m²) against the daylight surface, if there is one.
    pub cut_fill: Option<(f64, f64)>,
}

/// The turn from azimuth `a` to `b`, in (−π, π].
fn turn(a: f64, b: f64) -> f64 {
    let d = (b - a).rem_euclid(std::f64::consts::TAU);
    if d > std::f64::consts::PI { d - std::f64::consts::TAU } else { d }
}

fn same(a: &PlacedRme, b: &PlacedRme) -> bool {
    a.piece == b.piece && a.kind == b.kind && a.name == b.name
}

/// Add up one region's samples (in station order): its coded elements, its
/// earthwork (when every sample has ground areas) and its length. See the
/// module notes for the method.
pub fn integrate(samples: &[Sample]) -> (Vec<ElementQuantity>, Option<Earthwork>, f64) {
    let mut out: Vec<ElementQuantity> = Vec::new();
    let mut seen = |out: &mut Vec<ElementQuantity>, e: &PlacedRme, station: f64| -> usize {
        match out.iter().position(|q| q.piece == e.piece && q.kind == e.kind && q.name == e.name) {
            Some(i) => {
                out[i].to = station;
                i
            }
            None => {
                out.push(ElementQuantity {
                    piece: e.piece.clone(),
                    side: e.side,
                    kind: e.kind,
                    name: e.name.clone(),
                    codes: e.codes.clone(),
                    from: station,
                    to: station,
                    length: 0.0,
                    volume: 0.0,
                    plan_area: 0.0,
                    width_length: 0.0,
                    slope_area: 0.0,
                    line_length: 0.0,
                });
                out.len() - 1
            }
        }
    };
    for s in samples {
        for e in &s.elements {
            seen(&mut out, e, s.station);
        }
    }
    let (mut cut, mut fill, mut length) = (0.0, 0.0, 0.0);
    for w in samples.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        let ds = b.s - a.s;
        if !(ds > 0.0) {
            continue;
        }
        length += ds;
        let dphi = turn(a.azimuth, b.azimuth);
        if let (Some(ca), Some(cb)) = (a.cut_fill, b.cut_fill) {
            cut += (ca.0 + cb.0) / 2.0 * ds;
            fill += (ca.1 + cb.1) / 2.0 * ds;
        }
        let mut add = |e0: Option<&PlacedRme>, e1: Option<&PlacedRme>| {
            let Some(e) = e0.or(e1) else { return };
            let i = out.iter().position(|q| q.piece == e.piece && q.kind == e.kind && q.name == e.name).expect("listed above");
            let q = &mut out[i];
            // Absent at one end: zero there, so half the interval at the
            // present end's size.
            let share = if e0.is_some() && e1.is_some() { 1.0 } else { 0.5 };
            let (p0, p1) = (e0.unwrap_or(e), e1.unwrap_or(e));
            let offset = (p0.offset() + p1.offset()) / 2.0;
            let along = (ds - offset * dphi).max(0.0);
            let width = (p0.width() + p1.width()) / 2.0;
            q.length += ds * share;
            q.volume += (p0.area + p1.area) / 2.0 * ds * share;
            q.width_length += width * ds * share;
            q.plan_area += width * along * share;
            q.slope_area += (p0.slope_width + p1.slope_width) / 2.0 * along * share;
            q.line_length += along.hypot(p1.offset() - p0.offset()) * share;
        };
        for e in &a.elements {
            add(Some(e), b.elements.iter().find(|x| same(x, e)));
        }
        for e in b.elements.iter().filter(|e| !a.elements.iter().any(|x| same(x, e))) {
            add(None, Some(e));
        }
    }
    let earthwork = (!samples.is_empty() && samples.iter().all(|s| s.cut_fill.is_some())).then_some(Earthwork { cut, fill });
    (out, earthwork, length)
}

/// A region's own section at a station, for [`capture`]: where two regions
/// meet, the built corridor shows the later region's section there.
pub type OwnSection<'a> = &'a dyn Fn(&crate::corridor::Region, f64) -> Result<Option<CorridorSection>, String>;

/// Corridor `c`'s RME quantities from its built `sections` (SPEC F5.2):
/// per region, the coded elements and, with a `ground`, the earthwork.
/// Where a later region starts at a region's end, `own` places the ending
/// region's own section there. The pieces' `params` are left empty.
pub fn capture(a: &Alignment, c: &CorridorData, sections: &[CorridorSection], ground: Option<GroundAt>, own: OwnSection) -> Result<CorridorQuantities, String> {
    let regions = c.effective_regions(a);
    let mut out = CorridorQuantities { version: VERSION, corridor: c.name.clone(), alignment: c.alignment.clone(), surface: ground.and(c.surface.clone()), regions: Vec::new() };
    let sample = |sec: &CorridorSection| -> Result<Sample, String> {
        let (runs, azimuth) = crate::corridor::ground_and_azimuth(a, sec.station, ground).map_err(|e| e.to_string())?;
        let cut_fill = ground.map(|_| {
            let design = vec![crate::corridor::datum_line(sec)];
            (crate::section::area_between(&runs, &design), crate::section::area_between(&design, &runs))
        });
        Ok(Sample { s: a.station_to_internal(sec.station), station: sec.station, azimuth, elements: sec.placed.rme.clone(), cut_fill })
    };
    for (k, r) in regions.iter().enumerate() {
        let (s0, s1) = (a.station_to_internal(r.start), a.station_to_internal(r.end));
        let mut samples = Vec::new();
        for sec in sections {
            let x = a.station_to_internal(sec.station);
            if x < s0 - 1e-6 || x > s1 + 1e-6 {
                continue;
            }
            // The section where a later region starts is that region's.
            let taken = (x - s1).abs() < 1e-6 && s1 > s0 + 1e-6 && regions.iter().enumerate().any(|(j, o)| j != k && (a.station_to_internal(o.start) - s1).abs() < 1e-6);
            if taken {
                if let Some(own) = own(r, sec.station)? {
                    samples.push(sample(&own)?);
                }
            } else {
                samples.push(sample(sec)?);
            }
        }
        let (elements, earthwork, length) = integrate(&samples);
        let built = samples.first().zip(samples.last()).map(|(first, last)| (first.station, last.station));
        out.regions.push(RegionQuantities { region: k + 1, start: r.start, end: r.end, assembly: r.assembly.clone(), length, built, earthwork, params: BTreeMap::new(), elements });
    }
    Ok(out)
}

impl CorridorInputs {
    /// Corridor `c`'s RME quantities from its built `sections`
    /// ([`capture`]), with each coded piece's parameter values.
    pub fn rme_quantities(&self, p: &Project, a: &Alignment, c: &CorridorData, sections: &[CorridorSection]) -> Result<CorridorQuantities, String> {
        let ground_fn = self.surface.as_ref().map(crate::corridor_inputs::ground_of);
        let ground = ground_fn.as_ref().map(|g| g as GroundAt);
        let tg = self.targets();
        let mut out = self.with_slots(|slotted, lines| {
            capture(a, c, sections, ground, &|r, station| crate::corridor::section_of_region(a, &self.profile, slotted, r, station, ground, &tg, lines).map_err(|e| e.to_string()))
        })?;
        let regions = c.effective_regions(a);
        for (q, r) in out.regions.iter_mut().zip(&regions) {
            q.params = piece_params(p, r, &q.elements);
        }
        Ok(out)
    }
}

/// The parameter values of each piece that has a coded element in region
/// `r`, overrides applied. A piece whose values cannot be read has none.
fn piece_params(p: &Project, r: &crate::corridor::Region, elements: &[ElementQuantity]) -> BTreeMap<String, Map<String, Value>> {
    let mut out = BTreeMap::new();
    if elements.is_empty() {
        return out;
    }
    let Ok(list) = p.assembly_parameters(&r.assembly) else { return out };
    for q in &list {
        let (own, mirrored) = crate::subassembly::piece_component_names(&q.subassembly, q.piece);
        let over = r.overrides.iter().find(|o| o.piece == q.piece && o.name == q.name).map(|o| &o.value);
        // Numbers as numbers (an override's own number first), Yes/No as
        // booleans, Text, Choice and Side as their text.
        let value = match over.unwrap_or(&q.written) {
            ParameterValue::Bool(b) => json!(b),
            v if q.definition.kind.numeric() => json!(v.as_number().unwrap_or(q.value)),
            ParameterValue::Number(n) => json!(n),
            ParameterValue::Expression(t) => json!(t),
        };
        for piece in [own, mirrored] {
            if elements.iter().any(|e| e.piece == piece) {
                out.entry(piece).or_insert_with(Map::new).insert(q.name.clone(), value.clone());
            }
        }
    }
    out
}

/// Where corridor `name`'s capture is kept in project folder `dir`.
pub fn path(dir: &Path, name: &str) -> PathBuf {
    dir.join(FOLDER).join(CORRIDORS_FOLDER).join(format!("{}.json", file_stem(name)))
}

impl CorridorQuantities {
    /// Write the capture (whole, each rebuild).
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let p = path(dir, &self.corridor);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("Cannot create {}: {e}", d.display()))?;
        }
        let text = crate::finite::json(self, true, &p.display().to_string())?;
        crate::project::write_atomic(&p, text)
    }

    /// Corridor `name`'s capture, when it has a readable one.
    pub fn read(dir: &Path, name: &str) -> Option<Self> {
        let text = std::fs::read_to_string(path(dir, name)).ok()?;
        serde_json::from_str::<Self>(&text).ok().filter(|q| q.version == VERSION && q.corridor.eq_ignore_ascii_case(name))
    }

    /// Whether anything in it would make a line.
    pub fn is_empty(&self) -> bool {
        self.regions.iter().all(|r| r.elements.is_empty() && r.earthwork.is_none())
    }

    /// The export lines (SPEC F5, decision 13): one per region × element ×
    /// code with every measure the element has, then the region's cut and
    /// fill when it has a daylight surface. A line's `uid` names its region
    /// by its start station ([`crate::rme::region_key`]; user, 2026-11-20),
    /// not its number: splitting or adding a region renumbers the ones
    /// after it, and their lines (with the prices typed on them in RME)
    /// must stay the same lines.
    pub fn lines(&self) -> Vec<Line> {
        let mut out = Vec::new();
        for r in &self.regions {
            for e in &r.elements {
                let (measure, quantity) = e.primary();
                if !(e.length > 0.0) {
                    continue;
                }
                let subassembly = e.piece.split(" #").next().unwrap_or(&e.piece);
                let mut source = Map::new();
                source.insert("corridor".into(), json!(self.corridor));
                source.insert("region".into(), json!(r.region));
                source.insert("assembly".into(), json!(r.assembly));
                source.insert("subassembly".into(), json!(subassembly));
                source.insert("piece".into(), json!(e.piece));
                source.insert("side".into(), json!(if e.side == Side::Left { "left" } else { "right" }));
                source.insert("code".into(), json!(e.name));
                let measures: Map<String, Value> = e.measures().into_iter().map(|(k, v)| (k, round_value(v))).collect();
                let quantity = crate::rme::rounded(quantity);
                // The basis repeats the measures (older readers look there).
                let mut basis = measures.clone();
                match e.kind {
                    RmeKind::Shape => {
                        basis.insert("avg_area_m2".into(), json!(crate::rme::rounded(e.avg_area())));
                    }
                    RmeKind::Link => {}
                    RmeKind::Point => {
                        basis.insert("alignment_length_m".into(), json!(crate::rme::rounded(e.length)));
                    }
                }
                for code in &e.codes {
                    out.push(Line {
                        uid: format!("corr:{}:{}:{}:{}:{}:{}", self.corridor, crate::rme::region_key(r.start), e.piece, e.kind.word(), e.name, code),
                        element: code.clone(),
                        kind: format!("corridor-{}", e.kind.word()),
                        measure,
                        unit: measure.unit().into(),
                        quantity,
                        measures: measures.clone(),
                        alignment: Some(self.alignment.clone()),
                        from: Some(e.from),
                        to: Some(e.to),
                        source: source.clone(),
                        basis: basis.clone(),
                        params: r.params.get(&e.piece).cloned().unwrap_or_default(),
                    });
                }
            }
            let Some(w) = r.earthwork else { continue };
            // Where it was measured: the sections built, not the region's
            // limits (the element lines above say theirs the same way).
            let (from, to) = r.built.unwrap_or((r.start, r.end));
            for (element, word, volume) in [(EARTHWORK_CUT, "cut", w.cut), (EARTHWORK_FILL, "fill", w.fill)] {
                if !(volume > 0.0) {
                    continue;
                }
                let mut source = Map::new();
                source.insert("corridor".into(), json!(self.corridor));
                source.insert("region".into(), json!(r.region));
                source.insert("assembly".into(), json!(r.assembly));
                if let Some(s) = &self.surface {
                    source.insert("surface".into(), json!(s));
                }
                let volume = crate::rme::rounded(volume);
                let mut measures = Map::new();
                measures.insert("volume_m3".into(), json!(volume));
                measures.insert("length_m".into(), json!(crate::rme::rounded(r.length)));
                let mut basis = measures.clone();
                basis.insert(format!("avg_{word}_area_m2"), json!(crate::rme::rounded(if r.length > 1e-9 { volume / r.length } else { 0.0 })));
                out.push(Line {
                    uid: format!("earth:{}:{}:{word}", self.corridor, crate::rme::region_key(r.start)),
                    element: element.into(),
                    kind: "earthwork".into(),
                    measure: Measure::Volume,
                    unit: Measure::Volume.unit().into(),
                    quantity: volume,
                    measures,
                    alignment: Some(self.alignment.clone()),
                    from: Some(from),
                    to: Some(to),
                    source,
                    basis,
                    params: Map::new(),
                });
            }
        }
        out
    }

    /// The corridor's totals by RME code, in code order: what Civil
    /// Properties shows. Earthwork comes last, as its two fixed names.
    pub fn totals(&self) -> Vec<CodeTotal> {
        let mut out: Vec<CodeTotal> = Vec::new();
        for r in &self.regions {
            for e in &r.elements {
                for code in &e.codes {
                    let i = match out.iter().position(|t| t.code.eq_ignore_ascii_case(code)) {
                        Some(i) => i,
                        None => {
                            out.push(CodeTotal { code: code.clone(), ..Default::default() });
                            out.len() - 1
                        }
                    };
                    let t = &mut out[i];
                    t.lines += 1;
                    t.volume += e.volume;
                    t.plan_area += e.plan_area;
                    t.length += if e.kind == RmeKind::Point { e.line_length } else { e.length };
                }
            }
        }
        out.sort_by_key(|t| t.code.to_lowercase());
        let (cut, fill) = self.regions.iter().filter_map(|r| r.earthwork).fold((0.0, 0.0), |a, w| (a.0 + w.cut, a.1 + w.fill));
        let n = self.regions.iter().filter(|r| r.earthwork.is_some()).count();
        for (code, volume) in [(EARTHWORK_CUT, cut), (EARTHWORK_FILL, fill)] {
            if volume > 0.0 {
                out.push(CodeTotal { code: code.into(), lines: n, volume, plan_area: 0.0, length: 0.0 });
            }
        }
        out
    }
}

/// A number of a line as the file carries it (4 decimals).
fn round_value(v: Value) -> Value {
    match v.as_f64() {
        Some(x) => json!(crate::rme::rounded(x)),
        None => v,
    }
}

/// A corridor's total for one RME code.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CodeTotal {
    pub code: String,
    /// How many export lines add up to it.
    pub lines: usize,
    pub volume: f64,
    pub plan_area: f64,
    pub length: f64,
}

impl CodeTotal {
    /// `71.50 m³ · 1,430.00 m² · 220.00 m`, leaving out what it has none of.
    pub fn text(&self) -> String {
        let t = crate::rme::thousands;
        let parts: Vec<String> = [(self.volume, "m³"), (self.plan_area, "m²"), (self.length, "m")].iter().filter(|(v, _)| *v > 0.0).map(|(v, u)| format!("{} {u}", t(*v))).collect();
        if parts.is_empty() { "nothing measured".into() } else { parts.join(" · ") }
    }
}

/// How a corridor's quantities stand against the last Export to RME
/// (Civil Properties, "RME export").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportState {
    /// The project has no export yet.
    Never,
    /// The export holds exactly the lines the corridor would send now.
    Current,
    /// The corridor changed since: a line is new, gone, or has other numbers.
    Changed,
}

impl CorridorQuantities {
    /// Compare the lines this capture sends with the ones `export` (the
    /// project's last, `None`: never exported) holds for this corridor, by
    /// content: each line's uid, item, stations, quantity and measures.
    /// File times would call a rebuild that changed nothing a change.
    /// Names the export only repeats (alignment, surface) are not compared.
    pub fn export_state(&self, export: Option<&crate::rme::Export>) -> ExportState {
        let Some(export) = export else { return ExportState::Never };
        let key = |l: &Line| (l.uid.clone(), l.element.clone(), l.quantity.to_bits(), l.from.map(f64::to_bits), l.to.map(f64::to_bits), Value::Object(l.measures.clone()).to_string());
        let mut now: Vec<_> = self.lines().iter().map(key).collect();
        let mut then: Vec<_> = export.lines.iter().filter(|l| l.source.get("corridor").and_then(Value::as_str).is_some_and(|c| c == self.corridor)).map(key).collect();
        now.sort();
        then.sort();
        if now == then { ExportState::Current } else { ExportState::Changed }
    }
}

/// Move corridor `old`'s capture to the name `new` (a rename). Without a
/// capture there is nothing to move; the next rebuild or export makes one.
pub fn rename(dir: &Path, old: &str, new: &str) {
    let Some(mut q) = CorridorQuantities::read(dir, old) else { return };
    q.corridor = new.to_owned();
    if q.save(dir).is_ok() && path(dir, old) != path(dir, new) {
        remove(dir, old);
    }
}

/// Every capture file of the project (`rme/corridors/*.json`).
pub fn capture_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(read) = std::fs::read_dir(dir.join(FOLDER).join(CORRIDORS_FOLDER)) else { return Vec::new() };
    let mut out: Vec<PathBuf> = read.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "json")).collect();
    out.sort();
    out
}

/// What a capture names besides its corridor: both go out on its lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Named {
    Alignment,
    Surface,
}

/// Rename the alignment or the daylight surface `old` to `new` in every
/// capture that names it (workflow hunt 2: after a rename with no rebuild,
/// Export to RME still sent the old name). A capture that does not read is
/// left alone: the next rebuild writes it whole.
pub fn rename_named(dir: &Path, what: Named, old: &str, new: &str) -> Result<(), String> {
    let key = match what {
        Named::Alignment => "alignment",
        Named::Surface => "surface",
    };
    for p in capture_files(dir) {
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        let Ok(mut v) = serde_json::from_str::<Value>(&text) else { continue };
        let Some(field) = v.as_object_mut().and_then(|o| o.get_mut(key)) else { continue };
        if !field.as_str().is_some_and(|n| n.eq_ignore_ascii_case(old)) {
            continue;
        }
        *field = Value::String(new.to_owned());
        let text = crate::finite::json(&v, true, &p.display().to_string())?;
        crate::project::write_atomic(&p, text)?;
    }
    Ok(())
}

/// Remove corridor `name`'s capture (the corridor was deleted). A missing
/// file is fine.
pub fn remove(dir: &Path, name: &str) {
    let _ = crate::history::remove_file(path(dir, name));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slab(x0: f64, x1: f64, area: f64) -> PlacedRme {
        PlacedRme { piece: "Lane #1".into(), side: Side::Right, kind: RmeKind::Shape, name: "Slab".into(), codes: vec!["CON-19".into()], area, x0, x1, slope_width: x1 - x0 }
    }

    fn at(s: f64, elements: Vec<PlacedRme>) -> Sample {
        Sample { s, station: s, azimuth: 0.0, elements, cut_fill: None }
    }

    #[test]
    fn an_element_absent_over_part_of_a_region_counts_half_the_interval_it_ends_in() {
        // A 2 m x 0.1 m slab at stations 0, 10 and 20; gone at 30 and 40.
        // Full to 20, then zero at 30 (average end area): 20 + 10 / 2 = 25 m.
        let e = || vec![slab(1.0, 3.0, 0.2)];
        let (q, earth, length) = integrate(&[at(0.0, e()), at(10.0, e()), at(20.0, e()), at(30.0, vec![]), at(40.0, vec![])]);
        assert_eq!(q.len(), 1);
        assert!((q[0].length - 25.0).abs() < 1e-12, "{}", q[0].length);
        assert!((q[0].volume - 0.2 * 25.0).abs() < 1e-12, "{}", q[0].volume);
        assert!((q[0].plan_area - 2.0 * 25.0).abs() < 1e-12);
        assert!((q[0].avg_width() - 2.0).abs() < 1e-12 && (q[0].avg_thickness() - 0.1).abs() < 1e-12);
        assert_eq!((q[0].from, q[0].to), (0.0, 20.0), "the stations that have it");
        assert_eq!((earth, length), (None, 40.0));
        // Starting part-way is the same from the other end.
        let (q, _, _) = integrate(&[at(0.0, vec![]), at(10.0, e()), at(20.0, e())]);
        assert!((q[0].length - 15.0).abs() < 1e-12 && (q[0].volume - 3.0).abs() < 1e-12);
        assert_eq!((q[0].from, q[0].to), (10.0, 20.0));
    }

    #[test]
    fn a_taper_is_average_end_area_and_a_turn_shortens_the_inside() {
        // Area 0.2 to 0.4 over 10 m: 3 m³. Width 2 to 4: 30 m² on a tangent.
        let (q, _, _) = integrate(&[at(0.0, vec![slab(0.0, 2.0, 0.2)]), at(10.0, vec![slab(0.0, 4.0, 0.4)])]);
        assert!((q[0].volume - 3.0).abs() < 1e-12 && (q[0].plan_area - 30.0).abs() < 1e-12);
        // 10 m of alignment turning 0.1 rad to the right: the line at +2 m
        // (right, inside) is 10 - 2 x 0.1 = 9.8 m; at -2 m it is 10.2 m.
        let turn = |x0: f64, x1: f64| {
            let mut b = at(10.0, vec![slab(x0, x1, 0.2)]);
            b.azimuth = 0.1;
            integrate(&[at(0.0, vec![slab(x0, x1, 0.2)]), b]).0.remove(0)
        };
        let (inside, outside) = (turn(1.0, 3.0), turn(-3.0, -1.0));
        assert!((inside.plan_area - 2.0 * 9.8).abs() < 1e-12 && (outside.plan_area - 2.0 * 10.2).abs() < 1e-12);
        assert!((inside.line_length - 9.8).abs() < 1e-12);
        // The volume and the length stay on the centreline.
        assert!((inside.volume - 2.0).abs() < 1e-12 && (inside.length - 10.0).abs() < 1e-12);
    }

    #[test]
    fn earthwork_is_average_end_area_and_needs_ground_everywhere() {
        let cf = |s: f64, cut: f64, fill: f64| Sample { cut_fill: Some((cut, fill)), ..at(s, vec![]) };
        let (_, earth, _) = integrate(&[cf(0.0, 2.0, 0.0), cf(10.0, 4.0, 1.0), cf(30.0, 0.0, 3.0)]);
        assert_eq!(earth, Some(Earthwork { cut: 30.0 + 40.0, fill: 5.0 + 40.0 }));
        assert_eq!(integrate(&[cf(0.0, 2.0, 0.0), at(10.0, vec![])]).1, None);
    }

    #[test]
    fn totals_add_the_regions_up_by_code() {
        let e = |kind: RmeKind, code: &str, volume: f64, plan: f64, length: f64| ElementQuantity {
            piece: "Lane #1".into(),
            side: Side::Right,
            kind,
            name: "X".into(),
            codes: vec![code.into()],
            from: 0.0,
            to: length,
            length,
            volume,
            plan_area: plan,
            width_length: plan,
            slope_area: plan,
            line_length: length,
        };
        let region = |n: usize, elements: Vec<ElementQuantity>, earthwork: Option<Earthwork>| RegionQuantities { region: n, start: (n - 1) as f64 * 100.0, end: n as f64 * 100.0, assembly: "A".into(), length: 100.0, built: None, elements, earthwork, params: BTreeMap::new() };
        let q = CorridorQuantities {
            version: VERSION,
            corridor: "Main".into(),
            alignment: "Main Road".into(),
            surface: Some("EG".into()),
            regions: vec![
                region(1, vec![e(RmeKind::Shape, "CON-19", 10.0, 200.0, 100.0), e(RmeKind::Point, "CURB-1", 0.0, 0.0, 100.0)], Some(Earthwork { cut: 5.0, fill: 0.0 })),
                region(2, vec![e(RmeKind::Shape, "con-19", 5.0, 100.0, 50.0)], Some(Earthwork { cut: 7.0, fill: 0.0 })),
            ],
        };
        let t = q.totals();
        assert_eq!(t.iter().map(|t| (t.code.as_str(), t.lines, t.volume, t.plan_area, t.length)).collect::<Vec<_>>(), [("CON-19", 2, 15.0, 300.0, 150.0), ("CURB-1", 1, 0.0, 0.0, 100.0), (EARTHWORK_CUT, 2, 12.0, 0.0, 0.0)]);
        assert_eq!(t[0].text(), "15.00 m\u{b3} \u{b7} 300.00 m\u{b2} \u{b7} 150.00 m");
        assert_eq!(t[1].text(), "100.00 m");
        // Lines: region x element x code, then the cut (no fill to send).
        let lines = q.lines();
        // An earthwork line of a file with no `built` says the region's limits.
        assert_eq!((lines[2].from, lines[2].to), (Some(0.0), Some(100.0)));
        // Hunt 2: built from 40 only (the profile starts there), the line
        // says 40 to 100, as its length does, and keeps the region's uid.
        let mut short = q.clone();
        short.regions[0].built = Some((40.0, 100.0));
        short.regions[0].length = 60.0;
        let cut = short.lines().into_iter().find(|l| l.uid == "earth:Main:@0.00:cut").unwrap();
        assert_eq!((cut.from, cut.to), (Some(40.0), Some(100.0)));
        assert_eq!(lines.iter().map(|l| l.uid.as_str()).collect::<Vec<_>>(), [
            "corr:Main:@0.00:Lane #1:shape:X:CON-19",
            "corr:Main:@0.00:Lane #1:point:X:CURB-1",
            "earth:Main:@0.00:cut",
            "corr:Main:@100.00:Lane #1:shape:X:con-19",
            "earth:Main:@100.00:cut",
        ]);
    }
}
