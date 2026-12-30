//! Quantities for RME (Regina Master Estimator): the exchange file of
//! `docs/rme-exchange-spec.md` (`rme/civil-ocs-estimate.json`) and the
//! drawing take-off that fills it today (SPEC F5): plain drawing objects
//! measured by layer, closed shapes as area, open ones as length, points
//! and blocks as count. Each layer is given an RME element (usually an item
//! id such as `PAV-9`); Civil-OCS sends element and quantity, RME prices.
//!
//! Not a port of Road: Road has no estimator link. The numbers are plain
//! geometry (shoelace area, bulge arcs), checked by hand in the tests.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::alignment::Alignment;
use crate::Point;

/// `format` of the exchange file; RME refuses anything else.
pub const FORMAT: &str = "civil-ocs-estimate";
/// `version` of the exchange file.
pub const VERSION: u32 = 1;
/// The export's folder and file inside the project folder.
pub const FOLDER: &str = "rme";
pub const FILE: &str = "civil-ocs-estimate.json";
/// The export the last one replaced, beside it (RME never reads it).
pub const PREVIOUS_FILE: &str = "previous-export.json";
/// The layer → element choices, beside the export.
pub const LAYERS_FILE: &str = "layers.json";

/// What a line measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Measure {
    Volume,
    Area,
    Length,
    Count,
}

impl Measure {
    /// The unit a measure is sent in: always one of these four.
    pub fn unit(self) -> &'static str {
        match self {
            Measure::Volume => "m3",
            Measure::Area => "m2",
            Measure::Length => "m",
            Measure::Count => "ea",
        }
    }

    /// The unit as people read it.
    pub fn unit_text(self) -> &'static str {
        match self {
            Measure::Volume => "m³",
            Measure::Area => "m²",
            Measure::Length => "m",
            Measure::Count => "ea",
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Measure::Volume => "volume",
            Measure::Area => "area",
            Measure::Length => "length",
            Measure::Count => "count",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "volume" => Some(Measure::Volume),
            "area" => Some(Measure::Area),
            "length" => Some(Measure::Length),
            "count" => Some(Measure::Count),
            _ => None,
        }
    }
}

/// One line of the exchange file (see the spec's "A line").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub uid: String,
    pub element: String,
    pub kind: String,
    pub measure: Measure,
    pub unit: String,
    pub quantity: f64,
    /// Every measure the thing has (a corridor element's volume, length,
    /// width, plan area, thickness), by `<name>_<unit>` key; `quantity` is
    /// the primary one. RME picks what its item's unit needs. Not written
    /// when empty (a drawing take-off line has the one quantity).
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub measures: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alignment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<f64>,
    #[serde(default)]
    pub source: Map<String, Value>,
    #[serde(default)]
    pub basis: Map<String, Value>,
    #[serde(default)]
    pub params: Map<String, Value>,
}

impl Line {
    /// What the line carries, for the command line: its one quantity
    /// (`400.00 m²`), or every measure a corridor element has
    /// (`71.50 m³ · 220.00 m · 6.50 m wide · 1,430.00 m² · 0.050 m thick`).
    pub fn quantity_text(&self) -> String {
        let get = |k: &str| self.measures.get(k).and_then(Value::as_f64);
        let mut parts = Vec::new();
        if let Some(v) = get("volume_m3") {
            parts.push(format!("{} m³", thousands(v)));
        }
        if let Some(v) = get("length_m") {
            parts.push(format!("{} m", thousands(v)));
        }
        if let Some(v) = get("avg_width_m") {
            parts.push(format!("{v:.2} m wide"));
        }
        if let Some(v) = get("plan_area_m2") {
            parts.push(format!("{} m²", thousands(v)));
        }
        if let Some(v) = get("avg_thickness_m") {
            parts.push(format!("{v:.3} m thick"));
        }
        if parts.is_empty() {
            return format!("{} {}", thousands(self.quantity), self.measure.unit_text());
        }
        parts.join(" · ")
    }
}

/// The exchange file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Export {
    pub format: String,
    pub version: u32,
    pub project: String,
    pub exported: String,
    pub units: String,
    pub lines: Vec<Line>,
}

impl Export {
    pub fn new(project: &str, exported: &str, lines: Vec<Line>) -> Self {
        Self { format: FORMAT.into(), version: VERSION, project: project.into(), exported: exported.into(), units: "metric".into(), lines }
    }

    pub fn to_json(&self) -> String {
        let mut s = serde_json::to_string_pretty(self).expect("an export is plain data");
        s.push('\n');
        s
    }

    /// The export stored in `project_dir`, when there is a readable one.
    pub fn read(project_dir: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(export_path(project_dir)).ok()?;
        serde_json::from_str::<Self>(&text).ok().filter(|e| e.format == FORMAT)
    }

    /// The export before the stored one ([`PREVIOUS_FILE`]), when there
    /// was one: what "changed since the last export" is told against.
    pub fn read_previous(project_dir: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(project_dir.join(FOLDER).join(PREVIOUS_FILE)).ok()?;
        serde_json::from_str::<Self>(&text).ok().filter(|e| e.format == FORMAT)
    }

    /// Write the whole file (never appended) and say where it is. The
    /// export it replaces is kept beside it as [`PREVIOUS_FILE`].
    pub fn write(&self, project_dir: &Path) -> Result<PathBuf, String> {
        let path = export_path(project_dir);
        std::fs::create_dir_all(project_dir.join(FOLDER)).map_err(|e| format!("Cannot make {}: {e}", project_dir.join(FOLDER).display()))?;
        if path.is_file() {
            let _ = std::fs::copy(&path, project_dir.join(FOLDER).join(PREVIOUS_FILE)); // not project data: the export before this one
        }
        crate::project::write_atomic(&path, self.to_json())?;
        Ok(path)
    }
}

pub fn export_path(project_dir: &Path) -> PathBuf {
    project_dir.join(FOLDER).join(FILE)
}

/// The region part of a corridor or earthwork line's `uid`: the region's
/// start station (displayed, 2 decimals), as `@120.00`. A region keeps it
/// when another is split or added before it (user, 2026-11-20).
pub fn region_key(start: f64) -> String {
    // No "-0.00".
    let s = (start * 100.0).round() / 100.0;
    format!("@{:.2}", if s == 0.0 { 0.0 } else { s })
}

/// The `uid` a corridor or earthwork line had before 2026-11-20, when the
/// region part was its number (`R2`): from the line's own `source`
/// (`corridor`, `region`). An export stored before then
/// (`previous-export.json`, or the file itself) is compared through this,
/// so the first export after the change doesn't call every line gone and
/// new.
pub fn legacy_uid(line: &Line) -> Option<String> {
    let kind = ["corr", "earth"].into_iter().find(|k| line.uid.starts_with(&format!("{k}:")))?;
    let corridor = line.source.get("corridor")?.as_str()?;
    let region = line.source.get("region")?.as_u64()?;
    let rest = line.uid.strip_prefix(&format!("{kind}:{corridor}:@"))?;
    let rest = &rest[rest.find(':')?..];
    Some(format!("{kind}:{corridor}:R{region}{rest}"))
}

/// What a new export changes against the one before it, by `uid`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Changes {
    pub added: usize,
    pub changed: usize,
    pub removed: usize,
    pub same: usize,
}

impl Changes {
    /// Each line of `new` with the line of `old` it was: the same `uid`,
    /// or (an export from before the uids went by start station) the old
    /// numbered form of it.
    fn pairs<'a, 'b>(old: Option<&'a Export>, new: &'b Export) -> Vec<(&'b Line, Option<&'a Line>)> {
        let before: BTreeMap<&str, &Line> = old.map(|o| o.lines.iter().map(|l| (l.uid.as_str(), l)).collect()).unwrap_or_default();
        new.lines.iter().map(|l| (l, before.get(l.uid.as_str()).copied().or_else(|| legacy_uid(l).and_then(|u| before.get(u.as_str()).copied())))).collect()
    }

    /// Whether `new` is `old` in all but the `uid` (which may be the old
    /// numbered form).
    fn unchanged(old: &Line, new: &Line) -> bool {
        Line { uid: new.uid.clone(), ..old.clone() } == *new
    }

    pub fn between(old: Option<&Export>, new: &Export) -> Self {
        let mut c = Changes::default();
        for (l, o) in Self::pairs(old, new) {
            match o {
                None => c.added += 1,
                Some(o) if Self::unchanged(o, l) => c.same += 1,
                Some(_) => c.changed += 1,
            }
        }
        c.removed = Self::gone(old, new).len();
        c
    }

    /// What `line` is against the export before: ` · new`, ` · changed
    /// (was 380.00 m²)`, or nothing when it is the same (or there was no
    /// export before).
    pub fn mark(old: Option<&Export>, line: &Line) -> String {
        let Some(old) = old else { return String::new() };
        let legacy = legacy_uid(line);
        match old.lines.iter().find(|o| o.uid == line.uid).or_else(|| old.lines.iter().find(|o| Some(&o.uid) == legacy.as_ref())) {
            None => " · new".into(),
            Some(o) if Self::unchanged(o, line) => String::new(),
            Some(o) => format!(" · changed ({})", Self::what_changed(o, line)),
        }
    }

    /// What differs between `new` and the line it was, in words: the old
    /// quantities when they moved (`was 380.00 m²`), and otherwise what
    /// else did (`alignment renamed from 'Main'`, `stations were 0+000.00
    /// to 0+100.00`, `surface was 'EG'`), so a line never reads `changed
    /// (was …)` beside the same numbers.
    fn what_changed(old: &Line, new: &Line) -> String {
        let mut parts = Vec::new();
        if old.quantity_text() != new.quantity_text() {
            parts.push(format!("was {}", old.quantity_text()));
        }
        if old.element != new.element {
            parts.push(format!("item was {}", old.element));
        }
        if old.alignment != new.alignment {
            parts.push(match &old.alignment {
                Some(a) => format!("alignment renamed from '{a}'"),
                None => "alignment added".into(),
            });
        }
        if (old.from, old.to) != (new.from, new.to) {
            parts.push(match (old.from, old.to) {
                (Some(f), Some(t)) => format!("stations were {} to {}", crate::format::format_station(f, 2), crate::format::format_station(t, 2)),
                _ => "stations added".into(),
            });
        }
        if old.kind != new.kind {
            parts.push(format!("kind was {}", old.kind));
        }
        if old.measure != new.measure || old.unit != new.unit {
            parts.push(format!("was a {} in {}", old.measure.word(), old.unit));
        }
        // The rest is the line's details: what it was measured from and with.
        let shown = |v: &Value| match v {
            Value::String(s) => Some(format!("'{s}'")),
            Value::Number(n) => Some(n.as_f64().map_or_else(|| n.to_string(), |x| if x.fract() == 0.0 { format!("{x:.0}") } else { format!("{x:.3}") })),
            Value::Bool(b) => Some(b.to_string()),
            _ => None,
        };
        let quantity_keys = ["volume_m3", "length_m", "avg_width_m", "plan_area_m2", "avg_thickness_m"];
        for (was, now) in [(&old.source, &new.source), (&old.basis, &new.basis), (&old.params, &new.params), (&old.measures, &new.measures)] {
            let keys: std::collections::BTreeSet<&String> = was.keys().chain(now.keys()).collect();
            for k in keys {
                if was.get(k) == now.get(k) || quantity_keys.contains(&k.as_str()) {
                    continue;
                }
                let name = k.replace('_', " ");
                parts.push(match was.get(k) {
                    None => format!("{name} added"),
                    Some(v) => match shown(v) {
                        Some(t) => format!("{name} was {t}"),
                        None => format!("{name} changed"),
                    },
                });
            }
        }
        const MOST: usize = 4;
        if parts.len() > MOST {
            let more = parts.len() - MOST;
            parts.truncate(MOST);
            parts.push(format!("and {more} more"));
        }
        if parts.is_empty() { "details changed".into() } else { parts.join("; ") }
    }

    /// The lines of `old` that `new` no longer has.
    pub fn gone<'a>(old: Option<&'a Export>, new: &Export) -> Vec<&'a Line> {
        let kept: Vec<&Line> = Self::pairs(old, new).into_iter().filter_map(|(_, o)| o).collect();
        old.map(|o| o.lines.iter().filter(|l| !kept.iter().any(|k| std::ptr::eq(*k, *l))).collect()).unwrap_or_default()
    }

    /// `2 new, 1 changed, 1 gone` (nothing when it is the first export).
    pub fn text(&self) -> String {
        let parts: Vec<String> = [(self.added, "new"), (self.changed, "changed"), (self.removed, "gone")].iter().filter(|(n, _)| *n > 0).map(|(n, w)| format!("{n} {w}")).collect();
        if parts.is_empty() { "no change".into() } else { parts.join(", ") }
    }
}

// ── Drawing take-off ───────────────────────────────────────────────────────

/// One measured drawing object, in plan.
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    pub layer: String,
    /// The object's handle, for the per-object lines' `uid`.
    pub handle: u64,
    pub measure: Measure,
    /// m² (closed), m (open) or 1 (a point or block).
    pub quantity: f64,
    /// A closed shape's perimeter; an open one's length; 0 for a count.
    pub length: f64,
    /// Its vertices (drawing x, y), for the stations.
    pub points: Vec<[f64; 2]>,
}

/// Plan length and enclosed area of a path of `(x, y, bulge)` vertices
/// (bulge = tan(included angle / 4) of the arc to the next vertex, positive
/// counter-clockwise; 0 is a straight segment). The area is 0 unless closed.
pub fn path_measure(vertices: &[(f64, f64, f64)], closed: bool) -> (f64, f64) {
    let n = vertices.len();
    if n < 2 {
        return (0.0, 0.0);
    }
    let segments = if closed { n } else { n - 1 };
    let (mut length, mut twice_area) = (0.0, 0.0);
    for i in 0..segments {
        let (x1, y1, bulge) = vertices[i];
        let (x2, y2, _) = vertices[(i + 1) % n];
        let chord = (x2 - x1).hypot(y2 - y1);
        twice_area += x1 * y2 - x2 * y1;
        if bulge.abs() < 1e-12 || chord < 1e-12 {
            length += chord;
            continue;
        }
        let theta = 4.0 * bulge.abs().atan();
        let radius = chord / (2.0 * (theta / 2.0).sin());
        length += radius * theta;
        // The circular segment between the chord and the arc: outside a
        // counter-clockwise outline when the bulge is positive.
        twice_area += bulge.signum() * radius * radius * (theta - theta.sin());
    }
    (length, if closed { (twice_area / 2.0).abs() } else { 0.0 })
}

impl Shape {
    /// A line or polyline through `vertices`: its area when it is closed
    /// and encloses any, else its length. `None` when it measures nothing.
    pub fn path(layer: &str, handle: u64, vertices: &[(f64, f64, f64)], closed: bool) -> Option<Self> {
        let (length, area) = path_measure(vertices, closed);
        let points = vertices.iter().map(|v| [v.0, v.1]).collect();
        let (measure, quantity) = if closed && area > 0.0 { (Measure::Area, area) } else { (Measure::Length, length) };
        (quantity.is_finite() && quantity > 0.0).then(|| Self { layer: layer.into(), handle, measure, quantity, length, points })
    }

    pub fn circle(layer: &str, handle: u64, center: [f64; 2], radius: f64) -> Option<Self> {
        let r = radius.abs();
        let points = vec![[center[0] - r, center[1]], [center[0] + r, center[1]], [center[0], center[1] - r], [center[0], center[1] + r]];
        (r.is_finite() && r > 0.0).then(|| Self { layer: layer.into(), handle, measure: Measure::Area, quantity: std::f64::consts::PI * r * r, length: std::f64::consts::TAU * r, points })
    }

    /// An arc from `start` to `end` (radians, counter-clockwise).
    pub fn arc(layer: &str, handle: u64, center: [f64; 2], radius: f64, start: f64, end: f64) -> Option<Self> {
        let r = radius.abs();
        let mut sweep = (end - start).rem_euclid(std::f64::consts::TAU);
        if sweep == 0.0 {
            sweep = std::f64::consts::TAU;
        }
        let at = |a: f64| [center[0] + r * a.cos(), center[1] + r * a.sin()];
        let length = r * sweep;
        (length.is_finite() && length > 0.0).then(|| Self { layer: layer.into(), handle, measure: Measure::Length, quantity: length, length, points: vec![at(start), at(start + sweep / 2.0), at(end)] })
    }

    /// A point or a block: one each.
    pub fn each(layer: &str, handle: u64, at: [f64; 2]) -> Self {
        Self { layer: layer.into(), handle, measure: Measure::Count, quantity: 1.0, length: 0.0, points: vec![at] }
    }
}

/// A layer's shapes of one measure, added up: a row of the dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerTotal {
    pub layer: String,
    pub measure: Measure,
    pub objects: usize,
    pub quantity: f64,
    /// Perimeters (area) or lengths (length) added up.
    pub length: f64,
}

impl LayerTotal {
    /// `1,430.20 m² · 3 closed shapes`.
    pub fn text(&self) -> String {
        let what = match (self.measure, self.objects == 1) {
            (Measure::Area, true) => "closed shape",
            (Measure::Area, false) => "closed shapes",
            (Measure::Length, true) => "line",
            (Measure::Length, false) => "lines",
            (_, true) => "point or block",
            (_, false) => "points and blocks",
        };
        let qty = if self.measure == Measure::Count { format!("{}", self.quantity as u64) } else { thousands(self.quantity) };
        format!("{qty} {} · {} {what}", self.measure.unit_text(), self.objects)
    }
}

/// `1430.2` as `1,430.20`.
pub fn thousands(v: f64) -> String {
    let s = format!("{:.2}", v.abs());
    let (int, frac) = s.split_once('.').unwrap_or((&s, "00"));
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    format!("{}{out}.{frac}", if v < 0.0 { "-" } else { "" })
}

/// The shapes added up by layer (names ignore case, first spelling kept)
/// and measure, sorted by layer then area, length, count.
pub fn totals(shapes: &[Shape]) -> Vec<LayerTotal> {
    let mut out: Vec<LayerTotal> = Vec::new();
    for s in shapes {
        match out.iter_mut().find(|t| t.measure == s.measure && t.layer.eq_ignore_ascii_case(&s.layer)) {
            Some(t) => {
                t.objects += 1;
                t.quantity += s.quantity;
                t.length += s.length;
            }
            None => out.push(LayerTotal { layer: s.layer.clone(), measure: s.measure, objects: 1, quantity: s.quantity, length: s.length }),
        }
    }
    out.sort_by(|a, b| a.layer.to_lowercase().cmp(&b.layer.to_lowercase()).then(a.measure.cmp(&b.measure)));
    out
}

/// One line per layer, or one per object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum By {
    #[default]
    Layer,
    Object,
}

impl By {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_uppercase().as_str() {
            "LAYER" | "LAYERS" => Some(By::Layer),
            "OBJECT" | "OBJECTS" | "EACH" => Some(By::Object),
            _ => None,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            By::Layer => "LAYER",
            By::Object => "OBJECT",
        }
    }
}

/// A layer's RME element(s) for one measure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerElement {
    pub layer: String,
    pub measure: Measure,
    /// One element, or several separated by commas (one line each).
    pub element: String,
}

/// The take-off choices kept with the project (`rme/layers.json`), so the
/// second export is one click.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct LayerMap {
    #[serde(default)]
    pub layers: Vec<LayerElement>,
    /// The alignment the stations come from; `None`: no stations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alignment: Option<String>,
    #[serde(default)]
    pub by: By,
}

impl LayerMap {
    pub fn load(project_dir: &Path) -> Self {
        std::fs::read_to_string(project_dir.join(FOLDER).join(LAYERS_FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, project_dir: &Path) -> Result<(), String> {
        let dir = project_dir.join(FOLDER);
        std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot make {}: {e}", dir.display()))?;
        let mut text = serde_json::to_string_pretty(self).expect("a layer map is plain data");
        text.push('\n');
        crate::project::write_atomic(&dir.join(LAYERS_FILE), text)
    }

    /// The element text of a layer's measure (empty: not sent).
    pub fn element(&self, layer: &str, measure: Measure) -> &str {
        self.layers.iter().find(|l| l.measure == measure && l.layer.eq_ignore_ascii_case(layer)).map_or("", |l| l.element.as_str())
    }

    /// Set (or with an empty `element`, clear) a layer's element.
    pub fn set(&mut self, layer: &str, measure: Measure, element: &str) {
        let element = elements(element).join(", ");
        self.layers.retain(|l| !(l.measure == measure && l.layer.eq_ignore_ascii_case(layer)));
        if !element.is_empty() {
            self.layers.push(LayerElement { layer: layer.into(), measure, element });
            self.layers.sort_by(|a, b| a.layer.to_lowercase().cmp(&b.layer.to_lowercase()).then(a.measure.cmp(&b.measure)));
        }
    }
}

/// The elements a typed text names: split on commas, trimmed, no repeats.
pub fn elements(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in text.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(e)) {
            out.push(e.to_owned());
        }
    }
    out
}

/// A number as the file carries it: 4 decimals are below any tape.
pub fn rounded(v: f64) -> f64 {
    (v * 1e4).round() / 1e4
}

/// The displayed stations the points span along `a` (first, last), from
/// the points that project onto it; `None` when none does.
pub fn station_range(a: &Alignment, points: &[[f64; 2]]) -> Option<(f64, f64)> {
    let stations: Vec<f64> = points.iter().filter_map(|p| a.station_offset(Point::new(p[1], p[0]))).map(|(s, _)| s).filter(|s| s.is_finite()).collect();
    let from = stations.iter().copied().fold(f64::INFINITY, f64::min);
    let to = stations.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    (!stations.is_empty()).then_some((rounded(from), rounded(to)))
}

/// The drawing take-off as exchange lines: the shapes whose layer has an
/// element in `map`, one line per layer and measure (or per object), per
/// element. `drawing` names the drawing in `source`; `alignment` (its name
/// and geometry) gives `from` and `to`.
pub fn drawing_lines(shapes: &[Shape], map: &LayerMap, drawing: &str, alignment: Option<(&str, &Alignment)>) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut add = |layer: &str, measure: Measure, quantity: f64, length: f64, objects: usize, handle: Option<u64>, points: &[[f64; 2]]| {
        for element in elements(map.element(layer, measure)) {
            let uid = match handle {
                Some(h) => format!("draw:{layer}:{h:X}:{element}"),
                None => format!("draw:{layer}:{}:{element}", measure.word()),
            };
            let mut source = Map::new();
            source.insert("drawing".into(), json!(drawing));
            source.insert("layer".into(), json!(layer));
            match handle {
                Some(h) => source.insert("handle".into(), json!(format!("{h:X}"))),
                None => source.insert("objects".into(), json!(objects)),
            };
            let mut basis = Map::new();
            match measure {
                Measure::Area => {
                    basis.insert("plan_area_m2".into(), json!(rounded(quantity)));
                    basis.insert("perimeter_m".into(), json!(rounded(length)));
                }
                Measure::Length => {
                    basis.insert("length_m".into(), json!(rounded(length)));
                }
                _ => {}
            }
            let range = alignment.and_then(|(_, a)| station_range(a, points));
            lines.push(Line { measures: Default::default(),
                uid,
                element,
                kind: "drawing".into(),
                measure,
                unit: measure.unit().into(),
                quantity: rounded(quantity),
                alignment: range.and(alignment.map(|(n, _)| n.to_owned())),
                from: range.map(|r| r.0),
                to: range.map(|r| r.1),
                source,
                basis,
                params: Map::new(),
            });
        }
    };
    match map.by {
        By::Object => {
            let mut sorted: Vec<&Shape> = shapes.iter().collect();
            sorted.sort_by(|a, b| a.layer.to_lowercase().cmp(&b.layer.to_lowercase()).then(a.measure.cmp(&b.measure)).then(a.handle.cmp(&b.handle)));
            for s in sorted {
                add(&s.layer, s.measure, s.quantity, s.length, 1, Some(s.handle), &s.points);
            }
        }
        By::Layer => {
            for t in totals(shapes) {
                let points: Vec<[f64; 2]> = shapes.iter().filter(|s| s.measure == t.measure && s.layer.eq_ignore_ascii_case(&t.layer)).flat_map(|s| s.points.iter().copied()).collect();
                add(&t.layer, t.measure, t.quantity, t.length, t.objects, None, &points);
            }
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alignment::build::{from_pis, Pi};
    use crate::alignment::AlignmentData;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    /// A 20 × 10 rectangle on `layer`, its lower-left corner at (x, y).
    fn rect(layer: &str, handle: u64, x: f64, y: f64) -> Shape {
        Shape::path(layer, handle, &[(x, y, 0.0), (x + 20.0, y, 0.0), (x + 20.0, y + 10.0, 0.0), (x, y + 10.0, 0.0)], true).unwrap()
    }

    /// "Main Road": north from (0, 0) for 400 m, station 0 at the start.
    fn main_road() -> Alignment {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(400.0, 0.0), None)];
        Alignment::new(&AlignmentData { name: Some("Main Road".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
    }

    #[test]
    fn straight_paths_measure_by_hand() {
        // Open 3-4-5: 5 m. Closed: a 3 × 4 right triangle, 6 m², 12 m around.
        let tri = [(0.0, 0.0, 0.0), (3.0, 0.0, 0.0), (3.0, 4.0, 0.0)];
        assert_eq!(path_measure(&tri[1..], false), (4.0, 0.0));
        let (len, area) = path_measure(&tri, true);
        assert!(close(len, 12.0) && close(area, 6.0), "{len} {area}");
        // Clockwise is the same area.
        let cw: Vec<_> = tri.iter().rev().copied().collect();
        assert!(close(path_measure(&cw, true).1, 6.0));
        // A closed two-vertex path encloses nothing: it is sent as length.
        let s = Shape::path("L", 1, &tri[..2], true).unwrap();
        assert_eq!((s.measure, s.quantity), (Measure::Length, 6.0));
        assert!(Shape::path("L", 1, &[(1.0, 1.0, 0.0), (1.0, 1.0, 0.0)], false).is_none(), "zero length measures nothing");
    }

    #[test]
    fn bulges_are_arcs() {
        let pi = std::f64::consts::PI;
        // Two semicircles (bulge 1) between (0,0) and (10,0): a circle of
        // radius 5, whichever way round it is drawn.
        let circle = [(0.0, 0.0, 1.0), (10.0, 0.0, 1.0)];
        let (len, area) = path_measure(&circle, true);
        assert!(close(len, 10.0 * pi) && close(area, 25.0 * pi), "{len} {area}");
        let (len, area) = path_measure(&[(0.0, 0.0, -1.0), (10.0, 0.0, -1.0)], true);
        assert!(close(len, 10.0 * pi) && close(area, 25.0 * pi), "{len} {area}");
        // A 10 × 10 square whose top edge bows out as a semicircle: +π·5²/2;
        // bowing in: −π·5²/2.
        let out = [(0.0, 0.0, 0.0), (10.0, 0.0, 0.0), (10.0, 10.0, 1.0), (0.0, 10.0, 0.0)];
        assert!(close(path_measure(&out, true).1, 100.0 + 12.5 * pi));
        let inward = [(0.0, 0.0, 0.0), (10.0, 0.0, 0.0), (10.0, 10.0, -1.0), (0.0, 10.0, 0.0)];
        assert!(close(path_measure(&inward, true).1, 100.0 - 12.5 * pi));
        // An open quarter arc of radius 10: bulge tan(90°/4).
        let quarter = [(10.0, 0.0, (pi / 8.0).tan()), (0.0, 10.0, 0.0)];
        assert!(close(path_measure(&quarter, false).0, 5.0 * pi));
        // Circle and arc entities.
        let c = Shape::circle("C", 2, [0.0, 0.0], 2.0).unwrap();
        assert!(c.measure == Measure::Area && close(c.quantity, 4.0 * pi) && close(c.length, 4.0 * pi));
        let a = Shape::arc("A", 3, [0.0, 0.0], 10.0, 1.5 * pi, 0.5 * pi).unwrap();
        assert!(a.measure == Measure::Length && close(a.quantity, 10.0 * pi), "an arc through 0 rad");
    }

    #[test]
    fn layers_add_up_and_take_their_elements() {
        let shapes = vec![
            rect("ROAD-ASPH", 0x10, 5.0, 100.0),
            rect("road-asph", 0x11, 5.0, 150.0),
            Shape::path("CURB", 0x12, &[(0.0, 100.0, 0.0), (0.0, 160.0, 0.0)], false).unwrap(),
            Shape::each("CB", 0x13, [4.0, 120.0]),
            Shape::each("CB", 0x14, [4.0, 300.0]),
            rect("NOT-SENT", 0x15, 50.0, 0.0),
        ];
        let t = totals(&shapes);
        assert_eq!(t.iter().map(|t| (t.layer.as_str(), t.measure, t.objects, t.quantity)).collect::<Vec<_>>(), [
            ("CB", Measure::Count, 2, 2.0),
            ("CURB", Measure::Length, 1, 60.0),
            ("NOT-SENT", Measure::Area, 1, 200.0),
            ("ROAD-ASPH", Measure::Area, 2, 400.0),
        ]);
        assert_eq!(t[3].text(), "400.00 m² · 2 closed shapes");
        assert_eq!(t[0].text(), "2 ea · 2 points and blocks");
        assert_eq!(thousands(1234567.891), "1,234,567.89");

        let mut map = LayerMap::default();
        map.set("ROAD-ASPH", Measure::Area, " PAV-9 , REM-2, pav-9 ");
        map.set("CURB", Measure::Length, "CON-1");
        map.set("CB", Measure::Count, "WS-40");
        assert_eq!(map.element("road-asph", Measure::Area), "PAV-9, REM-2");
        let road = main_road();
        let lines = drawing_lines(&shapes, &map, "Site", Some(("Main Road", &road)));
        let got: Vec<(&str, &str, f64, Option<f64>, Option<f64>)> = lines.iter().map(|l| (l.uid.as_str(), l.unit.as_str(), l.quantity, l.from, l.to)).collect();
        assert_eq!(got, [
            ("draw:CB:count:WS-40", "ea", 2.0, Some(120.0), Some(300.0)),
            ("draw:CURB:length:CON-1", "m", 60.0, Some(100.0), Some(160.0)),
            ("draw:ROAD-ASPH:area:PAV-9", "m2", 400.0, Some(100.0), Some(160.0)),
            ("draw:ROAD-ASPH:area:REM-2", "m2", 400.0, Some(100.0), Some(160.0)),
        ]);
        assert_eq!(lines[2].basis["perimeter_m"], json!(120.0));
        assert_eq!(lines[2].source["objects"], json!(2));
        assert_eq!(lines[2].alignment.as_deref(), Some("Main Road"));

        // Per object: one line each, its own stations and handle.
        map.by = By::Object;
        map.set("ROAD-ASPH", Measure::Area, "PAV-9");
        let lines = drawing_lines(&shapes, &map, "Site", Some(("Main Road", &road)));
        let asph: Vec<(&str, f64, Option<f64>, Option<f64>)> = lines.iter().filter(|l| l.element == "PAV-9").map(|l| (l.uid.as_str(), l.quantity, l.from, l.to)).collect();
        assert_eq!(asph, [("draw:ROAD-ASPH:10:PAV-9", 200.0, Some(100.0), Some(110.0)), ("draw:road-asph:11:PAV-9", 200.0, Some(150.0), Some(160.0))]);

        // Without an alignment, or past its ends, a line has no stations.
        let none = drawing_lines(&shapes, &map, "Site", None);
        assert!(none.iter().all(|l| l.alignment.is_none() && l.from.is_none()));
        let far = [Shape::each("CB", 1, [0.0, 900.0])];
        let l = &drawing_lines(&far, &map, "Site", Some(("Main Road", &road)))[0];
        assert_eq!((l.alignment.as_deref(), l.from, l.to), (None, None, None));
    }

    /// The file as RME reads it (the spec's example shape), pinned whole.
    #[test]
    fn the_export_file_matches_the_spec() {
        let mut map = LayerMap::default();
        map.set("ROAD-ASPH", Measure::Area, "PAV-9");
        let road = main_road();
        let lines = drawing_lines(&[rect("ROAD-ASPH", 0x10, 5.0, 100.0)], &map, "Site", Some(("Main Road", &road)));
        let e = Export::new("Lewvan Rehab", "2026-11-20T15:04:05Z", lines);
        let want = r#"{
  "format": "civil-ocs-estimate",
  "version": 1,
  "project": "Lewvan Rehab",
  "exported": "2026-11-20T15:04:05Z",
  "units": "metric",
  "lines": [
    {
      "uid": "draw:ROAD-ASPH:area:PAV-9",
      "element": "PAV-9",
      "kind": "drawing",
      "measure": "area",
      "unit": "m2",
      "quantity": 200.0,
      "alignment": "Main Road",
      "from": 100.0,
      "to": 110.0,
      "source": {
        "drawing": "Site",
        "layer": "ROAD-ASPH",
        "objects": 1
      },
      "basis": {
        "perimeter_m": 60.0,
        "plan_area_m2": 200.0
      },
      "params": {}
    }
  ]
}
"#;
        assert_eq!(e.to_json(), want);
        assert_eq!(serde_json::from_str::<Export>(want).unwrap(), e);
    }

    #[test]
    fn written_read_back_and_compared() {
        let dir = crate::test_support::TempDir::new("rme-export");
        assert!(Export::read(dir.path()).is_none());
        let mut map = LayerMap::default();
        map.set("A", Measure::Area, "PAV-9");
        map.set("B", Measure::Area, "PAV-1");
        map.alignment = Some("Main Road".into());
        map.save(dir.path()).unwrap();
        assert_eq!(LayerMap::load(dir.path()), map);

        let first = Export::new("P", "t1", drawing_lines(&[rect("A", 1, 0.0, 0.0), rect("B", 2, 0.0, 0.0)], &map, "D", None));
        assert_eq!(Changes::between(None, &first).text(), "2 new");
        let path = first.write(dir.path()).unwrap();
        assert_eq!(path, dir.path().join("rme").join("civil-ocs-estimate.json"));
        let old = Export::read(dir.path()).unwrap();
        assert_eq!(old, first);

        // A gets a second rectangle, B goes, C comes.
        map.set("B", Measure::Area, "");
        map.set("C", Measure::Length, "CON-1");
        let shapes = [rect("A", 1, 0.0, 0.0), rect("A", 3, 30.0, 0.0), rect("B", 2, 0.0, 0.0), Shape::path("C", 4, &[(0.0, 0.0, 0.0), (5.0, 0.0, 0.0)], false).unwrap()];
        let second = Export::new("P", "t2", drawing_lines(&shapes, &map, "D", None));
        let c = Changes::between(Some(&old), &second);
        assert_eq!((c.added, c.changed, c.removed, c.same), (1, 1, 1, 0));
        assert_eq!(c.text(), "1 new, 1 changed, 1 gone");
        assert_eq!(Changes::between(Some(&second), &second).text(), "no change");
    }

    /// A corridor line, as `rme_corridor` writes it.
    fn corridor_line(uid: &str, region: u64, quantity: f64) -> Line {
        let source = serde_json::from_str(&format!(r#"{{"corridor": "Main", "region": {region}}}"#)).unwrap();
        Line { uid: uid.into(), element: "CON-19".into(), kind: "corridor-shape".into(), measure: Measure::Volume, unit: "m3".into(), quantity, measures: Map::new(), alignment: None, from: None, to: None, source, basis: Map::new(), params: Map::new() }
    }

    #[test]
    fn region_keys_are_start_stations_to_two_decimals() {
        assert_eq!(region_key(0.0), "@0.00");
        assert_eq!(region_key(-0.001), "@0.00");
        assert_eq!(region_key(120.0), "@120.00");
        assert_eq!(region_key(1234.567), "@1234.57");
        assert_eq!(region_key(-12.5), "@-12.50");
    }

    #[test]
    fn a_split_keeps_every_other_line() {
        // Regions at 0 and 100; then the first is split at 40: the region
        // at 100 becomes number 3 and is still the same line.
        let old = Export::new("P", "t1", vec![corridor_line("corr:Main:@0.00:Lane #1:shape:Pave:CON-19", 1, 10.0), corridor_line("corr:Main:@100.00:Lane #1:shape:Pave:CON-19", 2, 20.0)]);
        let new = Export::new("P", "t2", vec![
            corridor_line("corr:Main:@0.00:Lane #1:shape:Pave:CON-19", 1, 4.0),
            corridor_line("corr:Main:@40.00:Lane #1:shape:Pave:CON-19", 2, 6.0),
            corridor_line("corr:Main:@100.00:Lane #1:shape:Pave:CON-19", 3, 20.0),
        ]);
        let c = Changes::between(Some(&old), &new);
        // The third's region number (in `source`) changed: a changed line,
        // not a gone one and a new one.
        assert_eq!((c.added, c.changed, c.removed), (1, 2, 0));
        assert_eq!(Changes::mark(Some(&old), &new.lines[1]), " \u{b7} new");
        assert!(Changes::mark(Some(&old), &new.lines[2]).starts_with(" \u{b7} changed"));
        assert!(Changes::gone(Some(&old), &new).is_empty());
    }

    #[test]
    fn an_export_from_before_the_start_station_uids_still_compares() {
        let old = Export::new("P", "t1", vec![
            corridor_line("corr:Main:R1:Lane #1:shape:Pave:CON-19", 1, 10.0),
            corridor_line("corr:Main:R2:Lane #1:shape:Pave:CON-19", 2, 20.0),
            corridor_line("earth:Main:R1:cut", 1, 5.0),
            corridor_line("corr:Main:R3:Lane #1:shape:Pave:CON-19", 3, 1.0),
        ]);
        let new = Export::new("P", "t2", vec![
            corridor_line("corr:Main:@0.00:Lane #1:shape:Pave:CON-19", 1, 10.0),
            corridor_line("corr:Main:@100.00:Lane #1:shape:Pave:CON-19", 2, 25.0),
            corridor_line("earth:Main:@0.00:cut", 1, 5.0),
        ]);
        assert_eq!(legacy_uid(&new.lines[1]).as_deref(), Some("corr:Main:R2:Lane #1:shape:Pave:CON-19"));
        assert_eq!(legacy_uid(&new.lines[2]).as_deref(), Some("earth:Main:R1:cut"));
        let c = Changes::between(Some(&old), &new);
        assert_eq!((c.added, c.changed, c.removed, c.same), (0, 1, 1, 2));
        assert_eq!(Changes::mark(Some(&old), &new.lines[0]), "");
        assert_eq!(Changes::mark(Some(&old), &new.lines[1]), " \u{b7} changed (was 20.00 m\u{b3})");
        assert_eq!(Changes::gone(Some(&old), &new).iter().map(|l| l.uid.as_str()).collect::<Vec<_>>(), ["corr:Main:R3:Lane #1:shape:Pave:CON-19"]);
        // A drawing line has no old form.
        assert_eq!(legacy_uid(&Line { uid: "draw:A:area:PAV-9".into(), ..new.lines[0].clone() }), None);
    }

    /// Hunt 2: a line whose numbers are the same never reads `changed (was
    /// <the same numbers>)`: the mark says what did change.
    #[test]
    fn a_changed_line_says_what_changed() {
        let mut was = corridor_line("corr:Main:@0.00:Lane #1:shape:Pave:CON-19", 1, 10.0);
        was.alignment = Some("Main".into());
        (was.from, was.to) = (Some(0.0), Some(100.0));
        was.basis.insert("surface".into(), json!("EG"));
        let old = Export::new("P", "t1", vec![was.clone()]);
        let mark = |l: &Line| Changes::mark(Some(&old), l);
        assert_eq!(mark(&was), "");
        let renamed = Line { alignment: Some("High Street".into()), ..was.clone() };
        assert_eq!(mark(&renamed), " \u{b7} changed (alignment renamed from 'Main')");
        let moved = Line { to: Some(120.0), ..was.clone() };
        assert_eq!(mark(&moved), " \u{b7} changed (stations were 0+000.00 to 0+100.00)");
        let mut ground = was.clone();
        ground.basis.insert("surface".into(), json!("OG"));
        assert_eq!(mark(&ground), " \u{b7} changed (surface was 'EG')");
        let mut region = was.clone();
        region.source.insert("region".into(), json!(2));
        assert_eq!(mark(&region), " \u{b7} changed (region was 1)");
        // Numbers and stations: both said, the old numbers first.
        let both = Line { quantity: 12.0, to: Some(120.0), ..was.clone() };
        assert_eq!(mark(&both), " \u{b7} changed (was 10.00 m\u{b3}; stations were 0+000.00 to 0+100.00)");
        for l in [&renamed, &moved, &ground, &region] {
            assert!(!mark(l).contains(&l.quantity_text()), "{}", mark(l));
        }
    }
}
