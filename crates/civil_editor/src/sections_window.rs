// SPDX-License-Identifier: GPL-3.0-only
//! `civil-editor --sections --project <folder> --open <alignment> [--station <sta>]`:
//! the cross-section window (stage 1). The window owns one free cut line,
//! the equivalent of a single sample line that can be put at any station of
//! the alignment: typed exactly, stepped by the Step field, or dragged along
//! the station bar. At that station it shows every project surface sampled
//! along the line ([`civil_engine::section::SampleLine::section`]), each
//! corridor on the alignment placed as the section views place it
//! ([`civil_engine::corridor::section_slotted`]), the centreline and the cut
//! line with a drag handle at each end.
//!
//! What `RD_SECTIONPROJECT` projects onto the alignment's section views
//! (COGO points and crossing alignments) shows on the cut line too, read
//! only, as the drawing marks it: an X at its offset and elevation with its
//! label to the right ([`civil_engine::section_project`], each group's own
//! swath about the cut line). Projected drawing objects (`OBJ=`) live in
//! the drawing, which this window never reads: the side column counts them.
//!
//! The cut line's widths are the window's own (with Undo and Redo): they
//! start from the alignment's first sample line group, or 20 m each side, and
//! change only the view. The sample line groups are read only for their
//! stations, drawn as faint reference ticks on the station bar. The window
//! writes nothing but **Export CSV** (the points table), and never touches a
//! drawing.
//!
//! Only the shown station is computed, once: the surfaces are indexed once
//! when the window opens and each corridor's inputs loaded once, and the
//! newest [`CACHE_CAP`] stations are kept, so stepping back or a long drag of
//! the station bar stays fluid without the cache growing. Surfaces are
//! sampled wider than the cut line, so a handle drag resamples only when it
//! reaches past what was sampled; the part outside the line is drawn faint.
//!
//! Stage 2 adds two tabs under the section ([`crate::sections_ranges`]):
//! **Regions** edits a corridor's regions (assembly, stations, frequency;
//! split at the cut line, add, delete) and **Overrides** a range's own
//! values for its assembly's Subassembly Parameters. The section shows the
//! unsaved edits at once: the edited corridor is placed from the edited
//! copy, through the same engine path the corridor build uses. **Save…**
//! reviews the changes and writes the corridor files only
//! (`history::apply_corridor_regions`); the drawing is redrawn by OCS's
//! rebuild, not by this window.
//!
//! The corridors of **other** alignments (a crossing road, a parallel road,
//! a ramp) can be shown too, each off until its box is ticked. The first
//! time one is shown it is built as its own build places it and kept as a
//! model ([`civil_engine::corridor_cut`]: its top TIN, its feature lines
//! and its assembly swept between its sections), once per window; each
//! station then only cuts that model along the cut line: its whole
//! assembly (every link, its shapes), and a code marked wherever the
//! line crosses one of its feature lines. The Regions and Overrides tabs edit
//! only this alignment's corridors.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

use civil_engine::alignment::Alignment;
use civil_engine::corridor::{region_problems, same_overrides, section_slotted, top_line, CorridorData, CorridorSection, GroundAt, ParamOverride, Region};
use civil_engine::history;
use civil_engine::project_assemblies::PieceParameter;
use civil_engine::save_review::NamedOnAlignment;
use civil_engine::corridor_cut::{clip_polyline, CorridorCut, CorridorCutter, CorridorModel};
use civil_engine::corridor_inputs::{ground_of, CorridorInputs};
use civil_engine::format::format_station;
use civil_engine::names::file_stem;
use civil_engine::project::Project;
use civil_engine::section::{line_at, SampleLine};
use civil_engine::section_project::{project as project_onto, ProjMark, ProjSource};
use civil_engine::surface::{SurfaceData, TinIndex};
use eframe::egui::{self, Align, Color32, Layout, Pos2, Rect, RichText};

use crate::control::{self, Kind, Named as _};
use crate::drive::Driver;
use crate::save_dialog::{ReviewAction, ReviewLine, SaveDialog};
use crate::screenshot;
use crate::section_cut_live::{CutState, CutWriter};
use crate::sections_profile::{self as strip, Settings, Strip, Track};
use crate::sections_ranges::{self as ranges, Edit, RangeState};
use crate::super_window::parse_station;
use crate::theme;
use crate::ui_kit;

/// The vertical exaggeration a window opens with.
pub const DEFAULT_VEXAG: f64 = 2.0;
const MIN_VEXAG: f64 = 0.1;
const MAX_VEXAG: f64 = 50.0;
/// What ◀ ▶ step by when the window opens, in metres along the alignment.
pub const DEFAULT_STEP: f64 = 20.0;
/// The cut line's widths when the alignment has no sample line group.
pub const DEFAULT_WIDTH: f64 = 20.0;
/// How many stations' sections are kept.
pub const CACHE_CAP: usize = 200;
/// A sample line end's handle, and how near a press must be to grab it.
const HANDLE_RADIUS: f32 = 6.0;
const HANDLE_GRAB: f32 = 12.0;
/// How near the pointer must be to a line, on screen, for the readout to
/// name it.
const READOUT_PIXELS: f32 = 20.0;
/// The least a surface is sampled past the centreline on each side, in
/// metres, so a handle drag rarely needs a new sample.
const MIN_SPAN: f64 = 30.0;
/// Other alignments' corridors, drawn in this colour so they read
/// apart from this alignment's corridors (solid, in the primary colour).
const OTHER_CORRIDOR: Color32 = theme::PROFILE_DESIGN;
/// Projected objects (`RD_SECTIONPROJECT`): their X and label.
const PROJECTED: Color32 = theme::POINT;
/// One colour per project surface, in project order (the first is usually
/// the existing ground, drawn as the profile window draws it).
const SURFACE_COLOURS: [Color32; 5] = [theme::PROFILE_GROUND, theme::PROFILE_CURVE, theme::OTHER_ALIGNMENT, theme::PROFILE_PVI, theme::CONTOUR_MAJOR];

/// Runs of (offset, elevation), right positive, as a surface section is.
type Runs = Vec<Vec<(f64, f64)>>;

/// Which end of the sample line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Left,
    Right,
}

/// A sample line group's two widths, in metres from the centreline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Widths {
    pub left: f64,
    pub right: f64,
}

impl Widths {
    pub fn get(self, end: End) -> f64 {
        match end {
            End::Left => self.left,
            End::Right => self.right,
        }
    }

    /// The widths with one side set; a width is never below zero, and a
    /// value that is not a number keeps the old one.
    pub fn with(self, end: End, value: f64) -> Self {
        let value = if value.is_finite() { value.max(0.0) } else { self.get(end) };
        match end {
            End::Left => Self { left: value, ..self },
            End::Right => Self { right: value, ..self },
        }
    }
}

/// The cut line's width edits: what is shown, the last undo step, and the
/// steps either way. A drag or a typing session changes `current` live and
/// becomes one undo step when it ends ([`Self::commit`]).
#[derive(Debug, Clone, PartialEq)]
pub struct WidthEdit {
    pub current: Widths,
    committed: Widths,
    undo: Vec<Widths>,
    redo: Vec<Widths>,
}

impl WidthEdit {
    pub fn new(start: Widths) -> Self {
        Self { current: start, committed: start, undo: Vec::new(), redo: Vec::new() }
    }

    /// Change one side live (a handle drag, a field being typed).
    pub fn set(&mut self, end: End, value: f64) {
        self.current = self.current.with(end, value);
    }

    /// End the live change: it becomes one undo step if it changed anything.
    pub fn commit(&mut self) {
        if self.current != self.committed {
            self.undo.push(self.committed);
            self.redo.clear();
            self.committed = self.current;
        }
    }

    pub fn undo(&mut self) {
        self.commit();
        if let Some(w) = self.undo.pop() {
            self.redo.push(self.current);
            self.current = w;
            self.committed = w;
        }
    }

    pub fn redo(&mut self) {
        if let Some(w) = self.redo.pop() {
            self.undo.push(self.current);
            self.current = w;
            self.committed = w;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() || self.current != self.committed
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

/// A station picked on the station bar, to the centimetre.
pub fn bar_station(s: f64) -> f64 {
    (s * 100.0).round() / 100.0
}

/// One row of the "Points at this station" table.
#[derive(Debug, Clone, PartialEq)]
pub struct PointRow {
    pub source: String,
    pub code: String,
    pub offset: f64,
    pub elevation: f64,
    /// Percent, to the next point of the same source; `None` for the last.
    pub slope: Option<f64>,
}

/// The slope from `a` to `b` in percent; `None` for a vertical step.
pub fn slope(a: (f64, f64), b: (f64, f64)) -> Option<f64> {
    ((b.0 - a.0).abs() > 1e-9).then(|| (b.1 - a.1) / (b.0 - a.0) * 100.0)
}

/// The part of a run between offsets `lo` and `hi`, with the ends cut where
/// the run crosses them.
pub fn clip_run(run: &[(f64, f64)], lo: f64, hi: f64) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    let at = |a: (f64, f64), b: (f64, f64), o: f64| {
        let t = if (b.0 - a.0).abs() > 1e-12 { (o - a.0) / (b.0 - a.0) } else { 0.0 };
        (o, a.1 + t * (b.1 - a.1))
    };
    for (k, &p) in run.iter().enumerate() {
        let inside = p.0 >= lo - 1e-9 && p.0 <= hi + 1e-9;
        if k > 0 {
            let q = run[k - 1];
            for edge in [lo, hi] {
                if (q.0 < edge && p.0 > edge) || (q.0 > edge && p.0 < edge) {
                    out.push(at(q, p, edge));
                }
            }
        }
        if inside {
            out.push(p);
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-9);
    out
}

/// Rows of a run of points, each with its slope to the next.
fn run_rows(source: &str, code: &str, points: &[(f64, f64)], out: &mut Vec<PointRow>) {
    for (k, &p) in points.iter().enumerate() {
        let slope = points.get(k + 1).and_then(|&q| slope(p, q));
        out.push(PointRow { source: source.to_owned(), code: code.to_owned(), offset: p.0, elevation: p.1, slope });
    }
}

/// A corridor's rows: its top points left to right (as
/// [`civil_engine::corridor::top_line`] runs), then the points under the
/// finished top, each run with slopes to its next point.
pub fn corridor_rows(name: &str, s: &CorridorSection) -> Vec<PointRow> {
    let source = format!("Corridor {name}");
    let mut top: Vec<(String, f64, f64)> = Vec::new();
    let mut below: Vec<(String, f64, f64)> = Vec::new();
    for (k, (code, x, y)) in s.placed.points.iter().enumerate() {
        let p = (s.placed.label(code), *x, s.grade + y);
        if s.placed.below.get(k).copied().unwrap_or(false) {
            below.push(p);
        } else {
            top.push(p);
        }
    }
    let mut out = Vec::new();
    for mut group in [top, below] {
        group.sort_by(|a, b| a.1.total_cmp(&b.1).then(b.2.total_cmp(&a.2)));
        for (k, (code, o, z)) in group.iter().enumerate() {
            let slope = group.get(k + 1).and_then(|n| slope((*o, *z), (n.1, n.2)));
            out.push(PointRow { source: source.clone(), code: code.clone(), offset: *o, elevation: *z, slope });
        }
    }
    out
}

/// The rows as CSV: `source,code,offset,elevation,slope_to_next_percent`,
/// offsets right positive.
pub fn rows_csv(rows: &[PointRow]) -> String {
    let quote = |s: &str| if s.contains([',', '"']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_owned() };
    let mut out = String::from("source,code,offset,elevation,slope_to_next_percent\n");
    for r in rows {
        let slope = r.slope.map(|s| format!("{s:.2}")).unwrap_or_default();
        out.push_str(&format!("{},{},{:.3},{:.3},{slope}\n", quote(&r.source), quote(&r.code), r.offset, r.elevation));
    }
    out
}

/// An offset as read: `3.250 R`, `3.250 L`, or `0.000` on the centreline.
pub fn format_offset(o: f64) -> String {
    if o.abs() < 0.0005 {
        "0.000".to_owned()
    } else {
        format!("{:.3} {}", o.abs(), if o < 0.0 { "L" } else { "R" })
    }
}

/// What the readout says about the point under the pointer.
#[derive(Debug, Clone, PartialEq)]
pub struct Readout {
    pub offset: f64,
    /// The named line's elevation there, or the pointer's when none is near.
    pub elevation: f64,
    /// The pointer's own elevation.
    pub pointer: f64,
    pub slope: Option<f64>,
    pub source: Option<String>,
    /// Every line under the offset, in the lines' order (one per name, its
    /// segment nearest the pointer): name, elevation, slope.
    pub all: Vec<(String, f64, Option<f64>)>,
}

impl Readout {
    /// One row per line under the offset: its elevation, slope, and Δ from
    /// the named line (`▶`), or from the pointer when none is near.
    pub fn details(&self) -> Vec<String> {
        let base = if self.source.is_some() { self.elevation } else { f64::NAN };
        let width = self.all.iter().map(|r| r.0.chars().count()).max().unwrap_or(0);
        self.all
            .iter()
            .map(|(name, e, s)| {
                let me = self.source.as_deref() == Some(name.as_str());
                let slope = s.map_or("-".to_owned(), |s| format!("{s:.2} %"));
                let delta = if me {
                    String::new()
                } else if base.is_finite() {
                    format!("  Δ {:+.3}", e - base)
                } else {
                    format!("  Δ pointer {:+.3}", e - self.pointer)
                };
                format!("{} {name:<width$}  {e:>9.3}  {slope:>9}{delta}", if me { "▶" } else { " " })
            })
            .collect()
    }

    pub fn text(&self) -> String {
        match &self.source {
            Some(source) => {
                let slope = self.slope.map_or("-".to_owned(), |s| format!("{s:.2} %"));
                format!("Offset {} · Elevation {:.3} · Slope {slope} · {source}", format_offset(self.offset), self.elevation)
            }
            None => format!("Offset {} · Elevation {:.3} (pointer) · no line here", format_offset(self.offset), self.elevation),
        }
    }
}

/// The readout at offset `o`, pointer elevation `z`: the line of `lines`
/// whose segment under `o` is nearest in elevation, within `tolerance`
/// metres, with its elevation and slope there.
pub fn readout_at(o: f64, z: f64, lines: &[(String, Vec<(f64, f64)>)], tolerance: f64) -> Readout {
    let mut best: Option<(f64, f64, Option<f64>, &str)> = None;
    let mut all: Vec<(String, f64, Option<f64>, f64)> = Vec::new();
    for (name, points) in lines {
        for w in points.windows(2) {
            let (a, b) = (w[0], w[1]);
            if o < a.0.min(b.0) - 1e-9 || o > a.0.max(b.0) + 1e-9 {
                continue;
            }
            let t = if (b.0 - a.0).abs() > 1e-12 { (o - a.0) / (b.0 - a.0) } else { 0.0 };
            let e = a.1 + t * (b.1 - a.1);
            let d = (e - z).abs();
            match all.iter_mut().find(|r| r.0 == *name) {
                Some(r) if d < r.3 => *r = (name.clone(), e, slope(a, b), d),
                Some(_) => {}
                None => all.push((name.clone(), e, slope(a, b), d)),
            }
            if d <= tolerance && best.is_none_or(|(bd, ..)| d < bd) {
                best = Some((d, e, slope(a, b), name));
            }
        }
    }
    let all = all.into_iter().map(|(n, e, s, _)| (n, e, s)).collect();
    match best {
        Some((_, e, s, name)) => Readout { offset: o, elevation: e, pointer: z, slope: s, source: Some(name.to_owned()), all },
        None => Readout { offset: o, elevation: z, pointer: z, slope: None, source: None, all },
    }
}

/// A round grid step (1, 2 or 5 × 10ⁿ) at least `raw`.
fn nice_step(raw: f64) -> f64 {
    if !(raw.is_finite() && raw > 0.0) {
        return 1.0;
    }
    let p = 10f64.powf(raw.log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|m| m * p).find(|s| *s >= raw).unwrap_or(10.0 * p)
}

/// The project as the window reads it once: the alignment, every surface
/// with its index, and each corridor on the alignment with its inputs.
struct Loaded {
    alignment: Alignment,
    /// Held for the window's life: the indexes borrow them. A window opens
    /// one alignment and never reloads, so this is read once per process.
    surfaces: &'static [SurfaceData],
    indexes: Vec<TinIndex<'static>>,
    corridors: Vec<LoadedCorridor>,
    /// Every corridor on another alignment, in project order.
    others: Vec<OtherCorridor>,
    /// What the alignment's section view groups project
    /// (`RD_SECTIONPROJECT`): per group, its swath and its sources.
    projected: Vec<(f64, Vec<ProjSource>)>,
    /// Projected drawing objects (`OBJ=`), which only the drawing has.
    projected_objects: usize,
}

/// A corridor on another alignment, cut by this window's line.
struct OtherCorridor {
    data: CorridorData,
    /// Its built model, made the first time it is shown and kept for the
    /// window's life (it borrows the leaked model, as the surface indexes
    /// do); why it could not be built, if it could not.
    model: Option<Result<CorridorCutter<'static>, String>>,
}

impl OtherCorridor {
    /// Its checkbox: "Corridor: <name> (<its alignment>)".
    fn label(&self) -> String {
        format!("Corridor: {} ({})", self.data.name, self.data.alignment)
    }

    /// Its Source in the table and the readout.
    fn source(&self) -> String {
        format!("Corridor {} ({})", self.data.name, self.data.alignment)
    }
}

/// Build corridor `c` of another alignment, as its own build does, and its
/// model: done once per window.
fn other_model(project: &Project, surfaces: &[SurfaceData], c: &CorridorData) -> Result<CorridorCutter<'static>, String> {
    let data = project.alignment(&c.alignment)?;
    let a = Alignment::new(&data).map_err(|e| e.to_string())?;
    let inputs = project.corridor_inputs(c, surfaces)?;
    let sections = inputs.build(&a, c)?;
    let model = CorridorModel::new(&sections).map_err(|e| e.to_string())?;
    Ok(CorridorCutter::new(Box::leak(Box::new(model))))
}

/// The table rows of another alignment's corridor: each run of its top on
/// the cut line, with the feature line crossings in it carrying their codes
/// (the other points "-"), and a crossing outside every run on its own.
pub fn other_rows(source: &str, cut: &CorridorCut, lo: f64, hi: f64) -> Vec<PointRow> {
    let inside = |o: f64| o >= lo - 1e-9 && o <= hi + 1e-9;
    let mut placed = vec![false; cut.codes.len()];
    let mut out = Vec::new();
    for run in &cut.runs {
        let clipped = clip_run(run, lo, hi);
        let (Some(a), Some(b)) = (clipped.first(), clipped.last()) else { continue };
        let (a, b) = (a.0, b.0);
        let mut pts: Vec<(String, f64, f64)> = clipped.iter().map(|p| ("-".to_owned(), p.0, p.1)).collect();
        for (k, (code, o, z)) in cut.codes.iter().enumerate() {
            if !placed[k] && inside(*o) && *o >= a - 1e-6 && *o <= b + 1e-6 {
                placed[k] = true;
                pts.retain(|p| (p.1 - o).abs() > 1e-6);
                pts.push((code.clone(), *o, *z));
            }
        }
        pts.sort_by(|x, y| x.1.total_cmp(&y.1));
        for (k, (code, o, z)) in pts.iter().enumerate() {
            let slope = pts.get(k + 1).and_then(|n| slope((*o, *z), (n.1, n.2)));
            out.push(PointRow { source: source.to_owned(), code: code.clone(), offset: *o, elevation: *z, slope });
        }
    }
    for (k, (code, o, z)) in cut.codes.iter().enumerate() {
        if !placed[k] && inside(*o) {
            out.push(PointRow { source: source.to_owned(), code: code.clone(), offset: *o, elevation: *z, slope: None });
        }
    }
    out
}

/// One corridor on the alignment.
struct LoadedCorridor {
    /// As the project stored it when the window read it (or last saved it):
    /// Save refuses if the file says anything else by then.
    read: CorridorData,
    /// `read` with the window's unsaved ranges and overrides: what the
    /// section places.
    work: CorridorData,
    inputs: Result<CorridorInputs, String>,
    /// Why an assembly (with a region's overrides) cannot be placed.
    unplaced: Vec<(String, Vec<ParamOverride>, String)>,
}

/// One station's sections, kept in the cache.
struct StationSections {
    /// How far each side the surfaces were sampled.
    span: Widths,
    /// Why the guide line could not be made, if it could not.
    line_error: Option<String>,
    /// Per project surface.
    surfaces: Vec<Runs>,
    /// Per corridor on the alignment.
    corridors: Vec<Result<CorridorSection, String>>,
    /// Per corridor: its ranges were edited since it was placed here, so it
    /// is placed again when this station is shown.
    stale: Vec<bool>,
    /// Per corridor on another alignment: its cut along the sampled span,
    /// made when it is first shown at this station.
    others: Vec<Option<Result<CorridorCut, String>>>,
}

impl Loaded {
    fn load(project: &Project, name: &str) -> Result<(Self, String), String> {
        let data = project.alignment(name)?;
        let stored = data.name.clone().unwrap_or_else(|| name.to_owned());
        let alignment = Alignment::new(&data).map_err(|e| e.to_string())?;
        // Not the volume surfaces: their elevations are depths, and a
        // section cut through one would sit near elevation 0 (hunt 3).
        let surfaces: Vec<SurfaceData> = project.surfaces().into_iter().filter(|s| !s.definition.is_volume()).collect();
        let surfaces: &'static [SurfaceData] = Box::leak(surfaces.into_boxed_slice());
        let indexes = surfaces.iter().map(|s| TinIndex::new(&s.tin)).collect();
        let (mine, others): (Vec<CorridorData>, Vec<CorridorData>) = project.corridors().into_iter().partition(|c| c.alignment.eq_ignore_ascii_case(&stored));
        let corridors = mine
            .into_iter()
            .map(|c| {
                let inputs = project.corridor_inputs(&c, surfaces);
                LoadedCorridor { work: c.clone(), read: c, inputs, unplaced: Vec::new() }
            })
            .collect();
        let others = others.into_iter().map(|data| OtherCorridor { data, model: None }).collect();
        let sets = civil_engine::section_project::projected_on(project, &stored);
        let projected_objects = sets.iter().map(|v| v.objects.len()).sum();
        let projected = sets.iter().map(|v| (v.swath(), civil_engine::section_project::project_sources(project, v).0)).collect();
        Ok((Self { alignment, surfaces, indexes, corridors, others, projected, projected_objects }, stored))
    }

    /// Other corridor `k` cut by the line at `station` reaching `span`;
    /// its model must be built.
    fn other_at(&self, k: usize, station: f64, span: Widths) -> Result<CorridorCut, String> {
        match &self.others[k].model {
            Some(Ok(cutter)) => line_at(&self.alignment, station, span.left, span.right).map(|l| cutter.cut(&l)).map_err(|e| e.to_string()),
            Some(Err(e)) => Err(e.clone()),
            None => Err("not built".to_owned()),
        }
    }

    /// The projected objects on the cut line at `station` with widths `w`:
    /// each group's sources in its swath about the line, a mark two groups
    /// both place shown once.
    fn projected_at(&self, station: f64, w: Widths) -> Vec<ProjMark> {
        if self.projected.is_empty() {
            return Vec::new();
        }
        let Ok(line) = line_at(&self.alignment, station, w.left, w.right) else { return Vec::new() };
        let mut out: Vec<ProjMark> = Vec::new();
        for (swath, sources) in &self.projected {
            for m in sources.iter().flat_map(|src| project_onto(&line, *swath, src).marks) {
                if !out.iter().any(|o| o.label == m.label && (o.offset - m.offset).abs() < 1e-6 && (o.z - m.z).abs() < 1e-6) {
                    out.push(m);
                }
            }
        }
        out
    }

    /// The first station where a corridor on the alignment has a section
    /// (its first region's start, moved inside its profile), and what ◀
    /// says there. `None` with no corridor, or when that is the
    /// alignment's own start.
    fn first_section(&self) -> Option<(f64, String)> {
        use civil_engine::corridor_region_edit::{first_section_station, FirstBy};
        let a = &self.alignment;
        let (s, by, c) = self
            .corridors
            .iter()
            .filter_map(|c| {
                let inputs = c.inputs.as_ref().ok()?;
                let (s, by) = first_section_station(a, &inputs.profile, &c.read.effective_regions(a))?;
                Some((s, by, &c.read))
            })
            .min_by(|x, y| a.station_to_internal(x.0).total_cmp(&a.station_to_internal(y.0)))?;
        if a.station_to_internal(s) <= a.station_to_internal(a.sta_start) + 1e-6 {
            return None;
        }
        let why = match by {
            FirstBy::ProfileStart => format!("profile '{}' starts here", c.profile),
            FirstBy::RegionStart => format!("corridor '{}' starts here", c.name),
        };
        // Short: it sits in the top row, before Fit and Open.
        Some((s, format!("First section: {why}.")))
    }

    /// Every surface's section along the line at `station` reaching `span`.
    fn sample(&self, station: f64, span: Widths) -> (Vec<Runs>, Option<String>) {
        match line_at(&self.alignment, station, span.left, span.right) {
            Ok(line) => (self.indexes.iter().map(|idx| line.section(idx)).collect(), None),
            Err(e) => (vec![Vec::new(); self.indexes.len()], Some(e.to_string())),
        }
    }

    /// Corridor `k` placed at `station`, as the section views place it. Its
    /// ground is the window's own index of that surface.
    fn corridor_at(&self, k: usize, station: f64) -> Result<CorridorSection, String> {
        let LoadedCorridor { work: data, inputs, unplaced, .. } = &self.corridors[k];
        let inputs = inputs.as_ref().map_err(Clone::clone)?;
        let x = self.alignment.station_to_internal(station);
        let holding = data
            .effective_regions(&self.alignment)
            .into_iter()
            .rev()
            .find(|r| self.alignment.station_to_internal(r.start) - 1e-6 <= x && x <= self.alignment.station_to_internal(r.end) + 1e-6);
        if let Some(r) = holding {
            if let Some((_, _, why)) = unplaced.iter().find(|(n, o, _)| n.eq_ignore_ascii_case(&r.assembly) && same_overrides(o, &r.overrides)) {
                return Err(why.clone());
            }
        }
        let own = inputs.surface.as_ref().and_then(|s| self.surfaces.iter().position(|t| t.name == s.name)).map(|i| &self.indexes[i]);
        let ground: Option<Box<dyn Fn(&SampleLine) -> Runs + '_>> = match (&inputs.surface, own) {
            (Some(_), Some(idx)) => Some(Box::new(move |l: &SampleLine| l.section(idx))),
            (Some(s), None) => Some(Box::new(ground_of(s))),
            (None, _) => None,
        };
        let ground: Option<GroundAt> = ground.as_deref().map(|g| g as GroundAt);
        let targets = inputs.targets();
        let placed = inputs.with_slots(|slotted, lines| {
            section_slotted(&self.alignment, &inputs.profile, slotted, data, station, ground, &targets, lines).map_err(|e| e.to_string())
        })?;
        placed.ok_or_else(|| "no section at this station (outside its regions or its profile)".to_owned())
    }
}

/// How far to sample for widths `w`.
fn span_for(w: Widths) -> Widths {
    Widths { left: (w.left * 2.0).max(MIN_SPAN), right: (w.right * 2.0).max(MIN_SPAN) }
}

/// The cache key of a displayed station (to the millimetre).
fn station_key(station: f64) -> i64 {
    (station * 1000.0).round() as i64
}

/// The canvas view: the (offset, elevation) at the centre and the screen
/// points per metre across; up is that times the vertical scale.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SectionView {
    center: (f64, f64),
    scale: f64,
}

impl SectionView {
    fn fit(bounds: (f64, f64, f64, f64), rect: Rect, vexag: f64) -> Self {
        let (o0, o1, z0, z1) = bounds;
        let (w, h) = ((o1 - o0).max(1.0), ((z1 - z0) * vexag).max(1.0));
        let (aw, ah) = (f64::from(rect.width() - 120.0).max(40.0), f64::from(rect.height() - 90.0).max(40.0));
        let scale = (aw / w).min(ah / h);
        Self { center: ((o0 + o1) / 2.0, (z0 + z1) / 2.0), scale: if scale.is_finite() && scale > 0.0 { scale } else { 1.0 } }
    }

    fn to_screen(self, rect: Rect, vexag: f64, (o, z): (f64, f64)) -> Pos2 {
        let c = rect.center();
        Pos2::new(c.x + ((o - self.center.0) * self.scale) as f32, c.y - ((z - self.center.1) * self.scale * vexag) as f32)
    }

    fn to_world(self, rect: Rect, vexag: f64, p: Pos2) -> (f64, f64) {
        let c = rect.center();
        (self.center.0 + f64::from(p.x - c.x) / self.scale, self.center.1 - f64::from(p.y - c.y) / (self.scale * vexag))
    }
}

/// How much wider and taller than the corridor section Fit frames: the
/// section plus 20 %, a tenth on each side.
const FIT_MARGIN: f64 = 0.2;

/// The box Fit frames around a corridor section's points (offset,
/// elevation): their extent plus `FIT_MARGIN`, never less than half a metre
/// of air on a side (a level lane has no height of its own). `None` when
/// there is no point to frame.
fn corridor_frame(points: impl IntoIterator<Item = (f64, f64)>) -> Option<(f64, f64, f64, f64)> {
    let (mut o0, mut o1, mut z0, mut z1) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
    for (o, z) in points {
        if o.is_finite() && z.is_finite() {
            (o0, o1, z0, z1) = (o0.min(o), o1.max(o), z0.min(z), z1.max(z));
        }
    }
    if !(o0.is_finite() && z0.is_finite()) {
        return None;
    }
    let (po, pz) = (((o1 - o0) * FIT_MARGIN / 2.0).max(0.5), ((z1 - z0) * FIT_MARGIN / 2.0).max(0.5));
    Some((o0 - po, o1 + po, z0 - pz, z1 + pz))
}

/// Whether an elevation tick's label at screen height `y` is clear of the
/// axis title, which has the canvas's top row (`top` is the canvas's top
/// edge, `size` the labels' font size).
fn elevation_label_clear(y: f32, top: f32, size: f32) -> bool {
    y - size / 2.0 >= top + AXIS_TITLE_TOP + size + 2.0
}

/// Where the axis title starts under the canvas's top edge.
const AXIS_TITLE_TOP: f32 = 4.0;

/// The view `fit` would give, kept at `held`'s scale: the station bar drag
/// re-centres on each station without the scale jumping.
fn hold_scale(held: SectionView, fit: SectionView) -> SectionView {
    SectionView { center: fit.center, scale: held.scale }
}

/// Where an end's handle is drawn: at the end's offset, in the band under
/// the section.
fn handle_at(view: SectionView, rect: Rect, vexag: f64, w: Widths, band_y: f32, end: End) -> Pos2 {
    let o = if end == End::Left { -w.left } else { w.right };
    Pos2::new(view.to_screen(rect, vexag, (o, 0.0)).x, band_y)
}


/// What the window writes, said on Save…'s hover (enabled or not).
const WRITES_NOTE: &str = "This window writes only on Save… and Export CSV: the cut line and its widths are the window's own, and no sample line group is changed.";

/// The lower part's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    SectionData,
    Ranges,
    Overrides,
}

pub struct SectionsApp {
    project: Project,
    /// The alignment as typed, then as stored once loaded.
    alignment: String,
    loaded: Result<Loaded, String>,
    /// The cut line's displayed station, always on the alignment.
    station: f64,
    station_text: String,
    station_note: Option<String>,
    /// Where the corridor's first section is, when that is past the
    /// alignment's start, and what ◀ says there: the window opens on it,
    /// and stepping back stops on it.
    first_section: Option<(f64, String)>,
    /// How far ◀ ▶ and the arrow keys move, in metres along the alignment.
    step: f64,
    /// The cut line's widths: the window's own, never written anywhere.
    widths: WidthEdit,
    /// Every sample line group's stations, for faint reference ticks.
    ticks: Vec<f64>,
    vexag: f64,
    view: Option<SectionView>,
    /// The view was zoomed or panned by hand: a new station keeps it.
    touched: bool,
    /// Fit was pressed: the fit frames the road (the shown corridors'
    /// sections plus 20 %) and not the whole cut line. Off on open, so the
    /// cut line's handles and widths are on the canvas; a second press of
    /// Fit turns it off again (see [`Self::press_fit`]).
    fit_road: bool,
    /// What the view was last fitted to: the station and the canvas size.
    fitted: Option<(i64, egui::Vec2)>,
    /// The station bar is being dragged: a new station keeps the scale and
    /// only re-centres, and the view is fitted again on release.
    bar_dragging: bool,
    show_corridors: Vec<bool>,
    show_surfaces: Vec<bool>,
    show_codes: bool,
    /// Show the projected objects (`RD_SECTIONPROJECT`).
    show_projected: bool,
    /// Per corridor on another alignment: shown (off when the window opens).
    show_others: Vec<bool>,
    /// Other corridors' models built, for the state line and the tests:
    /// each is built once per window.
    other_built: usize,
    cache: HashMap<i64, StationSections>,
    /// The cache's keys, oldest first, so it can be capped.
    cache_order: VecDeque<i64>,
    /// Full station computations and surface resamples made, for the state
    /// line and the tests (a cached station adds none).
    computed: usize,
    resampled: usize,
    drag: Option<End>,
    /// A width field is being typed or dragged this frame.
    field_active: bool,
    readout: Option<Readout>,
    tab: Tab,
    export_confirm: Option<PathBuf>,
    export_note: Option<String>,
    /// Every corridor's regions as the window edits them, with undo.
    ranges: Edit<RangeState>,
    /// What each corridor's work copy was last made from.
    synced: RangeState,
    /// The corridor the Ranges and Overrides tabs edit.
    range_corridor: usize,
    /// The range the Overrides tab edits; the one holding the cut line
    /// when none was picked.
    range_selected: Option<usize>,
    /// What the last range operation said (a refusal, dropped slots).
    range_note: Option<String>,
    /// An override cell being typed, by (piece, parameter).
    override_text: HashMap<(usize, String), String>,
    /// Each assembly's parameters, by name in lower case, read once.
    params: HashMap<String, Result<Vec<PieceParameter>, String>>,
    /// The project's assemblies, for the Assembly dropdowns.
    assembly_names: Vec<String>,
    /// A range field is being typed or dragged this frame.
    range_active: bool,
    review: Option<SaveDialog>,
    save_note: Option<String>,
    /// What the title bar's Edit Corridor button last said: the composer
    /// opened, or why it could not.
    open_note: Option<Result<String, String>>,
    screenshot: Option<screenshot::Task>,
    drive: Option<Driver>,
    close_now: bool,
    /// Close was asked for with region or override edits unsaved: the
    /// Save, Discard edits or Cancel ask is open.
    close_ask: bool,
    /// The ask's Save opened the review: its write closes the window.
    close_after_save: bool,
    /// The cut line shown in the drawing (`.civil-live/section-cut.json`).
    live: CutWriter,
    /// The alignment's profiles, for the Profile strip above the section.
    strip: Strip,
    /// The Profile strip is being dragged along: as a station bar drag.
    strip_dragging: bool,
    /// What the window remembers between sessions: the Profile strip, on or
    /// off, and its height.
    settings: Settings,
    /// As last written to `settings_path`.
    settings_saved: Settings,
    /// Where the settings are kept; `None` in a driven or screenshotted
    /// window and in the tests, which remember nothing.
    settings_path: Option<PathBuf>,
}

impl SectionsApp {
    /// Open on `pick` of the project in `folder`, at displayed station `at`
    /// (the alignment's start when `None`).
    pub fn new(cc: &eframe::CreationContext<'_>, folder: PathBuf, pick: Option<&str>, at: Option<f64>, shot: Option<screenshot::Task>) -> Self {
        theme::apply(&cc.egui_ctx);
        let name = folder.file_name().and_then(|n| n.to_str()).unwrap_or("project").to_owned();
        Self::with_project(Project::new(&name, &folder), pick, at, shot)
    }

    /// Test seam (the window hunt): the window on `project`, at `pick`.
    #[cfg(test)]
    pub(crate) fn hunt_open(project: Project, pick: Option<&str>, at: Option<f64>) -> Self {
        Self::with_project(project, pick, at, None)
    }

    fn with_project(project: Project, pick: Option<&str>, at: Option<f64>, screenshot: Option<screenshot::Task>) -> Self {
        let mut app = Self {
            alignment: pick.unwrap_or_default().to_owned(),
            loaded: Err(format!("No alignment given: open the window from OCS ({}).", crate::ocs_path::SECTION_VIEWER.path())),
            station: 0.0,
            station_text: String::new(),
            station_note: None,
            first_section: None,
            step: DEFAULT_STEP,
            widths: WidthEdit::new(Widths { left: DEFAULT_WIDTH, right: DEFAULT_WIDTH }),
            ticks: Vec::new(),
            vexag: DEFAULT_VEXAG,
            view: None,
            touched: false,
            fit_road: false,
            fitted: None,
            bar_dragging: false,
            show_corridors: Vec::new(),
            show_surfaces: Vec::new(),
            show_codes: false,
            show_projected: true,
            show_others: Vec::new(),
            other_built: 0,
            cache: HashMap::new(),
            cache_order: VecDeque::new(),
            computed: 0,
            resampled: 0,
            drag: None,
            field_active: false,
            readout: None,
            tab: Tab::SectionData,
            export_confirm: None,
            export_note: None,
            ranges: Edit::new(Vec::new()),
            synced: Vec::new(),
            range_corridor: 0,
            range_selected: None,
            range_note: None,
            override_text: HashMap::new(),
            params: HashMap::new(),
            assembly_names: Vec::new(),
            range_active: false,
            review: None,
            save_note: None,
            open_note: None,
            screenshot,
            drive: None,
            close_now: false,
            close_ask: false,
            close_after_save: false,
            live: CutWriter::new(project.dir.clone()),
            strip: Strip::default(),
            strip_dragging: false,
            settings: Settings::default(),
            settings_saved: Settings::default(),
            settings_path: None,
            project,
        };
        if let Some(name) = pick {
            app.load(name, at);
        }
        app
    }

    pub fn start_drive(&mut self, driver: Driver) {
        self.drive = Some(driver);
    }

    /// Open with the settings kept in `path` and keep them there from now
    /// on (a window opened by hand).
    pub fn remember_settings(&mut self, path: PathBuf) {
        self.settings = Settings::load(&path);
        self.settings_saved = self.settings;
        self.settings_path = Some(path);
    }

    /// Write the settings once they have changed and the pointer is up (a
    /// resize drag writes once, on release).
    fn save_settings(&mut self, pointer_down: bool) {
        if self.settings == self.settings_saved || pointer_down {
            return;
        }
        if let Some(path) = &self.settings_path {
            self.settings.save(path);
        }
        self.settings_saved = self.settings;
    }

    /// Put the cut line at the station under screen `x` of `track` (to the
    /// centimetre): a click or drag on the station bar or the Profile strip.
    fn scrub(&mut self, track: Track, x: f32) {
        let Ok(loaded) = &self.loaded else { return };
        let target = bar_station(loaded.alignment.internal_to_station(track.internal_at(x)));
        if (target - self.station).abs() > 1e-9 {
            self.go_to(target);
        }
    }

    fn load(&mut self, name: &str, at: Option<f64>) {
        self.loaded = Loaded::load(&self.project, name).map(|(loaded, stored)| {
            self.alignment = stored;
            loaded
        });
        let Ok(loaded) = &self.loaded else { return };
        self.show_corridors = vec![true; loaded.corridors.len()];
        self.show_surfaces = vec![true; loaded.surfaces.len()];
        self.show_others = vec![false; loaded.others.len()];
        let start: RangeState = loaded.corridors.iter().map(|c| ranges::start_regions(&c.read, &loaded.alignment)).collect();
        self.ranges = Edit::new(start.clone());
        self.synced = start;
        self.assembly_names = self.project.assembly_copies();
        // The marker reads the profile the corridor follows.
        self.strip = Strip::load(&self.project, &self.alignment, loaded.corridors.first().map(|c| c.read.profile.as_str()));
        // The widths start from the first sample line group's, if any; the
        // groups' stations are only reference ticks.
        let groups = self.project.sample_groups(&self.alignment);
        if let Some(g) = groups.first() {
            self.widths = WidthEdit::new(Widths { left: g.left, right: g.right });
        }
        let mut ticks: Vec<f64> = groups.iter().filter_map(|g| g.stations(&loaded.alignment).ok()).flatten().collect();
        ticks.sort_by(f64::total_cmp);
        ticks.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        self.ticks = ticks;
        // The window opens where the corridor has a section, so the first
        // look shows the road; a station asked for is kept exactly.
        self.first_section = loaded.first_section();
        let start = self.first_section.as_ref().map_or(loaded.alignment.sta_start, |f| f.0);
        self.go_to(at.unwrap_or(start));
    }

    /// The alignment's first and last displayed stations.
    fn range(&self) -> Option<(f64, f64)> {
        self.loaded.as_ref().ok().map(|l| (l.alignment.sta_start, l.alignment.built_sta_end()))
    }

    /// Show displayed station `s`, clamped to the alignment. Returns whether
    /// it had to be clamped.
    fn go_to(&mut self, s: f64) -> bool {
        let Some((lo, hi)) = self.range() else { return false };
        let clamped = s.clamp(lo, hi);
        self.station = clamped;
        self.station_text = format_station(clamped, 2);
        self.station_note = None;
        (clamped - s).abs() > 1e-9
    }

    fn current_station(&self) -> Option<f64> {
        self.loaded.is_ok().then_some(self.station)
    }

    fn edit_mut(&mut self) -> Option<&mut WidthEdit> {
        Some(&mut self.widths)
    }

    fn widths(&self) -> Option<Widths> {
        Some(self.widths.current)
    }

    /// Move `by` steps (negative goes back) along the alignment, stopping at
    /// its ends. The step is a distance along the alignment, so a station
    /// equation does not change it.
    fn step_by(&mut self, by: f64) {
        let Ok(loaded) = &self.loaded else { return };
        let a = &loaded.alignment;
        let (x0, x1) = (a.station_to_internal(a.sta_start), a.station_to_internal(a.built_sta_end()));
        let from = a.station_to_internal(self.station);
        let x = (from + by * self.step).clamp(x0, x1);
        // Stepping back from the corridor stops on its first section and
        // says why; a station before it is typed or picked on the bar (and
        // from there the steps run free).
        if let Some((first, why)) = &self.first_section {
            let xf = a.station_to_internal(*first);
            if by < 0.0 && from >= xf - 1e-6 && x < xf - 1e-6 {
                let (first, why) = (*first, why.clone());
                self.go_to(first);
                self.station_note = Some(why);
                return;
            }
        }
        let s = a.internal_to_station(x);
        self.go_to(s);
    }

    /// Go to the station typed, exactly; one off the alignment goes to its
    /// nearest end and says so.
    fn go_to_typed(&mut self) {
        let Some(target) = parse_station(&self.station_text) else {
            self.station_note = Some(format!("'{}' is not a station; type 1+234.5 or 1234.5", self.station_text.trim()));
            return;
        };
        let typed = self.station_text.clone();
        if self.go_to(target) {
            self.station_note = Some(format!("{} is off the alignment; showing its end", civil_engine::format::station_as_typed(target, &typed)));
        } else {
            // The box keeps the precision typed (hunt 5, answer 2).
            self.station_text = civil_engine::format::station_as_typed(self.station, &typed);
        }
    }

    /// The shown station's sections, computed now if they are not kept or
    /// the surfaces were sampled narrower than the line is now. Only the
    /// shown station is ever computed; the cache keeps the newest
    /// [`CACHE_CAP`] stations.
    fn ensure_sections(&mut self) -> Option<i64> {
        let station = self.current_station()?;
        self.sync_ranges();
        let widths = self.widths.current;
        let Ok(loaded) = &self.loaded else { return None };
        let key = station_key(station);
        if let Some(s) = self.cache.get_mut(&key) {
            for k in 0..s.corridors.len() {
                if s.stale[k] {
                    s.corridors[k] = loaded.corridor_at(k, station);
                    s.stale[k] = false;
                }
            }
        }
        match self.cache.get_mut(&key) {
            Some(s) if s.span.left + 1e-9 >= widths.left && s.span.right + 1e-9 >= widths.right => {}
            Some(s) => {
                let span = span_for(widths);
                (s.surfaces, s.line_error) = loaded.sample(station, span);
                s.others = vec![None; loaded.others.len()];
                s.span = span;
                self.resampled += 1;
            }
            None => {
                let span = span_for(widths);
                let (surfaces, line_error) = loaded.sample(station, span);
                let corridors = (0..loaded.corridors.len()).map(|k| loaded.corridor_at(k, station)).collect();
                let stale = vec![false; loaded.corridors.len()];
                let others = vec![None; loaded.others.len()];
                self.cache.insert(key, StationSections { span, line_error, surfaces, corridors, stale, others });
                self.cache_order.push_back(key);
                self.computed += 1;
                while self.cache_order.len() > CACHE_CAP {
                    if let Some(old) = self.cache_order.pop_front() {
                        self.cache.remove(&old);
                    }
                }
            }
        }
        self.ensure_others(key, station);
        Some(key)
    }

    /// Cut each shown corridor of another alignment at the station of
    /// cache entry `key`, building its model the first time it is shown.
    fn ensure_others(&mut self, key: i64, station: f64) {
        let Ok(loaded) = &mut self.loaded else { return };
        for k in 0..loaded.others.len() {
            if !self.show_others.get(k).copied().unwrap_or(false) {
                continue;
            }
            if loaded.others[k].model.is_none() {
                loaded.others[k].model = Some(other_model(&self.project, loaded.surfaces, &loaded.others[k].data));
                self.other_built += 1;
            }
            let Some(s) = self.cache.get_mut(&key) else { return };
            if s.others.get(k).is_some_and(Option::is_none) {
                s.others[k] = Some(loaded.other_at(k, station, s.span));
            }
        }
    }

    /// Bring each corridor's work copy up to its edited ranges: the
    /// assemblies and overrides they place resolved, and its sections in the
    /// cache marked to be placed again. Only a corridor whose ranges changed
    /// is touched.
    fn sync_ranges(&mut self) {
        let Ok(loaded) = &mut self.loaded else { return };
        for k in 0..loaded.corridors.len() {
            let Some(now) = self.ranges.current.get(k) else { continue };
            if self.synced.get(k) == Some(now) {
                continue;
            }
            let c = &mut loaded.corridors[k];
            let mut work = c.read.clone();
            work.store_regions(&loaded.alignment, now.clone());
            match &mut c.inputs {
                Ok(inputs) => {
                    let problems = inputs.ensure_assemblies(&self.project, &work);
                    c.unplaced = problems
                        .into_iter()
                        .map(|(at, why)| match work.regions.get(at) {
                            Some(r) => (r.assembly.clone(), r.overrides.clone(), why),
                            None => (work.assembly.clone(), Vec::new(), why),
                        })
                        .collect();
                }
                // It did not load as read: an edit may have mended it.
                Err(_) => {
                    c.inputs = self.project.corridor_inputs(&work, loaded.surfaces);
                    c.unplaced.clear();
                }
            }
            c.work = work;
            for s in self.cache.values_mut() {
                if let Some(flag) = s.stale.get_mut(k) {
                    *flag = true;
                }
            }
            if let Some(slot) = self.synced.get_mut(k) {
                *slot = now.clone();
            }
        }
    }

    /// The lines the readout can name: each shown surface's runs within the
    /// cut line, each shown corridor's top.
    fn readout_lines(&self, s: &StationSections, w: Widths) -> Vec<(String, Vec<(f64, f64)>)> {
        let Ok(loaded) = &self.loaded else { return Vec::new() };
        let mut out = Vec::new();
        for (k, runs) in s.surfaces.iter().enumerate() {
            if self.show_surfaces.get(k).copied().unwrap_or(false) {
                for run in runs {
                    out.push((loaded.surfaces[k].name.clone(), clip_run(run, -w.left, w.right)));
                }
            }
        }
        for (k, c) in s.corridors.iter().enumerate() {
            if let (Ok(c), true) = (c, self.show_corridors.get(k).copied().unwrap_or(false)) {
                out.push((format!("Corridor {}", loaded.corridors[k].read.name), top_line(c)));
            }
        }
        for (k, cut) in self.other_cuts(s) {
            for run in &cut.runs {
                out.push((loaded.others[k].source(), clip_run(run, -w.left, w.right)));
            }
        }
        out
    }

    /// Each shown corridor of another alignment that was cut at this
    /// station, by its index.
    fn other_cuts<'s>(&self, s: &'s StationSections) -> impl Iterator<Item = (usize, &'s CorridorCut)> + 's {
        let show = self.show_others.clone();
        s.others.iter().enumerate().filter_map(move |(k, c)| match (c, show.get(k).copied().unwrap_or(false)) {
            (Some(Ok(c)), true) => Some((k, c)),
            _ => None,
        })
    }

    /// The table's rows at the shown station: each shown surface's points on
    /// the cut line, then each shown corridor's points.
    fn rows(&self, s: &StationSections, w: Widths) -> Vec<PointRow> {
        let Ok(loaded) = &self.loaded else { return Vec::new() };
        let mut out = Vec::new();
        for (k, runs) in s.surfaces.iter().enumerate() {
            if self.show_surfaces.get(k).copied().unwrap_or(false) {
                for run in runs {
                    run_rows(&loaded.surfaces[k].name, "-", &clip_run(run, -w.left, w.right), &mut out);
                }
            }
        }
        for (k, c) in s.corridors.iter().enumerate() {
            if let (Ok(c), true) = (c, self.show_corridors.get(k).copied().unwrap_or(false)) {
                out.extend(corridor_rows(&loaded.corridors[k].read.name, c));
            }
        }
        for (k, cut) in self.other_cuts(s) {
            out.extend(other_rows(&loaded.others[k].source(), cut, -w.left, w.right));
        }
        out
    }

    /// The projected objects shown at the current station, if shown.
    fn projected_marks(&self) -> Vec<ProjMark> {
        match (&self.loaded, self.show_projected, self.current_station()) {
            (Ok(l), true, Some(station)) => l.projected_at(station, self.widths.current),
            _ => Vec::new(),
        }
    }

    /// What a fit frames: the cut line, and what is shown along it.
    fn bounds(&self, s: &StationSections, w: Widths) -> (f64, f64, f64, f64) {
        let (mut o0, mut o1) = (-w.left, w.right);
        let (mut z0, mut z1) = (f64::INFINITY, f64::NEG_INFINITY);
        for (_, line) in self.readout_lines(s, w) {
            for (_, z) in line {
                z0 = z0.min(z);
                z1 = z1.max(z);
            }
        }
        for (_, cut) in self.other_cuts(s) {
            for part in cut.links.iter().flat_map(|p| clip_polyline(&p.pts, -w.left, w.right)) {
                for (_, z) in part {
                    z0 = z0.min(z);
                    z1 = z1.max(z);
                }
            }
        }
        for (k, c) in s.corridors.iter().enumerate() {
            if let (Ok(c), true) = (c, self.show_corridors.get(k).copied().unwrap_or(false)) {
                for (_, x, y) in &c.placed.points {
                    o0 = o0.min(*x);
                    o1 = o1.max(*x);
                    z0 = z0.min(c.grade + y);
                    z1 = z1.max(c.grade + y);
                }
            }
        }
        for m in self.projected_marks() {
            z0 = z0.min(m.z);
            z1 = z1.max(m.z);
        }
        if !z0.is_finite() {
            (z0, z1) = (-1.0, 1.0);
        }
        let pad = ((z1 - z0) * 0.1).max(0.5);
        (o0 - 2.0, o1 + 2.0, z0 - pad, z1 + pad)
    }

    /// Fit (the button and F). It frames the road; pressed again while the
    /// road is still framed (no zoom or pan since) it goes back to the whole
    /// cut line, the frame the window opens with. The choice holds from
    /// station to station.
    fn press_fit(&mut self) {
        self.fit_road = !(self.fit_road && !self.touched && self.fitted.is_some());
        self.touched = false;
        self.fitted = None;
    }

    /// What the view is fitted to. On open, and until Fit is pressed, the
    /// cut line and what is shown along it: the line's handles are on the
    /// canvas, to be seen and dragged, and the scale does not jump from
    /// station to station. After Fit, the shown corridors' sections here
    /// plus 20 %, so the road fills the canvas whatever the widths are (they
    /// stay as typed, and their handles may then be off the canvas); with
    /// no corridor section at this station it is the cut line again.
    fn fit_bounds(&self, s: &StationSections, w: Widths) -> (f64, f64, f64, f64) {
        if !self.fit_road {
            return self.bounds(s, w);
        }
        let shown = s.corridors.iter().enumerate().filter_map(|(k, c)| match c {
            Ok(c) if self.show_corridors.get(k).copied().unwrap_or(false) => Some(c),
            _ => None,
        });
        corridor_frame(shown.flat_map(|c| c.placed.points.iter().map(|(_, x, y)| (*x, c.grade + y)))).unwrap_or_else(|| self.bounds(s, w))
    }

    fn export_path(&self) -> Option<PathBuf> {
        // The file name keeps its millimetres (a file per section).
        let station = format_station(self.current_station()?, 3);
        Some(self.project.dir.join("reports").join(format!("{}_{}_Section.csv", file_stem(&self.alignment), file_stem(&station))))
    }

    fn export(&mut self, path: &std::path::Path, rows: &[PointRow]) {
        let result = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(path, rows_csv(rows)))
            .map_err(|e| format!("Export failed: {e}"));
        self.export_note = Some(match result {
            Ok(()) => format!("Wrote {}", path.display()),
            Err(e) => e,
        });
    }

    /// One line of what the window shows; a driven run prints it at the end.
    fn state_line(&self) -> String {
        let Ok(loaded) = &self.loaded else {
            return format!("sections-window: {} | error {}", self.alignment, self.loaded.as_ref().err().cloned().unwrap_or_default());
        };
        let w = self.widths.current;
        let s = self.cache.get(&station_key(self.station));
        let corridors: Vec<String> = loaded
            .corridors
            .iter()
            .enumerate()
            .map(|(k, c)| {
                let state = s.and_then(|s| s.corridors.get(k)).map_or("-".to_owned(), |r| match r {
                    Ok(sec) => {
                        let lo = sec.placed.points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
                        let hi = sec.placed.points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
                        format!("ok {lo:.3}..{hi:.3}")
                    }
                    Err(_) => "none".to_owned(),
                });
                format!("{}: {state}", c.read.name)
            })
            .collect();
        let ranges: Vec<String> = loaded
            .corridors
            .iter()
            .enumerate()
            .map(|(k, c)| {
                let rs = self.ranges.current.get(k).map(Vec::as_slice).unwrap_or_default();
                let list: Vec<String> = rs
                    .iter()
                    .map(|r| {
                        let ov: Vec<String> = r.overrides.iter().map(|o| format!("{}={}", o.name, o.value)).collect();
                        format!("{} {}{}", ranges::range_text(r), r.assembly, if ov.is_empty() { String::new() } else { format!(" ({})", ov.join(" ")) })
                    })
                    .collect();
                format!("{}{}: {}", c.read.name, if self.dirty(k) { "*" } else { "" }, list.join("; "))
            })
            .collect();
        let (rundo, rredo) = self.ranges.steps();
        let surfaces: Vec<String> = loaded
            .surfaces
            .iter()
            .enumerate()
            .map(|(k, sd)| format!("{}: {} runs", sd.name, s.and_then(|s| s.surfaces.get(k)).map_or(0, Vec::len)))
            .collect();
        let rows = s.map_or(0, |s| self.rows(s, w).len());
        let others: Vec<String> = loaded
            .others
            .iter()
            .enumerate()
            .map(|(k, c)| {
                let state = if !self.show_others.get(k).copied().unwrap_or(false) {
                    "off".to_owned()
                } else {
                    match s.and_then(|s| s.others.get(k)).and_then(Option::as_ref) {
                        Some(Ok(cut)) if cut.misses(-w.left, w.right) => "none".to_owned(),
                        Some(Ok(cut)) => {
                            let rs = other_rows("", cut, -w.left, w.right);
                            let lo = rs.iter().map(|r| r.offset).fold(f64::INFINITY, f64::min);
                            let hi = rs.iter().map(|r| r.offset).fold(f64::NEG_INFINITY, f64::max);
                            let z0 = rs.iter().map(|r| r.elevation).fold(f64::INFINITY, f64::min);
                            let z1 = rs.iter().map(|r| r.elevation).fold(f64::NEG_INFINITY, f64::max);
                            let codes: Vec<String> = rs.iter().filter(|r| r.code != "-").map(|r| format!("{}@{:.3}", r.code, r.offset)).collect();
                            format!("ok o {lo:.3}..{hi:.3} z {z0:.3}..{z1:.3} codes {}", codes.join(","))
                        }
                        Some(Err(e)) => format!("error {e}"),
                        None => "-".to_owned(),
                    }
                };
                format!("{}: {state}", c.source())
            })
            .collect();
        format!(
            "sections-window: {} | station {} | step {:.3} | left {:.3} right {:.3} | undo {} redo {} | vexag {:.1} | corridors [{}] | surfaces [{}] | rows {rows} | computed {} | cached {} | readout {} | {}",
            self.alignment,
            format_station(self.station, 2),
            self.step,
            w.left,
            w.right,
            self.widths.undo.len(),
            self.widths.redo.len(),
            self.vexag,
            corridors.join(", "),
            surfaces.join(", "),
            self.computed,
            self.cache.len(),
            self.readout.as_ref().map_or("-".to_owned(), Readout::text),
            self.station_note.clone().or_else(|| self.export_note.clone()).unwrap_or_else(|| "-".to_owned())
        ) + &format!(
            " | tab {:?} | ranges [{}] | rundo {rundo} rredo {rredo} | review {} | note {}",
            self.tab,
            ranges.join(" / "),
            self.review.as_ref().map_or("-".to_owned(), |d| d.error.clone().unwrap_or_else(|| "open".to_owned())),
            self.range_note.clone().or_else(|| self.save_note.clone()).unwrap_or_else(|| "-".to_owned())
        ) + &format!(" | others [{}] | other built {}", others.join(", "), self.other_built)
            // What Fit (the button, or `key F` in a drive script) left the
            // view framed on: the road, or the whole cut line.
            + &format!(" | fit {}", if self.fit_road { "road" } else { "line" })
    }

    // ---------------------------------------------------------------------
    // Drawing
    // ---------------------------------------------------------------------

    fn title_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui_kit::window_title(ui, ui_kit::window_name::SECTIONS);
            // The object switcher: this alignment and the project's others.
            // It is off while region or override edits are unsaved, so a
            // switch never drops them.
            let unsaved = self.any_dirty();
            let mut pick = None;
            ui.add_enabled_ui(!unsaved, |ui| {
                let combo = egui::ComboBox::from_id_salt("sections-alignment").selected_text(RichText::new(&self.alignment).color(theme::PRIMARY)).show_ui(ui, |ui| {
                    for name in self.project.alignments().into_iter().filter_map(|a| a.name) {
                        if ui.selectable_label(name == self.alignment, &name).named(&format!("Switch to: {name}")).clicked() && name != self.alignment {
                            pick = Some(name);
                        }
                    }
                });
                control::seen_value(combo.response, "Alignment", Kind::Button, || self.alignment.clone())
                    .on_hover_text("Show another alignment's cross sections")
                    .on_disabled_hover_text("Save or undo the region and override edits first");
            });
            if let Some(name) = pick {
                self.load(&name, None);
            }
            // The window's one Save, in the row where every window has it:
            // the review of the region and override edits.
            let dirty = self.any_dirty();
            if ui
                .add_enabled(dirty, ui_kit::save_button("Save…", dirty))
                .named("Save…")
                .on_hover_text(format!("Review the region and override edits, then write the corridor files (Ctrl+S). The drawing is not redrawn here. {WRITES_NOTE}"))
                .on_disabled_hover_text(format!("No region or override edits to save. {WRITES_NOTE}"))
                .clicked()
            {
                self.start_save();
            }
            ui.separator();
            let any = self.loaded.is_ok();
            if ui.add_enabled(any, egui::Button::new("◀")).named("Previous").on_hover_text("Back one step (Left, Page Up)").clicked() {
                self.step_by(-1.0);
            }
            ui.label("Station");
            let r = ui.add_enabled(any, egui::TextEdit::singleline(&mut self.station_text).desired_width(96.0));
            let typed = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            control::seen_value(r, "Station", Kind::Field, || self.station_text.clone())
                .on_hover_text("Type any station and press Enter: the cut line goes there");
            if typed {
                self.go_to_typed();
            }
            if ui.add_enabled(any, egui::Button::new("▶")).named("Next").on_hover_text("On one step (Right, Page Down)").clicked() {
                self.step_by(1.0);
            }
            ui.label("Step");
            let r = ui.add(egui::DragValue::new(&mut self.step).range(0.01..=10_000.0).speed(0.5).max_decimals(3).suffix(" m"));
            control::seen_value(r, "Step", Kind::Field, || self.step.to_string()).on_hover_text("How far ◀ ▶ and the arrow keys move along the alignment");
            if let Some(note) = &self.station_note {
                ui.label(RichText::new(note).size(theme::font::SMALL).color(theme::WARNING));
            }
            ui.separator();
            ui.label("Vertical scale");
            let r = ui.add(egui::DragValue::new(&mut self.vexag).range(MIN_VEXAG..=MAX_VEXAG).speed(0.05).max_decimals(2).suffix("×"));
            control::seen_value(r, "Vertical scale", Kind::Field, || self.vexag.to_string()).on_hover_text("Vertical exaggeration of the section");
            if ui.button("Fit (F)").named("Fit").on_hover_text("Frame the corridor section here, with a little room around it (F). The cut line's widths stay as typed and its handles may then be off the canvas: press Fit again for the whole cut line. With no corridor section here it frames the cut line.").clicked() {
                self.press_fit();
            }
            let on = self.settings.show_profile;
            let r = ui.add_enabled(any, egui::Button::new("Profile Strip").selected(on));
            let r = control::seen_value(r, "Profile", Kind::Button, || if on { "on" } else { "off" }.to_owned());
            if r.on_hover_text("Show the alignment's profile in a strip above the section, with the cut line marked on it. Click or drag in the strip to move the cut line; drag its lower edge to resize it.").clicked() {
                self.settings.show_profile = !on;
            }
            // The alignment's other windows, the same menu in every
            // window. A wrong lane seen here is fixed in the corridor: Edit
            // Corridor opens it at this station, its region selected.
            ui.separator();
            let corridor = self.edit_corridor_target();
            if let Some(window) = ui_kit::open_menu(ui, &[crate::open_window::Sibling::Sections], corridor.is_some()) {
                self.open_note = Some(crate::open_window::open_sibling(window, &self.project.dir, &self.alignment, corridor.as_deref(), Some(self.station)));
            }
            match &self.open_note {
                Some(Ok(done)) => {
                    ui.label(RichText::new(done).size(theme::font::SMALL).color(theme::TEXT_DIM));
                }
                Some(Err(why)) => {
                    ui.label(RichText::new(why).size(theme::font::SMALL).color(theme::WARNING));
                }
                None => {}
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Close").named("Close").clicked() {
                    self.request_close();
                }
            });
        });
    }

    /// Close the window: at once with nothing unsaved, otherwise the ask
    /// opens first (the Close button and the window's own close).
    fn request_close(&mut self) {
        if self.any_dirty() {
            self.close_ask = true;
        } else {
            self.close_now = true;
        }
    }

    /// The ask's answer. Save opens the Save review, whose write closes
    /// the window (a refusal or the review's Cancel leaves it open, edits
    /// kept); Discard edits closes without writing; Cancel stays.
    fn answer_close(&mut self, answer: ui_kit::Leave) {
        self.close_ask = false;
        match answer {
            ui_kit::Leave::Save => {
                self.start_save();
                self.close_after_save = self.review.is_some();
            }
            ui_kit::Leave::Discard => self.close_now = true,
            ui_kit::Leave::Cancel => {}
        }
    }

    /// The corridor Edit Corridor opens: the one the Regions and Overrides
    /// tabs edit (the first on the alignment until another is picked).
    fn edit_corridor_target(&self) -> Option<String> {
        let loaded = self.loaded.as_ref().ok()?;
        loaded.corridors.get(self.range_corridor).or_else(|| loaded.corridors.first()).map(|c| c.read.name.clone())
    }

    fn side_column(&mut self, ui: &mut egui::Ui) {
        self.field_active = false;
        let Ok(loaded) = &self.loaded else { return };
        let key = station_key(self.station);
        ui.label(ui_kit::heading("Show in the section"));
        let corridor_names: Vec<String> = loaded.corridors.iter().map(|c| c.read.name.clone()).collect();
        let surface_names: Vec<String> = loaded.surfaces.iter().map(|s| s.name.clone()).collect();
        if corridor_names.is_empty() {
            ui.label(RichText::new("No corridor on this alignment").size(theme::font::SMALL).color(theme::TEXT_DIM));
        }
        for (k, name) in corridor_names.iter().enumerate() {
            let why = self.cache.get(&key).and_then(|s| s.corridors.get(k)).and_then(|r| r.as_ref().err().cloned());
            let label = format!("Corridor: {name}");
            let r = ui.checkbox(&mut self.show_corridors[k], RichText::new(&label).color(theme::PRIMARY));
            let on = self.show_corridors[k];
            control::seen_value(r, &label, Kind::Button, || on.to_string());
            if let Some(why) = why {
                ui.label(RichText::new(format!("   {why}")).size(theme::font::TINY).color(theme::WARNING));
            }
        }
        for (k, name) in surface_names.iter().enumerate() {
            let label = format!("Surface: {name}");
            let r = ui.checkbox(&mut self.show_surfaces[k], RichText::new(&label).color(SURFACE_COLOURS[k % SURFACE_COLOURS.len()]));
            let on = self.show_surfaces[k];
            control::seen_value(r, &label, Kind::Button, || on.to_string());
        }
        let others: Vec<String> = loaded.others.iter().map(OtherCorridor::label).collect();
        if !others.is_empty() {
            ui.add_space(theme::space::XS);
            ui.label(RichText::new("Other alignments' corridors").size(theme::font::SMALL).strong());
            let w = self.widths.current;
            for (k, label) in others.iter().enumerate() {
                let r = ui.checkbox(&mut self.show_others[k], RichText::new(label).color(OTHER_CORRIDOR));
                let on = self.show_others[k];
                control::seen_value(r, label, Kind::Button, || on.to_string())
                    .on_hover_text("This corridor's built model cut by this window's line: every link of its assembly, its top links strongest. Its codes mark where the line crosses its feature lines.");
                if on {
                    match self.cache.get(&key).and_then(|s| s.others.get(k)).and_then(Option::as_ref) {
                        Some(Ok(cut)) if cut.misses(-w.left, w.right) => {
                            ui.label(RichText::new("   not at this station").size(theme::font::TINY).color(theme::TEXT_DIM));
                        }
                        Some(Err(why)) => {
                            ui.label(RichText::new(format!("   {why}")).size(theme::font::TINY).color(theme::WARNING));
                        }
                        _ => {}
                    }
                }
            }
        }
        if !loaded.projected.is_empty() || loaded.projected_objects > 0 {
            let label = "Projected objects";
            let r = ui.checkbox(&mut self.show_projected, RichText::new(label).color(PROJECTED));
            let on = self.show_projected;
            control::seen_value(r, label, Kind::Button, || on.to_string())
                .on_hover_text(format!(
                    "What {} projects onto this alignment's section views (COGO points, crossing alignments), placed on the cut line within each group's swath. Read only: change them in OCS ({}).",
                    crate::ocs_path::PROJECT_OBJECTS.label(),
                    crate::ocs_path::PROJECT_OBJECTS.path()
                ));
            if loaded.projected_objects > 0 {
                ui.label(RichText::new(format!("   {} {} only in the drawing", civil_engine::format::plural(loaded.projected_objects, "drawing object"), civil_engine::format::one_or(loaded.projected_objects, "shows", "show"))).size(theme::font::TINY).color(theme::TEXT_DIM));
            }
        }
        let r = ui.checkbox(&mut self.show_codes, "Point codes and offsets");
        let on = self.show_codes;
        control::seen_value(r, "Point codes and offsets", Kind::Button, || on.to_string());

        ui.add_space(theme::space::LG);
        ui.separator();
        ui.label(ui_kit::heading("Cut line"));
        ui.label(RichText::new("The window's own widths; nothing is saved").size(theme::font::TINY).color(theme::TEXT_DIM));
        let mut active = false;
        let edit = &mut self.widths;
        egui::Grid::new("sections-widths").num_columns(2).spacing([theme::space::MD, theme::space::XS]).show(ui, |ui| {
            for (label, end) in [("Left width (m)", End::Left), ("Right width (m)", End::Right)] {
                ui.label(label);
                let mut v = edit.current.get(end);
                let r = ui.add(egui::DragValue::new(&mut v).range(0.0..=10_000.0).speed(0.1).max_decimals(3));
                if r.changed() {
                    edit.set(end, v);
                }
                active |= r.has_focus() || r.dragged();
                let shown = edit.current.get(end);
                control::seen_value(r, label, Kind::Field, || shown.to_string());
                ui.end_row();
            }
        });
        ui.horizontal(|ui| {
            let (can_undo, can_redo) = (edit.can_undo(), edit.can_redo());
            if ui.add_enabled(can_undo, egui::Button::new("Undo")).named("Undo").on_hover_text("Ctrl+Z").clicked() {
                edit.undo();
            }
            if ui.add_enabled(can_redo, egui::Button::new("Redo")).named("Redo").on_hover_text("Ctrl+Y").clicked() {
                edit.redo();
            }
        });
        self.field_active = active;

        ui.add_space(theme::space::LG);
        ui.separator();
        ui.label(ui_kit::heading("Readout"));
        let text = self.readout.as_ref().map_or("Move the pointer over the section".to_owned(), Readout::text);
        let r = ui.add(egui::Label::new(RichText::new(&text).size(theme::font::SMALL).monospace()).wrap());
        control::seen_value(r, "Readout", Kind::Field, || text.clone());
        let rows = self.readout.as_ref().map(Readout::details).unwrap_or_default();
        if !rows.is_empty() {
            ui.add_space(theme::space::SM);
            ui.label(RichText::new("At this offset (Δ from ▶, the line pointed at)").size(theme::font::SMALL).color(theme::TEXT_DIM));
            let all = rows.join("\n");
            let r = ui.add(egui::Label::new(RichText::new(&all).size(theme::font::SMALL).monospace()).extend());
            control::seen_value(r, "Readout lines", Kind::Field, || all.clone());
        }
    }

    fn canvas(&mut self, ui: &mut egui::Ui) {
        if let Err(e) = &self.loaded {
            ui.label(RichText::new(e).color(theme::DANGER));
            return;
        }
        self.strip_dragging = false;
        if self.settings.show_profile {
            self.profile_strip(ui);
        }
        let Some(key) = self.ensure_sections() else { return };
        let w = self.widths.current;
        let height = (ui.available_height() - 48.0).max(160.0);
        let (response, painter) = ui.allocate_painter(egui::vec2(ui.available_width(), height), egui::Sense::click_and_drag());
        let rect = response.rect;
        control::seen(response.clone(), "Section canvas", Kind::Canvas);
        let painter = painter.with_clip_rect(rect);
        painter.rect_filled(rect, 2.0, theme::CANVAS);
        let vexag = self.vexag;

        // Fit on a new station or canvas size, unless zoomed by hand.
        let fit_key = (key, rect.size());
        if self.view.is_none() || (!self.touched && self.fitted != Some(fit_key)) {
            let bounds = self.fit_bounds(&self.cache[&key], w);
            let fit = SectionView::fit(bounds, rect, vexag);
            self.view = Some(match self.view {
                // While the bar is dragged the scale holds; only the centre follows.
                Some(v) if self.bar_dragging => hold_scale(v, fit),
                _ => {
                    self.fitted = Some(fit_key);
                    fit
                }
            });
        }
        let mut view = self.view.expect("fitted above");
        let band_y = rect.bottom() - 26.0;

        // Input: a handle drag sets its width; other drags pan; the wheel
        // zooms at the pointer.
        if response.drag_started_by(egui::PointerButton::Primary) {
            // Where the press began: the drag starts only once the pointer
            // has moved, and may already be off the handle by then.
            let at = ui.input(|i| i.pointer.press_origin()).or(response.interact_pointer_pos());
            self.drag = at.and_then(|p| [End::Left, End::Right].into_iter().find(|e| handle_at(view, rect, vexag, w, band_y, *e).distance(p) <= HANDLE_GRAB));
        }
        if let (Some(end), Some(p)) = (self.drag, response.interact_pointer_pos()) {
            if response.dragged_by(egui::PointerButton::Primary) {
                let (o, _) = view.to_world(rect, vexag, p);
                let value = if end == End::Left { -o } else { o };
                if let Some(e) = self.edit_mut() {
                    e.set(end, value);
                }
            }
        } else if response.dragged_by(egui::PointerButton::Middle) || response.dragged_by(egui::PointerButton::Primary) {
            let d = response.drag_delta();
            view.center.0 -= f64::from(d.x) / view.scale;
            view.center.1 += f64::from(d.y) / (view.scale * vexag);
            self.touched = true;
        }
        if response.drag_stopped() {
            self.drag = None;
            if let Some(e) = self.edit_mut() {
                e.commit();
            }
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta().y);
            if let (true, Some(p)) = (scroll != 0.0, response.hover_pos()) {
                let before = view.to_world(rect, vexag, p);
                view.scale = (view.scale * (f64::from(scroll) * 0.004).exp()).clamp(1e-4, 1e5);
                let after = view.to_world(rect, vexag, p);
                view.center.0 += before.0 - after.0;
                view.center.1 += before.1 - after.1;
                self.touched = true;
            }
        }
        self.view = Some(view);
        // The widths may have moved this frame; sample wider if needed.
        let w = self.widths.current;
        let _ = self.ensure_sections();
        let s = &self.cache[&key];
        let to = |p: (f64, f64)| view.to_screen(rect, vexag, p);

        // Grid with offset and elevation labels.
        let font = egui::FontId::proportional(theme::font::TINY);
        let (o_lo, z_hi) = view.to_world(rect, vexag, rect.left_top());
        let (o_hi, z_lo) = view.to_world(rect, vexag, rect.right_bottom());
        let ostep = nice_step(80.0 / view.scale);
        let zstep = nice_step(50.0 / (view.scale * vexag));
        let grid = egui::Stroke::new(1.0, theme::DIVIDER);
        let mut o = (o_lo / ostep).ceil() * ostep;
        while o <= o_hi {
            let x = to((o, 0.0)).x;
            painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, band_y - 32.0)], grid);
            painter.text(Pos2::new(x, band_y - 30.0), egui::Align2::CENTER_TOP, format_offset(o), font.clone(), theme::TEXT_DIM);
            o += ostep;
        }
        let mut z = (z_lo / zstep).ceil() * zstep;
        while z <= z_hi {
            let y = to((0.0, z)).y;
            if y < band_y - 32.0 {
                painter.line_segment([Pos2::new(rect.left() + 56.0, y), Pos2::new(rect.right(), y)], grid);
            }
            // The top row is the axis title's: a tick there has its line only.
            if y < band_y - 32.0 && elevation_label_clear(y, rect.top(), font.size) {
                painter.text(Pos2::new(rect.left() + 52.0, y), egui::Align2::RIGHT_CENTER, format!("{z:.2}"), font.clone(), theme::TEXT_DIM);
            }
            z += zstep;
        }

        // The centreline, dashed, and the sample line's ends as faint guides.
        let cx = to((0.0, 0.0)).x;
        painter.extend(egui::Shape::dashed_line(&[Pos2::new(cx, rect.top()), Pos2::new(cx, band_y)], egui::Stroke::new(1.0, theme::TEXT_DIM), 8.0, 5.0));
        for end in [End::Left, End::Right] {
            let x = handle_at(view, rect, vexag, w, band_y, end).x;
            painter.extend(egui::Shape::dashed_line(&[Pos2::new(x, rect.top()), Pos2::new(x, band_y)], egui::Stroke::new(1.0, theme::SELECTED.gamma_multiply(0.25)), 3.0, 5.0));
        }

        // Surfaces: full strength on the sample line, faint past its ends.
        for (k, runs) in s.surfaces.iter().enumerate() {
            if !self.show_surfaces.get(k).copied().unwrap_or(false) {
                continue;
            }
            let colour = SURFACE_COLOURS[k % SURFACE_COLOURS.len()];
            for run in runs {
                let all: Vec<Pos2> = run.iter().map(|p| to(*p)).collect();
                painter.add(egui::Shape::line(all, egui::Stroke::new(1.0, colour.gamma_multiply(0.35))));
                let inside: Vec<Pos2> = clip_run(run, -w.left, w.right).iter().map(|p| to(*p)).collect();
                painter.add(egui::Shape::line(inside, egui::Stroke::new(2.0, colour)));
            }
        }
        // Corridors as the composer's section preview draws them: shapes,
        // links, then points.
        let mut labels: Vec<Rect> = Vec::new();
        for (k, c) in s.corridors.iter().enumerate() {
            let (Ok(c), true) = (c, self.show_corridors.get(k).copied().unwrap_or(false)) else { continue };
            let at = |x: f64, y: f64| to((x, c.grade + y));
            for (_, _, outline) in &c.placed.shapes {
                let pts: Vec<Pos2> = outline.iter().map(|(x, y)| at(*x, *y)).collect();
                if pts.len() >= 3 {
                    painter.add(theme::filled_polygon(&pts, theme::PRIMARY_WASH));
                    for i in 0..pts.len() {
                        painter.line_segment([pts[i], pts[(i + 1) % pts.len()]], egui::Stroke::new(1.0, theme::PRIMARY));
                    }
                }
            }
            for (from, to_) in &c.placed.links {
                let (Some((_, ax, ay)), Some((_, bx, by))) = (c.placed.points.get(*from), c.placed.points.get(*to_)) else { continue };
                painter.line_segment([at(*ax, *ay), at(*bx, *by)], egui::Stroke::new(2.0, theme::PRIMARY));
            }
            for (name, x, y) in &c.placed.points {
                let p = at(*x, *y);
                painter.circle_filled(p, 3.0, theme::POINT);
                if self.show_codes {
                    let galley = painter.layout_no_wrap(format!("{} {}", c.placed.label(name), format_offset(*x)), egui::FontId::monospace(10.0), theme::TEXT_DIM);
                    let label = Rect::from_min_size(p + egui::vec2(5.0, -12.0 - galley.size().y), galley.size());
                    if labels.iter().any(|other| other.expand(3.0).intersects(label)) {
                        continue;
                    }
                    labels.push(label);
                    painter.galley(label.min, galley, theme::TEXT_DIM);
                }
            }
        }

        // Other alignments' corridors: their assembly cut by the line, continuous
        // (user, 2026-11-20: no dashes)
        // (its top links strong, the links under it fainter, its shapes
        // lightly filled), each feature line crossing marked with its code.
        // A corridor with no links swept shows its top as a line.
        for (_, cut) in self.other_cuts(s) {
            for r in cut.regions.iter().filter(|r| r.closed && r.outline.len() >= 3) {
                if r.outline.iter().all(|p| p.0 >= -w.left - 1e-9 && p.0 <= w.right + 1e-9) {
                    let pts: Vec<Pos2> = r.outline.iter().map(|p| to(*p)).collect();
                    painter.add(theme::filled_polygon(&pts, OTHER_CORRIDOR.gamma_multiply(0.08)));
                }
            }
            for below in [true, false] {
                for piece in cut.links.iter().filter(|p| p.top != below) {
                    let stroke = if piece.top { egui::Stroke::new(2.0, OTHER_CORRIDOR) } else { egui::Stroke::new(1.0, OTHER_CORRIDOR.gamma_multiply(0.55)) };
                    for part in clip_polyline(&piece.pts, -w.left, w.right) {
                        let pts: Vec<Pos2> = part.iter().map(|p| to(*p)).collect();
                        painter.add(egui::Shape::line(pts, stroke));
                    }
                }
            }
            if cut.links.is_empty() {
                for run in &cut.runs {
                    let all: Vec<Pos2> = run.iter().map(|p| to(*p)).collect();
                    painter.add(egui::Shape::line(all, egui::Stroke::new(1.0, OTHER_CORRIDOR.gamma_multiply(0.3))));
                    let inside: Vec<Pos2> = clip_run(run, -w.left, w.right).iter().map(|p| to(*p)).collect();
                    painter.add(egui::Shape::line(inside, egui::Stroke::new(2.0, OTHER_CORRIDOR)));
                }
            }
            for (code, o, z) in &cut.codes {
                if *o < -w.left - 1e-9 || *o > w.right + 1e-9 {
                    continue;
                }
                let p = to((*o, *z));
                let d = 4.0;
                let diamond = vec![p + egui::vec2(0.0, -d), p + egui::vec2(d, 0.0), p + egui::vec2(0.0, d), p + egui::vec2(-d, 0.0)];
                painter.add(egui::Shape::convex_polygon(diamond, theme::CANVAS, egui::Stroke::new(1.5, OTHER_CORRIDOR)));
                let text = if self.show_codes { format!("{code} {}", format_offset(*o)) } else { code.clone() };
                let galley = painter.layout_no_wrap(text, egui::FontId::monospace(10.0), OTHER_CORRIDOR);
                let label = Rect::from_min_size(p + egui::vec2(5.0, 6.0), galley.size());
                if labels.iter().any(|other| other.expand(3.0).intersects(label)) {
                    continue;
                }
                labels.push(label);
                painter.galley(label.min, galley, OTHER_CORRIDOR);
            }
        }

        // Projected objects (RD_SECTIONPROJECT), read only: an X at each
        // with its label to the right, as the drawing's section views mark
        // them.
        for m in self.projected_marks() {
            let p = to((m.offset, m.z));
            let d = 4.0;
            let stroke = egui::Stroke::new(1.5, PROJECTED);
            painter.line_segment([p + egui::vec2(-d, -d), p + egui::vec2(d, d)], stroke);
            painter.line_segment([p + egui::vec2(-d, d), p + egui::vec2(d, -d)], stroke);
            if m.label.is_empty() {
                continue;
            }
            let galley = painter.layout_no_wrap(m.label.clone(), egui::FontId::monospace(10.0), PROJECTED);
            let label = Rect::from_min_size(p + egui::vec2(d + 3.0, -galley.size().y / 2.0), galley.size());
            if labels.iter().any(|other| other.expand(3.0).intersects(label)) {
                continue;
            }
            labels.push(label);
            painter.galley(label.min, galley, PROJECTED);
        }

        // The sample line in its band, with a handle at each end.
        let (l, r) = (handle_at(view, rect, vexag, w, band_y, End::Left), handle_at(view, rect, vexag, w, band_y, End::Right));
        painter.line_segment([l, r], egui::Stroke::new(2.0, theme::SELECTED));
        for (end, p) in [(End::Left, l), (End::Right, r)] {
            let hot = self.drag == Some(end) || response.hover_pos().is_some_and(|h| h.distance(p) <= HANDLE_GRAB);
            painter.circle(p, HANDLE_RADIUS, if hot { theme::PRIMARY } else { theme::CANVAS }, egui::Stroke::new(2.0, theme::SELECTED));
        }
        painter.text(Pos2::new(l.x - 10.0, band_y), egui::Align2::RIGHT_CENTER, format!("{:.3} m", w.left), font.clone(), theme::TEXT);
        painter.text(Pos2::new(r.x + 10.0, band_y), egui::Align2::LEFT_CENTER, format!("{:.3} m", w.right), font.clone(), theme::TEXT);
        if let Some(e) = &s.line_error {
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, e, egui::FontId::proportional(theme::font::LABEL), theme::WARNING);
        }
        painter.text(rect.left_top() + egui::vec2(6.0, AXIS_TITLE_TOP), egui::Align2::LEFT_TOP, "elevation (m) / offset (m)", font, theme::TEXT_DIM);

        // The readout follows the pointer.
        let readout = response.hover_pos().map(|p| {
            let (o, z) = view.to_world(rect, vexag, p);
            readout_at(o, z, &self.readout_lines(s, w), f64::from(READOUT_PIXELS) / (view.scale * vexag))
        });
        if response.hover_pos().is_some() || self.drive.is_none() {
            self.readout = readout;
        }

        self.station_bar(ui);
    }

    /// The bar under the canvas: the alignment with a tick at every sample
    /// line; a click or drag goes to the nearest one.

    /// The bar under the canvas: the whole alignment, with every sample line
    /// group's stations as faint ticks for reference. A click or drag puts
    /// the cut line at that station (to the centimetre).
    fn station_bar(&mut self, ui: &mut egui::Ui) {
        let Ok(loaded) = &self.loaded else { return };
        let a = &loaded.alignment;
        ui.add_space(theme::space::SM);
        let (response, painter) = ui.allocate_painter(egui::vec2(ui.available_width(), 36.0), egui::Sense::click_and_drag());
        let rect = response.rect;
        control::seen(response.clone(), "Station bar", Kind::Canvas);
        painter.rect_filled(rect, 2.0, theme::PANEL);
        let track = Track::new(rect, a.station_to_internal(a.sta_start), a.station_to_internal(a.built_sta_end()));
        let sx = |s: f64| track.x_of(a.station_to_internal(s));
        let y = rect.center().y;
        painter.line_segment([Pos2::new(track.left, y), Pos2::new(track.right(), y)], egui::Stroke::new(2.0, theme::DIVIDER));
        for s in &self.ticks {
            let x = sx(*s);
            painter.line_segment([Pos2::new(x, y - 5.0), Pos2::new(x, y + 5.0)], egui::Stroke::new(1.0, theme::TEXT_DIM.gamma_multiply(0.5)));
        }
        let font = egui::FontId::proportional(theme::font::TINY);
        painter.text(Pos2::new(rect.left() + 6.0, y), egui::Align2::LEFT_CENTER, format_station(a.sta_start, 1), font.clone(), theme::TEXT_DIM);
        painter.text(Pos2::new(rect.right() - 6.0, y), egui::Align2::RIGHT_CENTER, format_station(a.built_sta_end(), 1), font, theme::TEXT_DIM);
        let x = sx(self.station);
        painter.add(egui::Shape::convex_polygon(vec![Pos2::new(x, y + 2.0), Pos2::new(x + 7.0, y - 10.0), Pos2::new(x - 7.0, y - 10.0)], theme::PRIMARY, egui::Stroke::NONE));
        self.bar_dragging = response.dragged() || self.strip_dragging;
        let pointer = if response.clicked() || response.dragged() { response.interact_pointer_pos() } else { None };
        if let Some(p) = pointer {
            self.scrub(track, p.x);
        }
    }

    /// The Profile strip above the section: the alignment's profiles over
    /// the whole alignment on the station bar's own track, the cut line
    /// marked with its station and design elevation. A click or drag moves
    /// the cut line as the station bar does; the lower edge resizes it, up
    /// to half the space.
    fn profile_strip(&mut self, ui: &mut egui::Ui) {
        let Ok(loaded) = &self.loaded else { return };
        let a = &loaded.alignment;
        let (x0, x1) = (a.station_to_internal(a.sta_start), a.station_to_internal(a.built_sta_end()));
        let marker = a.station_to_internal(self.station);
        let covered: Vec<(f64, f64)> = self.ranges.current.iter().flatten().map(|r| (a.station_to_internal(r.start), a.station_to_internal(r.end))).collect();
        let station = format_station(self.station, 2);
        let max = (ui.available_height() * 0.5).max(strip::MIN_HEIGHT);
        let profiles = &self.strip;
        let shown = egui::Panel::top("sections-profile")
            .resizable(true)
            .default_size(self.settings.profile_height)
            .size_range(strip::MIN_HEIGHT..=max)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin { bottom: strip::GAP as i8, ..Default::default() }))
            .show(ui, |ui| {
                let (response, painter) = ui.allocate_painter(ui.available_size(), egui::Sense::click_and_drag());
                let rect = response.rect;
                let track = Track::new(rect, x0, x1);
                strip::paint(&painter.with_clip_rect(rect), rect, track, profiles, marker, &station, &covered);
                (control::seen(response, "Profile strip", Kind::Canvas), track)
            });
        let (response, track) = shown.inner;
        self.strip_dragging = response.dragged();
        if response.clicked() || response.dragged() {
            if let Some(p) = response.interact_pointer_pos() {
                self.scrub(track, p.x);
            }
        }
        // Only a drag of the edge is remembered, not a small window
        // squeezing the strip.
        let height = shown.response.rect.height();
        if (height - self.settings.profile_height).abs() > 0.5 && ui.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
            self.settings.profile_height = height;
        }
    }

    fn lower_pane(&mut self, ui: &mut egui::Ui) {
        self.range_active = false;
        ui.horizontal(|ui| {
            for (tab, label) in [(Tab::SectionData, "Section data"), (Tab::Ranges, "Regions"), (Tab::Overrides, "Overrides")] {
                let r = ui.selectable_label(self.tab == tab, RichText::new(label).strong());
                if control::seen(r, &format!("Tab: {label}"), Kind::Tab).clicked() {
                    self.tab = tab;
                    self.override_text.clear();
                }
            }
            if self.any_dirty() {
                ui.label(RichText::new("Unsaved region edits").size(theme::font::SMALL).color(theme::WARNING));
            }
        });
        ui.separator();
        match self.tab {
            Tab::SectionData => self.section_data_tab(ui),
            Tab::Ranges => self.ranges_tab(ui),
            Tab::Overrides => self.overrides_tab(ui),
        }
    }

    // ---------------------------------------------------------------------
    // Ranges and overrides
    // ---------------------------------------------------------------------

    /// Whether corridor `k`'s ranges differ from what it stores.
    fn dirty(&self, k: usize) -> bool {
        let Ok(loaded) = &self.loaded else { return false };
        match (loaded.corridors.get(k), self.ranges.current.get(k)) {
            (Some(c), Some(now)) => *now != ranges::start_regions(&c.read, &loaded.alignment),
            _ => false,
        }
    }

    fn any_dirty(&self) -> bool {
        (0..self.ranges.current.len()).any(|k| self.dirty(k))
    }

    /// Why each of corridor `k`'s ranges cannot be built, by row: the
    /// engine's region checks, then its assembly with the range's overrides.
    fn row_problems(&self, k: usize) -> Vec<Option<String>> {
        let (Ok(loaded), Some(regions)) = (&self.loaded, self.ranges.current.get(k)) else { return Vec::new() };
        let c = &loaded.corridors[k];
        let mut out: Vec<Option<String>> = vec![None; regions.len()];
        for (row, why) in region_problems(&loaded.alignment, regions, c.read.frequency) {
            out[row] = Some(why);
        }
        if let Err(e) = &c.inputs {
            for slot in out.iter_mut().filter(|s| s.is_none()) {
                *slot = Some(e.clone());
            }
        }
        for (row, r) in regions.iter().enumerate() {
            if out[row].is_none() {
                out[row] = c.unplaced.iter().find(|(n, o, _)| n.eq_ignore_ascii_case(&r.assembly) && same_overrides(o, &r.overrides)).map(|(_, _, w)| w.clone());
            }
        }
        out
    }

    /// The range of the edited corridor that holds the cut line.
    fn range_at_cut(&self) -> Option<usize> {
        let (Ok(loaded), Some(regions)) = (&self.loaded, self.ranges.current.get(self.range_corridor)) else { return None };
        ranges::region_at(regions, &loaded.alignment, self.station)
    }

    /// The range the Overrides tab and Delete range act on.
    fn picked_range(&self) -> Option<usize> {
        let n = self.ranges.current.get(self.range_corridor).map_or(0, Vec::len);
        self.range_selected.filter(|k| *k < n).or_else(|| self.range_at_cut())
    }

    /// Run `f` on the edited corridor's ranges as one undo step; a refusal
    /// changes nothing and is shown.
    fn range_op(&mut self, f: impl FnOnce(&mut Vec<Region>, &Alignment) -> Result<Option<String>, String>) {
        let Ok(loaded) = &self.loaded else { return };
        let Some(regions) = self.ranges.current.get(self.range_corridor) else { return };
        let mut edited = regions.clone();
        match f(&mut edited, &loaded.alignment) {
            Ok(note) => {
                self.ranges.commit();
                self.ranges.current[self.range_corridor] = edited;
                self.ranges.commit();
                self.range_note = note;
                self.override_text.clear();
            }
            Err(why) => self.range_note = Some(why),
        }
    }

    fn split_at_cut(&mut self) {
        let station = self.station;
        let mut picked = None;
        self.range_op(|regions, a| {
            picked = Some(ranges::split_at(regions, a, station)?);
            Ok(None)
        });
        if picked.is_some() {
            self.range_selected = picked;
        }
    }

    fn add_range(&mut self) {
        let fallback = match &self.loaded {
            Ok(l) => l.corridors.get(self.range_corridor).map(|c| c.read.assembly.clone()).unwrap_or_default(),
            Err(_) => return,
        };
        let mut picked = None;
        self.range_op(|regions, a| {
            picked = Some(ranges::add_range(regions, a, &fallback)?);
            Ok(None)
        });
        if picked.is_some() {
            self.range_selected = picked;
        }
    }

    fn delete_range(&mut self) {
        let Some(k) = self.picked_range() else {
            self.range_note = Some("Pick a region first (click its number)".to_owned());
            return;
        };
        self.range_op(|regions, _| ranges::delete_range(regions, k).map(|()| None));
        self.range_selected = None;
    }

    /// Give range `k` assembly `name`, keeping the slot choices that fit.
    fn set_range_assembly(&mut self, k: usize, name: &str) {
        let uses = match self.project.resolve_assembly_copy(name) {
            Ok((_, uses)) => uses,
            Err(e) => {
                self.range_note = Some(format!("Assembly '{name}': {e}"));
                return;
            }
        };
        let name = name.to_owned();
        self.range_op(|regions, _| {
            let r = regions.get_mut(k).ok_or("No such region")?;
            let (slots, overrides) = ranges::set_assembly(r, &name, &uses);
            Ok(ranges::dropped_note(&slots, &overrides))
        });
    }

    /// The parameters of assembly `name`, read once.
    fn parameters(&mut self, name: &str) -> Result<Vec<PieceParameter>, String> {
        let key = name.to_lowercase();
        if !self.params.contains_key(&key) {
            let read = self.project.assembly_parameters(name).map_err(|e| format!("Assembly '{name}': {e}"));
            self.params.insert(key.clone(), read);
        }
        self.params[&key].clone()
    }

    fn undo_ranges(&mut self) {
        self.ranges.undo();
        self.override_text.clear();
        self.range_note = None;
    }

    fn redo_ranges(&mut self) {
        self.ranges.redo();
        self.override_text.clear();
        self.range_note = None;
    }

    /// The corridor dropdown and the buttons the two tabs share.
    fn range_header(&mut self, ui: &mut egui::Ui) {
        let names: Vec<String> = match &self.loaded {
            Ok(l) => l.corridors.iter().map(|c| c.read.name.clone()).collect(),
            Err(_) => Vec::new(),
        };
        ui.label("Corridor");
        let current = names.get(self.range_corridor).cloned().unwrap_or_default();
        let mut picked = self.range_corridor;
        let combo = egui::ComboBox::from_id_salt("sections-range-corridor").selected_text(&current).width(170.0).show_ui(ui, |ui| {
            for (k, n) in names.iter().enumerate() {
                ui.selectable_value(&mut picked, k, n).named(&format!("Corridor: {n}"));
            }
        });
        control::seen_value(combo.response, "Corridor", Kind::Field, || current.clone());
        if picked != self.range_corridor {
            self.range_corridor = picked;
            self.range_selected = None;
            self.override_text.clear();
        }
        ui.separator();
        let (can_undo, can_redo) = (self.ranges.can_undo(), self.ranges.can_redo());
        if ui.add_enabled(can_undo, egui::Button::new("Undo")).named("Regions: Undo").on_hover_text("Ctrl+Z on this tab").clicked() {
            self.undo_ranges();
        }
        if ui.add_enabled(can_redo, egui::Button::new("Redo")).named("Regions: Redo").on_hover_text("Ctrl+Y on this tab").clicked() {
            self.redo_ranges();
        }
        // Save… is in the title row, where every window has its Save.
    }

    fn notes(&self, ui: &mut egui::Ui) {
        if let Some(note) = &self.range_note {
            ui.add(egui::Label::new(RichText::new(note).size(theme::font::SMALL).color(theme::WARNING)).wrap());
        }
        if let Some(note) = &self.save_note {
            ui.add(egui::Label::new(RichText::new(note).size(theme::font::SMALL).color(theme::TEXT_DIM)).wrap());
        }
    }

    fn ranges_tab(&mut self, ui: &mut egui::Ui) {
        let Ok(loaded) = &self.loaded else { return };
        if loaded.corridors.is_empty() {
            ui.label(RichText::new("No corridor on this alignment.").color(theme::TEXT_DIM));
            return;
        }
        ui.horizontal_wrapped(|ui| {
            self.range_header(ui);
            ui.separator();
            if ui.button("Split at cut line").named("Split at cut line").on_hover_text("Split the region holding the cut line in two at it").clicked() {
                self.split_at_cut();
            }
            if ui.button("Add region").named("Add region").on_hover_text("A new region in the first gap the regions leave on the alignment").clicked() {
                self.add_range();
            }
            if ui.button("Delete region").named("Delete region").on_hover_text("Delete the picked region (or the one holding the cut line)").clicked() {
                self.delete_range();
            }
        });
        self.notes(ui);
        let Ok(loaded) = &self.loaded else { return };
        let k = self.range_corridor.min(loaded.corridors.len() - 1);
        let corridor_freq = loaded.corridors[k].read.frequency;
        let problems = self.row_problems(k);
        let at_cut = self.range_at_cut();
        let picked = self.picked_range();
        let assemblies = self.assembly_names.clone();
        let mut regions = self.ranges.current[k].clone();
        let header = ["#", "Start", "End", "Assembly", "Frequency (m)", "Overrides", "Problem"];
        let rows_for_table: Vec<Vec<String>> = regions
            .iter()
            .enumerate()
            .map(|(n, r)| {
                vec![
                    format!("{}{}", n + 1, if at_cut == Some(n) { " (cut line)" } else { "" }),
                    format_station(r.start, 2),
                    format_station(r.end, 2),
                    r.assembly.clone(),
                    format!("{}", r.frequency.unwrap_or(corridor_freq)),
                    r.overrides.len().to_string(),
                    problems.get(n).cloned().flatten().unwrap_or_default(),
                ]
            })
            .collect();
        control::table("Regions", &header, || rows_for_table.clone());
        let mut go_to: Option<(usize, f64)> = None;
        let mut new_assembly: Option<(usize, String)> = None;
        let mut active = false;
        egui::ScrollArea::vertical().id_salt("sections-ranges").auto_shrink([false, false]).show(ui, |ui| {
            egui::Grid::new("sections-ranges-grid").striped(true).num_columns(header.len()).spacing([theme::space::LG, theme::space::XS]).show(ui, |ui| {
                for h in header {
                    ui.label(ui_kit::col_head(h));
                }
                ui.end_row();
                for (n, r) in regions.iter_mut().enumerate() {
                    let label = format!("{}", n + 1);
                    let text = if at_cut == Some(n) { RichText::new(format!("{label} ▶")).color(theme::PRIMARY).strong() } else { RichText::new(&label) };
                    let row = ui.selectable_label(picked == Some(n), text).on_hover_text("Go to this region's start; ▶ holds the cut line");
                    if row.named(&format!("Region {label}")).clicked() {
                        go_to = Some((n, r.start));
                    }
                    for (field, value) in [("start", &mut r.start), ("end", &mut r.end)] {
                        let now = *value;
                        let d = ui.add(
                            egui::DragValue::new(value)
                                .speed(0.5)
                                .custom_formatter(|v, _| format_station(v, 2))
                                .custom_parser(move |text| typed_bound(text, now)),
                        );
                        active |= d.has_focus() || d.dragged();
                        let shown = format_station(*value, 2);
                        control::seen_value(d, &format!("Region {label} {field}"), Kind::Field, || shown);
                    }
                    let combo = egui::ComboBox::from_id_salt(("sections-range-assembly", n)).selected_text(&r.assembly).width(140.0).show_ui(ui, |ui| {
                        for name in &assemblies {
                            if ui.selectable_label(name.eq_ignore_ascii_case(&r.assembly), name).named(&format!("Region {label} assembly: {name}")).clicked() {
                                new_assembly = Some((n, name.clone()));
                            }
                        }
                    });
                    let shown = r.assembly.clone();
                    control::seen_value(combo.response, &format!("Region {label} assembly"), Kind::Field, || shown);
                    let mut f = r.frequency.unwrap_or(corridor_freq);
                    let least = region_frequency_least(f);
                    let d = ui.add(egui::DragValue::new(&mut f).range(least..=1000.0).speed(0.1).max_decimals(3));
                    if d.changed() {
                        r.frequency = if (f - corridor_freq).abs() < 1e-9 { None } else { Some(f) };
                    }
                    active |= d.has_focus() || d.dragged();
                    control::seen_value(d, &format!("Region {label} frequency"), Kind::Field, || f.to_string()).on_hover_text("Metres between sections, 0.5 or more; the corridor's own when left at it");
                    ui.label(if r.overrides.is_empty() { "-".to_owned() } else { r.overrides.len().to_string() });
                    match problems.get(n).cloned().flatten() {
                        Some(why) => ui.add(egui::Label::new(RichText::new(why).size(theme::font::SMALL).color(theme::DANGER)).wrap()),
                        None => ui.label(RichText::new("ok").size(theme::font::SMALL).color(theme::TEXT_DIM)),
                    };
                    ui.end_row();
                }
            });
            ui.add_space(theme::space::SM);
            ui.label(
                RichText::new("The section shows these edits at once. Save… writes the corridor file; the drawing changes when the corridor is rebuilt in OCS.")
                    .size(theme::font::TINY)
                    .color(theme::TEXT_DIM),
            );
        });
        if regions != self.ranges.current[k] {
            self.ranges.current[k] = regions;
        }
        self.range_active = active;
        if let Some((n, start)) = go_to {
            self.range_selected = Some(n);
            self.go_to(start);
        }
        if let Some((n, name)) = new_assembly {
            self.set_range_assembly(n, &name);
        }
    }

    fn overrides_tab(&mut self, ui: &mut egui::Ui) {
        let Ok(loaded) = &self.loaded else { return };
        if loaded.corridors.is_empty() {
            ui.label(RichText::new("No corridor on this alignment.").color(theme::TEXT_DIM));
            return;
        }
        let k = self.range_corridor.min(loaded.corridors.len() - 1);
        let regions = self.ranges.current[k].clone();
        let picked = self.picked_range();
        ui.horizontal_wrapped(|ui| {
            self.range_header(ui);
            ui.separator();
            ui.label("Region");
            let text = picked.and_then(|n| regions.get(n)).map_or("-".to_owned(), |r| format!("{}: {}", ranges::range_text(r), r.assembly));
            let mut choice = picked;
            let combo = egui::ComboBox::from_id_salt("sections-override-range").selected_text(&text).width(260.0).show_ui(ui, |ui| {
                for (n, r) in regions.iter().enumerate() {
                    let item = format!("{}: {}", ranges::range_text(r), r.assembly);
                    ui.selectable_value(&mut choice, Some(n), &item).named(&format!("Region: {}", n + 1));
                }
            });
            control::seen_value(combo.response, "Region", Kind::Field, || text.clone());
            if choice != picked {
                self.range_selected = choice;
                self.override_text.clear();
            }
        });
        self.notes(ui);
        let Some(n) = self.picked_range() else {
            ui.label(RichText::new("No region holds the cut line; pick one above.").color(theme::TEXT_DIM));
            return;
        };
        let region = self.ranges.current[k][n].clone();
        let params = match self.parameters(&region.assembly) {
            Ok(p) => p,
            Err(e) => {
                ui.label(RichText::new(e).color(theme::DANGER));
                return;
            }
        };
        ui.label(
            RichText::new(format!(
                "{}: the region's own values for '{}'. Blank = the assembly's value. Constant over the region; split it for another value along it.",
                ranges::range_text(&region),
                region.assembly
            ))
            .size(theme::font::TINY)
            .color(theme::TEXT_DIM),
        );
        if params.is_empty() {
            ui.label(RichText::new("This assembly's subassemblies have no Subassembly Parameters to override.").color(theme::TEXT_DIM));
            return;
        }
        let header = ["Piece", "Subassembly", "Parameter", "Assembly value", "Override", ""];
        control::table("Overrides", &header, || {
            params
                .iter()
                .map(|p| {
                    let o = ranges::override_of(&region, p.piece, &p.name).map_or(String::new(), |v| p.definition.shown(&v));
                    vec![p.piece.to_string(), p.subassembly.clone(), p.name.clone(), p.shown(), o, String::new()]
                })
                .collect()
        });
        let mut changes: Vec<(usize, String, Option<civil_engine::subassembly::ParameterValue>)> = Vec::new();
        let mut reset: Option<(usize, String)> = None;
        let mut active = false;
        let mut bad: Option<String> = None;
        egui::ScrollArea::vertical().id_salt("sections-overrides").auto_shrink([false, false]).show(ui, |ui| {
            egui::Grid::new("sections-overrides-grid").striped(true).num_columns(header.len()).spacing([theme::space::LG, theme::space::XS]).show(ui, |ui| {
                for h in header {
                    ui.label(ui_kit::col_head(h));
                }
                ui.end_row();
                for p in &params {
                    ui.label(format!("{}{}", p.piece, if p.mirrored { " (and mirror)" } else { "" }));
                    ui.label(&p.subassembly);
                    ui.label(&p.name);
                    ui.label(RichText::new(p.shown()).monospace());
                    let key = (p.piece, p.name.clone());
                    let now = ranges::override_of(&region, p.piece, &p.name);
                    let mut text = self.override_text.get(&key).cloned().unwrap_or_else(|| now.as_ref().map_or(String::new(), |v| p.definition.shown(v)));
                    let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(90.0).hint_text("-"));
                    let name = format!("Override {} {}", p.piece, p.name);
                    if r.changed() {
                        // A number (a decimal comma reads), or the value of a
                        // typed parameter: Yes/No, a choice, Left/Right/None.
                        let t = if p.definition.kind.numeric() { text.trim().replace(',', ".") } else { text.trim().to_owned() };
                        if t.is_empty() {
                            changes.push((p.piece, p.name.clone(), None));
                        } else {
                            match p.definition.read_override(&t) {
                                Ok(v) => changes.push((p.piece, p.name.clone(), Some(v))),
                                Err(e) => bad = Some(e),
                            }
                        }
                        self.override_text.insert(key.clone(), text.clone());
                    }
                    if r.has_focus() {
                        active = true;
                    } else if r.lost_focus() {
                        self.override_text.remove(&key);
                    }
                    let shown = text.clone();
                    control::seen_value(r, &name, Kind::Field, || shown);
                    if ui.add_enabled(now.is_some(), egui::Button::new("Reset")).named(&format!("Reset {} {}", p.piece, p.name)).clicked() {
                        reset = Some(key.clone());
                    }
                    ui.end_row();
                }
            });
        });
        let current = &mut self.ranges.current[k][n];
        for (piece, name, value) in changes {
            ranges::set_override(current, piece, &name, value);
        }
        if let Some((piece, name)) = reset {
            self.ranges.commit();
            ranges::set_override(&mut self.ranges.current[k][n], piece, &name, None);
            self.ranges.commit();
            self.override_text.remove(&(piece, name));
        }
        if let Some(b) = bad {
            self.range_note = Some(b);
        }
        self.range_active = active;
    }

    /// Check the edited corridors and open the review; a corridor that would
    /// not build is named instead and nothing opens.
    fn start_save(&mut self) {
        let dirty: Vec<usize> = (0..self.ranges.current.len()).filter(|k| self.dirty(*k)).collect();
        if dirty.is_empty() {
            self.save_note = Some("Nothing to save.".to_owned());
            return;
        }
        self.sync_ranges();
        let Ok(loaded) = &self.loaded else { return };
        for &k in &dirty {
            let c = &loaded.corridors[k];
            let problems = self.row_problems(k);
            if let Some((row, why)) = problems.iter().enumerate().find_map(|(n, p)| p.clone().map(|w| (n, w))) {
                self.save_note = Some(format!("Not saved: corridor '{}', region {}: {why}", c.read.name, row + 1));
                return;
            }
            let built = match &c.inputs {
                Ok(inputs) => inputs.build(&loaded.alignment, &c.work),
                Err(e) => Err(e.clone()),
            };
            if let Err(e) = built {
                self.save_note = Some(format!("Not saved: corridor '{}' would not build: {e}", c.read.name));
                return;
            }
        }
        let mut dialog = SaveDialog::new(
            "Save corridor regions",
            format!(
                "Writes the corridor files below (a version-history save: Restore puts them back). This window does not redraw the drawing: the corridors are marked out of date, and OCS rebuilds a ticked one after the save when a drawing with this project is open; otherwise press {} there.",
                crate::ocs_path::REBUILD.label()
            ),
        );
        let mut named = Vec::new();
        for &k in &dirty {
            let c = &loaded.corridors[k];
            let before = ranges::start_regions(&c.read, &loaded.alignment);
            let lines = ranges::change_lines(&before, &self.ranges.current[k]).into_iter().map(ReviewLine::plain).collect();
            dialog.section(format!("Corridor '{}'", c.read.name), lines);
            named.push(NamedOnAlignment { alignment: c.read.alignment.clone(), name: c.read.name.clone() });
        }
        dialog.set_corridors(&self.project.dir, &named);
        self.save_note = None;
        self.review = Some(dialog);
    }

    /// The review's Save: write each edited corridor. A refusal (the file
    /// changed since it was read, a check failed) stays in the review and
    /// writes nothing more.
    fn finish_save(&mut self) {
        let Some(dialog) = &mut self.review else { return };
        if let Err(e) = dialog.store_corridor_ticks(&self.project.dir) {
            dialog.error = Some(e);
            return;
        }
        let dirty: Vec<usize> = (0..self.ranges.current.len()).filter(|k| self.dirty(*k)).collect();
        let mut saved = Vec::new();
        for k in dirty {
            let Ok(loaded) = &mut self.loaded else { return };
            let c = &mut loaded.corridors[k];
            match history::apply_corridor_regions(&self.project, &c.read, self.ranges.current[k].clone(), "Section Viewer: regions and overrides") {
                Ok(done) => {
                    if let Ok(stored) = self.project.corridor_stored(&done.applied.name) {
                        c.read = stored;
                    }
                    saved.push(c.read.name.clone());
                }
                Err(e) => {
                    if let Some(d) = &mut self.review {
                        d.error = Some(if saved.is_empty() { e } else { format!("Saved {}; then: {e}", saved.join(", ")) });
                    }
                    return;
                }
            }
        }
        let Ok(loaded) = &self.loaded else { return };
        let start: RangeState = loaded.corridors.iter().map(|c| ranges::start_regions(&c.read, &loaded.alignment)).collect();
        self.ranges.reset(start);
        self.review = None;
        self.save_note = Some(format!(
            "Saved {}. The drawing is not redrawn by this window: rebuild the corridor in OCS (a ticked one rebuilds after the save when its drawing is open).",
            saved.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(", ")
        ));
        // The close ask's Save: the write is done, so the window closes.
        if std::mem::take(&mut self.close_after_save) {
            self.close_now = true;
        }
    }

    fn section_data_tab(&mut self, ui: &mut egui::Ui) {
        let (Some(key), Some(w)) = (self.current_station().map(station_key), self.widths()) else {
            ui.label(RichText::new("No section to list.").color(theme::TEXT_DIM));
            return;
        };
        let rows = self.cache.get(&key).map(|s| self.rows(s, w)).unwrap_or_default();
        let station = self.current_station().map_or(String::new(), |s| format_station(s, 2));
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Points at this station ({station})")).strong());
            if let Some(asked) = self.export_confirm.clone() {
                ui.label(RichText::new(format!("{} exists. Overwrite?", asked.display())).color(theme::WARNING));
                if ui.button("Overwrite").named("Overwrite").clicked() {
                    self.export_confirm = None;
                    self.export(&asked, &rows);
                }
                if ui.button("Cancel").named("Cancel").clicked() {
                    self.export_confirm = None;
                    self.export_note = Some("Export cancelled; nothing written.".to_owned());
                }
            } else {
                let path = self.export_path();
                let hover = path.as_ref().map_or(String::new(), |p| p.display().to_string());
                if ui.add_enabled(!rows.is_empty(), egui::Button::new("Export CSV")).named("Export CSV").on_hover_text(hover).clicked() {
                    if let Some(path) = path {
                        if path.exists() {
                            self.export_confirm = Some(path);
                        } else {
                            self.export(&path, &rows);
                        }
                    }
                }
                if let Some(note) = &self.export_note {
                    ui.label(RichText::new(note).size(theme::font::SMALL).color(theme::TEXT_DIM));
                }
            }
        });
        let header = ["Source", "Code", "Offset", "Elevation", "Slope to next"];
        let cells = |r: &PointRow| {
            vec![r.source.clone(), r.code.clone(), format_offset(r.offset), format!("{:.3}", r.elevation), r.slope.map_or("-".to_owned(), |s| format!("{s:.2} %"))]
        };
        control::table("Points at this station", &header, || rows.iter().map(cells).collect());
        egui::ScrollArea::vertical().id_salt("sections-points").auto_shrink([false, false]).show(ui, |ui| {
            egui::Grid::new("sections-points-grid").striped(true).num_columns(5).min_col_width(110.0).show(ui, |ui| {
                for h in header {
                    ui.label(ui_kit::col_head(h));
                }
                ui.end_row();
                for r in &rows {
                    for c in cells(r) {
                        ui.label(RichText::new(c).size(theme::font::SMALL).monospace());
                    }
                    ui.end_row();
                }
            });
        });
    }
}

impl eframe::App for SectionsApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if let Some(driver) = &mut self.drive {
            driver.tick(ctx, raw_input);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(task) = &mut self.screenshot {
            if task.tick(&ctx) {
                self.screenshot = None;
                self.close_now = true;
            }
        }
        if self.drive.as_ref().is_some_and(Driver::finished) {
            self.drive = None;
            self.close_now = true;
            println!("{}", self.state_line());
        }
        // The window's own close (its title bar X) asks about unsaved
        // region and override edits; it closes at once when there are none.
        if ctx.input(|input| input.viewport().close_requested()) && !self.close_now {
            self.request_close();
            if !self.close_now {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
        // Ctrl+S is Save…, the review of the region and override edits.
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) && self.review.is_none() && !self.close_ask && self.any_dirty() {
            self.start_save();
        }
        if ctx.memory(|m| m.focused().is_none()) {
            // F fits, as its button; not while a field has the keyboard.
            if ctx.input(|i| i.modifiers.is_none() && i.key_pressed(egui::Key::F)) {
                self.press_fit();
            }
            let (back, on) = ctx.input(|i| {
                (
                    i.key_pressed(egui::Key::ArrowLeft) || i.key_pressed(egui::Key::PageUp),
                    i.key_pressed(egui::Key::ArrowRight) || i.key_pressed(egui::Key::PageDown),
                )
            });
            if back {
                self.step_by(-1.0);
            } else if on {
                self.step_by(1.0);
            }
            let (undo, redo) = ctx.input(|i| {
                (i.modifiers.command && !i.modifiers.shift && i.key_pressed(egui::Key::Z), i.modifiers.command && (i.key_pressed(egui::Key::Y) || (i.modifiers.shift && i.key_pressed(egui::Key::Z))))
            });
            let on_ranges = matches!(self.tab, Tab::Ranges | Tab::Overrides);
            if self.review.is_some() {
                // The review is open: nothing changes under it.
            } else if on_ranges {
                if undo {
                    self.undo_ranges();
                } else if redo {
                    self.redo_ranges();
                }
            } else if let Some(e) = self.edit_mut() {
                if undo {
                    e.undo();
                } else if redo {
                    e.redo();
                }
            }
        }
        self.sync_ranges();
        egui::Panel::top("sections-title")
            .frame(theme::title_frame())
            .show(ui, |ui| self.title_bar(ui));
        egui::Panel::bottom("sections-lower")
            .resizable(true)
            .default_size(300.0)
            .size_range(160.0..=600.0)
            .frame(theme::dock_frame())
            .show(ui, |ui| self.lower_pane(ui));
        egui::Panel::right("sections-side")
            .resizable(true)
            .default_size(310.0)
            .size_range(240.0..=420.0)
            .frame(theme::side_frame())
            .show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("sections-side-scroll").auto_shrink([false, false]).show(ui, |ui| self.side_column(ui));
            });
        egui::CentralPanel::default()
            .frame(theme::content_frame())
            .show(ui, |ui| self.canvas(ui));
        if !self.field_active && self.drag.is_none() {
            if let Some(e) = self.edit_mut() {
                e.commit();
            }
        }
        if !self.range_active {
            self.ranges.commit();
        }
        if let Some(dialog) = &mut self.review {
            match dialog.show(&ctx) {
                ReviewAction::Save => self.finish_save(),
                ReviewAction::Cancel => {
                    self.review = None;
                    self.close_after_save = false;
                    self.save_note = Some("Save cancelled; nothing written.".to_owned());
                }
                ReviewAction::None => {}
            }
        }
        if self.close_ask {
            let answer = ui_kit::leave_ask(
                &ctx,
                "Close the Section Viewer?",
                "The corridor regions or overrides have edits that are not saved.",
                "Save opens the Save review; the window closes once the write is done. Discard edits closes without writing.",
            );
            if let Some(answer) = answer {
                self.answer_close(answer);
            }
        }
        // The drawing follows the cut line (the plugin draws it).
        let cut = self.loaded.is_ok().then(|| CutState {
            alignment: self.alignment.clone(),
            station: self.station,
            left: self.widths.current.left,
            right: self.widths.current.right,
        });
        if let Some(wait) = self.live.publish(std::time::Instant::now(), cut) {
            ctx.request_repaint_after(wait);
        }
        self.save_settings(ctx.input(|i| i.pointer.any_down()));
        if self.close_now {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}


/// A region bound as typed in the Regions table. The table shows two
/// decimals (`1+514.16`) and egui reads a box's text back when it loses
/// focus, changed or not: text that is only what the bound already shows
/// keeps the bound (`1514.159`, the alignment's end), so clicking into a
/// box and out again moves nothing.
fn typed_bound(text: &str, now: f64) -> Option<f64> {
    let typed = parse_station(text)?;
    Some(if format_station(typed, 2) == format_station(now, 2) { now } else { typed })
}

/// The least a region's frequency box goes to: the plugin's bound on
/// `FREQ=` (`civil_engine::corridor::MIN_FREQUENCY`, 0.5 m). A region saved
/// with a smaller spacing `now` keeps it until it is changed, and can't go
/// lower.
fn region_frequency_least(now: f64) -> f64 {
    let least = civil_engine::corridor::MIN_FREQUENCY;
    if now > 0.0 && now < least { now } else { least }
}

#[cfg(test)]
mod tests {
    /// The region frequency box stops at the plugin's 0.5 m, and leaves a
    /// smaller saved spacing as it is.
    #[test]
    fn a_region_frequency_box_stops_at_half_a_metre() {
        assert_eq!(super::region_frequency_least(10.0), 0.5);
        assert_eq!(super::region_frequency_least(0.5), 0.5);
        assert_eq!(super::region_frequency_least(0.2), 0.2);
    }

    use super::*;
    use civil_engine::section::SampleLines;
    use civil_engine::test_support::TempDir;

    /// The Regions table shows two decimals: a box left as it is keeps its
    /// bound to the millimetre, and a typed station is taken as typed.
    #[test]
    fn a_region_bound_left_as_shown_is_not_rounded() {
        assert_eq!(typed_bound("1+514.16", 1514.159), Some(1514.159));
        assert_eq!(typed_bound("1514.16", 1514.159), Some(1514.159));
        assert_eq!(typed_bound("1+514.2", 1514.159), Some(1514.2));
        assert_eq!(typed_bound("1+500", 1514.159), Some(1500.0));
        assert_eq!(typed_bound("end", 1514.159), None);
    }

    /// A copy of the superelevation window's fixture (tools/data/super_window:
    /// the straight 400 m `Drain Straight`, its profile FG, the surface EG
    /// and the corridor `Drain Road`) with a sample line group `SL` every
    /// 50 m, 25 m left and 15 m right.
    fn fixture(tag: &str) -> (TempDir, Project) {
        let dir = TempDir::new(tag);
        let from = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/data/super_window");
        copy_tree(&from, dir.path());
        let p = Project::new("P", dir.path());
        let mut g = SampleLines::new("SL", "Drain Straight");
        (g.inc_tangent, g.inc_curve, g.inc_spiral, g.left, g.right) = (50.0, 50.0, 50.0, 25.0, 15.0);
        p.save_sample_group(&g).unwrap();
        (dir, p)
    }

    fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_tree(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    fn app(p: Project) -> SectionsApp {
        SectionsApp::with_project(p, Some("Drain_Straight"), None, None)
    }

    /// Bug hunt on copies of real projects (#ignored; `HUNT_ROOT` names a
    /// folder of project copies). Each alignment with RD_SECTIONPROJECT
    /// sets opens in the window (no screen), the cut line steps through its
    /// sample line stations and the projected marks are counted, timed.
    #[test]
    #[ignore]
    fn copies_sections_projected() {
        let Ok(root) = std::env::var("HUNT_ROOT") else { return };
        for e in std::fs::read_dir(&root).unwrap().flatten().filter(|e| e.path().join("project.json").is_file()) {
            let name = e.file_name().to_string_lossy().to_string();
            let p = Project::new(name.clone(), e.path());
            for a in p.alignments() {
                let an = a.name.clone().unwrap_or_default();
                if civil_engine::section_project::projected_on(&p, &an).is_empty() {
                    continue;
                }
                let t = std::time::Instant::now();
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut app = SectionsApp::with_project(Project::new(name.clone(), e.path()), Some(&an.replace(' ', "_")), None, None);
                    let Ok(al) = Alignment::new(&a) else { return (0, 0, String::from("alignment does not build")) };
                    let stations: Vec<f64> = p.sample_groups(&an).iter().flat_map(|g| g.stations(&al).unwrap_or_default()).collect();
                    let (mut at, mut marks) = (0, 0);
                    for s in &stations {
                        if !app.go_to(*s) {
                            at += 1;
                            marks += app.projected_marks().len();
                        }
                    }
                    (at, marks, app.loaded.as_ref().err().cloned().unwrap_or_default())
                }));
                eprintln!("[{}] {}ms {name}/{an}: {:?}", if r.is_err() { "PANIC" } else { "ok" }, t.elapsed().as_millis(), r.ok());
            }
        }
    }

    fn tree(root: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    out.push((p.clone(), std::fs::read(&p).unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn widths_edit_live_commit_once_and_undo_redo() {
        let mut e = WidthEdit::new(Widths { left: 20.0, right: 20.0 });
        // A drag: many live values, one undo step.
        for v in [21.0, 23.5, 25.0] {
            e.set(End::Left, v);
        }
        assert!(e.can_undo());
        e.commit();
        e.commit();
        assert_eq!(e.undo.len(), 1);
        e.set(End::Right, -4.0);
        assert_eq!(e.current, Widths { left: 25.0, right: 0.0 }, "a width is never below zero");
        e.set(End::Right, f64::NAN);
        assert_eq!(e.current.right, 0.0, "a value that is not a number keeps the old one");
        e.undo();
        assert_eq!(e.current, Widths { left: 25.0, right: 20.0 });
        e.undo();
        assert_eq!(e.current, Widths { left: 20.0, right: 20.0 });
        assert!(!e.can_undo());
        e.redo();
        assert_eq!(e.current.left, 25.0);
        // A new change drops the redo steps.
        e.set(End::Left, 30.0);
        e.commit();
        assert!(!e.can_redo());
    }

    #[test]
    fn the_window_opens_at_the_start_with_the_first_groups_widths() {
        let (dir, p) = fixture("sections-open");
        let a = app(p);
        assert_eq!(a.alignment, "Drain Straight");
        assert_eq!(a.current_station(), Some(0.0));
        assert_eq!(a.station_text, "0+000.00");
        assert_eq!(a.widths(), Some(Widths { left: 25.0, right: 15.0 }));
        // A station given at open is shown; no group means 20 m each side.
        std::fs::remove_dir_all(dir.join("samplelines")).unwrap();
        let a = SectionsApp::with_project(Project::new("P", dir.path()), Some("Drain Straight"), Some(123.4), None);
        assert_eq!(a.current_station(), Some(123.4));
        assert_eq!(a.widths(), Some(Widths { left: DEFAULT_WIDTH, right: DEFAULT_WIDTH }));
        assert!(a.ticks.is_empty());
    }

    #[test]
    fn a_typed_station_is_shown_exactly_and_one_off_the_alignment_is_clamped() {
        let (_dir, p) = fixture("sections-typed");
        let mut a = app(p);
        a.station_text = "0+137.25".into();
        a.go_to_typed();
        assert_eq!(a.current_station(), Some(137.25), "no snapping to a sample line");
        assert_eq!(a.station_text, "0+137.25");
        assert!(a.station_note.is_none());
        // The precision typed stays (hunt 5, answer 2): more than the usual 2.
        a.station_text = "137.255".into();
        a.go_to_typed();
        assert_eq!(a.station_text, "0+137.255");
        a.station_text = "1+000".into();
        a.go_to_typed();
        assert_eq!(a.current_station(), Some(400.0));
        assert!(a.station_note.as_deref().unwrap().contains("off the alignment"));
        a.station_text = "-5".into();
        a.go_to_typed();
        assert_eq!(a.current_station(), Some(0.0));
        a.station_text = "abc".into();
        a.go_to_typed();
        assert_eq!(a.current_station(), Some(0.0));
        assert!(a.station_note.as_deref().unwrap().contains("not a station"));
    }

    #[test]
    fn stepping_moves_by_the_step_field_and_stops_at_the_ends() {
        let (_dir, p) = fixture("sections-step");
        let mut a = app(p);
        assert_eq!(a.step, DEFAULT_STEP);
        for _ in 0..3 {
            a.step_by(1.0);
        }
        assert!((a.station - 60.0).abs() < 1e-9);
        a.step = 7.5;
        a.step_by(-1.0);
        assert!((a.station - 52.5).abs() < 1e-9);
        for _ in 0..20 {
            a.step_by(-1.0);
        }
        assert_eq!(a.station, 0.0, "back stops at the start");
        a.step = 1000.0;
        a.step_by(1.0);
        assert_eq!(a.station, 400.0, "on stops at the end");
        assert_eq!(bar_station(123.4567), 123.46);
    }

    /// 2026-11-29 (workflow pass, B4): the window opens where the corridor
    /// has a section, not on a station before its profile starts; ◀ there
    /// stays and says why; a station asked for is kept exactly.
    #[test]
    fn the_window_opens_on_the_corridors_first_section_and_back_stops_there() {
        let (dir, p) = fixture("sections-first");
        // The design profile starts 12.3404 m into the alignment.
        let file = dir.path().join("profile/Drain Straight/FG.json");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("\"station\": 0.0,"));
        std::fs::write(&file, text.replacen("\"station\": 0.0,", "\"station\": 12.3404,", 1)).unwrap();
        let mut a = app(Project::new("P", dir.path()));
        assert!((a.station - 12.341).abs() < 1e-9, "opens on the first section, to the millimetre: {}", a.station);
        assert_eq!(a.station_text, "0+012.34");
        assert!(a.station_note.is_none());
        let key = a.ensure_sections().unwrap();
        assert!(a.cache[&key].corridors[0].is_ok(), "the road is drawn on open: {:?}", a.cache[&key].corridors[0].as_ref().err());
        // ◀ there stays, and says why.
        a.step_by(-1.0);
        assert!((a.station - 12.341).abs() < 1e-9);
        let note = a.station_note.clone().unwrap();
        assert_eq!(note, "First section: profile 'FG' starts here.");
        // ▶ moves on and the note goes; ◀ from past it lands on it again.
        a.step_by(1.0);
        assert!((a.station - 32.341).abs() < 1e-9 && a.station_note.is_none());
        a.step = 50.0;
        a.step_by(-1.0);
        assert!((a.station - 12.341).abs() < 1e-9 && a.station_note.is_some());
        // A typed station before it is shown, and from there the steps run free.
        a.station_text = "0+010".to_owned();
        a.go_to_typed();
        assert_eq!((a.station, a.station_note.clone()), (10.0, None));
        a.step = 4.0;
        a.step_by(-1.0);
        assert_eq!(a.station, 6.0);
        a.step_by(1.0);
        a.step_by(1.0);
        assert_eq!(a.station, 14.0, "forward steps pass the first section");
        // STATION= keeps its exact station.
        let b = SectionsApp::with_project(Project::new("P", dir.path()), Some("Drain_Straight"), Some(3.0), None);
        assert_eq!(b.station, 3.0);

        // A profile from the alignment's start: the start, and no note.
        let (_dir, p2) = fixture("sections-first-none");
        let mut c = app(p2);
        assert_eq!(c.station, 0.0);
        assert!(c.first_section.is_none());
        c.step_by(-1.0);
        assert!(c.station_note.is_none());
        drop(p);
    }

    #[test]
    fn the_ticks_list_every_groups_stations() {
        let (_dir, p) = fixture("sections-ticks");
        let mut g2 = SampleLines::new("Odd", "Drain Straight");
        (g2.inc_tangent, g2.inc_curve, g2.inc_spiral) = (400.0, 400.0, 400.0);
        g2.extra = vec![75.0];
        p.save_sample_group(&g2).unwrap();
        let a = app(p);
        assert_eq!(a.ticks, [0.0, 50.0, 75.0, 100.0, 150.0, 200.0, 250.0, 300.0, 350.0, 400.0]);
    }

    #[test]
    fn a_station_is_computed_once_and_the_cache_is_capped() {
        let (dir, p) = fixture("sections-cache");
        let before = tree(dir.path());
        let mut a = app(p);
        let key = a.ensure_sections().unwrap();
        let s = &a.cache[&key];
        assert_eq!(s.surfaces.len(), 1);
        assert!(!s.surfaces[0].is_empty(), "EG is sampled along the line");
        assert!(s.corridors[0].is_ok(), "the corridor is placed at the station: {:?}", s.corridors[0].as_ref().err());
        for _ in 0..5 {
            a.ensure_sections();
        }
        assert_eq!((a.computed, a.resampled), (1, 0), "a kept station is not computed again");
        // A width past what was sampled resamples the surfaces only.
        a.edit_mut().unwrap().set(End::Right, 80.0);
        a.ensure_sections();
        assert_eq!((a.computed, a.resampled), (1, 1));
        // A long drag: every station computed once, the cache never past its cap.
        for k in 0..(CACHE_CAP + 50) {
            a.go_to(k as f64 * 0.5);
            a.ensure_sections();
            assert!(a.cache.len() <= CACHE_CAP);
        }
        assert_eq!(a.cache.len(), CACHE_CAP);
        assert_eq!(a.cache_order.len(), CACHE_CAP);
        assert!(!a.cache.contains_key(&station_key(0.5)), "the oldest stations are dropped");
        assert!(a.cache.contains_key(&station_key(a.station)));
        assert_eq!(tree(dir.path()), before, "the window writes nothing to the project");
    }

    #[test]
    fn rows_list_the_surface_on_the_line_and_the_corridor_points() {
        let (_dir, p) = fixture("sections-rows");
        let mut a = app(p);
        a.go_to(100.0);
        let key = a.ensure_sections().unwrap();
        let w = a.widths().unwrap();
        let rows = a.rows(&a.cache[&key], w);
        let eg: Vec<&PointRow> = rows.iter().filter(|r| r.source == "EG").collect();
        assert!((eg.first().unwrap().offset + 25.0).abs() < 1e-6 && (eg.last().unwrap().offset - 15.0).abs() < 1e-6, "the surface is cut at the line's ends");
        assert!(eg.last().unwrap().slope.is_none());
        assert!(rows.iter().any(|r| r.source == "Corridor Drain Road"));
        a.show_surfaces[0] = false;
        assert!(a.rows(&a.cache[&key], w).iter().all(|r| r.source != "EG"));
        let csv = rows_csv(&rows);
        assert!(csv.starts_with("source,code,offset,elevation,slope_to_next_percent\n"));
        assert_eq!(csv.lines().count(), rows.len() + 1);
        assert!(a.export_path().unwrap().ends_with("reports/Drain Straight_0_100.000_Section.csv"));
    }

    #[test]
    fn the_readout_names_the_nearest_line_with_its_slope() {
        let lines = vec![("EG".to_owned(), vec![(-10.0, 100.0), (0.0, 101.0), (10.0, 99.0)]), ("Corridor C".to_owned(), vec![(-5.0, 102.0), (5.0, 102.0)])];
        let r = readout_at(5.0, 100.2, &lines, 0.5);
        assert_eq!(r.source.as_deref(), Some("EG"));
        assert!((r.elevation - 100.0).abs() < 1e-9 && (r.slope.unwrap() + 20.0).abs() < 1e-9);
        assert_eq!(r.text(), "Offset 5.000 R · Elevation 100.000 · Slope -20.00 % · EG");
        let r = readout_at(-2.0, 101.9, &lines, 0.5);
        assert_eq!(r.source.as_deref(), Some("Corridor C"));
        let r = readout_at(-2.0, 120.0, &lines, 0.5);
        assert!(r.source.is_none() && r.text().contains("no line here"));
    }

    #[test]
    fn the_readout_lists_every_line_with_its_delta() {
        let lines = vec![("EG".to_owned(), vec![(-10.0, 100.0), (0.0, 101.0), (10.0, 99.0)]), ("Corridor C".to_owned(), vec![(-5.0, 102.0), (5.0, 102.0)]), ("FG".to_owned(), vec![(20.0, 0.0), (30.0, 0.0)])];
        // Pointing at the corridor at 2 m right: EG is 100.6 there.
        let r = readout_at(2.0, 101.9, &lines, 0.5);
        assert_eq!(r.all.len(), 2, "FG is not under 2 m: {:?}", r.all);
        let d = r.details();
        assert!(d[0].starts_with("  EG") && d[0].contains("100.600") && d[0].ends_with("Δ -1.400"), "{d:?}");
        assert!(d[1].starts_with("▶ Corridor C") && d[1].contains("102.000") && d[1].contains("0.00 %") && !d[1].contains('Δ'), "{d:?}");
        // Near no line: each is measured from the pointer.
        let r = readout_at(2.0, 110.0, &lines, 0.5);
        assert!(r.details()[1].ends_with("Δ pointer -8.000"), "{:?}", r.details());
    }

    #[test]
    fn a_bar_drag_keeps_the_scale_and_follows_the_centre() {
        let held = SectionView { center: (0.0, 100.0), scale: 12.0 };
        let fit = SectionView { center: (1.0, 104.0), scale: 7.0 };
        assert_eq!(hold_scale(held, fit), SectionView { center: (1.0, 104.0), scale: 12.0 });
    }

    #[test]
    fn clipping_cuts_a_run_at_the_line_ends() {
        let run = [(-30.0, 0.0), (-10.0, 2.0), (10.0, 2.0), (30.0, 0.0)];
        assert_eq!(clip_run(&run, -20.0, 20.0), vec![(-20.0, 1.0), (-10.0, 2.0), (10.0, 2.0), (20.0, 1.0)]);
        assert!(clip_run(&run, 40.0, 50.0).is_empty());
        assert_eq!(format_offset(-3.25), "3.250 L");
        assert_eq!(format_offset(0.0), "0.000");
        assert_eq!(nice_step(3.3), 5.0);
        assert_eq!(nice_step(0.12), 0.2);
    }

    /// What RD_SECTIONPROJECT projects onto the alignment's section views
    /// shows on the cut line, read only: a point in the group's swath at its
    /// offset and elevation with its `<number> <description>` label, one
    /// past the swath not; the drawing objects are only counted.
    #[test]
    fn projected_points_show_on_the_cut_line_within_the_swath() {
        use civil_engine::points::{CogoPoint, PointStore};
        let (dir, p) = fixture("sections-projected");
        let alignment = Alignment::new(&p.alignment("Drain Straight").unwrap()).unwrap();
        let at = |station: f64, offset: f64| {
            let l = line_at(&alignment, station, 25.0, 15.0).unwrap();
            let k = offset / 15.0;
            (l.center.n + k * (l.right.n - l.center.n), l.center.e + k * (l.right.e - l.center.e))
        };
        let pt = |number, (n, e): (f64, f64), z| CogoPoint { number, name: None, northing: n, easting: e, elevation: Some(z), desc: "TP".into(), layer: None };
        // 1 on the line at 100 (4.5 m right), 2 on the line at 150.
        let store = PointStore { points: vec![pt(1, at(100.0, 4.5), 12.25), pt(2, at(150.0, -3.0), 11.0)], ..Default::default() };
        std::fs::write(dir.join("points.json"), serde_json::to_string(&store).unwrap()).unwrap();
        std::fs::write(
            dir.join("sectionviews.json"),
            r#"[{"alignment":"Drain Straight","group":"SL","origin":[0,0],"columns":5,"vexag":1,"hgrid":5,"vgrid":1,"points":[1,2],"objects":["2A"],"swath":10}]"#,
        )
        .unwrap();
        let before = tree(dir.path());
        let mut a = app(p);
        let loaded = a.loaded.as_ref().unwrap();
        assert_eq!(loaded.projected_objects, 1);
        a.go_to(100.0);
        let marks = a.projected_marks();
        assert_eq!(marks.len(), 1, "{marks:?}");
        assert_eq!(marks[0].label, "1 TP");
        assert!((marks[0].offset - 4.5).abs() < 1e-6 && (marks[0].z - 12.25).abs() < 1e-9, "{marks:?}");
        // The fit frames it.
        let s = a.ensure_sections().unwrap();
        let (_, _, z0, z1) = a.bounds(&a.cache[&s], a.widths.current);
        assert!(z0 < 12.25 && z1 > 12.25);
        // 2 is 50 m on, far outside the 10 m swath; at 153 it is in it.
        a.go_to(120.0);
        assert!(a.projected_marks().is_empty());
        a.go_to(153.0);
        assert_eq!(a.projected_marks().iter().map(|m| m.label.as_str()).collect::<Vec<_>>(), ["2 TP"]);
        a.show_projected = false;
        assert!(a.projected_marks().is_empty());
        // Read only: nothing written.
        assert_eq!(tree(dir.path()), before);
    }

    fn bar_track() -> Track {
        // A 1160-wide bar at x = 20: the track runs 1000 wide from x = 100.
        Track::new(Rect::from_min_size(Pos2::new(20.0, 0.0), egui::vec2(1160.0, 100.0)), 0.0, 400.0)
    }

    #[test]
    fn a_click_on_the_profile_strip_puts_the_cut_line_there() {
        let (_dir, p) = fixture("sections-strip-click");
        let mut a = app(p);
        a.station_note = Some("old".to_owned());
        // x = 443.75 is 137.5 m along the 400 m alignment.
        a.scrub(bar_track(), 443.75);
        assert!((a.station - 137.5).abs() < 1e-9, "{}", a.station);
        assert_eq!(a.station_text, "0+137.50", "through go_to: the Station box follows");
        assert_eq!(a.station_note, None);
        // Off either end of the track is the alignment's end.
        a.scrub(bar_track(), 5000.0);
        assert!((a.station - 400.0).abs() < 1e-9);
        a.scrub(bar_track(), -50.0);
        assert!(a.station.abs() < 1e-9);
    }

    #[test]
    fn the_strip_marks_the_corridors_profile_at_the_cut_line() {
        let (_dir, p) = fixture("sections-strip-marker");
        let mut a = app(p);
        assert_eq!(a.strip.marked().map(|l| l.name.as_str()), Some("FG"));
        // FG climbs from 100 at 0+000 to 106 at 0+100.
        a.go_to(50.0);
        let Ok(loaded) = &a.loaded else { panic!() };
        let internal = loaded.alignment.station_to_internal(a.station);
        assert_eq!(a.strip.marker_text(internal).as_deref(), Some("FG 103.000"));
        assert!(!a.settings.show_profile, "off until turned on");
    }

    /// One frame of the canvas (the strip, the section, the station bar) on
    /// a 1200 x 800 screen.
    fn canvas_frame(ctx: &egui::Context, a: &mut SectionsApp, events: Vec<egui::Event>, time: f64) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1200.0, 800.0))),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| a.canvas(ui));
        output.textures_delta.clear();
    }

    #[test]
    fn the_strip_is_drawn_and_a_click_or_drag_in_it_moves_the_cut_line() {
        let (_dir, p) = fixture("sections-strip-frame");
        let mut a = app(p);
        a.settings.show_profile = true;
        let ctx = egui::Context::default();
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        let mut time = 0.0;
        let mut frame = |a: &mut SectionsApp, events| {
            time += 1.0 / 60.0;
            canvas_frame(&ctx, a, events, time);
        };
        frame(&mut a, Vec::new());
        frame(&mut a, Vec::new());
        assert!(a.station.abs() < 1e-9);
        // The strip is the top of the canvas: the track runs from x = 80 to
        // 1120, so x = 600 is the middle of the alignment.
        let at = Pos2::new(600.0, 50.0);
        frame(&mut a, vec![egui::Event::PointerMoved(at)]);
        frame(&mut a, vec![button(at, true)]);
        frame(&mut a, vec![button(at, false)]);
        frame(&mut a, Vec::new());
        assert!((a.station - 200.0).abs() < 0.5, "a click went to mid alignment: {}", a.station);
        assert_eq!(a.station_text, format_station(a.station, 2));

        // A drag scrubs: the cut line follows while the button is down.
        let to = Pos2::new(860.0, 60.0);
        frame(&mut a, vec![button(at, true)]);
        frame(&mut a, vec![egui::Event::PointerMoved(Pos2::new(700.0, 55.0))]);
        frame(&mut a, vec![egui::Event::PointerMoved(to)]);
        assert!((a.station - 300.0).abs() < 0.5, "the drag follows the pointer: {}", a.station);
        assert!(a.bar_dragging, "a strip drag holds the section's scale as a bar drag does");
        frame(&mut a, vec![button(to, false)]);
        frame(&mut a, Vec::new());
        assert!((a.station - 300.0).abs() < 0.5);
        assert!(!a.bar_dragging);

        // Off, the same click lands on the section and moves nothing.
        a.settings.show_profile = false;
        frame(&mut a, Vec::new());
        frame(&mut a, vec![egui::Event::PointerMoved(at)]);
        frame(&mut a, vec![button(at, true)]);
        frame(&mut a, vec![button(at, false)]);
        assert!((a.station - 300.0).abs() < 0.5);
    }

    #[test]
    fn settings_are_written_once_the_pointer_is_up_and_read_back() {
        let (dir, p) = fixture("sections-strip-settings");
        let path = dir.path().join("prefs").join("section-viewer.json");
        let mut a = app(p);
        a.remember_settings(path.clone());
        assert_eq!(a.settings, Settings::default());
        a.settings.show_profile = true;
        a.settings.profile_height = 180.0;
        a.save_settings(true);
        assert!(!path.exists(), "nothing is written in the middle of a drag");
        a.save_settings(false);
        assert_eq!(Settings::load(&path), Settings { show_profile: true, profile_height: 180.0 });
        let (_dir2, p2) = fixture("sections-strip-settings-2");
        let mut b = app(p2);
        b.remember_settings(path);
        assert!(b.settings.show_profile && b.settings.profile_height == 180.0);
    }

    #[test]
    fn a_missing_alignment_says_why() {
        let (_dir, p) = fixture("sections-missing");
        let a = SectionsApp::with_project(p, Some("Nope"), None, None);
        assert!(a.loaded.is_err());
        assert!(a.state_line().contains("error"));
        assert_eq!(a.current_station(), None);
    }

    // ---- stage 2: ranges and overrides ----

    /// [`fixture`] with tools/data/sections_window on top: the assembly
    /// `Param Road`, whose lane has LaneWidth 3.5, LaneSlope -2 and
    /// ShoulderWidth 1.5.
    fn fixture2(tag: &str) -> (TempDir, Project) {
        let (dir, p) = fixture(tag);
        copy_tree(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/data/sections_window"), dir.path());
        (dir, p)
    }

    /// The right edge of travelled way's offset in corridor `k`'s section at
    /// the shown station.
    fn etw_right(a: &mut SectionsApp, k: usize) -> f64 {
        let key = a.ensure_sections().unwrap();
        let s = a.cache[&key].corridors[k].as_ref().unwrap_or_else(|e| panic!("{e}"));
        s.placed.points.iter().find(|q| q.0.starts_with("ETW") && q.0.ends_with("_R")).unwrap_or_else(|| panic!("{:?}", s.placed.points)).1
    }

    /// Edit Corridor opens the corridor the Regions tab is on, and has
    /// nothing to open when the alignment did not load.
    #[test]
    fn edit_corridor_opens_the_corridor_the_regions_tab_is_on() {
        let (_dir, p) = fixture2("sections-edit-corridor");
        let mut a = app(p);
        assert_eq!(a.edit_corridor_target().as_deref(), Some("Drain Road"));
        a.range_corridor = 1;
        assert_eq!(a.edit_corridor_target().as_deref(), Some("Drain Road 2"));
        let (_dir, p) = fixture("sections-edit-corridor-none");
        let a = SectionsApp::with_project(p, Some("Nope"), None, None);
        assert_eq!(a.edit_corridor_target(), None);
    }

    #[test]
    fn split_at_the_cut_line_and_undo_redo_on_the_tab() {
        let (dir, p) = fixture2("sections-split");
        let before = tree(dir.path());
        let mut a = app(p);
        a.tab = Tab::Ranges;
        assert_eq!(a.ranges.current[0].len(), 1, "a corridor without regions is one range");
        a.split_at_cut();
        assert!(a.range_note.as_deref().unwrap().contains("edge"), "the cut line at 0+000 is at an edge");
        assert_eq!(a.ranges.current[0].len(), 1);
        a.go_to(100.0);
        a.split_at_cut();
        let r = &a.ranges.current[0];
        assert_eq!((r.len(), r[0].end, r[1].start, r[1].end), (2, 100.0, 100.0, 400.0));
        assert_eq!(a.range_selected, Some(1));
        assert!(a.dirty(0) && !a.dirty(1));
        assert_eq!(a.range_at_cut(), Some(1), "the later range holds a shared edge");
        a.undo_ranges();
        assert_eq!(a.ranges.current[0].len(), 1);
        a.redo_ranges();
        assert_eq!(a.ranges.current[0].len(), 2);
        // Add range has no gap to fill; delete leaves one, and not none.
        a.add_range();
        assert!(a.range_note.as_deref().unwrap().contains("whole alignment"));
        a.range_selected = Some(0);
        a.delete_range();
        assert_eq!(a.ranges.current[0].len(), 1);
        assert_eq!(a.ranges.current[0][0].start, 100.0);
        a.add_range();
        assert_eq!(a.ranges.current[0].len(), 2, "the gap 0+000 to 0+100 gets a range");
        assert_eq!((a.ranges.current[0][0].start, a.ranges.current[0][0].end), (0.0, 100.0));
        a.range_selected = Some(0);
        a.delete_range();
        a.range_selected = Some(0);
        a.delete_range();
        assert!(a.range_note.as_deref().unwrap().contains("at least one"));
        assert!(a.state_line().contains("ranges [Drain Road*: 0+100.00 to 0+400.00 Road"), "{}", a.state_line());
        assert_eq!(tree(dir.path()), before, "edits write nothing");
    }

    #[test]
    fn an_assembly_change_and_an_override_show_in_the_section_at_once() {
        let (_dir, p) = fixture2("sections-live");
        let mut a = app(p);
        a.go_to(150.0);
        assert!((etw_right(&mut a, 0) - 3.5).abs() < 1e-9);
        a.split_at_cut();
        a.set_range_assembly(1, "Param Road");
        assert_eq!(a.ranges.current[0][1].assembly, "Param Road");
        assert!(a.range_note.is_none(), "no slot choices to drop");
        assert!((etw_right(&mut a, 0) - 3.5).abs() < 1e-9, "Param Road places 3.5 too");
        let params = a.parameters("Param Road").unwrap();
        assert_eq!(params.iter().map(|q| (q.name.as_str(), q.value)).collect::<Vec<_>>(), [("LaneWidth", 3.5), ("LaneSlope", -2.0), ("ShoulderWidth", 1.5)]);
        // A live override (no commit yet), placed at once; the other
        // corridor is not.
        ranges::set_override(&mut a.ranges.current[0][1], 1, "LaneWidth", Some(4.25.into()));
        assert!((etw_right(&mut a, 0) - 4.25).abs() < 1e-9, "the edited corridor is placed again");
        assert!((etw_right(&mut a, 1) - 3.5).abs() < 1e-9, "Drain Road 2 is untouched");
        a.ranges.commit();
        // Before the split the assembly's value holds.
        a.go_to(50.0);
        assert!((etw_right(&mut a, 0) - 3.5).abs() < 1e-9);
        a.go_to(150.0);
        a.undo_ranges();
        assert!((etw_right(&mut a, 0) - 3.5).abs() < 1e-9, "undo takes the override back, in the section too");
        a.redo_ranges();
        assert!((etw_right(&mut a, 0) - 4.25).abs() < 1e-9);
        // An assembly change drops the old assembly's overrides and says so.
        a.set_range_assembly(1, "Road");
        assert!(a.ranges.current[0][1].overrides.is_empty());
        assert!(a.range_note.as_deref().unwrap().contains("override LaneWidth"));
        // An override the assembly does not have is named on its row.
        a.set_range_assembly(1, "Param Road");
        ranges::set_override(&mut a.ranges.current[0][1], 1, "Nope", Some(1.0.into()));
        a.sync_ranges();
        let rows = a.row_problems(0);
        assert!(rows[0].is_none() && rows[1].as_deref().unwrap().contains("Nope"), "{rows:?}");
        let key = a.ensure_sections().unwrap();
        assert!(a.cache[&key].corridors[0].is_err(), "no section for that range");
    }

    #[test]
    fn save_writes_the_corridor_and_refuses_a_file_changed_since_read() {
        let (dir, p) = fixture2("sections-save");
        let mut a = app(p);
        a.go_to(200.0);
        a.split_at_cut();
        a.set_range_assembly(1, "Param Road");
        ranges::set_override(&mut a.ranges.current[0][1], 1, "LaneWidth", Some(4.0.into()));
        a.ranges.commit();
        a.start_save();
        let d = a.review.as_ref().expect("the review opens");
        assert_eq!(d.sections.len(), 1);
        assert!(d.sections[0].lines.iter().any(|l| l.text.contains("LaneWidth (piece 1) = 4")), "{:?}", d.sections[0].lines);
        assert_eq!(d.corridors.len(), 1);
        a.finish_save();
        assert!(a.review.is_none(), "{:?}", a.review.as_ref().map(|d| d.error.clone()));
        assert!(a.save_note.as_deref().unwrap().contains("not redrawn"));
        assert!(!a.any_dirty() && !a.ranges.can_undo(), "saved: the window starts over from the file");
        let stored = a.project.corridor_stored("Drain Road").unwrap();
        assert_eq!(stored.regions.len(), 2);
        assert_eq!(stored.regions[1].overrides.len(), 1);
        assert!(history::saves(&a.project).len() == 1);
        // The next edit is checked against the file as saved; a change made
        // elsewhere since is refused and nothing is written.
        a.go_to(300.0);
        a.split_at_cut();
        let path = a.project.corridor_path("Drain Road");
        let mut other = stored.clone();
        other.frequency = 5.0;
        std::fs::write(&path, serde_json::to_string_pretty(&other).unwrap()).unwrap();
        let elsewhere = std::fs::read(&path).unwrap();
        a.start_save();
        a.finish_save();
        let err = a.review.as_ref().and_then(|d| d.error.clone()).unwrap_or_default();
        assert!(err.contains("changed since"), "{err}");
        assert_eq!(std::fs::read(&path).unwrap(), elsewhere);
        assert!(a.state_line().contains("review Corridor 'Drain Road' was changed"), "{}", a.state_line());
        // A range that would not build is named, and no review opens.
        a.review = None;
        a.ranges.current[0][0].end = 250.0;
        a.start_save();
        assert!(a.review.is_none());
        assert!(a.save_note.as_deref().unwrap().contains("overlaps"), "{:?}", a.save_note);
        let _ = dir;
    }

    #[test]
    fn ctrl_z_follows_the_tab() {
        let (_dir, p) = fixture2("sections-undo-tab");
        let mut a = app(p);
        a.go_to(100.0);
        a.split_at_cut();
        a.edit_mut().unwrap().set(End::Left, 30.0);
        a.widths.commit();
        // The two histories are apart: the ranges' undo leaves the widths.
        a.undo_ranges();
        assert_eq!(a.ranges.current[0].len(), 1);
        assert_eq!(a.widths.current.left, 30.0);
        assert_eq!(a.ranges.steps(), (0, 1));
    }

    /// [`fixture`] with tools/data/sections_other on top: the alignment
    /// Cross Street runs at 45° across Drain Straight, through its station
    /// 200 (where FG is 100.0), with a flat profile FG at 101.0 and the
    /// corridor Cross Road (the same Road assembly, frequency 10).
    fn fixture_other(tag: &str) -> (TempDir, Project) {
        let (dir, _) = fixture(tag);
        copy_tree(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/data/sections_other"), dir.path());
        let p = Project::new("P", dir.path());
        (dir, p)
    }

    fn other_index(a: &SectionsApp, name: &str) -> usize {
        a.loaded.as_ref().unwrap().others.iter().position(|o| o.data.name == name).unwrap()
    }

    #[test]
    fn a_crossing_corridor_shows_at_the_crossing_with_its_codes_and_nothing_away() {
        let (dir, p) = fixture_other("sections-other");
        let before = tree(dir.path());
        let mut a = app(p);
        let k = other_index(&a, "Cross Road");
        assert_eq!(a.loaded.as_ref().unwrap().others[k].label(), "Corridor: Cross Road (Cross Street)");
        assert!(a.loaded.as_ref().unwrap().corridors.iter().all(|c| c.read.name != "Cross Road"), "it is not one of this alignment's corridors");
        assert_eq!(a.show_others, [false], "off when the window opens");
        a.go_to(200.0);
        let key = a.ensure_sections().unwrap();
        assert_eq!(a.other_built, 0, "nothing is built while it is off");
        assert!(a.rows(&a.cache[&key], a.widths().unwrap()).iter().all(|r| !r.source.contains("Cross Road")));

        a.show_others[k] = true;
        let key = a.ensure_sections().unwrap();
        let w = a.widths().unwrap();
        let s = &a.cache[&key];
        let cut = s.others[k].as_ref().unwrap().as_ref().expect("Cross Road is cut");
        assert!(!cut.misses(-w.left, w.right));
        // Its links are cut, each lane, shoulder and daylight on its own: the
        // crown at 101.0 on the centre, the lane edges at ±3.5·√2.
        assert!(cut.links.len() >= 6 && cut.links.iter().any(|p| p.top && p.pts.iter().any(|&(o, z)| o.abs() < 1e-6 && (z - 101.0).abs() < 0.01)), "{:?}", cut.links);
        let rows: Vec<PointRow> = a.rows(s, w).into_iter().filter(|r| r.source == "Corridor Cross Road (Cross Street)").collect();
        assert!(!rows.is_empty(), "{}", a.state_line());
        // The crown at the crossing is the cross profile's 101.0, at offset 0.
        let crown = rows.iter().min_by(|x, y| x.offset.abs().total_cmp(&y.offset.abs())).unwrap();
        assert!(crown.offset.abs() < 1e-6 && (crown.elevation - 101.0).abs() < 0.01, "{crown:?}");
        // The lanes edges (3.5 m across, -2 %) cross the 45° line at ±3.5·√2.
        let etw: Vec<&PointRow> = rows.iter().filter(|r| r.code.contains("ETW")).collect();
        assert_eq!(etw.len(), 2, "{rows:?}");
        let edge = 3.5 * std::f64::consts::SQRT_2;
        assert!((etw[0].offset + edge).abs() < 1e-3 && (etw[1].offset - edge).abs() < 1e-3, "{etw:?}");
        for e in &etw {
            assert!((e.elevation - (101.0 - 0.07)).abs() < 1e-3, "{e:?}");
        }
        assert!(rows.iter().filter(|r| r.code != "-").count() >= 4, "the shoulders' codes too: {rows:?}");
        assert!(rows.iter().all(|r| r.offset >= -w.left - 1e-9 && r.offset <= w.right + 1e-9 && (99.0..103.0).contains(&r.elevation)), "{rows:?}");
        assert!(rows_csv(&a.rows(s, w)).contains("Corridor Cross Road (Cross Street),"));
        let line = a.state_line();
        assert!(line.contains("others [Corridor Cross Road (Cross Street): ok") && line.contains("other built 1"), "{line}");
        // The readout can name it.
        assert!(a.readout_lines(s, w).iter().any(|(n, l)| n == "Corridor Cross Road (Cross Street)" && !l.is_empty()));

        // Away from the crossing it reports nothing.
        a.go_to(50.0);
        let key = a.ensure_sections().unwrap();
        let s = &a.cache[&key];
        assert!(s.others[k].as_ref().unwrap().as_ref().unwrap().misses(-w.left, w.right));
        assert!(a.rows(s, w).iter().all(|r| !r.source.contains("Cross Road")));
        assert!(a.state_line().contains("Corridor Cross Road (Cross Street): none"));
        assert_eq!(tree(dir.path()), before, "the window writes nothing to the project");
    }

    #[test]
    fn an_other_corridor_is_built_once_and_each_station_cut_once() {
        let (_dir, p) = fixture_other("sections-other-cache");
        let mut a = app(p);
        let k = other_index(&a, "Cross Road");
        a.show_others[k] = true;
        for step in 0..60 {
            a.go_to(170.0 + step as f64);
            a.ensure_sections();
        }
        a.show_others[k] = false;
        a.ensure_sections();
        a.show_others[k] = true;
        a.go_to(200.0);
        let key = a.ensure_sections().unwrap();
        let first = a.cache[&key].others[k].clone();
        a.ensure_sections();
        assert_eq!(a.cache[&key].others[k], first, "a kept station is not cut again");
        assert_eq!(a.other_built, 1, "the model is built once per window");
        // A width past the sampled span cuts again on the wider line.
        a.edit_mut().unwrap().set(End::Right, 80.0);
        a.ensure_sections();
        assert_eq!((a.other_built, a.resampled), (1, 1));
        assert!(a.cache[&key].others[k].as_ref().is_some_and(Result::is_ok));
    }

    #[test]
    fn opened_on_the_cross_street_the_drain_corridors_are_the_other_ones() {
        let (_dir, p) = fixture_other("sections-other-cross");
        let a = SectionsApp::with_project(p, Some("Cross Street"), None, None);
        let labels: Vec<String> = a.loaded.as_ref().unwrap().others.iter().map(OtherCorridor::label).collect();
        assert_eq!(labels, ["Corridor: Drain Road (Drain Straight)", "Corridor: Drain Road 2 (Drain Straight)"]);
        let mine: Vec<&str> = a.loaded.as_ref().unwrap().corridors.iter().map(|c| c.read.name.as_str()).collect();
        assert_eq!(mine, ["Cross Road"]);
    }

    /// The user's project FP_CEPA, whose assemblies flag every point below
    /// with no TOP codes: a copy at $CIVIL_FP_CEPA or ~/.cache/ru2/FP_CEPA
    /// (never the original), skipped when there is none. Grama crosses
    /// Ampli1's corridor (on Ampliacion).
    #[test]
    fn fp_cepa_grama_shows_ampli1s_whole_assembly() {
        let dir = std::env::var_os("CIVIL_FP_CEPA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache/ru2/FP_CEPA"));
        if !dir.join("project.json").exists() || dir.starts_with(PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("CivilProjects")) {
            eprintln!("no FP_CEPA copy at {}: skipped", dir.display());
            return;
        }
        let before = tree(&dir);
        let mut a = SectionsApp::with_project(Project::new("FP_CEPA", &dir), Some("Grama"), None, None);
        // Station 100 is well inside both corridors (they run beside Grama
        // from about 35 to 215).
        a.go_to(100.0);
        for name in ["Ampli1", "cons1"] {
            let k = other_index(&a, name);
            a.show_others[k] = true;
            let w = a.widths().unwrap();
            let key = a.ensure_sections().unwrap();
            let s = &a.cache[&key];
            let cut = s.others[k].as_ref().unwrap().as_ref().unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(!cut.misses(-w.left, w.right), "{name}");
            let parts: Vec<(bool, Vec<(f64, f64)>)> = cut.links.iter().flat_map(|p| clip_polyline(&p.pts, -w.left, w.right).into_iter().map(move |q| (p.top, q))).collect();
            let segments: usize = parts.iter().map(|(_, q)| q.len() - 1).sum();
            assert!(segments > 10, "{name}: {segments} segments");
            assert!(parts.iter().any(|(top, _)| *top) && parts.iter().any(|(top, _)| !*top), "{name}: its top and the links under it");
            // Its top links lie on its top surface's cut, and every link a
            // little under it (the pavement layers) or on it.
            let runs = &cut.runs;
            let (z0, z1) = runs.iter().flatten().fold((f64::INFINITY, f64::NEG_INFINITY), |e, p| (e.0.min(p.1), e.1.max(p.1)));
            for (top, q) in &parts {
                for &(o, z) in q {
                    assert!(z > z0 - 1.5 && z < z1 + 0.05, "{name}: {o} {z} not near {z0}..{z1}");
                    if let (true, Some(t)) = (*top, civil_engine::section::elevation_at(runs, o)) {
                        assert!((z - t).abs() < 0.1, "{name}: top link at {o}: {z} vs its top {t}");
                    }
                }
            }
            assert!(a.rows(s, w).iter().any(|r| r.source.contains(name) && r.code != "-"), "{name}: the table lists its codes");
            a.show_others[k] = false;
        }
        assert_eq!(tree(&dir), before, "the window writes nothing to the project");
    }

    #[test]
    fn other_rows_put_the_codes_in_their_run() {
        let cut = CorridorCut { runs: vec![vec![(-10.0, 100.0), (0.0, 101.0), (10.0, 100.0)]], codes: vec![("E".into(), -4.0, 100.6), ("F".into(), 0.0, 101.0), ("X".into(), 30.0, 99.0)], ..Default::default() };
        let rows = other_rows("S", &cut, -5.0, 20.0);
        let got: Vec<(&str, f64)> = rows.iter().map(|r| (r.code.as_str(), r.offset)).collect();
        assert_eq!(got, [("-", -5.0), ("E", -4.0), ("F", 0.0), ("-", 10.0)]);
        assert!((rows[1].slope.unwrap() - 10.0).abs() < 1e-9);
        assert!(rows[3].slope.is_none());
    }

    /// Batch 12 (B15): Fit frames the corridor section plus 20 %, a tenth
    /// on each side, with at least half a metre of air.
    #[test]
    fn the_fit_frame_is_the_corridor_section_plus_twenty_percent() {
        // 10 m wide, 10 m high: a metre on every side.
        assert_eq!(corridor_frame([(-5.0, 100.0), (5.0, 100.0), (0.0, 110.0)]), Some((-6.0, 6.0, 99.0, 111.0)));
        // A level 30 m road has no height: half a metre above and below.
        assert_eq!(corridor_frame([(-15.0, 50.0), (15.0, 50.0)]), Some((-18.0, 18.0, 49.5, 50.5)));
        // One point, and nothing.
        assert_eq!(corridor_frame([(2.0, 7.0)]), Some((1.5, 2.5, 6.5, 7.5)));
        assert_eq!(corridor_frame([]), None);
        assert_eq!(corridor_frame([(f64::NAN, 1.0), (1.0, f64::INFINITY)]), None);
    }

    /// The fit closes in on the road whatever the cut line's widths are,
    /// leaves the widths as they are, and falls back to the cut line when
    /// no corridor section is shown here.
    #[test]
    fn fit_closes_in_on_the_road_whatever_the_widths() {
        let (_dir, p) = fixture("sections-fit-road");
        let mut a = app(p);
        let key = a.ensure_sections().unwrap();
        let w = a.widths.current;
        let (mut o0, mut o1, mut z0, mut z1) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
        {
            let c = a.cache[&key].corridors[0].as_ref().unwrap();
            for (_, x, y) in &c.placed.points {
                (o0, o1, z0, z1) = (o0.min(*x), o1.max(*x), z0.min(c.grade + y), z1.max(c.grade + y));
            }
        }
        assert!(o1 > o0, "the fixture's corridor has a width");
        // On open the frame is the whole cut line: both handles are on the
        // canvas, to be seen and dragged.
        assert!(!a.fit_road);
        assert_eq!(a.fit_bounds(&a.cache[&key], w), a.bounds(&a.cache[&key], w));
        {
            let rect = Rect::from_min_size(Pos2::new(0.0, 0.0), egui::vec2(1000.0, 600.0));
            let open = SectionView::fit(a.bounds(&a.cache[&key], w), rect, 1.0);
            for end in [End::Left, End::Right] {
                let h = handle_at(open, rect, 1.0, w, rect.bottom() - 26.0, end);
                assert!(rect.contains(h), "the {end:?} handle is on the canvas on open: {h:?}");
            }
        }
        // Fit closes in on the road, and asks for a new fit.
        a.touched = true;
        a.press_fit();
        assert!(a.fit_road && !a.touched && a.fitted.is_none());
        let frame = a.fit_bounds(&a.cache[&key], w);
        let (po, pz) = (((o1 - o0) * 0.1).max(0.5), ((z1 - z0) * 0.1).max(0.5));
        for (got, want) in [(frame.0, o0 - po), (frame.1, o1 + po), (frame.2, z0 - pz), (frame.3, z1 + pz)] {
            assert!((got - want).abs() < 1e-9, "{frame:?}");
        }
        // The cut line is wider than the road: the old frame (the whole
        // line) is wider than the fit's.
        let line = a.bounds(&a.cache[&key], w);
        assert!(line.1 - line.0 > frame.1 - frame.0, "{line:?} {frame:?}");
        // Wider widths do not move the frame, and Fit does not touch them.
        let wide = Widths { left: w.left + 60.0, right: w.right + 60.0 };
        assert_eq!(a.fit_bounds(&a.cache[&key], wide), frame);
        assert_eq!(a.widths.current, w);
        // What the view is fitted with: the road across the canvas.
        let rect = Rect::from_min_size(Pos2::new(0.0, 0.0), egui::vec2(1000.0, 600.0));
        let view = SectionView::fit(frame, rect, 1.0);
        let (l, r) = (view.to_screen(rect, 1.0, (o0, z0)).x, view.to_screen(rect, 1.0, (o1, z0)).x);
        assert!(l >= rect.left() && r <= rect.right(), "the road is inside the canvas: {l} {r}");
        let old = SectionView::fit(line, rect, 1.0);
        assert!(view.scale > old.scale, "the fit is closer than the cut line's: {} vs {}", view.scale, old.scale);
        // Fit again with the road still framed: back to the whole cut line.
        // After a zoom or pan it frames the road again instead.
        a.fitted = Some((key, rect.size()));
        a.press_fit();
        assert!(!a.fit_road && a.fitted.is_none());
        assert_eq!(a.fit_bounds(&a.cache[&key], w), line);
        a.press_fit();
        assert!(a.fit_road, "nothing was fitted since: Fit frames the road");
        a.fitted = Some((key, rect.size()));
        a.touched = true;
        a.press_fit();
        assert!(a.fit_road && !a.touched, "after a zoom or pan Fit frames the road again");
        // The corridor unticked: the cut line and what is shown along it.
        a.show_corridors.iter_mut().for_each(|shown| *shown = false);
        assert_eq!(a.fit_bounds(&a.cache[&key], w), a.bounds(&a.cache[&key], w));
    }

    /// An elevation tick in the axis title's row keeps its grid line and
    /// loses its label, so the title is never written over.
    #[test]
    fn an_elevation_label_keeps_out_of_the_axis_titles_row() {
        let (top, size) = (100.0, theme::font::TINY);
        // The title's row: from 4 under the top edge, one line high.
        assert!(!elevation_label_clear(top + 2.0, top, size));
        assert!(!elevation_label_clear(top + AXIS_TITLE_TOP + size, top, size));
        assert!(!elevation_label_clear(top + 22.0, top, size));
        // Clear once the label's top is under the title's bottom.
        assert!(elevation_label_clear(top + AXIS_TITLE_TOP + size + 2.0 + size / 2.0, top, size));
        assert!(elevation_label_clear(top + 200.0, top, size));
    }

    /// Hunt 5: the Close button and the window's own close closed the
    /// window with region and override edits unsaved, and they were gone.
    /// Both ask now: Cancel stays, Discard edits closes without writing,
    /// and Save opens the review, whose write closes the window.
    #[test]
    fn closing_with_unsaved_region_edits_asks_first() {
        use crate::hunt5_tests::{has, Headless};
        let (dir, p) = fixture2("sections-close-ask");
        let file = p.corridor_path("Drain Road");
        let before = std::fs::read(&file).unwrap();
        let mut a = app(p);
        let mut h = Headless::new();
        h.settle(&mut a, 3);
        // Nothing unsaved: the window's own close goes through.
        h.close(&mut a);
        assert!(a.close_now && !a.close_ask, "a clean window closes at once");
        a.close_now = false;

        a.go_to(200.0);
        a.split_at_cut();
        a.ranges.commit();
        assert!(a.any_dirty());
        // The title bar's X.
        h.close(&mut a);
        assert!(a.close_ask && !a.close_now && !h.closed, "the close is held and the ask is open");
        assert!(h.reads("Close the Section Viewer?") && h.reads("edits that are not saved"), "{:?}", h.texts);
        assert!(has("Close ask: Save") && has("Close ask: Discard edits") && has("Close ask: Cancel"));
        h.drive(&mut a, "press Close ask: Cancel").unwrap();
        assert!(!a.close_ask && !a.close_now && a.any_dirty(), "Cancel stays, edits kept");
        // The Close button asks the same.
        h.drive(&mut a, "press Close").unwrap();
        assert!(a.close_ask && !a.close_now);
        // Save: the review opens, and its Cancel leaves the window open.
        h.drive(&mut a, "press Close ask: Save").unwrap();
        assert!(a.review.is_some() && !a.close_ask && !a.close_now);
        h.drive(&mut a, "press Review: Cancel").unwrap();
        assert!(a.review.is_none() && !a.close_now && a.any_dirty(), "the review's Cancel keeps the window and the edits");
        assert_eq!(std::fs::read(&file).unwrap(), before, "nothing written so far");
        // Save again, and the review's Save: written, then closed.
        h.drive(&mut a, "press Close\npress Close ask: Save\npress Review: Save").unwrap();
        assert!(a.close_now && h.closed, "the write closes the window");
        assert_eq!(a.project.corridor_stored("Drain Road").unwrap().regions.len(), 2, "the split is in the file");
        let _ = dir;

        // Discard edits closes and writes nothing.
        let (dir, p) = fixture2("sections-close-discard");
        let file = p.corridor_path("Drain Road");
        let before = std::fs::read(&file).unwrap();
        let mut a = app(p);
        let mut h = Headless::new();
        a.go_to(200.0);
        a.split_at_cut();
        a.ranges.commit();
        h.settle(&mut a, 3);
        h.close(&mut a);
        h.drive(&mut a, "press Close ask: Discard edits").unwrap();
        assert!(a.close_now && h.closed);
        assert_eq!(std::fs::read(&file).unwrap(), before, "Discard edits writes nothing");
        assert!(civil_engine::history::saves(&a.project).is_empty());
        let _ = dir;
    }
}
