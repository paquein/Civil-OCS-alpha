// SPDX-License-Identifier: GPL-3.0-only
//! The profile pane: the open alignment's existing ground and design
//! profile, drawn against station and elevation with a vertical
//! exaggeration, its PVIs and vertical curves marked, and a PVI table
//! below. Station links go both ways: the pointer in the plan marks its
//! station in the profile, and a hover or click in the profile marks its
//! station in the plan. A selected plan element shows its station range in
//! the profile; a selected PVI row shows its station in the plan.
//!
//! A design profile opens an engine `ProfileEditSession`, the profile
//! counterpart of the plan's: grips on the PVIs and their curve ends drag a
//! live preview (committed as one undo step on release), the tools panel
//! adds and deletes PVIs and curves, the PVI table's cells take typed
//! stations, elevations, curve lengths and K values, and Undo and Redo walk
//! the session's stack. A refused edit changes nothing and says why. The
//! session's edits reach the project through the window's Save review (the
//! pane only asks for it) and stay in the window until then. A surface
//! (ground) profile stays view-only, and so does an alignment with no design
//! profile. With several design profiles it opens a Choice; switching the
//! shown one with unsaved edits asks Save first, Discard or Cancel.

use civil_engine::alignment::Alignment;
use civil_engine::format::format_station;
use civil_engine::profile::{Pvi, Source, VCurve};
use civil_engine::profile_edit_session::{Grip, GripInfo, GripValues, ProfileEditSession};
use civil_engine::project::Project;
use civil_engine::view::{self, AlignmentView, Layer, ProfileElementKind, ProfileLine, ProfilePviRow, ProfileView};
use civil_engine::Point;
use eframe::egui::{
    self, pos2, vec2, Align, Color32, FontId, Layout, Painter, Pos2, Rect, RichText, Shape, Stroke,
    Vec2,
};

use crate::camera::Camera;
use crate::control::{self, Kind};
use crate::labels_toggle;
use crate::profile_save_view;
use crate::theme;
use crate::ui_kit;

/// Which canvas the window shows: the plan alone, the profile alone, or
/// both, linked by station.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Plan,
    Profile,
    Both,
}

impl ViewMode {
    pub fn has_profile(self) -> bool {
        matches!(self, Self::Profile | Self::Both)
    }
}

/// Vertical exaggeration the profile opens with: 1 m of elevation is drawn
/// as this many metres of station. Civil 3D profile views typically start
/// at 10×.
pub const DEFAULT_EXAGGERATION: f64 = 10.0;
pub const MIN_EXAGGERATION: f64 = 1.0;
pub const MAX_EXAGGERATION: f64 = 100.0;
/// The vertical exaggerations the window chooses between on open and on
/// Fit (B11). A typed value may be anything in the range.
pub const EXAGGERATION_STEPS: [f64; 7] = [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0];
/// The share of the canvas height the chosen exaggeration aims the profile
/// at: tall enough to read the grades, with room for the PVI boxes.
pub const FIT_FILL: f64 = 0.6;

/// The exaggeration, of [`EXAGGERATION_STEPS`], that draws a profile
/// `station_span` metres long and `elevation_span` metres high nearest to
/// [`FIT_FILL`] of a canvas of `size`, once [`ProfilePane::fit`] has framed
/// it. Only steps that leave the stations their full width are taken: a
/// larger one would make the height decide the scale and squeeze the
/// profile sideways. A steep profile that does not fit even at 1× gets 1;
/// one with no length or no height (a single point, a level line) keeps
/// [`DEFAULT_EXAGGERATION`].
pub fn pick_exaggeration(station_span: f64, elevation_span: f64, size: egui::Vec2) -> f64 {
    if !(station_span.is_finite() && elevation_span.is_finite() && station_span > 0.0 && elevation_span > 0.0) {
        return DEFAULT_EXAGGERATION;
    }
    if size.x <= 0.0 || size.y <= 0.0 {
        return DEFAULT_EXAGGERATION;
    }
    // The room `Camera::fit_capped` leaves inside its margins.
    let avail_w = f64::from((size.x - 2.0 * FIT_MARGIN.min(size.x * 0.2)).max(1.0));
    let avail_h = f64::from((size.y - 2.0 * FIT_MARGIN.min(size.y * 0.2)).max(1.0));
    // Screen points the profile is high at 1x, with the stations at full width.
    let height_at_one = elevation_span * avail_w / station_span;
    let mut best: Option<(f64, f64)> = None;
    for step in EXAGGERATION_STEPS {
        let height = height_at_one * step;
        if height > avail_h {
            break;
        }
        // The steps are a geometric ladder, so nearness is a ratio.
        let miss = (height / f64::from(size.y) / FIT_FILL).ln().abs();
        if best.is_none_or(|(_, m)| miss < m) {
            best = Some((step, miss));
        }
    }
    best.map_or(EXAGGERATION_STEPS[0], |(step, _)| step)
}

/// World metres the fitted profile keeps clear of the canvas edge, for the
/// scale labels along the bottom and left.
const FIT_MARGIN: f32 = 46.0;
/// Screen points a click may miss a PVI marker by and still select it.
const PVI_TOLERANCE: f32 = 10.0;
/// Screen points a press may miss a grip by and still grab it.
const GRIP_TOLERANCE: f32 = 10.0;
/// Screen points a curve-length grip keeps clear of every PVI grip and of
/// the curve-length grips kept before it. Closer than this it is not drawn:
/// at a whole profile's fit its curve ends would bury the design line.
const CURVE_GRIP_GAP: f32 = 14.0;
/// Curve lengths the Add curve tool tries, longest first, so one fits
/// between the neighbouring curves on most PVIs; the table changes it after.
const ADD_CURVE_LENGTHS: [f64; 4] = [50.0, 25.0, 10.0, 5.0];
/// A PVI table row's height before the first frame measured one. It is the
/// tallest cell's height as the table draws it; the measured value takes
/// over from the next frame.
const DEFAULT_ROW_HEIGHT: f32 = 26.0;
/// The PVI table's columns, left to right.
const HEADINGS: [&str; 8] = ["#", "Station", "Elevation", "In %", "Out %", "Curve", "Length", "K"];
/// Least screen points between grid labels, so they don't overlap: a
/// station label is about 45 points wide, an elevation label one line high.
const MIN_STATION_LABEL_PX: f32 = 64.0;
const MIN_ELEVATION_LABEL_PX: f32 = 24.0;
/// Screen points the plan pointer may be from the alignment to link a
/// station into the profile.
pub const PLAN_LINK_TOLERANCE: f32 = 16.0;
/// The legend's distance from the pane's top and left edges.
const LEGEND_TOP: f32 = 10.0;
const LEGEND_LEFT: f32 = 12.0;
/// A stacked legend entry's line height, and the row's own height in the
/// compact form a short pane gets instead.
const LEGEND_ROW_HEIGHT: f32 = 18.0;
const COMPACT_LEGEND_HEIGHT: f32 = 22.0;
/// Below this pane height the stacked legend would cover the data it
/// explains, so it becomes one compact row; below the second it is hidden.
const STACKED_LEGEND_PANE_HEIGHT: f32 = 200.0;
const MIN_LEGEND_PANE_HEIGHT: f32 = 54.0;

/// The edited alignment as a station path: each element's plan stroke, its
/// displayed station range, and the distance along the stroke at each
/// vertex, so a plan point maps to a station and back. Stations are
/// displayed stations, like the profile's x axis.
#[derive(Debug, Clone, PartialEq)]
pub struct StationPath {
    pieces: Vec<StationPiece>,
}

#[derive(Debug, Clone, PartialEq)]
struct StationPiece {
    sta_start: f64,
    length: f64,
    points: Vec<Point>,
    /// Distance along the stroke from its first point, per point.
    along: Vec<f64>,
}

impl StationPath {
    /// Build from the view's edited-alignment strokes, matched to their
    /// element rows by index. An element without a stroke is left out.
    pub fn from_view(view: &AlignmentView) -> Self {
        let mut pieces = Vec::new();
        for layer in &view.layers {
            let Layer::EditedAlignment { elements } = layer else { continue };
            for stroke in elements {
                let Some(row) = view.elements.iter().find(|row| row.index == stroke.element) else { continue };
                if stroke.points.len() < 2 || !row.length.is_finite() || row.length <= 0.0 {
                    continue;
                }
                let along = cumulative_lengths(&stroke.points);
                pieces.push(StationPiece {
                    sta_start: row.sta_start,
                    length: row.length,
                    points: stroke.points.clone(),
                    along,
                });
            }
        }
        Self { pieces }
    }

    /// The station and off-alignment distance (metres) of the path point
    /// nearest `p`.
    pub fn nearest(&self, p: Point) -> Option<(f64, f64)> {
        let mut best: Option<(f64, f64)> = None; // (distance, station)
        for piece in &self.pieces {
            let total = piece.along.last().copied().unwrap_or(0.0);
            for i in 1..piece.points.len() {
                let (a, b) = (piece.points[i - 1], piece.points[i]);
                let (fraction, distance) = project_on_segment(p, a, b);
                let along = piece.along[i - 1] + (piece.along[i] - piece.along[i - 1]) * fraction;
                let station = if total > 0.0 {
                    piece.sta_start + piece.length * along / total
                } else {
                    piece.sta_start
                };
                if best.is_none_or(|(d, _)| distance < d) {
                    best = Some((distance, station));
                }
            }
        }
        best.map(|(distance, station)| (station, distance))
    }

    /// The plan point at a displayed `station`; `None` off the alignment.
    pub fn point_at(&self, station: f64) -> Option<Point> {
        for piece in &self.pieces {
            let end = piece.sta_start + piece.length;
            if station < piece.sta_start - 1e-9 || station > end + 1e-9 {
                continue;
            }
            let fraction = ((station - piece.sta_start) / piece.length).clamp(0.0, 1.0);
            let total = *piece.along.last()?;
            return Some(point_along(&piece.points, &piece.along, fraction * total));
        }
        None
    }
}

/// Distance along the polyline at each point.
fn cumulative_lengths(points: &[Point]) -> Vec<f64> {
    let mut along = Vec::with_capacity(points.len());
    along.push(0.0);
    for pair in points.windows(2) {
        along.push(along.last().copied().unwrap_or(0.0) + pair[0].distance(pair[1]));
    }
    along
}

/// Where `p` falls on the segment `a`–`b`: the fraction along it (clamped)
/// and the distance from `p` to it.
fn project_on_segment(p: Point, a: Point, b: Point) -> (f64, f64) {
    let (ab_n, ab_e) = (b.n - a.n, b.e - a.e);
    let len2 = ab_n * ab_n + ab_e * ab_e;
    if len2 <= f64::EPSILON {
        return (0.0, p.distance(a));
    }
    let fraction = (((p.n - a.n) * ab_n + (p.e - a.e) * ab_e) / len2).clamp(0.0, 1.0);
    let q = Point::new(a.n + ab_n * fraction, a.e + ab_e * fraction);
    (fraction, p.distance(q))
}

/// The point `along` metres from the first vertex, by linear interpolation.
fn point_along(points: &[Point], along: &[f64], target: f64) -> Point {
    let Some(total) = along.last().copied() else { return points[0] };
    if target <= 0.0 || total <= 0.0 {
        return points[0];
    }
    if target >= total {
        return points[points.len() - 1];
    }
    for i in 1..points.len() {
        if target <= along[i] {
            let span = along[i] - along[i - 1];
            let fraction = if span > 0.0 { (target - along[i - 1]) / span } else { 0.0 };
            return Point::new(
                points[i - 1].n + (points[i].n - points[i - 1].n) * fraction,
                points[i - 1].e + (points[i].e - points[i - 1].e) * fraction,
            );
        }
    }
    points[points.len() - 1]
}

/// A grid step (in `span`'s units) that keeps labels at least `min_px`
/// screen points apart when one world unit is `px_per_world` points. The
/// step follows the zoom: it shrinks as the view grows and widens as it
/// shrinks. A span too small for two labels still gets one label, with a
/// step that keeps the minimum spacing rather than a fraction of the span.
fn grid_step(span: f64, px_per_world: f64, min_px: f32) -> f64 {
    if !span.is_finite() || span <= 0.0 || !px_per_world.is_finite() || px_per_world <= 0.0 {
        return 1.0;
    }
    let total_px = span * px_per_world;
    let min_world = min_px as f64 / px_per_world;
    let mut intervals = (total_px / min_px as f64).floor().max(1.0);
    loop {
        let step = nice_step(span, intervals as usize);
        // `nice_step` can round a step down by up to 1.2; widen until the
        // labels really fit.
        if step >= min_world {
            return step;
        }
        if intervals > 1.0 {
            intervals -= 1.0;
        } else {
            // Wider than the span: one label, but never a crowded one.
            return nice_step_at_least(min_world);
        }
    }
}

/// The smallest round step (1, 2 or 5 × 10^k) that is at least `min`.
fn nice_step_at_least(min: f64) -> f64 {
    if !min.is_finite() || min <= 0.0 {
        return 1.0;
    }
    let magnitude = 10f64.powf(min.log10().floor());
    let normalized = min / magnitude;
    let step = if normalized <= 1.0 {
        1.0
    } else if normalized <= 2.0 {
        2.0
    } else if normalized <= 5.0 {
        5.0
    } else {
        10.0
    };
    step * magnitude
}

/// A round grid step (1, 2 or 5 × 10^k) that divides `span` into about
/// `target` intervals.
pub fn nice_step(span: f64, target: usize) -> f64 {
    if !span.is_finite() || span <= 0.0 {
        return 1.0;
    }
    let raw = span / target.max(1) as f64;
    let magnitude = 10f64.powf(raw.log10().floor());
    let normalized = raw / magnitude;
    let step = if normalized <= 1.5 {
        1.0
    } else if normalized <= 3.5 {
        2.0
    } else if normalized <= 7.5 {
        5.0
    } else {
        10.0
    };
    step * magnitude
}

/// The profile pane's data and view state.
/// A grip drag in progress on the profile canvas: the grip, where the
/// pointer is (`None` for a screenshot's synthetic preview, drawn at the
/// grip), the live values and the refusal if the pointer's position could
/// not be applied.
struct PaneDrag {
    grip: Grip,
    pointer: Option<Pos2>,
    values: Option<GripValues>,
    error: Option<String>,
}

/// The numbers the PVI table's cells edit, one row per PVI, in displayed
/// stations. Rebuilt from the session after every change, so a refused
/// edit's text goes back to what the profile holds.
#[derive(Debug, Clone, Copy, PartialEq)]
struct CellValues {
    station: f64,
    elevation: f64,
    /// The curve's length, and the length per percent of grade change; both
    /// only editable when `has_curve`.
    length: f64,
    k: f64,
    has_curve: bool,
}

pub struct ProfilePane {
    /// The alignment as it is stored.
    alignment: String,
    /// Its design (layout) profile names, sorted as the project stores them.
    designs: Vec<String>,
    /// The chosen design profile, once the Choice is answered.
    selected: Option<String>,
    /// Whether the several-designs Choice is still to be put. A Cancel
    /// stops asking; the table's combo can still pick one.
    ask_choice: bool,
    /// The design profile's view: design line, PVIs, elements and ground.
    view: Option<ProfileView>,
    /// The existing ground, drawn even when there is no design profile.
    ground: Option<ProfileLine>,
    /// Whether `ground` was re-sampled along the plan's unsaved edits
    /// ([`Self::follow_plan`]); the legend marks it unsaved.
    ground_revised: bool,
    /// The stored ground, kept while `ground` shows a re-sampled one.
    stored_ground: Option<ProfileLine>,
    /// Whether [`Self::show`] or [`Self::refresh`] read the stored ground
    /// from the project since the window last followed the plan. The window
    /// takes it ([`Self::take_ground_reread`]) and re-applies the plan's
    /// unsaved edits, so every caller needs no follow of its own.
    ground_reread: bool,
    /// Why there is no design line, or what the pane needs next.
    message: Option<String>,
    /// Vertical exaggeration: 1 m of elevation is drawn as this many metres.
    exaggeration: f64,
    /// Whether the user typed the exaggeration since the last Fit. A typed
    /// value stays (a resize or another profile keeps it) until Fit chooses
    /// again.
    exaggeration_typed: bool,
    camera: Camera,
    fitted: bool,
    fit_requested: bool,
    fit_size: egui::Vec2,
    /// Whether pan or zoom moved the camera since the last fit.
    camera_touched: bool,
    /// The station under the profile pointer, for the plan marker.
    hover: Option<f64>,
    /// The station under the plan pointer, for the profile marker.
    plan_hover: Option<f64>,
    /// The clicked station, drawn in both panes until another click.
    pinned: Option<f64>,
    /// The selected PVI row, linked to `pinned`.
    selected_pvi: Option<usize>,
    /// A PVI was picked on the canvas: scroll the table to its row.
    scroll_pvi: bool,
    /// The alignment as it builds, for internal and displayed stations.
    geometry: Option<Alignment>,
    /// The design profile's PVI editing session; `None` when what is shown
    /// is view-only (a surface profile, or no design profile).
    session: Option<ProfileEditSession>,
    /// The session's grips, in displayed stations.
    grips: Vec<GripInfo>,
    /// The grip drag in progress, if any.
    drag: Option<PaneDrag>,
    /// A press that grabbed a grip, until the button is released. Undo
    /// during the drag cancels the preview, but the held button must not
    /// start panning.
    grip_press: bool,
    /// The last refused edit or tool message, until a later edit succeeds
    /// or it is dismissed.
    error: Option<String>,
    /// The design profile the combo asked to switch to, held while the
    /// unsaved-edits ask is open.
    switch_to: Option<String>,
    /// Whether the plot draws its labels: the selected PVI's box, the grade
    /// labels and the vertical curves' L and K.
    show_labels: bool,
    /// The Add PVI tool is waiting for a click on the profile.
    adding: bool,
    /// The Add curve ask: a typed length or K, until Add or Cancel.
    curve_ask: Option<CurveAsk>,
    /// The strip along the top of the profile while a tool is armed; a
    /// refused Add PVI click turns it amber for two seconds.
    strip: crate::tool_strip::ToolStrip,
    /// The numbers the table's cells edit, one per PVI.
    cells: Vec<CellValues>,
    /// The height of one PVI table row as drawn, so a click between cells
    /// still counts for its row.
    row_height: f32,
    /// Where each PVI table column starts, relative to the table's left
    /// edge as the last frame drew it, so the headings above the scrolling
    /// rows line up with their cells.
    col_lefts: Vec<f32>,
    /// The profile's file as the pane last read or wrote it, so the Save
    /// review can tell whether something outside the window changed it.
    stored: Option<Vec<u8>>,
    /// The New design profile ask: the name being typed, and why it was
    /// refused. `None` when the ask is closed.
    new_design: Option<(String, Option<String>)>,
    /// The alignment has no design profile (read without error).
    no_design: bool,
    /// The Station checker tab's stations, kept per alignment.
    checker: crate::station_check::StationChecker,
    /// Which tab the PVI table's panel shows.
    checker_tab: bool,
}

/// What the pane's tools column asked the window to do. The window owns the
/// Save review and the Restore list, so the pane only reports the click.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ToolsAction {
    pub save: bool,
    pub restore: bool,
    /// The Rename profile… button.
    pub rename: bool,
    /// Delete profile… was pressed: the window confirms and removes it.
    pub delete: bool,
}

/// The second line of the canvas's start card when the alignment has no
/// ground profile either: where OCS makes one. civil_plugin's test
/// `the_editor_names_ribbon_places_as_the_ribbon_has_them` checks the path.
pub(crate) const NO_GROUND_LINE: &str = "No ground profile either. In OCS: Road Design › Profiles › New Profile › Ground Profile from Surface.";

impl ProfilePane {
    /// Open the pane for an alignment: its design profiles and existing
    /// ground. One design profile opens at once; several wait for the
    /// Choice; none leaves the ground (if any) and a message.
    pub fn open(project: &Project, alignment: &str) -> Self {
        let mut pane = Self {
            alignment: alignment.to_owned(),
            designs: Vec::new(),
            selected: None,
            ask_choice: false,
            view: None,
            ground: None,
            ground_revised: false,
            stored_ground: None,
            ground_reread: false,
            message: None,
            exaggeration: DEFAULT_EXAGGERATION,
            exaggeration_typed: false,
            camera: Camera { center: Point::new(0.0, 0.0), scale: 1.0 },
            fitted: false,
            fit_requested: false,
            fit_size: egui::Vec2::ZERO,
            camera_touched: false,
            hover: None,
            plan_hover: None,
            pinned: None,
            selected_pvi: None,
            scroll_pvi: false,
            geometry: None,
            session: None,
            grips: Vec::new(),
            drag: None,
            grip_press: false,
            error: None,
            switch_to: None,
            show_labels: true,
            adding: false,
            curve_ask: None,
            strip: crate::tool_strip::ToolStrip::default(),
            cells: Vec::new(),
            row_height: DEFAULT_ROW_HEIGHT,
            col_lefts: Vec::new(),
            stored: None,
            new_design: None,
            no_design: false,
            checker: crate::station_check::StationChecker::open(project, alignment),
            checker_tab: false,
        };

        match view::existing_ground(project, alignment) {
            Ok(ground) => pane.ground = ground,
            Err(error) => pane.message = Some(error),
        }
        match view::design_profiles(project, alignment) {
            Ok(designs) => {
                pane.designs = designs;
                match pane.designs.len() {
                    // The canvas says so once, with the button ([`Self::start_card`]).
                    0 => pane.no_design = true,
                    1 => {
                        let name = pane.designs[0].clone();
                        pane.choose(project, &name);
                    }
                    _ => {
                        pane.ask_choice = true;
                        pane.message = Some(format!(
                            "'{alignment}' has several design profiles. Choose the one to show."
                        ));
                    }
                }
            }
            Err(error) => pane.message = Some(error),
        }
        pane
    }

    /// Show the design profile `name`: build its view from the project and
    /// open an editing session for it. A profile with unsaved edits is
    /// asked about before it is replaced, so this is only called once that
    /// is answered (or when nothing is unsaved).
    pub fn choose(&mut self, project: &Project, name: &str) {
        self.show(project, name, true);
    }

    /// Re-read the shown design profile from the project after a save, a
    /// restore or a conflict Reload: a fresh session from the file, its undo
    /// stack empty, and the file as the new conflict baseline. The camera
    /// and the fit stay as they were.
    pub fn reload(&mut self, project: &Project) {
        let Some(name) = self.selected.clone() else { return };
        self.show(project, &name, false);
    }

    /// Show `name`: build its view from the project and open an editing
    /// session. `refit` clears the selection and fits the camera, as a
    /// fresh choice does; a reload keeps both.
    fn show(&mut self, project: &Project, name: &str, refit: bool) {
        self.session = None;
        self.grips.clear();
        self.cells.clear();
        self.drag = None;
        self.grip_press = false;
        self.adding = false;
        self.error = None;
        match ProfileView::build(project, &self.alignment, name) {
            Ok(built) => {
                if built.existing_ground.is_some() {
                    self.ground = built.existing_ground.clone();
                    // The ground just read from the project replaces any
                    // re-sample along unsaved plan edits; the window
                    // re-applies them on the next frame.
                    self.ground_revised = false;
                    self.stored_ground = None;
                    self.ground_reread = true;
                }
                self.geometry = project.alignment(&built.alignment).ok().and_then(|d| Alignment::new(&d).ok());
                self.stored = profile_save_view::stored_file(project, &self.alignment, &built.name);
                self.selected = Some(built.name.clone());
                self.message = None;
                self.session = self.open_session(project, &built);
                self.view = Some(built);
            }
            Err(error) => {
                self.selected = Some(name.to_owned());
                self.view = None;
                self.stored = None;
                self.message = Some(error);
            }
        }
        self.refresh_from_session();
        self.ask_choice = false;
        if refit {
            self.selected_pvi = None;
            self.pinned = None;
            self.fitted = false;
            self.camera_touched = false;
        }
    }

    /// The alignment's design profile names, as the project stores them.
    pub fn designs(&self) -> &[String] {
        &self.designs
    }

    /// The design profile the pane shows, once one is chosen; the window's
    /// Save review and Restore list name it.
    pub fn shown(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// Whether this profile's file no longer holds what the pane last read
    /// or wrote, so a Save would write over an outside change. Compared by
    /// content, not mtime.
    pub fn stored_file_changed(&self, project: &Project) -> bool {
        let Some(profile) = self.selected.as_deref() else { return false };
        profile_save_view::stored_file_changed(project, &self.alignment, profile, self.stored.as_deref())
    }

    /// Take the profile's file as it is now as the pane's baseline (the Save
    /// conflict's Overwrite), so the pending write goes ahead without
    /// warning again.
    pub fn accept_stored(&mut self, project: &Project) {
        if let Some(profile) = self.selected.clone() {
            self.stored = profile_save_view::stored_file(project, &self.alignment, &profile);
        }
    }

    /// Commit the preview [`Self::start_preview_drag`] started, as releasing
    /// the pointer would. The `--save-profile` screenshot path uses it so the
    /// Save review has a change to list.
    pub fn commit_preview_drag(&mut self) {
        self.finish_grip_drag();
    }

    /// The editing session for the design profile `view` shows, or `None`
    /// when it is view-only. A session that won't open leaves the reason in
    /// [`Self::message`].
    fn open_session(&mut self, project: &Project, view: &ProfileView) -> Option<ProfileEditSession> {
        if !view.can_edit {
            return None;
        }
        let profiles = project.profiles(&view.alignment);
        let names: Vec<&str> = profiles.iter().map(|pr| pr.name.as_str()).collect();
        let i = civil_engine::names::find_stored(&names, &view.name)?;
        match ProfileEditSession::open(&profiles[i]) {
            Ok(session) => Some(session),
            Err(error) => {
                self.message = Some(format!("'{}' cannot be edited: {error}", view.name));
                None
            }
        }
    }

    /// Re-read the pane after a save rewrote the project: the same design
    /// profile keeps showing, or the only one when the chosen one is gone.
    /// A new alignment name comes with it (a tangent rebuild saved as new).
    pub fn refresh(&mut self, project: &Project, alignment: &str) {
        self.alignment = alignment.to_owned();
        self.checker.retarget(project, alignment);
        match view::existing_ground(project, alignment) {
            Ok(ground) => {
                self.ground = ground;
                // The stored ground replaces any re-sample along unsaved
                // plan edits; the window re-applies them on the next frame.
                self.ground_revised = false;
                self.stored_ground = None;
                self.ground_reread = true;
            }
            Err(error) => {
                self.message = Some(error);
                self.ground = None;
            }
        }
        match view::design_profiles(project, alignment) {
            Ok(designs) => {
                self.designs = designs;
                let chosen = self
                    .selected
                    .clone()
                    .filter(|name| self.designs.iter().any(|d| d.eq_ignore_ascii_case(name)));
                if let Some(name) = chosen {
                    self.choose(project, &name);
                } else if self.designs.len() == 1 {
                    let name = self.designs[0].clone();
                    self.choose(project, &name);
                } else {
                    self.view = None;
                    self.selected = None;
                    self.reset_session();
                    self.ask_choice = self.designs.len() > 1;
                    if self.designs.is_empty() {
                        self.no_design = true;
                    } else {
                        self.message = Some(format!("'{alignment}' has several design profiles. Choose the one to show."));
                    }
                    self.fitted = false;
                }
            }
            Err(error) => {
                self.designs.clear();
                self.selected = None;
                self.view = None;
                self.reset_session();
                // Unreadable is not "none yet": no start card over the error.
                self.no_design = false;
                self.message = Some(error);
                self.fitted = false;
            }
        }
    }

    /// Re-read the existing ground after a save that wrote the alignment
    /// but not this profile (Both's plan row). The design session and its
    /// unsaved edits stay open; only the ground and the alignment's
    /// geometry are taken from the project again.
    pub fn refresh_ground(&mut self, project: &Project, alignment: &str) {
        self.alignment = alignment.to_owned();
        match view::existing_ground(project, alignment) {
            Ok(ground) => {
                self.ground = ground;
                self.ground_revised = false;
                self.stored_ground = None;
                self.ground_reread = true;
            }
            Err(error) => {
                self.message = Some(error);
                self.ground = None;
            }
        }
        self.geometry = project.alignment(alignment).ok().and_then(|d| Alignment::new(&d).ok());
    }

    /// Draw the existing ground sampled from its surface along `alignment`,
    /// the plan's current (possibly unsaved) geometry, so a plan edit shows
    /// in the profile before Save: the vertical can be redesigned from it.
    /// Nothing is written and the design profile is untouched. The first
    /// re-sample keeps the stored ground for [`Self::restore_ground`].
    /// Returns whether a ground was re-sampled (the alignment has none, the
    /// ground's surface is not in the project, or it can't be sampled).
    pub fn follow_plan(&mut self, project: &Project, alignment: &Alignment) -> bool {
        let Some(ground) = &self.ground else { return false };
        let ground_name = ground.name.clone();
        let Ok(data) = project.alignment(&self.alignment) else { return false };
        let stored_alignment = data.name.clone().unwrap_or_else(|| self.alignment.clone());
        let profiles = project.profiles(&stored_alignment);
        let Some(profile) = profiles.iter().find(|q| q.name.eq_ignore_ascii_case(&ground_name)) else {
            return false;
        };
        let Source::Surface { surface, offset } = &profile.source else { return false };
        let surfaces = project.surfaces();
        let Some(surface) = surfaces.iter().find(|s| s.name.eq_ignore_ascii_case(surface)) else {
            return false;
        };
        let Ok(runs) = civil_engine::surface::sample_alignment(alignment, &surface.tin, *offset) else {
            return false;
        };
        if !self.ground_revised {
            self.stored_ground = self.ground.clone();
            self.ground_revised = true;
        }
        let runs = runs
            .into_iter()
            .map(|run| run.into_iter().map(|(station, z)| (alignment.internal_to_station(station), z)).collect())
            .collect();
        self.ground = Some(ProfileLine { name: ground_name, runs });
        true
    }

    /// Put the stored ground back once the plan has no unsaved edits again
    /// (an undo, Redo back to the saved state, or Discard edits).
    pub fn restore_ground(&mut self) {
        if !self.ground_revised() {
            return;
        }
        self.ground = self.stored_ground.take();
        self.ground_revised = false;
    }

    /// Whether the ground drawn was re-sampled along the plan's unsaved
    /// edits, rather than read from the stored profile.
    pub fn ground_revised(&self) -> bool {
        self.ground_revised
    }

    /// Take the flag [`Self::show`] and [`Self::refresh`] raise when they
    /// re-read the stored ground: the window then follows the plan's
    /// unsaved edits again, on the next frame.
    pub fn take_ground_reread(&mut self) -> bool {
        std::mem::take(&mut self.ground_reread)
    }

    /// Drop the editing session and everything measured against it, leaving
    /// the pane as if nothing had been edited.
    fn reset_session(&mut self) {
        self.session = None;
        self.grips.clear();
        self.cells.clear();
        self.drag = None;
        self.grip_press = false;
        self.adding = false;
        self.error = None;
        self.switch_to = None;
        self.selected_pvi = None;
        self.pinned = None;
        self.stored = None;
    }

    /// Rebuild the drawn design line, the PVI rows, the grips and the table
    /// cells from the session's current PVIs, so every preview, edit and
    /// undo shows at once.
    fn refresh_from_session(&mut self) {
        let (data, grips) = match &self.session {
            Some(session) => (session.data(), session.grips()),
            None => {
                self.grips.clear();
                self.cells.clear();
                return;
            }
        };
        if let Some(geometry) = &self.geometry {
            let name = self.view.as_ref().map_or_else(|| self.alignment.clone(), |v| v.alignment.clone());
            match ProfileView::from_data(&data, &name, geometry, self.ground.clone()) {
                Ok(view) => self.view = Some(view),
                Err(message) => self.message = Some(message),
            }
            self.grips = grips
                .into_iter()
                .map(|info| GripInfo {
                    grip: info.grip,
                    station: geometry.internal_to_station(info.station),
                    elevation: info.elevation,
                })
                .collect();
        }
        self.cells = self.cells_from_view();
        if self.selected_pvi.is_some_and(|index| index >= data.pvis.len()) {
            self.selected_pvi = None;
            self.pinned = None;
        }
    }

    /// The table's editable numbers, one per PVI, in displayed stations.
    fn cells_from_view(&self) -> Vec<CellValues> {
        self.view
            .as_ref()
            .map(|view| {
                view.pvis
                    .iter()
                    .map(|row| {
                        let (length, k, has_curve) = match &row.pvi.curve {
                            Some(curve) => (curve.length, curve.k, true),
                            None => (0.0, 0.0, false),
                        };
                        CellValues { station: row.pvi.station, elevation: row.pvi.elevation, length, k, has_curve }
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The design profile's editing session, when one is open. The profile
    /// Save review (the next step) reads its data and changed PVIs.
    pub fn edit_session(&self) -> Option<&ProfileEditSession> {
        self.session.as_ref()
    }

    /// Whether the session's edits differ from the profile as opened.
    pub fn has_unsaved(&self) -> bool {
        self.edit_session().is_some_and(|session| !session.changed_pvis().is_empty())
    }

    /// Whether the session has an edit to undo or redo.
    pub fn can_undo(&self) -> bool {
        self.session.as_ref().is_some_and(|session| session.can_undo())
    }

    pub fn can_redo(&self) -> bool {
        self.session.as_ref().is_some_and(|session| session.can_redo())
    }

    /// Whether a design profile is shown, so Rename and Delete name one.
    pub fn has_design(&self) -> bool {
        self.selected.is_some()
    }

    /// Whether a grip drag is open; the action row waits for it to finish.
    pub fn drag_active(&self) -> bool {
        self.drag.is_some()
    }

    /// The PVI table's row count, for its title.
    pub fn pvi_count(&self) -> usize {
        self.view.as_ref().map_or(0, |view| view.pvis.len())
    }

    /// Whether a dialog belongs to the pane and the keyboard must wait:
    /// the several-designs Choice or the unsaved-edits ask.
    pub fn has_modal(&self) -> bool {
        self.has_choice() || self.switch_to.is_some()
    }

    /// The displayed station for an internal one.
    fn to_displayed(&self, station: f64) -> f64 {
        self.geometry.as_ref().map_or(station, |a| a.internal_to_station(station))
    }

    /// The internal station for a displayed one; `None` without the
    /// alignment's geometry.
    fn to_internal(&self, station: f64) -> Option<f64> {
        self.geometry.as_ref().map(|a| a.station_to_internal(station))
    }

    /// The session's PVIs as they are now (none without a session).
    fn pvis_now(&self) -> Vec<civil_engine::profile::Pvi> {
        self.session.as_ref().map(|s| s.pvis().to_vec()).unwrap_or_default()
    }

    /// After an Undo or Redo: the selected PVI stays selected while it is
    /// still there, followed to its new place when a PVI was added or
    /// removed before it ([`crate::ui_kit::same_item`], hunt 5 answer 3c);
    /// one that is gone leaves nothing selected.
    fn keep_pvi_selection(&mut self, before: &[civil_engine::profile::Pvi]) {
        let kept = crate::ui_kit::same_item(before, &self.pvis_now(), self.selected_pvi, |a, b| a.station == b.station && a.elevation == b.elevation);
        if kept != self.selected_pvi {
            self.selected_pvi = kept;
            self.pinned = None;
        }
    }

    /// Undo the session's last edit, or cancel an open grip preview.
    pub fn undo(&mut self) {
        if self.drag.take().is_some() {
            if let Some(session) = &mut self.session {
                session.cancel_drag();
            }
            self.refresh_from_session();
            return;
        }
        let before = self.pvis_now();
        if let Some(session) = &mut self.session {
            if session.undo() {
                self.error = None;
            }
        }
        self.keep_pvi_selection(&before);
        self.refresh_from_session();
    }

    /// Redo the last undone edit, or cancel an open grip preview.
    pub fn redo(&mut self) {
        if self.drag.take().is_some() {
            if let Some(session) = &mut self.session {
                session.cancel_drag();
            }
            self.refresh_from_session();
            return;
        }
        let before = self.pvis_now();
        if let Some(session) = &mut self.session {
            if session.redo() {
                self.error = None;
            }
        }
        self.keep_pvi_selection(&before);
        self.refresh_from_session();
    }

    /// Run `edit` on the session; a refusal changes nothing, is shown in the
    /// tools panel and returns false.
    fn apply_edit(&mut self, edit: impl FnOnce(&mut ProfileEditSession) -> Result<(), String>) -> bool {
        let result = match &mut self.session {
            Some(session) => edit(session),
            None => Err("This profile opens view-only".to_owned()),
        };
        match result {
            Ok(()) => {
                self.error = None;
                self.refresh_from_session();
                true
            }
            Err(message) => {
                self.error = Some(message);
                self.refresh_from_session();
                false
            }
        }
    }

    /// Insert a PVI at a displayed `station` and `elevation`, selecting it.
    /// A station past either profile end but on the alignment adds a new
    /// first or last PVI and extends the profile; a station off the
    /// alignment, within 1 mm of a PVI, or too close to a curve changes
    /// nothing and says why.
    pub fn insert_pvi(&mut self, station: f64, elevation: f64) -> bool {
        let Some(internal) = self.to_internal(station) else {
            self.error = Some("The profile's alignment is not available, so its stations can't be read.".into());
            return false;
        };
        // The alignment's ends are the limit, not the profile's: a click on
        // terrain past the profile's end extends the profile.
        if let Some(a) = &self.geometry {
            let (s0, s1) = (a.internal_start(), a.internal_start() + a.length);
            if internal < s0 - 1e-6 || internal > s1 + 1e-6 {
                self.error = Some(format!(
                    "Station {} is off the alignment ({} to {}).",
                    format_station(station, 2),
                    format_station(a.internal_to_station(s0), 2),
                    format_station(a.internal_to_station(s1), 2)
                ));
                return false;
            }
        }
        let mut inserted = None;
        let applied = self.apply_edit(|session| session.insert(internal, elevation).map(|index| inserted = Some(index)));
        if let (true, Some(index)) = (applied, inserted) {
            self.selected_pvi = Some(index);
            self.pinned = Some(station);
            self.scroll_pvi = true;
        }
        applied
    }

    /// The PVI the tools and the Delete key act on, if one is selected.
    pub fn selected_pvi_index(&self) -> Option<usize> {
        self.selected_pvi
    }

    /// Delete the selected PVI. The profile keeps at least two.
    pub fn delete_selected_pvi(&mut self) -> bool {
        let Some(index) = self.selected_pvi else {
            self.error = Some("Select a PVI to delete".into());
            return false;
        };
        let applied = self.apply_edit(|session| session.delete(index));
        if applied {
            self.selected_pvi = None;
            self.pinned = None;
        }
        applied
    }

    /// Add a vertical curve (a parabola) at the selected PVI, the longest of
    /// [`ADD_CURVE_LENGTHS`] that fits between the neighbouring curves. The
    /// table then takes any other length or K.
    pub fn add_curve(&mut self) -> bool {
        let Some(index) = self.selected_pvi else {
            self.error = Some("Select a PVI to give a curve".into());
            return false;
        };
        let mut last: Result<(), String> = Err("No curve length fits between the neighbouring curves".to_owned());
        for &length in &ADD_CURVE_LENGTHS {
            let result = match &mut self.session {
                Some(session) => session.set_curve(index, Some(VCurve::Parabola { length: Some(length), k: None })),
                None => Err("This profile opens view-only".to_owned()),
            };
            match result {
                Ok(()) => {
                    self.error = None;
                    self.refresh_from_session();
                    return true;
                }
                Err(message) => last = Err(message),
            }
        }
        self.error = last.err();
        self.refresh_from_session();
        false
    }

    /// Remove the selected PVI's curve.
    pub fn remove_curve(&mut self) -> bool {
        let Some(index) = self.selected_pvi else {
            self.error = Some("Select a PVI whose curve goes".into());
            return false;
        };
        self.apply_edit(|session| session.set_curve(index, None))
    }

    /// Add a parabola at the selected PVI with a typed `length`, instead of
    /// the fitting default [`Self::add_curve`] uses. A value the profile
    /// refuses (it doesn't fit between the neighbouring curves) changes
    /// nothing and says why.
    pub fn add_curve_with_length(&mut self, length: f64) -> bool {
        self.add_curve_value(CurveValue::Length(length))
    }

    /// Add a parabola at the selected PVI with a typed `k` (length per
    /// percent of grade change), as [`Self::add_curve_with_length`] does.
    pub fn add_curve_with_k(&mut self, k: f64) -> bool {
        self.add_curve_value(CurveValue::K(k))
    }

    fn add_curve_value(&mut self, value: CurveValue) -> bool {
        let Some(index) = self.selected_pvi else {
            self.error = Some("Select a PVI to give a curve".into());
            return false;
        };
        let (length, k) = match value {
            CurveValue::Length(length) if length.is_finite() && length > 0.0 => (Some(length), None),
            CurveValue::K(k) if k.is_finite() && k > 0.0 => (None, Some(k)),
            _ => {
                self.error = Some("A curve length or K must be a number above 0".into());
                return false;
            }
        };
        let Some(session) = &mut self.session else {
            self.error = Some("This profile opens view-only".into());
            return false;
        };
        if index == 0 || index + 1 == session.pvis().len() {
            self.error = Some(format!("PVI {} is an end of the profile: it can't have a curve", index + 1));
            return false;
        }
        if session.pvis().get(index).is_some_and(|pvi| pvi.curve.is_some()) {
            self.error = Some(format!("PVI {} already has a curve; remove it first", index + 1));
            return false;
        }
        match session.set_curve(index, Some(VCurve::Parabola { length, k })) {
            Ok(()) => {
                self.error = None;
                self.refresh_from_session();
                true
            }
            Err(message) => {
                self.error = Some(message);
                self.refresh_from_session();
                false
            }
        }
    }

    /// Move PVI `index` to a displayed `station`, keeping its elevation.
    pub fn set_station(&mut self, index: usize, station: f64) -> bool {
        let Some(internal) = self.to_internal(station) else {
            self.error = Some("The profile's alignment is not available, so its stations can't be read.".into());
            return false;
        };
        let elevation = self.session.as_ref().and_then(|s| s.pvis().get(index)).map(|p| p.elevation);
        let Some(elevation) = elevation else {
            self.error = Some(format!("The profile has no PVI {}", index + 1));
            return false;
        };
        self.apply_edit(|session| session.move_pvi(index, internal, elevation))
    }

    /// Move PVI `index` to a new `elevation`, keeping its station.
    pub fn set_elevation(&mut self, index: usize, elevation: f64) -> bool {
        let station = self.session.as_ref().and_then(|s| s.pvis().get(index)).map(|p| p.station);
        let Some(station) = station else {
            self.error = Some(format!("The profile has no PVI {}", index + 1));
            return false;
        };
        self.apply_edit(|session| session.move_pvi(index, station, elevation))
    }

    /// Set the length of the curve at PVI `index`, keeping its kind: a
    /// parabola stores the length, a circular curve the length, and an
    /// unsymmetric curve scales both of its lengths to the new total.
    pub fn set_curve_length(&mut self, index: usize, length: f64) -> bool {
        self.set_curve_value(index, CurveValue::Length(length))
    }

    /// Set K (length per percent of grade change) for the curve at PVI
    /// `index`, in the same way [`Self::set_curve_length`] sets its length.
    pub fn set_curve_k(&mut self, index: usize, k: f64) -> bool {
        self.set_curve_value(index, CurveValue::K(k))
    }

    fn set_curve_value(&mut self, index: usize, value: CurveValue) -> bool {
        let Some(session) = &self.session else {
            self.error = Some("This profile opens view-only".into());
            return false;
        };
        let Some(pvi) = session.pvis().get(index).copied() else {
            self.error = Some(format!("The profile has no PVI {}", index + 1));
            return false;
        };
        let Some(curve) = pvi.curve else {
            self.error = Some(format!("PVI {} has no curve; add one first", index + 1));
            return false;
        };
        if index == 0 || index + 1 == session.pvis().len() {
            self.error = Some(format!("PVI {} is an end of the profile: it can't have a curve", index + 1));
            return false;
        }
        let (g1, g2) = grades(session.pvis(), index);
        match curve_with_value(curve, value, g1, g2) {
            Ok(curve) => self.apply_edit(|session| session.set_curve(index, Some(curve))),
            Err(message) => {
                self.error = Some(message);
                self.refresh_from_session();
                false
            }
        }
    }

    /// The selected PVI's curve state, for enabling the curve tools:
    /// `None` without a selected PVI.
    fn selected_curve(&self) -> Option<(bool, bool)> {
        let index = self.selected_pvi?;
        let session = self.session.as_ref()?;
        let pvi = session.pvis().get(index)?;
        Some((pvi.curve.is_some(), index == 0 || index + 1 == session.pvis().len()))
    }

    /// Grab the grip nearest `origin`, if it is within [`GRIP_TOLERANCE`].
    fn start_grip_drag(&mut self, rect: Rect, origin: Pos2) -> bool {
        let Some(grip) = self.grip_hit_test(rect, origin) else { return false };
        self.drag = Some(PaneDrag { grip, pointer: Some(origin), values: None, error: None });
        self.grip_press = true;
        self.error = None;
        true
    }

    /// The grips the canvas draws, with their screen positions: every PVI
    /// grip and the curve-length grips the crowding rule leaves room for.
    /// The grip being dragged is always drawn, so a drag that passes a
    /// neighbour doesn't lose sight of its handle.
    fn drawn_grips(&self, rect: Rect) -> Vec<(GripInfo, Pos2)> {
        let placed: Vec<(Grip, Pos2)> = self
            .grips
            .iter()
            .map(|info| (info.grip, self.screen(rect, info.station, info.elevation)))
            .collect();
        let active = self.drag.as_ref().map(|drag| drag.grip);
        let kept = uncrowded_grips(&placed, active);
        self.grips
            .iter()
            .filter_map(|info| kept.iter().find(|(grip, _)| *grip == info.grip).map(|&(_, at)| (*info, at)))
            .collect()
    }

    /// The nearest drawn grip within [`GRIP_TOLERANCE`]. It uses the same
    /// list as the painting, so a grip that is left out can't be grabbed.
    fn grip_hit_test(&self, rect: Rect, pointer: Pos2) -> Option<Grip> {
        let mut best: Option<(Grip, f32)> = None;
        for (info, at) in self.drawn_grips(rect) {
            let distance = (pointer - at).length_sq();
            if distance <= GRIP_TOLERANCE * GRIP_TOLERANCE && best.is_none_or(|(_, d)| distance < d) {
                best = Some((info.grip, distance));
            }
        }
        best.map(|(grip, _)| grip)
    }

    /// Preview the grabbed grip under the pointer.
    fn update_grip_drag(&mut self, rect: Rect, pointer: Pos2) {
        let Some(drag) = &self.drag else { return };
        let grip = drag.grip;
        let world = self.camera.screen_to_world(pointer, rect);
        let elevation = world.n / self.exaggeration;
        let station = self.to_internal(world.e);
        let result = match (station, &mut self.session) {
            (Some(station), Some(session)) => Some(session.drag(grip, (station, elevation))),
            (None, _) => Some(Err("The profile's alignment is not available, so its stations can't be read.".into())),
            (_, None) => None,
        };
        if let Some(drag) = &mut self.drag {
            drag.pointer = Some(pointer);
            match result {
                Some(Ok(values)) => {
                    drag.values = Some(values);
                    drag.error = None;
                }
                Some(Err(error)) => {
                    drag.values = None;
                    drag.error = Some(error);
                }
                None => {}
            }
        }
        self.refresh_from_session();
    }

    /// Commit the open grip preview as one undo step.
    fn finish_grip_drag(&mut self) {
        self.grip_press = false;
        if self.drag.take().is_some() {
            if let Some(session) = &mut self.session {
                session.commit_drag();
            }
            self.refresh_from_session();
        }
    }

    /// Abandon the open grip preview, restoring the profile it started from.
    /// The held button still counts as a grip press until it is released,
    /// so cancelling the preview can't turn into a pan.
    fn cancel_grip_drag(&mut self) {
        if self.drag.take().is_some() {
            if let Some(session) = &mut self.session {
                session.cancel_drag();
            }
            self.refresh_from_session();
        }
    }

    /// Start a PVI grip preview without a pointer, for a screenshot: PVI
    /// `index` (0-based) is dragged 2 m along and 0.4 m up.
    pub fn start_preview_drag(&mut self, index: usize) -> bool {
        let Some(pvi) = self.session.as_ref().and_then(|s| s.pvis().get(index)).copied() else {
            return false;
        };
        let grip = Grip::Pvi { index };
        let result = self.session.as_mut().map(|s| s.drag(grip, (pvi.station + 2.0, pvi.elevation + 0.4)));
        let Some(Ok(values)) = result else { return false };
        self.drag = Some(PaneDrag { grip, pointer: None, values: Some(values), error: None });
        self.selected_pvi = Some(index);
        self.refresh_from_session();
        true
    }

    /// The design view, once one is shown. Only the window's tests read it;
    /// the window itself draws through the canvas methods.
    #[cfg(test)]
    pub fn view(&self) -> Option<&ProfileView> {
        self.view.as_ref()
    }

    /// Whether a design profile is shown. A reload of a file that cannot be
    /// read leaves none; [`Self::message`] says why.
    pub fn shown_view(&self) -> bool {
        self.view.is_some()
    }

    /// The pane's status message, such as why a profile cannot be read.
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// The ground line, for the window's tests.
    #[cfg(test)]
    pub fn ground(&self) -> Option<&ProfileLine> {
        self.ground.as_ref()
    }

    /// Ask the canvas to frame its content on the next frame.
    pub fn request_fit(&mut self) {
        self.fit_requested = true;
    }

    /// Set the station under the plan pointer, for the profile's marker.
    pub fn set_hover(&mut self, station: Option<f64>) {
        self.hover = station;
    }

    /// Whether the several-designs Choice is still waiting to be answered.
    pub fn has_choice(&self) -> bool {
        self.ask_choice && self.designs.len() > 1 && self.selected.is_none()
    }

    /// The station the plan should mark: the pinned one, else the profile
    /// hover. The bool is whether it is pinned (bright rather than dim).
    pub fn plan_marker(&self) -> Option<(f64, bool)> {
        self.pinned.or(self.hover).map(|station| (station, self.pinned.is_some()))
    }

    /// The station under the plan pointer, for the profile's marker.
    pub fn set_plan_hover(&mut self, station: Option<f64>) {
        self.plan_hover = station;
    }

    /// Where a profile point goes in the camera's world: elevation is
    /// raised to its drawn height by the vertical exaggeration.
    pub fn profile_point(&self, station: f64, elevation: f64) -> Point {
        Point::new(elevation * self.exaggeration, station)
    }

    fn screen(&self, rect: Rect, station: f64, elevation: f64) -> Pos2 {
        self.camera.world_to_screen(self.profile_point(station, elevation), rect)
    }

    /// The world bounds of the ground and design lines.
    pub fn bounds(&self) -> Option<(Point, Point)> {
        let mut min = Point::new(f64::INFINITY, f64::INFINITY);
        let mut max = Point::new(f64::NEG_INFINITY, f64::NEG_INFINITY);
        let mut any = false;
        let mut add = |&(station, elevation): &(f64, f64)| {
            if station.is_finite() && elevation.is_finite() {
                let p = self.profile_point(station, elevation);
                min.n = min.n.min(p.n);
                min.e = min.e.min(p.e);
                max.n = max.n.max(p.n);
                max.e = max.e.max(p.e);
                any = true;
            }
        };
        if let Some(ground) = &self.ground {
            ground.runs.iter().flatten().for_each(&mut add);
        }
        if let Some(view) = &self.view {
            view.design.runs.iter().flatten().for_each(&mut add);
        }
        any.then_some((min, max))
    }

    /// Frame the ground and design lines in `rect`.
    pub fn fit(&mut self, rect: Rect) {
        self.camera = Camera::fit_capped(self.bounds(), rect, FIT_MARGIN);
        self.fitted = true;
        self.fit_size = rect.size();
        self.camera_touched = false;
    }

    /// The Fit button and key, and the first frame of a profile: choose the
    /// exaggeration that fills about [`FIT_FILL`] of `rect`
    /// ([`pick_exaggeration`]), then frame the lines. It drops a typed
    /// exaggeration.
    pub fn fit_choosing(&mut self, rect: Rect) {
        self.exaggeration_typed = false;
        self.choose_exaggeration(rect);
        self.fit(rect);
    }

    /// Set the exaggeration [`pick_exaggeration`] gives the shown lines in
    /// `rect`. With nothing drawn it stays as it is.
    fn choose_exaggeration(&mut self, rect: Rect) {
        if let Some((min, max)) = self.bounds() {
            // `bounds` are drawn heights: divide the exaggeration out.
            let elevations = (max.n - min.n) / self.exaggeration;
            self.exaggeration = pick_exaggeration(max.e - min.e, elevations, rect.size());
        }
    }

    /// The vertical exaggeration in use, for the tests.
    #[cfg(test)]
    pub fn exaggeration(&self) -> f64 {
        self.exaggeration
    }

    /// The displayed station under a screen x position.
    pub fn station_at_x(&self, x: f32, rect: Rect) -> f64 {
        self.camera.screen_to_world(pos2(x, rect.center().y), rect).e
    }

    /// The nearest PVI marker within [`PVI_TOLERANCE`] screen points.
    fn pvi_at(&self, pointer: Pos2, rect: Rect) -> Option<usize> {
        let view = self.view.as_ref()?;
        let mut best: Option<(usize, f32)> = None;
        for row in &view.pvis {
            let at = self.screen(rect, row.pvi.station, row.pvi.elevation);
            let distance = (pointer - at).length_sq();
            if distance <= PVI_TOLERANCE * PVI_TOLERANCE && best.is_none_or(|(_, d)| distance < d) {
                best = Some((row.index, distance));
            }
        }
        best.map(|(index, _)| index)
    }

    /// Select a PVI row and pin its station.
    fn select_pvi(&mut self, index: usize, scroll: bool) {
        let Some(view) = &self.view else { return };
        let Some(row) = view.pvis.iter().find(|row| row.index == index) else { return };
        self.selected_pvi = Some(index);
        self.pinned = Some(row.pvi.station);
        self.scroll_pvi = scroll;
    }

    /// The several-designs Choice. Only its buttons decide; Cancel stops
    /// asking and leaves the ground drawn.
    pub fn choice_window(&mut self, ctx: &egui::Context, project: &Project) {
        if !self.has_choice() {
            return;
        }
        let mut pick = None;
        let mut dismiss = false;
        egui::Modal::new(egui::Id::new("profile-choice")).show(ctx, |ui| {
            ui.set_min_width(460.0);
            ui.set_max_width(640.0);
            ui.label(ui_kit::dialog_title(format!("Profile for '{}'", self.alignment)));
            ui.label(
                RichText::new(
                    "This alignment has several design profiles. Choose the one the profile pane shows; the existing ground is drawn under it.",
                )
                .size(theme::font::SMALL)
                .color(theme::TEXT_DIM),
            );
            ui.add_space(theme::space::MD);
            egui::ScrollArea::vertical().max_height(320.0).auto_shrink([false, true]).show(ui, |ui| {
                for name in &self.designs {
                    if ui
                        .add(egui::Button::new(name).min_size(vec2(ui.available_width(), 0.0)))
                        .clicked()
                    {
                        pick = Some(name.clone());
                    }
                }
            });
            ui.add_space(theme::space::SM);
            if ui.button("Cancel").clicked() {
                dismiss = true;
            }
        });
        if let Some(name) = pick {
            self.choose(project, &name);
        } else if dismiss {
            self.ask_choice = false;
        }
    }

    /// The PVI table under `title`; In Both it shares the bottom panel with
    /// the horizontal alignment's table.
    pub fn table(&mut self, ui: &mut egui::Ui, title: &str) {
        ui.horizontal(|ui| {
            ui.label(ui_kit::heading(title));
            if let Some(view) = &self.view {
                ui.label(RichText::new(&view.name).size(theme::font::SMALL).color(theme::TEXT_DIM));
            }
        });

        let rows: Vec<RowSummary> = self
            .view
            .as_ref()
            .map(|view| view.pvis.iter().map(RowSummary::of).collect())
            .unwrap_or_default();
        control::table("PVI table", &HEADINGS, || {
            rows.iter()
                .map(|row| {
                    vec![
                        (row.index + 1).to_string(),
                        format!("{:.2}", row.station),
                        format!("{:.3}", row.elevation),
                        grade_text(row.grade_in),
                        grade_text(row.grade_out),
                        row.kind.clone().unwrap_or_else(|| "-".to_owned()),
                        if row.kind.is_some() { format!("{:.2}", row.length) } else { "-".to_owned() },
                        if row.kind.is_none() {
                            "-".to_owned()
                        } else if row.k.is_finite() {
                            format!("{:.2}", row.k)
                        } else {
                            "∞".to_owned()
                        },
                    ]
                })
                .collect()
        });
        if rows.is_empty() && self.message.is_none() && self.no_design() {
            // The canvas says why and has the button; the table is just empty.
            ui.label(RichText::new("No PVIs yet.").size(theme::font::SMALL).color(theme::TEXT_DIM));
            return;
        }
        if rows.is_empty() {
            let message = self
                .message
                .clone()
                .unwrap_or_else(|| "This alignment has no design profile, so it has no PVI table.".to_owned());
            theme::notice_frame()
                .show(ui, |ui| {
                    ui.label(RichText::new(message).size(theme::font::SMALL).color(theme::WARNING));
                });
            return;
        }

        // The cells edit these numbers; an edit is applied once the widget
        // is done with it (a drag released, or typed text accepted), so a
        // drag makes one undo step rather than one per frame.
        let editable = self.session.is_some();
        let selected = self.selected_pvi;
        let scrolling = self.scroll_pvi;
        let row_height = self.row_height;
        // The headings strip is reserved above the rows; the headings
        // themselves are painted once the body has scrolled, so they can
        // follow its horizontal offset. A narrow window keeps the last
        // columns (K among them) reachable by scrolling sideways, and the
        // headings go with them instead of naming the wrong columns.
        let strip = ui.allocate_response(vec2(ui.available_width(), row_height), egui::Sense::hover());
        let cells = &mut self.cells;
        let mut clicked = None;
        let mut edits = Vec::new();
        let mut first_lefts: Option<Vec<f32>> = None;
        let mut tallest = 0.0_f32;
        let scroll = egui::ScrollArea::both().id_salt("pvi-table").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            egui::Grid::new("pvi-grid").num_columns(8).spacing(vec2(10.0, 2.0)).show(ui, |ui| {
                for (row, cell) in rows.iter().zip(cells.iter_mut()) {
                    // A click anywhere in the row selects its PVI. The
                    // background is registered before the cells, so a cell's
                    // own widget still takes its click first; this catches
                    // the plain values, the gaps and the room to the right.
                    let row_rect = egui::Rect::from_min_size(
                        ui.cursor().min,
                        vec2((ui.max_rect().right() - ui.cursor().min.x).max(0.0), row_height),
                    );
                    let row_response = ui
                        .interact(row_rect, ui.id().with(("pvi-row", row.index)), egui::Sense::click());
                    if row_response.clicked() {
                        clicked = Some(row.index);
                    }
                    let table_left = row_rect.left();
                    let mut lefts = Vec::with_capacity(HEADINGS.len());
                    let mut note = |response: &egui::Response| {
                        lefts.push(response.rect.left() - table_left);
                        tallest = tallest.max(response.rect.height());
                    };
                    let is_selected = selected == Some(row.index);
                    let response = ui.add(egui::Button::selectable(
                        is_selected,
                        RichText::new(format!("{:>3}", row.index + 1)).monospace(),
                    ));
                    note(&response);
                    if response.clicked() {
                        clicked = Some(row.index);
                    }
                    if is_selected && scrolling {
                        response.scroll_to_me(Some(Align::Center));
                    }

                    let response = ui.add_enabled(editable, station_value(&mut cell.station));
                    note(&response);
                    if response.clicked() {
                        clicked = Some(row.index);
                    }
                    if editable && committed(&response, cell.station, row.station, 2) {
                        edits.push(TableEdit::Station(row.index, cell.station));
                    }
                    let response = ui.add_enabled(editable, elevation_value(&mut cell.elevation));
                    note(&response);
                    if response.clicked() {
                        clicked = Some(row.index);
                    }
                    if editable && committed(&response, cell.elevation, row.elevation, 3) {
                        edits.push(TableEdit::Elevation(row.index, cell.elevation));
                    }
                    let response = ui.label(mono(&grade_text(row.grade_in)));
                    note(&response);
                    if response.clicked() {
                        clicked = Some(row.index);
                    }
                    let response = ui.label(mono(&grade_text(row.grade_out)));
                    note(&response);
                    if response.clicked() {
                        clicked = Some(row.index);
                    }
                    let response = ui.label(RichText::new(row.kind.as_deref().unwrap_or("-")).size(theme::font::SMALL).monospace());
                    note(&response);
                    if response.clicked() {
                        clicked = Some(row.index);
                    }
                    if cell.has_curve {
                        let response = ui.add_enabled(editable, length_value(&mut cell.length));
                        note(&response);
                        if response.clicked() {
                            clicked = Some(row.index);
                        }
                        if editable && committed(&response, cell.length, row.length, 2) {
                            edits.push(TableEdit::Length(row.index, cell.length));
                        }
                        if cell.k.is_finite() {
                            let response = ui.add_enabled(editable, k_value(&mut cell.k));
                            note(&response);
                            if response.clicked() {
                                clicked = Some(row.index);
                            }
                            if editable && committed(&response, cell.k, row.k, 2) {
                                edits.push(TableEdit::K(row.index, cell.k));
                            }
                        } else {
                            let response = ui.label(mono("∞"));
                            note(&response);
                            if response.clicked() {
                                clicked = Some(row.index);
                            }
                        }
                    } else {
                        let response = ui.label(mono("-"));
                        note(&response);
                        if response.clicked() {
                            clicked = Some(row.index);
                        }
                        let response = ui.label(mono("-"));
                        note(&response);
                        if response.clicked() {
                            clicked = Some(row.index);
                        }
                    }
                    if first_lefts.is_none() {
                        first_lefts = Some(lefts);
                    }
                    ui.end_row();
                }
            });
        });
        self.scroll_pvi = false;
        if let Some(lefts) = first_lefts {
            // The first row's cells start at each column's left, relative to
            // the table; the body's Grid keeps every row in a column there.
            self.col_lefts = lefts;
        }
        // The first frame has no column positions yet and draws no headings;
        // the table settles on the next frame either way.
        if self.col_lefts.len() == HEADINGS.len() {
            let painter = ui.painter().with_clip_rect(strip.rect);
            let offset = scroll.state.offset.x;
            for (heading, left) in HEADINGS.iter().zip(self.col_lefts.iter()) {
                painter.text(
                    pos2(strip.rect.left() + left - offset, strip.rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    *heading,
                    FontId::monospace(theme::font::SMALL),
                    theme::TEXT_DIM,
                );
            }
        }
        if tallest > 0.0 {
            self.row_height = tallest;
        }
        if let Some(index) = clicked {
            self.select_pvi(index, false);
        }
        for edit in edits {
            match edit {
                TableEdit::Station(index, station) => {
                    self.set_station(index, station);
                }
                TableEdit::Elevation(index, elevation) => {
                    self.set_elevation(index, elevation);
                }
                TableEdit::Length(index, length) => {
                    self.set_curve_length(index, length);
                }
                TableEdit::K(index, k) => {
                    self.set_curve_k(index, k);
                }
            }
        }
    }

    /// The PVI table's panel with its tabs: the PVI table (`title`) or the
    /// Station checker.
    pub fn tables(&mut self, ui: &mut egui::Ui, title: &str, project: &Project) {
        ui.horizontal(|ui| {
            let pvis = ui.selectable_label(!self.checker_tab, RichText::new(title).strong());
            if control::seen(pvis, "Tab: PVIs", Kind::Tab).clicked() {
                self.checker_tab = false;
            }
            let label = format!("Station checker ({})", self.checker.stations().len());
            let checker = ui.selectable_label(self.checker_tab, RichText::new(label).strong());
            if control::seen(checker, "Tab: Station checker", Kind::Tab).clicked() {
                self.checker_tab = true;
            }
        });
        if self.checker_tab {
            self.station_checker(ui, project);
        } else {
            self.table(ui, title);
        }
    }

    /// The design the Station checker reads: the session's PVIs as edited,
    /// in internal stations.
    fn checker_design(&self) -> Option<crate::station_check::Design> {
        let data = self.session.as_ref()?.data();
        let profile = data.profile().ok()?;
        Some(crate::station_check::Design { pvis: data.pvis, profile })
    }

    /// The Station checker tab: EG from the ground drawn, FG and its grade
    /// from the live session, at displayed stations.
    pub fn station_checker(&mut self, ui: &mut egui::Ui, project: &Project) {
        let design = self.checker_design();
        let sources = crate::station_check::Sources {
            ground: self.ground.as_ref(),
            design: design.as_ref(),
            geometry: self.geometry.as_ref(),
        };
        let names = (self.ground.as_ref().map(|g| g.name.as_str()), design.as_ref().and(self.selected.as_deref()));
        self.checker.ui(ui, project, &sources, names);
    }

    /// The switch ask's Save first: the window opens the profile Save review
    /// and shows the profile it hands back once the review has written.
    pub fn save_first_switch(&mut self) -> Option<String> {
        self.switch_to.take()
    }

    /// The design profile the switch ask is waiting on. For the tests.
    #[cfg(test)]
    pub fn switch_to_name(&self) -> Option<&str> {
        self.switch_to.as_deref()
    }

    /// Show `name` instead of the profile shown, asking first when the
    /// session has unsaved edits (the answer is the switch ask's).
    pub(crate) fn request_choose(&mut self, project: &Project, name: &str) {
        if self.selected.as_deref().is_some_and(|shown| shown.eq_ignore_ascii_case(name)) {
            return;
        }
        if self.has_unsaved() {
            self.switch_to = Some(name.to_owned());
        } else {
            self.choose(project, name);
        }
    }

    /// The unsaved-edits ask before the table's combo replaces the profile
    /// shown. Only its buttons decide; Esc cancels. Save first returns the
    /// name to show once the window's Save review has written the edits; the
    /// window opens the review and switches the profile itself.
    pub fn switch_window(&mut self, ctx: &egui::Context, project: &Project) -> Option<String> {
        let name = self.switch_to.clone()?;
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.switch_to = None;
            return None;
        }
        let current = self.selected.clone().unwrap_or_default();
        let mut save = false;
        let mut discard = false;
        let mut cancel = false;
        egui::Modal::new(egui::Id::new("profile-switch-unsaved")).show(ctx, |ui| {
            ui.set_min_width(520.0);
            ui.set_max_width(640.0);
            ui.label(ui_kit::dialog_title(format!("Show '{name}' instead?")));
            ui.label(
                RichText::new(format!(
                    "'{current}' has edits that are not saved. Save them first, or show '{name}' and discard them."
                ))
                .size(theme::font::SMALL)
                .color(theme::TEXT_DIM),
            );
            ui.add_space(theme::space::LG);
            ui.horizontal(|ui| {
                if control::seen(
                    ui.add(
                        ui_kit::primary_button("Save first"),
                    ),
                    "Save first",
                    Kind::Button,
                )
                .clicked()
                {
                    save = true;
                }
                if control::seen(ui.button("Discard edits"), "Discard edits", Kind::Button).clicked() {
                    discard = true;
                }
                if control::seen(ui.button("Cancel"), "Cancel switch", Kind::Button).clicked() {
                    cancel = true;
                }
            });
            ui.add_space(theme::space::XS);
            ui.label(
                RichText::new(format!(
                    "Save first opens the Save review for '{current}'; the switch happens once the save is written. Discard edits loses them."
                ))
                .size(theme::font::TINY)
                .color(theme::TEXT_DIM),
            );
        });
        if save {
            self.save_first_switch()
        } else {
            if discard {
                self.switch_to = None;
                self.choose(project, &name);
            } else if cancel {
                self.switch_to = None;
            }
            None
        }
    }

    /// The action row's buttons, in the order the window lays them out over
    /// the profile canvas: Save, Undo, Redo, Restore…, Rename profile… and
    /// Delete profile…. The window owns the Save review and the Restore
    /// list, so the clicks come back in a [`ToolsAction`]; Undo and Redo work
    /// the session here. `plan_edits` says the plan has unsaved edits that
    /// the window's one Save would carry in Profile mode (the mockup's
    /// action row has no alignment Save there); in Both each Save saves its
    /// own part, so the caller passes false.
    pub fn action_buttons(&mut self, ui: &mut egui::Ui, plan_edits: bool, with_save: bool) -> ToolsAction {
        self.action_buttons_with_tools(ui, plan_edits, with_save, None)
    }

    /// [`Self::action_buttons`], with the PVI tools between Redo and More
    /// when `tools` is given (`Some(both)`): the window passes it while the
    /// profile can be edited.
    pub fn action_buttons_with_tools(&mut self, ui: &mut egui::Ui, plan_edits: bool, with_save: bool, tools: Option<bool>) -> ToolsAction {
        let mut action = ToolsAction::default();
        let can_save = (self.has_unsaved() || plan_edits) && !self.drag_active();
        let save_reason = if self.drag_active() { "Finish the grip drag first" } else { "No unsaved changes" };
        // One Save per window: with both views shown it is on the plan's
        // row and writes this profile's edits too.
        if with_save {
            action.save = control::seen(ui.add_enabled(can_save, egui::Button::new("Save")), "Save", Kind::Button)
                .on_hover_text("Review and save the profile, and the alignment's edits with it (Ctrl+S)")
                .on_disabled_hover_text(save_reason)
                .clicked();
        }
        let undo = control::seen(ui.add_enabled(self.can_undo(), egui::Button::new("Undo")), "Undo", Kind::Button)
            .on_hover_text("Undo the last profile edit (Ctrl+Z in the Profile view)")
            .on_disabled_hover_text("Nothing to undo")
            .clicked();
        let redo = control::seen(ui.add_enabled(self.can_redo(), egui::Button::new("Redo")), "Redo", Kind::Button)
            .on_hover_text("Redo (Ctrl+Y in the Profile view)")
            .on_disabled_hover_text("Nothing to redo")
            .clicked();
        // The row is drawn before the table, so the undone values reach the
        // cells and the plot on the next frame.
        if undo {
            self.undo();
        }
        if redo {
            self.redo();
        }
        let can_name = self.has_design() && !self.drag_active();
        let name_reason = if self.has_design() {
            "Finish the grip drag first"
        } else {
            "No design profile is shown"
        };
        if let Some(both) = tools {
            self.pvi_tool_buttons(ui, both);
            ui.separator();
        }
        // The rare and the destructive, in one menu at the row's end.
        let can_act = !self.drag_active();
        let more = crate::ui_kit::arrow_menu(ui, "More", |ui| {
            action.restore = control::seen(ui.add_enabled(can_act, egui::Button::new("Restore…")), "Restore…", Kind::Button)
                .on_disabled_hover_text("Finish the grip drag first")
                .clicked();
            action.rename = control::seen(ui.add_enabled(can_name, egui::Button::new("Rename profile…")), "Rename profile…", Kind::Button)
                .on_disabled_hover_text(name_reason)
                .clicked();
            action.delete = control::seen(ui.add_enabled(can_name, egui::Button::new("Delete profile…")), "Delete profile…", Kind::Button)
                .on_disabled_hover_text(name_reason)
                .clicked();
            if action.restore || action.rename || action.delete {
                ui.close();
            }
        });
        control::seen(more.response, "Profile More", Kind::Button).on_hover_text("Restore, Rename and Delete the profile");
        action
    }

    /// The related-profiles dropdown: the alignment's design profiles, with
    /// the shown one selected. Picking another asks about the shown one's
    /// unsaved edits first, as the table's combo did.
    pub fn design_combo(&mut self, ui: &mut egui::Ui, project: &Project) {
        ui.label(ui_kit::heading("Profile"));
        let shown = self.design_combo_text();
        let mut pick: Option<String> = None;
        let mut new = false;
        egui::ComboBox::from_id_salt("profile-related")
            .selected_text(shown)
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for name in &self.designs {
                    if ui
                        .selectable_label(self.selected.as_deref() == Some(name.as_str()), name)
                        .clicked()
                    {
                        pick = Some(name.clone());
                    }
                }
                if !self.designs.is_empty() {
                    ui.separator();
                }
                if control::seen(ui.selectable_label(false, "New design profile…"), "New design profile", Kind::Button)
                    .clicked()
                {
                    new = true;
                }
            });
        if new {
            self.new_design = Some((self.unique_design_name(project), None));
        }
        if let Some(name) = pick {
            self.request_choose(project, &name);
        }
    }

    /// What the dropdown shows closed: the shown design profile's name and
    /// nothing else (the heading above it says `Profile`).
    pub(crate) fn design_combo_text(&self) -> String {
        self.selected.clone().unwrap_or_else(|| "No design profile".to_owned())
    }

    /// A free name for a new design profile: `<alignment> - FG 1`, then
    /// `- FG 2`, … (the first not used on the alignment, case ignored; see
    /// [`civil_engine::names::default_name`]).
    fn unique_design_name(&self, project: &Project) -> String {
        let stored = project.alignment(&self.alignment).ok().and_then(|d| d.name).unwrap_or_else(|| self.alignment.clone());
        let used: Vec<String> = project.profiles(&stored).into_iter().map(|p| p.name).collect();
        civil_engine::names::default_name(&stored, civil_engine::names::DESIGN_PROFILE, &used)
    }

    /// Whether the New design profile ask is open. For the tests.
    #[cfg(test)]
    pub fn new_design_open(&self) -> bool {
        self.new_design.is_some()
    }

    /// Open the New design profile ask. For the tests.
    #[cfg(test)]
    pub fn begin_new_design(&mut self, project: &Project) {
        self.new_design = Some((self.unique_design_name(project), None));
    }

    /// Set the typed name of the New design profile ask. For the tests.
    #[cfg(test)]
    pub fn type_new_design(&mut self, name: &str) {
        if let Some((text, _)) = &mut self.new_design {
            *text = name.to_owned();
        }
    }

    /// Why the New design profile ask refused, if it did. For the tests.
    #[cfg(test)]
    pub fn new_design_error(&self) -> Option<&str> {
        self.new_design.as_ref().and_then(|(_, e)| e.as_deref())
    }

    /// Create the design profile the ask names: two PVIs at the alignment's
    /// ends, on the existing ground's elevations (the ground's end elevation
    /// when it has a gap there, 0 without ground), then show it for editing.
    /// Returns false, with the reason kept in the ask, when it was refused.
    pub fn create_design(&mut self, project: &Project) -> bool {
        let Some((name, _)) = self.new_design.clone() else { return false };
        match self.write_new_design(project, name.trim()) {
            Ok(created) => {
                self.new_design = None;
                if let Ok(designs) = view::design_profiles(project, &self.alignment) {
                    self.designs = designs;
                }
                self.request_choose(project, &created);
                true
            }
            Err(error) => {
                self.new_design = Some((name, Some(error)));
                false
            }
        }
    }

    fn write_new_design(&self, project: &Project, name: &str) -> Result<String, String> {
        if name.is_empty() {
            return Err("Give the profile a name".to_owned());
        }
        let data = project.alignment(&self.alignment)?;
        let stored = data.name.clone().unwrap_or_else(|| self.alignment.clone());
        let a = Alignment::new(&data).map_err(|e| format!("'{stored}' doesn't build: {e}"))?;
        let profiles = project.profiles(&stored);
        if profiles.iter().any(|p| p.name.eq_ignore_ascii_case(name)) {
            return Err(format!("'{name}' is already a profile of '{stored}'"));
        }
        // Profile stations are the alignment's internal stations, which
        // start at its start station (1+000 on a road stationed from
        // there), not at 0.
        let start = a.internal_start();
        let end = start + a.length;
        let ground = profiles.iter().find(|p| matches!(p.source, Source::Surface { .. })).and_then(|p| p.profile().ok().map(|pr| (p, pr)));
        let (z0, z1) = match &ground {
            Some((p, pr)) => {
                let first = p.pvis.first().map_or(0.0, |v| v.elevation);
                let last = p.pvis.last().map_or(first, |v| v.elevation);
                (pr.elevation_at(start).unwrap_or(first), pr.elevation_at(end).unwrap_or(last))
            }
            None => (0.0, 0.0),
        };
        let design = civil_engine::profile::ProfileData {
            name: name.to_owned(),
            alignment: stored,
            source: Source::Layout,
            pvis: vec![Pvi::new(start, z0), Pvi::new(end, z1)],
            ..Default::default()
        };
        project.save_profile(&design)?;
        Ok(design.name)
    }

    /// The New design profile ask: a name, Create and Cancel.
    pub fn new_design_window(&mut self, ctx: &egui::Context, project: &Project) {
        let alignment = self.alignment.clone();
        let Some((name, error)) = self.new_design.as_mut() else { return };
        let mut create = false;
        let mut cancel = false;
        egui::Modal::new(egui::Id::new("profile-new-design")).show(ctx, |ui| {
            ui.set_min_width(380.0);
            ui.label(ui_kit::dialog_title(format!("New design profile on '{alignment}'")));
            ui.label(
                RichText::new("It starts with two PVIs, at the alignment's ends, on the existing ground (flat at 0 with none). Edit and save it as any profile.")
                    .size(theme::font::SMALL)
                    .color(theme::TEXT_DIM),
            );
            ui.add_space(theme::space::MD);
            ui.horizontal(|ui| {
                ui.label("Name");
                ui.add(egui::TextEdit::singleline(name).desired_width(220.0));
            });
            if let Some(error) = error {
                ui.colored_label(theme::DANGER, error.as_str());
            }
            ui.add_space(theme::space::MD);
            ui.horizontal(|ui| {
                if control::seen(ui.button("Create"), "Create design profile", Kind::Button).clicked() {
                    create = true;
                }
                if control::seen(ui.button("Cancel"), "Cancel new design profile", Kind::Button).clicked() {
                    cancel = true;
                }
            });
        });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            cancel = true;
        }
        if create {
            self.create_design(project);
        } else if cancel {
            self.new_design = None;
        }
    }

    /// Whether the alignment has no design profile to show: the canvas then
    /// carries the one message about it, with its button.
    pub fn no_design(&self) -> bool {
        self.no_design && self.designs.is_empty() && self.view.is_none()
    }

    /// What the canvas says with no design profile: the line over the **New
    /// design profile…** button and, with no ground profile either, where
    /// OCS makes one. `None` when a design profile exists.
    pub fn start_lines(&self) -> Option<(String, Option<&'static str>)> {
        self.no_design().then(|| (format!("No design profile on '{}' yet.", self.alignment), self.ground.is_none().then_some(NO_GROUND_LINE)))
    }

    /// With no design profile: one message in the middle of the canvas
    /// `rect`, with **New design profile…** as a button (2026-11-29: the
    /// same sentence stood on the canvas, in the side column and in the
    /// table, naming a dropdown item and a command to type).
    pub fn start_card(&mut self, ui: &mut egui::Ui, rect: Rect, project: &Project) {
        let Some((title, ground)) = self.start_lines() else { return };
        if self.new_design.is_some() {
            return;
        }
        let size = vec2(rect.width().min(560.0) - 32.0, if ground.is_some() { 118.0 } else { 92.0 });
        let card = Rect::from_center_size(rect.center(), size);
        let mut new = false;
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(card).layout(egui::Layout::top_down(egui::Align::Center)));
        ui_kit::frame().show(&mut child, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(title).size(theme::font::HEADING).color(theme::TEXT_STRONG));
                ui.add_space(theme::space::SM);
                new = control::seen(ui.add(ui_kit::primary_button("New design profile…")), "Start a design profile", Kind::Button)
                    .on_hover_text("Starts one with two PVIs at the alignment's ends, on the existing ground; then edit and save it")
                    .clicked();
                if let Some(ground) = ground {
                    ui.add_space(theme::space::SM);
                    ui.label(RichText::new(ground).size(theme::font::SMALL).color(theme::TEXT_DIM));
                }
            });
        });
        if new {
            self.new_design = Some((self.unique_design_name(project), None));
        }
    }

    /// Why the pane has no editable design profile (a file that cannot be
    /// read, a view-only surface profile). With none at all the canvas says
    /// so ([`Self::start_card`]) and this shows nothing. The action row
    /// still offers Restore.
    pub fn message_panel(&self, ui: &mut egui::Ui) {
        let Some(message) = &self.message else { return };
        theme::notice_frame()
            .show(ui, |ui| {
                ui.label(RichText::new(message).size(theme::font::SMALL).color(theme::WARNING));
            });
    }

    /// The profile's editing tools, in the row over the profile beside
    /// Undo and Redo (they were in the side column): Add PVI (filled while
    /// it is on), Delete PVI, Add curve and Remove curve on the selected
    /// PVI. `both` gives the Both window's longer curve names.
    pub fn pvi_tool_buttons(&mut self, ui: &mut egui::Ui, both: bool) {
        ui.separator();
        if control::seen(ui.add(egui::Button::new("Add PVI").selected(self.adding)), "Add PVI", Kind::Button)
            .on_hover_text("Places one at the profile point you click (Esc cancels)")
            .clicked()
        {
            self.adding = !self.adding;
            self.curve_ask = None;
            self.strip.clear();
            self.error = None;
        }
        let delete = control::seen(ui.add_enabled(self.selected_pvi.is_some(), egui::Button::new("Delete PVI")), "Delete PVI", Kind::Button)
            .on_hover_text("Deletes the selected PVI (Delete, in the Profile view)")
            .on_disabled_hover_text("Select a PVI first")
            .clicked();
        // The curve tools say why they can't run while disabled, rather
        // than leaving a grey button with no explanation. Both mode names
        // them after the vertical alignment.
        let add_reason = self.add_curve_disabled();
        let remove_reason = self.remove_curve_disabled();
        let (add_name, remove_name) = if both { ("Add vertical curve", "Remove vertical curve") } else { ("Add curve", "Remove curve") };
        let ask_curve = control::seen(ui.add_enabled(add_reason.is_none(), egui::Button::new(add_name).selected(self.curve_ask.is_some())), add_name, Kind::Button)
            .on_disabled_hover_text(add_reason.unwrap_or_default())
            .on_hover_text("Asks for a length or K, here in this row; the table changes it after")
            .clicked();
        // The ask sits beside the button that opened it: Enter adds, Esc
        // cancels (the strip over the profile says so).
        let mut add_typed = false;
        let mut cancel_typed = false;
        if let Some(ask) = &mut self.curve_ask {
            let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
            ui.label(RichText::new("Length").size(theme::font::SMALL));
            let length = ui.add(
                egui::TextEdit::singleline(&mut ask.length).id(egui::Id::new(CURVE_ASK_FIELD)).desired_width(60.0).hint_text("m"),
            );
            let mut entered = length.lost_focus() && enter;
            control::seen_value(length, "Curve length", Kind::Field, || ask.length.clone());
            ui.label(RichText::new("or K").size(theme::font::SMALL));
            let k = ui.add(egui::TextEdit::singleline(&mut ask.k).id(egui::Id::new(CURVE_ASK_K_FIELD)).desired_width(60.0));
            entered |= k.lost_focus() && enter;
            control::seen_value(k, "Curve K", Kind::Field, || ask.k.clone());
            add_typed = control::seen(ui.button("Add"), "Add", Kind::Button).on_hover_text("Enter").clicked() || entered;
            cancel_typed = control::seen(ui.button("Cancel"), "Cancel curve ask", Kind::Button).on_hover_text("Esc").clicked();
        }
        let remove_curve = control::seen(ui.add_enabled(remove_reason.is_none(), egui::Button::new(remove_name)), remove_name, Kind::Button)
            .on_disabled_hover_text(remove_reason.unwrap_or_default())
            .clicked();
        if delete {
            self.delete_selected_pvi();
        }
        if ask_curve {
            // One tool at a time: the ask takes over from a waiting Add
            // PVI, and its first field takes the keyboard.
            self.curve_ask = Some(CurveAsk::default());
            self.adding = false;
            self.strip.clear();
            self.error = None;
            ui.memory_mut(|memory| memory.request_focus(egui::Id::new(CURVE_ASK_FIELD)));
        }
        if remove_curve {
            self.remove_curve();
        }
        if cancel_typed {
            self.curve_ask = None;
        }
        if add_typed {
            self.add_asked_curve();
            // A refused value keeps the ask open: hand the keyboard back to
            // the field that holds it, so the next try needs no click.
            if let Some(ask) = &self.curve_ask {
                let field = if ask.length.trim().is_empty() && !ask.k.trim().is_empty() { CURVE_ASK_K_FIELD } else { CURVE_ASK_FIELD };
                ui.memory_mut(|memory| memory.request_focus(egui::Id::new(field)));
            }
        }
    }

    /// The Add curve ask's Add (or Enter): add the curve with the typed
    /// length or K, or the fitting default when both are blank. The ask
    /// closes when the curve is in; a refused value keeps it open and says
    /// why.
    fn add_asked_curve(&mut self) {
        let added = match self.curve_ask.as_ref().map(CurveAsk::value) {
            Some(Ok(None)) => self.add_curve(),
            Some(Ok(Some(CurveValue::Length(length)))) => self.add_curve_with_length(length),
            Some(Ok(Some(CurveValue::K(k)))) => self.add_curve_with_k(k),
            Some(Err(message)) => {
                self.error = Some(message);
                false
            }
            None => false,
        };
        if added {
            self.curve_ask = None;
        }
    }

    /// Close the Add curve ask, typed values and all. The window's Save
    /// does it, so no ask is left open behind the review.
    /// A value that was typed and not added is not dropped without a word:
    /// the side column says so.
    pub fn close_curve_ask(&mut self) {
        if let Some(ask) = self.curve_ask.take() {
            let typed = match (ask.length.trim(), ask.k.trim()) {
                ("", "") => None,
                (length, "") => Some(format!("length {length}")),
                ("", k) => Some(format!("K {k}")),
                (length, k) => Some(format!("length {length}, K {k}")),
            };
            if let Some(typed) = typed {
                self.error = Some(format!("Add curve closed for the save; the typed {typed} was not added."));
            }
        }
    }

    /// What the strip over the profile says: the armed tool's hint, or
    /// `None` with no tool armed.
    pub fn tool_hint(&self) -> Option<&'static str> {
        if self.adding {
            Some(ADD_PVI_HINT)
        } else if self.curve_ask.is_some() {
            Some(CURVE_ASK_HINT)
        } else {
            None
        }
    }

    /// What the profile's tools say in the side column: the last refused
    /// edit. The Add PVI hint is the strip over the profile
    /// ([`crate::tool_strip`]) and the curve length or K ask is in the
    /// action row ([`Self::pvi_tool_buttons`]).
    pub fn pvi_tools(&mut self, ui: &mut egui::Ui, both: bool) {
        let _ = both;
        let mut dismiss = false;
        if let Some(error) = &self.error {
            theme::notice_frame()
                .show(ui, |ui| {
                    ui.label(RichText::new(error).size(theme::font::SMALL).color(theme::WARNING));
                    dismiss = control::seen(ui.small_button("Dismiss"), "Dismiss", Kind::Button).clicked();
                });
            ui.add_space(theme::space::SM);
        }
        if dismiss {
            self.error = None;
        }
    }

    /// Why the Add curve tool can't run for the selected PVI, or `None`
    /// when it can.
    fn add_curve_disabled(&self) -> Option<&'static str> {
        match self.selected_curve() {
            Some((true, _)) => Some("This PVI already has a curve; Remove curve takes it away"),
            Some((false, true)) => Some("A curve has to be between the profile's first and last PVI"),
            Some((false, false)) => None,
            None => Some("Select a PVI first"),
        }
    }

    /// Why the Remove curve tool can't run for the selected PVI, or `None`
    /// when it can.
    fn remove_curve_disabled(&self) -> Option<&'static str> {
        match self.selected_curve() {
            Some((true, _)) => None,
            Some((false, _)) => Some("This PVI has no curve; Add curve gives it one"),
            None => Some("Select a PVI first"),
        }
    }

    /// Handle pan, wheel zoom, hover and clicks over the profile canvas and
    /// paint it. `selection` is the plan's selected element station range,
    /// shown as a band in the profile.
    pub fn canvas(
        &mut self,
        ui: &egui::Ui,
        painter: &Painter,
        rect: Rect,
        response: &egui::Response,
        selection: Option<(f64, f64)>,
    ) {
        // F fits, but never while a text field has the keyboard (a name, a
        // table cell, the curve ask), as on the plan.
        let fit_key = crate::ui_kit::plain_keys_allowed(ui.ctx())
            && ui.input(|input| input.modifiers.is_none() && input.key_pressed(egui::Key::F));
        if self.fit_requested || fit_key {
            self.fit_requested = false;
            self.fit_choosing(rect);
        } else if !self.fitted || (!self.camera_touched && rect.size() != self.fit_size) {
            // The compositor can give the window its final size after the
            // first frame; frame the content again unless the user moved it.
            // The exaggeration is chosen again with it, unless it was typed.
            if !self.exaggeration_typed {
                self.choose_exaggeration(rect);
            }
            self.fit(rect);
        }

        // A press that begins on the Labels box belongs to the box: it
        // grabs no grip and pans nothing, even with Add PVI waiting.
        let press_on_labels = ui
            .input(|input| input.pointer.press_origin())
            .is_some_and(|origin| labels_toggle::rect(rect).contains(origin));
        if !press_on_labels && response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(origin) = ui.input(|input| input.pointer.press_origin()) {
                self.start_grip_drag(rect, origin);
            }
        }
        let gripping = self.drag.is_some();
        // A press that grabbed a grip never pans, even after undo cancelled
        // the preview while the button is still held.
        if !press_on_labels
            && (response.dragged_by(egui::PointerButton::Middle)
                || (response.dragged_by(egui::PointerButton::Primary) && !self.grip_press && !gripping))
        {
            self.camera.pan(response.drag_delta());
            self.camera_touched = true;
        }
        if gripping && response.dragged_by(egui::PointerButton::Primary) {
            if let Some(pointer) = response.interact_pointer_pos() {
                self.update_grip_drag(rect, pointer);
            }
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) {
            self.finish_grip_drag();
        }
        if response.hovered() {
            if let Some(pointer) = response.hover_pos() {
                let scroll = ui.input(|input| input.smooth_scroll_delta().y);
                if scroll != 0.0 {
                    self.camera.zoom_at(pointer, (scroll as f64 * 0.004).exp(), rect);
                    self.camera_touched = true;
                }
            }
        }
        self.hover = response.hover_pos().map(|pointer| self.station_at_x(pointer.x, rect));
        // The canvas is named for a client, with the ground it shows so a
        // click can be aimed at a station and elevation.
        control::seen_value(response.clone(), "Profile canvas", Kind::Canvas, || {
            let a = self.camera.screen_to_world(rect.left_bottom(), rect);
            let b = self.camera.screen_to_world(rect.right_top(), rect);
            format!(
                "stations {:.1} to {:.1}, elevations {:.1} to {:.1}; click_in fx fy are fractions from the left and top",
                a.e,
                b.e,
                a.n / self.exaggeration,
                b.n / self.exaggeration
            )
        });

        // A click on the Labels box belongs to the box: it pins no station
        // and adds no PVI, even with Add PVI waiting.
        let click_on_labels = response
            .interact_pointer_pos()
            .is_some_and(|pointer| labels_toggle::rect(rect).contains(pointer));
        if response.clicked() && !click_on_labels {
            if let Some(pointer) = response.interact_pointer_pos() {
                if self.adding {
                    // The Add PVI tool's click: the profile's own axes give
                    // the station and the elevation. A click it can't use
                    // (off the alignment, on a PVI, inside a curve) is a
                    // miss: the strip says why in amber for two seconds and
                    // the tool stays armed, as Add PI does on the plan.
                    let world = self.camera.screen_to_world(pointer, rect);
                    if self.insert_pvi(world.e, world.n / self.exaggeration) {
                        self.adding = false;
                        self.strip.clear();
                    } else if let Some(reason) = self.error.take() {
                        self.strip.miss(reason);
                    }
                } else if let Some(index) = self.pvi_at(pointer, rect) {
                    self.select_pvi(index, true);
                } else {
                    self.pinned = Some(self.station_at_x(pointer.x, rect));
                    self.selected_pvi = None;
                }
            }
        }
        if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.cancel_grip_drag();
            self.strip.clear();
            if self.curve_ask.take().is_some() {
                // Esc cancels the Add curve ask alone: the PVI it was
                // opened on stays selected.
                self.adding = false;
            } else {
                self.adding = false;
                self.pinned = None;
                self.selected_pvi = None;
            }
        }

        self.paint(painter, rect, selection);
        // The profile's own Labels box, in the canvas's lower-left corner,
        // clear of the station axis along the bottom.
        labels_toggle::show(
            ui,
            "profile",
            painter,
            rect,
            &mut self.show_labels,
            "PVI box, grades and vertical curve L and K",
        );
        self.exaggeration_controls(ui, rect);
        // The armed tool's hint, along the top of the profile.
        let hint = self.tool_hint();
        self.strip.show(ui, "profile", painter, rect, hint);
    }

    /// The Vertical exaggeration box, floating over the profile view's
    /// lower-right corner across from the Labels box. A pane too small to
    /// carry it without covering the plot leaves it out.
    fn exaggeration_controls(&mut self, ui: &egui::Ui, rect: Rect) {
        const WIDTH: f32 = 230.0;
        if rect.width() < WIDTH + 150.0 || rect.height() < 80.0 {
            return;
        }
        let at = pos2(rect.right() - WIDTH - 12.0, rect.bottom() - 28.0 - 22.0);
        let mut exaggeration = self.exaggeration;
        egui::Area::new(egui::Id::new("profile-exaggeration"))
            .order(egui::Order::Middle)
            .fixed_pos(at)
            .show(ui.ctx(), |ui| {
                ui.set_width(WIDTH);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add(
                        egui::DragValue::new(&mut exaggeration)
                            .range(MIN_EXAGGERATION..=MAX_EXAGGERATION)
                            .speed(0.25)
                            .suffix("×"),
                    )
                    .on_hover_text("Chosen to fill the view on open and on Fit (F). Type or drag another; it stays until the next Fit.");
                    ui.label(RichText::new("Vertical exaggeration").size(theme::font::TINY).color(theme::TEXT_DIM));
                });
            });
        if exaggeration != self.exaggeration {
            self.exaggeration = exaggeration;
            self.exaggeration_typed = true;
            self.fitted = false;
        }
    }

    /// Paint the grid, the ground and design lines, PVIs, curves and the
    /// station markers.
    pub fn paint(&self, painter: &Painter, rect: Rect, selection: Option<(f64, f64)>) {
        painter.rect_filled(rect, 0.0, theme::CANVAS);
        self.paint_grid(painter, rect);
        if let Some((start, end)) = selection {
            self.paint_band(painter, rect, start.min(end), start.max(end));
        }
        // Station markers go under the lines and labels: the selected PVI
        // pins its station, and its marker must not cut through its box.
        if let Some(station) = self.plan_hover {
            self.paint_station_marker(painter, rect, station, theme::SELECTED, 1.5);
        }
        if let Some(station) = self.hover {
            self.paint_station_marker(painter, rect, station, theme::TEXT_DIM, 1.0);
        }
        if let Some(station) = self.pinned {
            // The selected PVI's ring and box label already mark its
            // station; its white pinned marker would cut through the label.
            if !self.pinned_is_selected_pvi() {
                self.paint_station_marker(painter, rect, station, theme::HIGHLIGHT, 2.0);
            }
        }
        if let Some(ground) = &self.ground {
            paint_profile_line(painter, rect, &self.camera, self.exaggeration, ground, theme::PROFILE_GROUND, 1.5);
        }
        if let Some(view) = &self.view {
            paint_profile_line(painter, rect, &self.camera, self.exaggeration, &view.design, theme::PROFILE_DESIGN, 2.0);
            for stroke in &view.strokes {
                let curve = view
                    .elements
                    .get(stroke.element)
                    .is_some_and(|row| row.kind == ProfileElementKind::Curve);
                if !curve || stroke.points.len() < 2 {
                    continue;
                }
                let screen: Vec<Pos2> = stroke
                    .points
                    .iter()
                    .map(|&(station, elevation)| self.screen(rect, station, elevation))
                    .collect();
                painter.add(Shape::line(screen, Stroke::new(2.0, theme::PROFILE_CURVE)));
            }
            if self.show_labels {
                let mut drawn: Vec<Rect> = Vec::new();
                self.paint_grade_labels(painter, rect, view, &mut drawn);
                self.paint_curve_labels(painter, rect, view, &mut drawn);
            }
            for row in &view.pvis {
                let at = self.screen(rect, row.pvi.station, row.pvi.elevation);
                // PVIs are dots on the line, the selected one a ring with its
                // label: filled squares buried the design line at a whole
                // profile's fit, where a long profile's PVIs crowd.
                if self.selected_pvi == Some(row.index) {
                    painter.rect_stroke(
                        Rect::from_center_size(at, vec2(12.0, 12.0)),
                        1.0,
                        Stroke::new(1.5, theme::PROFILE_PVI),
                        egui::StrokeKind::Middle,
                    );
                } else {
                    painter.circle_filled(at, 2.0, theme::PROFILE_PVI);
                }
                if let Some(curve) = &row.pvi.curve {
                    for &(station, elevation) in &[curve.bvc, curve.evc] {
                        let tick = self.screen(rect, station, elevation);
                        painter.line_segment(
                            [tick + vec2(0.0, -4.0), tick + vec2(0.0, 4.0)],
                            Stroke::new(1.0, theme::PROFILE_CURVE),
                        );
                    }
                }
                if self.show_labels && self.selected_pvi == Some(row.index) {
                    self.paint_pvi_label(painter, row, at);
                }
            }
            self.paint_grips(painter, rect);
            self.paint_drag_readout(painter, rect);
        }
        self.paint_legend(painter, rect);
        if let Some(message) = &self.message {
            let at = pos2(rect.left() + 14.0, self.legend_top(rect) + 4.0 + self.legend_height(rect));
            let galley = painter.layout(
                message.clone(),
                FontId::proportional(theme::font::SMALL),
                theme::WARNING,
                (rect.width() - 40.0).max(120.0),
            );
            painter.galley(at, galley, theme::WARNING);
        }
    }

    /// The session's grips: open squares on the PVIs for moving them, and
    /// diamonds on their curve ends for changing the curves' lengths. A PVI
    /// grip is open so the design line and its PVI dot show through it at a
    /// whole profile's fit, where the PVIs crowd; the dragged grip is filled
    /// white, and curve ends too close to their neighbours are left out (see
    /// [`uncrowded_grips`]).
    fn paint_grips(&self, painter: &Painter, rect: Rect) {
        for (info, at) in self.drawn_grips(rect) {
            let active = self.drag.as_ref().is_some_and(|drag| drag.grip == info.grip);
            let size = if active { 5.0 } else { 3.0 };
            let color = if active {
                theme::HIGHLIGHT
            } else {
                match info.grip {
                    Grip::Pvi { .. } => theme::PROFILE_PVI,
                    Grip::CurveLength { .. } => theme::PROFILE_CURVE,
                }
            };
            match info.grip {
                Grip::Pvi { .. } if !active => {
                    painter.rect_stroke(
                        Rect::from_center_size(at, vec2(size * 2.0, size * 2.0)),
                        1.0,
                        Stroke::new(1.0, color),
                        egui::StrokeKind::Middle,
                    );
                }
                Grip::Pvi { .. } => {
                    painter.rect_filled(Rect::from_center_size(at, vec2(size * 2.0, size * 2.0)), 1.0, color);
                }
                Grip::CurveLength { .. } => {
                    let corners =
                        vec![at + vec2(0.0, -size), at + vec2(size, 0.0), at + vec2(0.0, size), at + vec2(-size, 0.0)];
                    painter.add(Shape::convex_polygon(corners, color, Stroke::NONE));
                }
            }
        }
    }

    /// The live text beside a dragged grip: the value it changes, or a
    /// refusal. A screenshot's synthetic preview has no pointer, so it sits
    /// beside the grip.
    fn paint_drag_readout(&self, painter: &Painter, rect: Rect) {
        let Some(drag) = &self.drag else { return };
        let (text, color) = match &drag.error {
            Some(error) => (error.clone(), theme::WARNING),
            None => (self.drag_readout(drag), theme::TEXT),
        };
        let at = drag
            .pointer
            .or_else(|| self.grips.iter().find(|info| info.grip == drag.grip).map(|info| self.screen(rect, info.station, info.elevation)))
            .unwrap_or(rect.center())
            + vec2(14.0, -14.0);
        let galley = painter.layout_no_wrap(text, FontId::monospace(theme::font::SMALL), color);
        painter.rect_filled(Rect::from_min_size(at, galley.size()).expand(4.0), 4.0, theme::PANEL);
        painter.galley(at, galley, color);
    }

    /// What a grip drag is changing, in displayed stations.
    fn drag_readout(&self, drag: &PaneDrag) -> String {
        if let Some(values) = drag.values {
            if let Some(length) = values.curve_length {
                return format!("L {length:.2} m");
            }
            if let (Some(station), Some(elevation)) = (values.station, values.elevation) {
                return format!("{}  {:.3} m", format_station(self.to_displayed(station), 2), elevation);
            }
        }
        match drag.grip {
            Grip::Pvi { index } => format!("PVI {}", index + 1),
            Grip::CurveLength { index } => format!("Curve at PVI {}", index + 1),
        }
    }

    fn paint_grid(&self, painter: &Painter, rect: Rect) {
        let (min, max) = match self.bounds() {
            Some(bounds) => bounds,
            None => return,
        };
        let (z0, z1) = (min.n / self.exaggeration, max.n / self.exaggeration);
        let (s0, s1) = (min.e, max.e);
        let station_step = grid_step(s1 - s0, self.camera.scale, MIN_STATION_LABEL_PX);
        let elevation_step =
            grid_step(z1 - z0, self.camera.scale * self.exaggeration, MIN_ELEVATION_LABEL_PX);
        let color = theme::DIVIDER;
        let label = FontId::proportional(theme::font::TINY);
        let mut s = (s0 / station_step).floor() * station_step;
        while s <= s1 + station_step * 0.5 {
            let x = self.screen(rect, s, z0).x;
            painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0, color));
            painter.text(
                pos2(x + 4.0, rect.bottom() - 4.0),
                egui::Align2::LEFT_BOTTOM,
                format_station(s, 0),
                label.clone(),
                theme::TEXT_DIM,
            );
            s += station_step;
        }
        let mut z = (z0 / elevation_step).floor() * elevation_step;
        while z <= z1 + elevation_step * 0.5 {
            let y = self.screen(rect, s0, z).y;
            painter.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], Stroke::new(1.0, color));
            // The legend sits over the top-left corner; a label there would
            // be hidden under it, so skip that one and keep the line.
            if y >= self.legend_bottom(rect) + 2.0 {
                let decimals = if elevation_step < 1.0 { 2 } else if elevation_step < 10.0 { 1 } else { 0 };
                painter.text(
                    pos2(rect.left() + 4.0, y - 2.0),
                    egui::Align2::LEFT_BOTTOM,
                    format!("{z:.decimals$}"),
                    label.clone(),
                    theme::TEXT_DIM,
                );
            }
            z += elevation_step;
        }
    }

    fn paint_band(&self, painter: &Painter, rect: Rect, start: f64, end: f64) {
        let left = self.screen(rect, start, 0.0).x;
        let right = self.screen(rect, end, 0.0).x;
        let band = Rect::from_min_max(pos2(left, rect.top()), pos2(right, rect.bottom()));
        painter.rect_filled(band, 0.0, theme::SELECTED_BAND);
    }

    fn paint_station_marker(&self, painter: &Painter, rect: Rect, station: f64, color: Color32, width: f32) {
        let x = self.screen(rect, station, 0.0).x;
        painter.line_segment(
            [pos2(x, rect.top() + 18.0), pos2(x, rect.bottom() - 18.0)],
            Stroke::new(width, color),
        );
        let text = format_station(station, 2);
        let galley = painter.layout_no_wrap(text, FontId::monospace(theme::font::TINY), color);
        let at = pos2(x + 5.0, rect.top() + 20.0);
        painter.rect_filled(Rect::from_min_size(at, galley.size()).expand(2.0), 3.0, theme::PANEL);
        painter.galley(at, galley, color);
    }

    /// The grade between each pair of neighbouring PVIs, as a label over
    /// the tangent the profile draws there (item 4): from the first PVI's
    /// curve end, or the PVI itself, to the next PVI's curve start, or the
    /// PVI itself. A whole profile's fit crowds the PVIs, so a label that
    /// would touch one already drawn is left out, as Civil 3D's label
    /// weeding does; zoomed in, they all fit and all show. `drawn` is
    /// shared with the curve labels, so the two don't overlap either.
    fn paint_grade_labels(&self, painter: &Painter, rect: Rect, view: &ProfileView, drawn: &mut Vec<Rect>) {
        for pair in view.pvis.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            let Some(grade) = a.pvi.grade_out else { continue };
            let pct = grade * 100.0;
            let pct = if pct.abs() < 0.005 { 0.0 } else { pct };
            let start = a.pvi.curve.as_ref().map_or(a.pvi.station, |curve| curve.evc.0);
            let end = b.pvi.curve.as_ref().map_or(b.pvi.station, |curve| curve.bvc.0);
            if end - start < 1e-6 {
                continue;
            }
            let elevation = |station: f64| a.pvi.elevation + grade * (station - a.pvi.station);
            let from = self.screen(rect, start, elevation(start));
            let to = self.screen(rect, end, elevation(end));
            // A tangent that is not really on screen (a curve ran out of it)
            // has nowhere to put a label.
            if to.x - from.x < 8.0 {
                continue;
            }
            let mid = self.screen(rect, (start + end) / 2.0, elevation((start + end) / 2.0));
            let text = format!("{pct:+.2}%");
            let galley = painter.layout_no_wrap(text, FontId::monospace(10.0), theme::TEXT_DIM);
            let origin = pos2(mid.x - galley.size().x / 2.0, mid.y - galley.size().y - 4.0);
            let label = Rect::from_min_size(origin, galley.size());
            if label.left() < rect.left() + 2.0
                || label.right() > rect.right() - 2.0
                || label.top() < rect.top() + 2.0
                || label.bottom() > rect.bottom() - 2.0
            {
                continue;
            }
            if drawn.iter().any(|other| other.expand(4.0).intersects(label)) {
                continue;
            }
            drawn.push(label);
            painter.galley(origin, galley, theme::TEXT_DIM);
        }
    }

    /// Each vertical curve's length and K, over the middle of the curve, as
    /// the drawing's profile labels show them. A whole profile's fit
    /// crowds them with the grade labels; one that would touch a label
    /// already drawn is left out, and zooming in brings it back.
    fn paint_curve_labels(&self, painter: &Painter, rect: Rect, view: &ProfileView, drawn: &mut Vec<Rect>) {
        for row in &view.pvis {
            let Some(curve) = &row.pvi.curve else { continue };
            let Some(element) = row.element else { continue };
            let Some(stroke) = view.strokes.iter().find(|stroke| stroke.element == element) else { continue };
            let Some(&(station, elevation)) = stroke.points.get(stroke.points.len() / 2) else { continue };
            let text = if curve.k.is_finite() {
                format!("L {:.2}  K {:.2}", curve.length, curve.k)
            } else {
                format!("L {:.2}", curve.length)
            };
            let galley = painter.layout_no_wrap(text, FontId::monospace(10.0), theme::PROFILE_CURVE);
            let at = self.screen(rect, station, elevation);
            let origin = pos2(at.x - galley.size().x / 2.0, at.y - galley.size().y - 4.0);
            let label = Rect::from_min_size(origin, galley.size());
            if label.left() < rect.left() + 2.0
                || label.right() > rect.right() - 2.0
                || label.top() < rect.top() + 2.0
                || label.bottom() > rect.bottom() - 2.0
            {
                continue;
            }
            if drawn.iter().any(|other| other.expand(4.0).intersects(label)) {
                continue;
            }
            drawn.push(label);
            painter.galley(origin, galley, theme::PROFILE_CURVE);
        }
    }

    /// The selected PVI's label, as the user's example: `STA:` and `Elev:`
    /// with three decimals, written at 90° reading bottom to top inside a
    /// thin grey box, with a vertical leader up from the PVI to the box.
    fn paint_pvi_label(&self, painter: &Painter, row: &ProfilePviRow, at: Pos2) {
        let (sta, elev) = pvi_label_texts(row.pvi.station, row.pvi.elevation);
        let font = FontId::monospace(theme::font::TINY);
        let sta_galley = painter.layout_no_wrap(sta, font.clone(), theme::TEXT);
        let elev_galley = painter.layout_no_wrap(elev, font, theme::TEXT);
        let layout = pvi_label_layout(at, sta_galley.size(), elev_galley.size());
        painter.line_segment(layout.leader, Stroke::new(1.0, theme::TEXT_DIM));
        let box_rect = Rect::from_min_max(layout.min, layout.max);
        painter.rect_filled(box_rect, 2.0, theme::PANEL);
        painter.rect_stroke(box_rect, 2.0, Stroke::new(1.0, theme::TEXT_DIM), egui::StrokeKind::Middle);
        for (galley, pivot) in [(sta_galley, layout.sta_at), (elev_galley, layout.elev_at)] {
            let shape = egui::epaint::TextShape::new(pivot, galley, theme::TEXT)
                .with_angle(-std::f32::consts::FRAC_PI_2);
            painter.add(Shape::Text(shape));
        }
    }

    /// Whether the pinned station is the selected PVI's station: its ring
    /// and box label already mark it, so the white pinned marker would only
    /// run through the label. Pins elsewhere keep their marker.
    fn pinned_is_selected_pvi(&self) -> bool {
        let Some(index) = self.selected_pvi else { return false };
        let Some(view) = &self.view else { return false };
        let Some(row) = view.pvis.iter().find(|row| row.index == index) else { return false };
        self.pinned == Some(row.pvi.station)
    }

    /// The legend's entries: the design profile (when there is one) and the
    /// existing ground, each with the colour it is drawn in.
    fn legend_lines(&self) -> Vec<(String, Color32)> {
        let mut lines: Vec<(String, Color32)> = Vec::new();
        if let Some(view) = &self.view {
            lines.push((view.design.name.clone(), theme::PROFILE_DESIGN));
        }
        if let Some(ground) = &self.ground {
            // A ground re-sampled along unsaved plan edits is marked, so it
            // is not mistaken for the stored profile.
            let name =
                if self.ground_revised() { format!("{} (unsaved plan)", ground.name) } else { ground.name.clone() };
            lines.push((name, theme::PROFILE_GROUND));
        }
        lines
    }

    /// How the legend fits this pane: a stacked box when the pane is tall
    /// enough to carry it without hiding the lines, one compact row in a
    /// short pane (Both, or a Profile pane squeezed by the table), nothing
    /// in a pane too small to spare any.
    fn legend_layout(&self, rect: Rect) -> LegendLayout {
        if self.legend_lines().is_empty()
            || rect.height() < MIN_LEGEND_PANE_HEIGHT
            || rect.width() < 150.0
        {
            LegendLayout::Hidden
        } else if rect.height() >= STACKED_LEGEND_PANE_HEIGHT {
            LegendLayout::Stacked
        } else {
            LegendLayout::Compact
        }
    }

    /// The legend's height in this pane, zero when it is hidden.
    fn legend_height(&self, rect: Rect) -> f32 {
        match self.legend_layout(rect) {
            LegendLayout::Stacked => 12.0 + self.legend_lines().len() as f32 * LEGEND_ROW_HEIGHT,
            LegendLayout::Compact => COMPACT_LEGEND_HEIGHT,
            LegendLayout::Hidden => 0.0,
        }
    }

    /// The bottom of the legend's box: elevation labels above it are hidden
    /// under the legend and are not drawn.
    fn legend_bottom(&self, rect: Rect) -> f32 {
        match self.legend_layout(rect) {
            LegendLayout::Hidden => rect.top(),
            _ => self.legend_top(rect) + self.legend_height(rect),
        }
    }

    /// The top of the legend's box: its usual gap under the pane's top
    /// edge, and under the tool strip while a tool is armed, so the strip
    /// never covers the legend's first row.
    fn legend_top(&self, rect: Rect) -> f32 {
        let strip = if self.tool_hint().is_some() { crate::tool_strip::HEIGHT } else { 0.0 };
        rect.top() + strip + LEGEND_TOP
    }

    fn paint_legend(&self, painter: &Painter, rect: Rect) {
        let lines = self.legend_lines();
        match self.legend_layout(rect) {
            LegendLayout::Hidden => {}
            LegendLayout::Stacked => self.paint_stacked_legend(painter, rect, &lines),
            LegendLayout::Compact => self.paint_compact_legend(painter, rect, &lines),
        }
    }

    fn paint_stacked_legend(&self, painter: &Painter, rect: Rect, lines: &[(String, Color32)]) {
        let height = 12.0 + lines.len() as f32 * LEGEND_ROW_HEIGHT;
        let box_rect = Rect::from_min_size(pos2(rect.left() + LEGEND_LEFT, self.legend_top(rect)), vec2(250.0, height));
        painter.rect_filled(box_rect, 4.0, theme::PANEL);
        let mut y = box_rect.min.y + 8.0;
        for (name, color) in lines {
            painter.line_segment(
                [pos2(box_rect.min.x + 8.0, y + 6.0), pos2(box_rect.min.x + 26.0, y + 6.0)],
                Stroke::new(2.0, *color),
            );
            painter.text(
                pos2(box_rect.min.x + 32.0, y),
                egui::Align2::LEFT_TOP,
                name,
                FontId::proportional(theme::font::SMALL),
                *color,
            );
            y += LEGEND_ROW_HEIGHT;
        }
    }

    /// One row: a swatch and a name per entry, side by side, never wider
    /// than the pane. A short pane has no room for the stacked box, and a
    /// row this high sits inside the fit's top margin instead of over the
    /// lines.
    fn paint_compact_legend(&self, painter: &Painter, rect: Rect, lines: &[(String, Color32)]) {
        let font = FontId::proportional(theme::font::TINY);
        let pad = 7.0;
        let swatch = 12.0;
        let entry_gap = 10.0;
        let room = (rect.width() - 2.0 * LEGEND_LEFT - 2.0 * pad).max(60.0);
        let per_name = ((room - entry_gap * (lines.len() as f32 - 1.0))
            / lines.len() as f32
            - swatch
            - 4.0)
            .max(20.0);
        let texts: Vec<(String, Color32)> = lines
            .iter()
            .map(|(name, color)| (elide(painter, name, &font, per_name), *color))
            .collect();
        let galleys: Vec<_> = texts
            .iter()
            .map(|(name, color)| painter.layout_no_wrap(name.clone(), font.clone(), *color))
            .collect();
        let inner: f32 = galleys.iter().map(|galley| galley.size().x + swatch + 4.0).sum::<f32>()
            + entry_gap * (galleys.len() as f32 - 1.0);
        let width = (inner + 2.0 * pad).min(rect.width() - 2.0 * LEGEND_LEFT);
        let box_rect = Rect::from_min_size(
            pos2(rect.left() + LEGEND_LEFT, self.legend_top(rect)),
            vec2(width, COMPACT_LEGEND_HEIGHT),
        );
        painter.rect_filled(box_rect, 3.0, theme::PANEL);
        let mut x = box_rect.min.x + pad;
        let center = box_rect.center().y;
        for ((_, color), galley) in texts.iter().zip(galleys) {
            painter.line_segment([pos2(x, center), pos2(x + swatch, center)], Stroke::new(2.0, *color));
            x += swatch + 4.0;
            let width = galley.size().x;
            let height = galley.size().y;
            painter.galley(pos2(x, center - height / 2.0), galley, *color);
            x += width + entry_gap;
        }
    }
}

/// The legend's shape in a pane: one line per entry, one row, or nothing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LegendLayout {
    Stacked,
    Compact,
    Hidden,
}

/// `text` cut with an ellipsis so it is at most `max_width` points wide.
fn elide(painter: &Painter, text: &str, font: &FontId, max_width: f32) -> String {
    let full = painter.layout_no_wrap(text.to_owned(), font.clone(), theme::TEXT_DIM);
    if full.size().x <= max_width {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    for keep in (0..chars.len()).rev() {
        let mut short: String = chars[..keep].iter().collect();
        short.push('…');
        let width = painter.layout_no_wrap(short.clone(), font.clone(), theme::TEXT_DIM).size().x;
        if width <= max_width {
            return short;
        }
    }
    "…".to_owned()
}

/// Paint a profile line: each run is a polyline of (station, elevation).
fn paint_profile_line(
    painter: &Painter,
    rect: Rect,
    cam: &Camera,
    exaggeration: f64,
    line: &ProfileLine,
    color: Color32,
    width: f32,
) {
    for run in &line.runs {
        if run.len() < 2 {
            continue;
        }
        let screen: Vec<Pos2> =
            run.iter().map(|&(station, elevation)| cam.world_to_screen(Point::new(elevation * exaggeration, station), rect)).collect();
        painter.add(Shape::line(screen, Stroke::new(width, color)));
    }
}

/// One row of the PVI table as its widgets need it: the model's numbers, to
/// compare an edited cell against, and the read-only text.
struct RowSummary {
    index: usize,
    station: f64,
    elevation: f64,
    grade_in: Option<f64>,
    grade_out: Option<f64>,
    kind: Option<String>,
    length: f64,
    k: f64,
}

impl RowSummary {
    fn of(row: &ProfilePviRow) -> Self {
        let (kind, length, k) = match &row.pvi.curve {
            Some(curve) => (Some(curve.kind.to_owned()), curve.length, curve.k),
            None => (None, 0.0, 0.0),
        };
        Self {
            index: row.index,
            station: row.pvi.station,
            elevation: row.pvi.elevation,
            grade_in: row.pvi.grade_in,
            grade_out: row.pvi.grade_out,
            kind,
            length,
            k,
        }
    }
}

/// A cell edit the table picked up this frame, applied once the row is
/// drawn so the session is not changed in the middle of the widgets.
#[derive(Debug, Clone, Copy, PartialEq)]
enum TableEdit {
    Station(usize, f64),
    Elevation(usize, f64),
    Length(usize, f64),
    K(usize, f64),
}

/// The selected PVI label's two lines, station first, both to three
/// decimals as the user's example shows them.
fn pvi_label_texts(station: f64, elevation: f64) -> (String, String) {
    (format!("STA: {}", format_station(station, 2)), format!("Elev: {elevation:.3}"))
}

/// Where a PVI label goes, in screen points: a box centred over the PVI,
/// four line heights above it, with the two lines' rotated pivots starting
/// inside its bottom edge, and a leader from the PVI up to the box.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PviLabelLayout {
    min: Pos2,
    max: Pos2,
    sta_at: Pos2,
    elev_at: Pos2,
    leader: [Pos2; 2],
}

fn pvi_label_layout(at: Pos2, sta_size: Vec2, elev_size: Vec2) -> PviLabelLayout {
    const PAD: f32 = 3.0;
    const GAP: f32 = 2.0;
    let line_h = sta_size.y.max(elev_size.y);
    let width = sta_size.y + GAP + elev_size.y + 2.0 * PAD;
    let depth = sta_size.x.max(elev_size.x) + 2.0 * PAD;
    let bottom = at.y - 4.0 * line_h;
    let left = at.x - width / 2.0;
    PviLabelLayout {
        min: pos2(left, bottom - depth),
        max: pos2(left + width, bottom),
        sta_at: pos2(left + PAD, bottom - PAD),
        elev_at: pos2(left + PAD + sta_size.y + GAP, bottom - PAD),
        leader: [at, pos2(at.x, bottom)],
    }
}

fn grade_text(grade: Option<f64>) -> String {
    grade.map_or_else(|| "-".to_owned(), |g| format!("{:.2}", g * 100.0))
}

fn mono(text: &str) -> RichText {
    RichText::new(text).size(theme::font::SMALL).monospace()
}

/// A station cell: shown as the profile shows stations, and typed as one
/// ("1+234.50") or as plain metres ("1234.5").
fn station_value(value: &mut f64) -> egui::DragValue<'_> {
    egui::DragValue::new(value)
        .speed(0.05)
        .update_while_editing(false)
        .custom_formatter(|v, _| format_station(v, 2))
        .custom_parser(|text| text.replace('+', "").parse::<f64>().ok().filter(|v| v.is_finite()))
}

fn elevation_value(value: &mut f64) -> egui::DragValue<'_> {
    egui::DragValue::new(value).speed(0.02).min_decimals(3).update_while_editing(false)
}

fn length_value(value: &mut f64) -> egui::DragValue<'_> {
    egui::DragValue::new(value).speed(0.1).min_decimals(2).update_while_editing(false)
}

fn k_value(value: &mut f64) -> egui::DragValue<'_> {
    egui::DragValue::new(value).speed(0.1).min_decimals(2).update_while_editing(false)
}

/// Whether a cell's widget finished an edit this frame: a drag that was
/// released, or typed text that was accepted. A drag still in progress
/// leaves its value for the release, so one drag is one undo step.
///
/// egui re-parses a cell's rounded text when focus is lost, so a cell that
/// was only clicked comes back rounded; a value within half a unit of the
/// last displayed decimal (`decimals`) of the model is that, not an edit.
fn committed(response: &egui::Response, value: f64, model: f64, decimals: i32) -> bool {
    differs(value, model, decimals)
        && !response.dragged()
        && (response.changed() || response.drag_stopped() || response.lost_focus())
}

fn differs(value: f64, model: f64, decimals: i32) -> bool {
    (value - model).abs() > 0.5 * 10f64.powi(-decimals)
}

/// The grips to draw from `grips` and their screen positions: every PVI
/// grip, and a curve-length grip only when it stands at least
/// [`CURVE_GRIP_GAP`] points clear of every PVI grip and of the
/// curve-length grips kept before it. A crowded curve end is left out
/// rather than drawn over its neighbours; `always` (the grip being dragged)
/// is kept whatever the crowding.
fn uncrowded_grips(grips: &[(Grip, Pos2)], always: Option<Grip>) -> Vec<(Grip, Pos2)> {
    let mut drawn: Vec<(Grip, Pos2)> = Vec::with_capacity(grips.len());
    for &(grip, at) in grips.iter().filter(|(grip, _)| matches!(grip, Grip::Pvi { .. })) {
        drawn.push((grip, at));
    }
    for &(grip, at) in grips {
        if !matches!(grip, Grip::CurveLength { .. }) {
            continue;
        }
        let room = drawn.iter().all(|(_, other)| other.distance(at) >= CURVE_GRIP_GAP);
        if room || always == Some(grip) {
            drawn.push((grip, at));
        }
    }
    drawn
}

/// One value the PVI table sets for a curve.
#[derive(Debug, Clone, Copy, PartialEq)]
enum CurveValue {
    Length(f64),
    K(f64),
}

/// The profile's tool strip: what an armed tool waits for.
const ADD_PVI_HINT: &str = "Add PVI: click the profile where it goes. Esc cancels.";
const CURVE_ASK_HINT: &str = "Add curve: type a length or a K and press Enter. Blank: the longest of 50, 25, 10 or 5 m that fits. Esc cancels.";
/// The Add curve ask's Length field, so opening the ask can hand it the
/// keyboard.
const CURVE_ASK_FIELD: &str = "profile-curve-ask-length";
/// Its K field, for the same after a refused K.
const CURVE_ASK_K_FIELD: &str = "profile-curve-ask-k";

/// The Add curve ask's typed values. Blank both uses the fitting default;
/// filling both is refused, so a number always means one thing.
#[derive(Debug, Default, Clone, PartialEq)]
struct CurveAsk {
    length: String,
    k: String,
}

impl CurveAsk {
    /// The value typed, or `None` for the fitting default, or the reason
    /// the typed value can't be used.
    fn value(&self) -> Result<Option<CurveValue>, String> {
        let length = self.length.trim();
        let k = self.k.trim();
        match (length.is_empty(), k.is_empty()) {
            (true, true) => Ok(None),
            (false, false) => Err("Fill only one of Length and K".into()),
            (false, true) => curve_number(length, "length").map(|value| Some(CurveValue::Length(value))),
            (true, false) => curve_number(k, "K").map(|value| Some(CurveValue::K(value))),
        }
    }
}

/// A typed curve length or K: a finite number above zero.
fn curve_number(text: &str, what: &str) -> Result<f64, String> {
    let value: f64 = text.parse().map_err(|_| format!("'{text}' is not a number for the {what}"))?;
    if !(value.is_finite() && value > 0.0) {
        return Err(format!("The {what} must be a number above 0"));
    }
    Ok(value)
}

/// The grades entering and leaving PVI `index` (fractions).
fn grades(pvis: &[Pvi], index: usize) -> (f64, f64) {
    let (a, p, b) = (pvis[index - 1], pvis[index], pvis[index + 1]);
    let g1 = (p.elevation - a.elevation) / (p.station - a.station);
    let g2 = (b.elevation - p.elevation) / (b.station - p.station);
    (g1, g2)
}

/// The curve at a PVI with a new length or K, keeping its kind, as
/// `RD_PROFELEMENTS` does: a parabola stores the length or K, a circular
/// curve the length (K gives it that length from the grade change), and an
/// unsymmetric curve's two lengths are scaled to the new total.
fn curve_with_value(curve: VCurve, value: CurveValue, g1: f64, g2: f64) -> Result<VCurve, String> {
    let dg = g2 - g1;
    let (lin, lout) = match curve {
        VCurve::Parabola { length: Some(length), .. } => (length / 2.0, length / 2.0),
        VCurve::Parabola { k: Some(k), .. } => {
            let length = k * (dg * 100.0).abs();
            (length / 2.0, length / 2.0)
        }
        VCurve::Parabola { .. } => return Err("The curve has no length or K to change".into()),
        VCurve::Unsymmetric { length_in, length_out } => (length_in, length_out),
        VCurve::Circular { length: Some(length), .. } => (length / 2.0, length / 2.0),
        VCurve::Circular { radius: Some(radius), .. } => {
            let length = radius * (g2.atan() - g1.atan()).abs();
            (length / 2.0, length / 2.0)
        }
        VCurve::Circular { .. } => return Err("The curve has no length or radius to change".into()),
    };
    let length = match value {
        CurveValue::Length(length) => length,
        CurveValue::K(k) => {
            if dg.abs() < 1e-12 {
                return Err("The grades either side of the PVI are the same, so K gives no length; change the length instead".into());
            }
            let length = k * (dg * 100.0).abs();
            if !(length.is_finite() && length > 0.0) {
                return Err(format!("K {k} gives no length: use a number above 0"));
            }
            length
        }
    };
    if !(length.is_finite() && length > 0.0) {
        return Err("A curve length must be a number above 0".into());
    }
    Ok(match curve {
        VCurve::Parabola { .. } => match value {
            CurveValue::Length(length) => VCurve::Parabola { length: Some(length), k: None },
            CurveValue::K(k) => VCurve::Parabola { length: None, k: Some(k) },
        },
        VCurve::Circular { .. } => VCurve::Circular { length: Some(length), radius: None },
        VCurve::Unsymmetric { .. } => {
            let total = lin + lout;
            if !(total.is_finite() && total > 0.0) {
                return Err("The curve has no length to scale".into());
            }
            let new_lin = lin * length / total;
            VCurve::Unsymmetric { length_in: new_lin, length_out: length - new_lin }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use civil_engine::alignment::build::{self, Pi};
    use civil_engine::alignment::AlignmentData;
    use civil_engine::profile::{Pvi, ProfileData, Source, VCurve};
    use eframe::egui::{pos2, Rect};

    /// A fresh project folder for one test, removed when the test's thread
    /// ends even if it panics.
    fn temp(tag: &str) -> Project {
        let root = civil_engine::test_support::TempDir::new(&format!("editor-profile-{tag}"));
        Project::new("P", root.path())
    }

    fn line(name: &str, from: (f64, f64), to: (f64, f64)) -> AlignmentData {
        let pis = [Pi::new(Point::new(from.0, from.1), None), Pi::new(Point::new(to.0, to.1), None)];
        AlignmentData { name: Some(name.into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
    }

    /// A line, a curve and a line: stations run 0 to about 200 m.
    fn curved(name: &str) -> AlignmentData {
        let pis = [
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(0.0, 100.0), Some(50.0)),
            Pi::new(Point::new(100.0, 100.0), None),
        ];
        AlignmentData { name: Some(name.into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
    }

    fn design(name: &str, alignment: &str, pvis: Vec<Pvi>) -> ProfileData {
        ProfileData { name: name.into(), alignment: alignment.into(), pvis, ..Default::default() }
    }

    fn ground(name: &str, alignment: &str, surface: &str, pvis: Vec<Pvi>) -> ProfileData {
        ProfileData {
            name: name.into(),
            alignment: alignment.into(),
            source: Source::Surface { surface: surface.into(), offset: 0.0 },
            pvis,
            ..Default::default()
        }
    }

    fn rect() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 400.0))
    }

    /// Save a surface named `Ground`: the tilted plane
    /// `z = 100 + 0.02·(N+50) + 0.01·(E+50)` on a jittered 10 m grid from
    /// -50 to 250 m, as the plugin's `Project::save_surface` writes one. The
    /// window reads it back through `Project::surfaces`.
    fn save_ground_surface(p: &Project) {
        use civil_engine::surface::{Definition, SurfaceData, SurfaceStyle, Tin};
        let z = |n: f64, e: f64| 100.0 + 0.02 * (n + 50.0) + 0.01 * (e + 50.0);
        let mut pts = Vec::new();
        for i in 0..=30 {
            for j in 0..=30 {
                let (n, e) = (
                    i as f64 * 10.0 - 50.0 + ((i * 7 + j * 3) % 5) as f64 * 0.37,
                    j as f64 * 10.0 - 50.0 + ((i * 3 + j * 5) % 7) as f64 * 0.21,
                );
                pts.push((Point::new(n, e), z(n, e)));
            }
        }
        let (tin, _) = Tin::build(&pts, &[], 500.0, 180.0).unwrap();
        let surface = SurfaceData {
            name: "Ground".into(),
            desc: None,
            definition: Definition::Tin,
            style: SurfaceStyle::default(),
            edits: Vec::new(),
            boundaries: Vec::new(),
            base: None,
            tin,
        };
        let dir = p.dir.join("surface");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Ground.json"), serde_json::to_string(&surface).unwrap()).unwrap();
    }

    /// A 180 m straight alignment with a ground profile and one design
    /// profile with a 20 m crest curve.
    fn project_with_one_design(tag: &str) -> Project {
        let p = temp(tag);
        p.save_alignment(&line("Main", (0.0, 0.0), (0.0, 180.0))).unwrap();
        p.save_profile(&ground("EG", "Main", "Ground", vec![Pvi::new(0.0, 100.0), Pvi::new(180.0, 100.0)]))
            .unwrap();
        p.save_profile(&design(
            "FG",
            "Main",
            vec![
                Pvi::new(0.0, 100.0),
                Pvi { station: 50.0, elevation: 102.0, curve: Some(VCurve::Parabola { length: Some(20.0), k: None }) },
                Pvi::new(100.0, 100.0),
            ],
        ))
        .unwrap();
        p
    }

    #[test]
    fn one_design_profile_opens_with_its_ground() {
        let p = project_with_one_design("one");
        let pane = ProfilePane::open(&p, "Main");
        assert_eq!(pane.designs, ["FG"]);
        assert_eq!(pane.selected.as_deref(), Some("FG"));
        assert!(!pane.has_choice());
        assert!(pane.message.is_none());
        let view = pane.view.as_ref().expect("the design view");
        assert_eq!(view.name, "FG");
        assert_eq!(view.pvis.len(), 3);
        assert_eq!(pane.ground.as_ref().map(|g| g.name.as_str()), Some("EG"));
        assert_eq!(pane.bounds(), Some((Point::new(1000.0, 0.0), Point::new(1018.0, 180.0))));
    }

    #[test]
    fn several_design_profiles_ask_first_and_then_show_the_pick() {
        let p = project_with_one_design("several");
        p.save_profile(&design("Building line", "Main", vec![Pvi::new(0.0, 99.0), Pvi::new(180.0, 99.0)]))
            .unwrap();
        let mut pane = ProfilePane::open(&p, "Main");
        assert_eq!(pane.designs, ["Building line", "FG"]);
        assert!(pane.has_choice(), "several design profiles ask which");
        assert_eq!(pane.selected, None);
        assert!(pane.view.is_none());
        assert!(pane.message.as_deref().unwrap().contains("several design profiles"));

        pane.choose(&p, "FG");
        assert!(!pane.has_choice());
        assert_eq!(pane.selected.as_deref(), Some("FG"));
        assert_eq!(pane.view.as_ref().map(|v| v.name.as_str()), Some("FG"));
        assert!(pane.message.is_none());
        // The ground is still drawn under the chosen design.
        assert_eq!(pane.ground.as_ref().map(|g| g.name.as_str()), Some("EG"));
    }

    /// Draw the canvas's start card, the side column's message and the
    /// table, as the window does. Returns whether the card's button is
    /// drawn, how many times "No design profile on" is written, and whether
    /// the table shows its quiet "No PVIs yet." line.
    fn drawn_card(pane: &mut ProfilePane, p: &Project) -> (bool, usize, bool) {
        control::enable_registry();
        let ctx = egui::Context::default();
        let mut texts = Vec::new();
        for _ in 0..2 {
            control::frame_start();
            let mut output = ctx.run_ui(egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))), ..Default::default() }, |ui| {
                pane.start_card(ui, Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 500.0)), p);
                pane.message_panel(ui);
                pane.table(ui, "PVIs");
            });
            output.textures_delta.clear();
            texts = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                })
                .collect();
        }
        control::frame_start();
        let button = control::test_shown_controls().iter().any(|c| c.name == "Start a design profile");
        let said = texts.iter().filter(|t| t.contains("No design profile on")).count();
        (button, said, texts.iter().any(|t| t == "No PVIs yet."))
    }

    #[test]
    fn an_alignment_with_no_profiles_says_so_and_draws_nothing() {
        let p = temp("none");
        p.save_alignment(&line("Main", (0.0, 0.0), (0.0, 100.0))).unwrap();
        let mut pane = ProfilePane::open(&p, "Main");
        assert!(pane.designs.is_empty());
        assert!(pane.view.is_none());
        assert!(pane.ground.is_none());
        // One message, on the canvas, with the button; a second line says
        // where the ground profile is made. No typed command, no copies.
        assert!(pane.message.is_none(), "{:?}", pane.message);
        let (title, ground) = pane.start_lines().expect("the start card");
        assert_eq!(title, "No design profile on 'Main' yet.");
        let ground = ground.expect("no ground profile either");
        assert!(ground.contains("Road Design › Profiles › New Profile › Ground Profile from Surface") && !ground.contains("RD_"), "{ground}");
        assert_eq!(pane.bounds(), None);
        assert_eq!(drawn_card(&mut pane, &p), (true, 1, true), "the card's button, the message once, the table's quiet line");

        // With nothing to frame, Fit leaves the camera as it was.
        let camera = pane.camera;
        pane.fit(rect());
        assert_eq!(pane.camera, camera);
    }

    #[test]
    fn ground_only_still_draws_and_names_the_missing_design() {
        let p = temp("ground-only");
        p.save_alignment(&line("Main", (0.0, 0.0), (0.0, 180.0))).unwrap();
        p.save_profile(&ground("EG", "Main", "Ground", vec![Pvi::new(0.0, 100.0), Pvi::new(180.0, 102.0)]))
            .unwrap();
        let mut pane = ProfilePane::open(&p, "Main");
        assert!(pane.designs.is_empty());
        assert!(pane.view.is_none());
        let ground = pane.ground.as_ref().expect("the ground line");
        assert_eq!(ground.name, "EG");
        assert!(pane.message.is_none());
        assert_eq!(pane.start_lines(), Some(("No design profile on 'Main' yet.".to_owned(), None)), "the ground is there: one line");
        assert_eq!(drawn_card(&mut pane, &p), (true, 1, true));
        // Once a design profile exists the card is gone.
        pane.begin_new_design(&p);
        assert!(pane.create_design(&p));
        assert_eq!(pane.start_lines(), None);
        assert_eq!(drawn_card(&mut pane, &p), (false, 0, false));
        assert_eq!(pane.bounds(), Some((Point::new(1000.0, 0.0), Point::new(1020.0, 180.0))));
    }

    #[test]
    fn a_plan_edit_re_samples_the_ground_along_the_edited_alignment() {
        let p = temp("follow-plan");
        p.save_alignment(&line("Main", (20.0, 20.0), (20.0, 160.0))).unwrap();
        save_ground_surface(&p);
        p.save_profile(&ground("EG", "Main", "Ground", vec![Pvi::new(0.0, 100.0), Pvi::new(140.0, 100.0)]))
            .unwrap();
        p.save_profile(&design("FG", "Main", vec![Pvi::new(0.0, 100.0), Pvi::new(140.0, 100.0)])).unwrap();
        let mut pane = ProfilePane::open(&p, "Main");
        let stored = pane.ground.clone().expect("the stored ground");
        assert!(!pane.ground_revised());
        let stored_file = std::fs::read(p.dir.join("profile").join("Main").join("EG.json")).unwrap();

        // The plan edit moves the alignment from N 20 to N 40: the plane
        // rises 0.40 m there. The pane's ground follows the edited geometry.
        let moved = Alignment::new(&line("Main", (40.0, 20.0), (40.0, 160.0))).unwrap();
        assert!(pane.follow_plan(&p, &moved), "the ground's surface is in the project");
        assert!(pane.ground_revised());
        let revised = pane.ground.as_ref().expect("the revised ground");
        // z = 100 + 0.02·(N + 50) + 0.01·(E + 50) at the alignment's start.
        let expected = 100.0 + 0.02 * 90.0 + 0.01 * 70.0;
        assert!((revised.runs[0][0].1 - expected).abs() < 1e-6, "{} vs {expected}", revised.runs[0][0].1);
        assert_ne!(revised.runs, stored.runs, "the stored ground did not follow the edit");
        assert!(
            pane.legend_lines().iter().any(|(name, _)| name == "EG (unsaved plan)"),
            "the revised ground is not marked unsaved"
        );
        // Nothing was written: a plan edit stays in the window until Save.
        assert_eq!(std::fs::read(p.dir.join("profile").join("Main").join("EG.json")).unwrap(), stored_file);
        // The design profile is untouched.
        assert!(!pane.has_unsaved());

        // An undo back to the saved geometry puts the stored ground back.
        pane.restore_ground();
        assert!(!pane.ground_revised());
        assert_eq!(pane.ground, Some(stored));
        assert!(pane.legend_lines().iter().any(|(name, _)| name == "EG"));
    }

    #[test]
    fn a_ground_whose_surface_is_missing_is_left_as_it_is() {
        let p = project_with_one_design("follow-missing");
        let mut pane = ProfilePane::open(&p, "Main");
        let stored = pane.ground.clone().expect("the stored ground");
        let moved = Alignment::new(&line("Main", (10.0, 0.0), (10.0, 180.0))).unwrap();
        assert!(!pane.follow_plan(&p, &moved), "no surface named Ground is in the project");
        assert!(!pane.ground_revised());
        assert_eq!(pane.ground, Some(stored));
    }

    #[test]
    fn exaggeration_scales_elevation_but_not_station() {
        let p = project_with_one_design("exaggeration");
        let mut pane = ProfilePane::open(&p, "Main");
        pane.exaggeration = 10.0;
        assert_eq!(pane.profile_point(100.0, 2.0), Point::new(20.0, 100.0));
        pane.fit(rect());
        let at = |station, elevation| pane.screen(rect(), station, elevation);
        let station_metre = (at(100.0, 50.0) - at(101.0, 50.0)).length();
        let elevation_metre = (at(100.0, 50.0) - at(100.0, 51.0)).length();
        assert!((elevation_metre - 10.0 * station_metre).abs() < 1e-3, "{elevation_metre} vs {station_metre}");

        // Doubling the exaggeration doubles the drawn rise; the fit keeps
        // the design in view.
        pane.exaggeration = 20.0;
        pane.fit(rect());
        let at = |station, elevation| pane.screen(rect(), station, elevation);
        let doubled = (at(100.0, 50.0) - at(100.0, 51.0)).length();
        assert!((doubled - 20.0 * (at(100.0, 50.0) - at(101.0, 50.0)).length()).abs() < 1e-3);
    }

    #[test]
    fn the_exaggeration_pick_fills_about_sixty_percent_of_the_height() {
        let size = vec2(800.0, 400.0);
        // 708 of the 800 points carry the stations (the fit's margins), and
        // 308 of the 400 the elevations.
        // A flat street: 1000 m long, 2 m of rise is 1.4 points at 1x. Even
        // 100x reaches only 35 %, and it is the nearest there is.
        assert_eq!(pick_exaggeration(1000.0, 2.0, size), 100.0);
        // 1000 m and 10 m: 20x draws 142 points (35 %), 50x 354 (over the
        // room), so 20x.
        assert_eq!(pick_exaggeration(1000.0, 10.0, size), 20.0);
        // 1000 m and 6 m: 50x draws 212 points, 53 %.
        assert_eq!(pick_exaggeration(1000.0, 6.0, size), 50.0);
        // 500 m and 30 m: 42 points at 1x; 5x is 53 %, 10x would not fit.
        assert_eq!(pick_exaggeration(500.0, 30.0, size), 5.0);
        // 200 m and 30 m: 106 points at 1x; 2x is 53 %.
        assert_eq!(pick_exaggeration(200.0, 30.0, size), 2.0);
        // A wall: 50 m and 60 m does not fit at 1x either; 1x is the least.
        assert_eq!(pick_exaggeration(50.0, 60.0, size), 1.0);
        // Nothing to measure keeps the default.
        assert_eq!(pick_exaggeration(1000.0, 0.0, size), DEFAULT_EXAGGERATION);
        assert_eq!(pick_exaggeration(0.0, 5.0, size), DEFAULT_EXAGGERATION);
        assert_eq!(pick_exaggeration(f64::NAN, 5.0, size), DEFAULT_EXAGGERATION);
        assert_eq!(pick_exaggeration(1000.0, 5.0, vec2(0.0, 0.0)), DEFAULT_EXAGGERATION);
        // Every answer is one of the steps, and the profile it draws keeps
        // the stations at full width (the height never decides the scale)
        // unless 1x itself is too tall.
        for (stations, elevations) in [(50.0, 0.3), (120.0, 4.0), (800.0, 45.0), (3000.0, 12.0), (20000.0, 300.0)] {
            for size in [vec2(800.0, 400.0), vec2(1276.0, 300.0), vec2(1600.0, 800.0)] {
                let picked = pick_exaggeration(stations, elevations, size);
                assert!(EXAGGERATION_STEPS.contains(&picked), "{picked}");
                let avail_w = f64::from(size.x - 92.0);
                let avail_h = f64::from(size.y - 92.0);
                let height = elevations * picked * avail_w / stations;
                assert!(height <= avail_h || picked == 1.0, "{stations} {elevations} {size:?}: {picked}x is {height} high");
                // The next step up is no nearer to 60 %, or does not fit.
                if let Some(next) = EXAGGERATION_STEPS.iter().copied().find(|s| *s > picked) {
                    let up = elevations * next * avail_w / stations;
                    let near = |h: f64| (h / f64::from(size.y) / FIT_FILL).ln().abs();
                    assert!(up > avail_h || near(up) >= near(height), "{stations} {elevations} {size:?}: {next}x is nearer");
                }
            }
        }
    }

    #[test]
    fn the_canvas_picks_the_exaggeration_on_open_and_on_fit_and_keeps_a_typed_one() {
        let p = project_with_one_design("exaggeration-pick");
        let mut pane = ProfilePane::open(&p, "Main");
        let (min, max) = pane.bounds().expect("lines to frame");
        let want = pick_exaggeration(max.e - min.e, (max.n - min.n) / pane.exaggeration(), rect().size());
        let ctx = egui::Context::default();
        canvas_frame(&ctx, &mut pane, Vec::new(), 0.0);
        assert_eq!(pane.exaggeration(), want, "chosen on open");
        // The drawn lines fill the height as the pick promised: no more than
        // the room between the margins.
        let (min, max) = pane.bounds().unwrap();
        let drawn = (max.n - min.n) * pane.camera.scale;
        assert!(drawn <= f64::from(rect().height() - 2.0 * FIT_MARGIN) + 1e-6, "{drawn}");

        // A typed value stays: over the refit its own change asks for, and
        // over a resize.
        let typed = if want == 2.0 { 5.0 } else { 2.0 };
        pane.exaggeration = typed;
        pane.exaggeration_typed = true;
        pane.fitted = false;
        canvas_frame(&ctx, &mut pane, Vec::new(), 0.1);
        assert_eq!(pane.exaggeration(), typed, "a typed value is kept");
        pane.fit_size = vec2(1.0, 1.0);
        canvas_frame(&ctx, &mut pane, Vec::new(), 0.2);
        assert_eq!(pane.exaggeration(), typed, "a resize keeps a typed value");

        // Fit chooses again.
        pane.request_fit();
        canvas_frame(&ctx, &mut pane, Vec::new(), 0.3);
        assert_eq!(pane.exaggeration(), want, "Fit chooses again");
        // And from then on a resize follows the size.
        pane.exaggeration = typed;
        pane.fit_size = vec2(1.0, 1.0);
        canvas_frame(&ctx, &mut pane, Vec::new(), 0.4);
        assert_eq!(pane.exaggeration(), want, "not typed: chosen again with the new size");
    }

    #[test]
    fn station_at_x_uses_the_fitted_camera() {
        let p = project_with_one_design("station-x");
        let mut pane = ProfilePane::open(&p, "Main");
        pane.fit(rect());
        let center_station = pane.camera.center.e;
        assert!((pane.station_at_x(rect().center().x, rect()) - center_station).abs() < 1e-6);
        let left = pane.station_at_x(rect().left(), rect());
        let right = pane.station_at_x(rect().right(), rect());
        assert!(left < center_station && center_station < right);
    }

    #[test]
    fn the_station_path_maps_plan_points_both_ways_on_a_line() {
        let p = temp("path-line");
        p.save_alignment(&line("Main", (0.0, 0.0), (0.0, 100.0))).unwrap();
        let view = AlignmentView::build(&p, "Main", None).unwrap();
        let path = StationPath::from_view(&view);
        assert!(path.point_at(0.0).is_some());
        assert_eq!(path.point_at(0.0), Some(Point::new(0.0, 0.0)));
        assert_eq!(path.point_at(100.0), Some(Point::new(0.0, 100.0)));
        assert_eq!(path.point_at(101.0), None);
        let (station, distance) = path.nearest(Point::new(0.0, 40.0)).unwrap();
        assert!((station - 40.0).abs() < 1e-9 && distance < 1e-9);
        // Off to the side: same station, the distance is reported.
        let (station, distance) = path.nearest(Point::new(5.0, 40.0)).unwrap();
        assert!((station - 40.0).abs() < 1e-9 && (distance - 5.0).abs() < 1e-9);
    }

    #[test]
    fn the_station_path_follows_a_curve() {
        let p = temp("path-curve");
        let data = curved("Main");
        p.save_alignment(&data).unwrap();
        let view = AlignmentView::build(&p, "Main", None).unwrap();
        let path = StationPath::from_view(&view);
        let alignment = civil_engine::alignment::Alignment::new(&data).unwrap();
        for station in [0.0, 50.0, 100.0, 120.0, 150.0, 170.0] {
            let on = alignment.point_at_station(station).unwrap();
            let mapped = path.point_at(station).expect("on the path");
            assert!(mapped.distance(on) < 2e-3, "station {station}: {:?} vs {:?}", mapped, on);
            let (back, distance) = path.nearest(on).unwrap();
            assert!((back - station).abs() < 0.01, "station {station} came back as {back}");
            assert!(distance < 2e-3);
        }
    }

    #[test]
    fn grid_steps_keep_labels_apart_at_any_zoom() {
        // 880 m across a short pane at 0.8 points per metre: about 11
        // labels fit, so the step must be at least 64 points wide.
        let step = grid_step(880.0, 0.8, MIN_STATION_LABEL_PX);
        assert!(step * 0.8 >= MIN_STATION_LABEL_PX as f64, "step {step}");
        // Zoomed in four times the labels thin out, not crowd.
        let near = grid_step(880.0, 3.2, MIN_STATION_LABEL_PX);
        assert!(near * 3.2 >= MIN_STATION_LABEL_PX as f64, "step {near}");
        assert!(near < step);
        // Elevation labels: 13 m of drawn height in 70 points is ~5.4
        // points per metre; a 24-point line height sets the step.
        let z = grid_step(13.0, 70.0 / 13.0, MIN_ELEVATION_LABEL_PX);
        assert!(z * (70.0 / 13.0) >= MIN_ELEVATION_LABEL_PX as f64, "step {z}");
        // A span too short for two labels still gets one label, and its
        // step keeps the minimum spacing instead of shrinking to the span:
        // 2.8 m at 8 points per metre is under three 24-point steps, so
        // the step widens to 5 m (576 and 578 do not crowd).
        let one = grid_step(2.8, 8.0, MIN_ELEVATION_LABEL_PX);
        assert!(one * 8.0 >= MIN_ELEVATION_LABEL_PX as f64, "{one}");
        assert_eq!(one, 5.0);
        // The same for a small station span: the step leaves the span.
        let tiny = grid_step(10.0, 0.5, MIN_STATION_LABEL_PX);
        assert!(tiny * 0.5 >= MIN_STATION_LABEL_PX as f64, "{tiny}");
        assert_eq!(tiny, 200.0);
        assert_eq!(grid_step(0.0, 1.0, 64.0), 1.0);
    }

    #[test]
    fn a_short_pane_gets_a_compact_legend() {
        let p = project_with_one_design("legend-short");
        let pane = ProfilePane::open(&p, "Main");
        let tall = Rect::from_min_size(pos2(0.0, 0.0), vec2(500.0, 300.0));
        let short = Rect::from_min_size(pos2(0.0, 0.0), vec2(500.0, 76.0));
        let tiny = Rect::from_min_size(pos2(0.0, 0.0), vec2(500.0, 40.0));
        assert_eq!(pane.legend_layout(tall), LegendLayout::Stacked);
        assert_eq!(pane.legend_layout(short), LegendLayout::Compact);
        assert_eq!(pane.legend_layout(tiny), LegendLayout::Hidden);
        // The compact row stays inside the top margin a short pane's fit
        // leaves, instead of covering the lines.
        assert!(pane.legend_height(short) < pane.legend_height(tall));
        assert!(pane.legend_bottom(short) < pane.legend_bottom(tall));
        assert_eq!(pane.legend_height(tiny), 0.0);
    }

    #[test]
    fn the_legend_moves_under_the_tool_strip_while_a_tool_is_armed() {
        let p = project_with_one_design("legend-strip");
        let mut pane = ProfilePane::open(&p, "Main");
        let tall = Rect::from_min_size(pos2(0.0, 40.0), vec2(500.0, 300.0));
        assert_eq!(pane.legend_top(tall), 40.0 + LEGEND_TOP);
        let bottom = pane.legend_bottom(tall);
        pane.adding = true;
        let strip = crate::tool_strip::ToolStrip::rect(tall);
        assert!(pane.legend_top(tall) >= strip.bottom(), "the strip covers the legend");
        assert_eq!(pane.legend_bottom(tall), bottom + crate::tool_strip::HEIGHT);
        pane.adding = false;
        pane.curve_ask = Some(CurveAsk::default());
        assert!(pane.legend_top(tall) >= strip.bottom(), "the ask's strip covers the legend");
    }

    #[test]
    fn nice_steps_are_round_numbers() {
        assert_eq!(nice_step(1000.0, 8), 100.0);
        assert_eq!(nice_step(8.0, 8), 1.0);
        assert_eq!(nice_step(2.5, 5), 0.5);
        assert_eq!(nice_step(0.0, 8), 1.0);
        assert_eq!(nice_step(f64::NAN, 8), 1.0);
    }

    /// The grip's screen position, as the canvas draws it.
    fn grip_at(pane: &ProfilePane, grip: Grip) -> Pos2 {
        let info = pane.grips.iter().find(|info| info.grip == grip).expect("the grip is drawn");
        pane.screen(rect(), info.station, info.elevation)
    }

    /// The current station and elevation of PVI `index` on the pane.
    fn pvi(pane: &ProfilePane, index: usize) -> (f64, f64) {
        let pvi = pane.view.as_ref().unwrap().pvis[index].pvi.clone();
        (pvi.station, pvi.elevation)
    }

    #[test]
    fn a_design_profile_opens_an_editing_session() {
        let p = project_with_one_design("edit-open");
        let pane = ProfilePane::open(&p, "Main");
        assert!(pane.session.is_some(), "a design profile is editable");
        assert!(pane.view.as_ref().unwrap().can_edit);
        assert!(!pane.has_unsaved());
        // Each PVI, plus the end of the curve at PVI 2.
        assert_eq!(pane.grips.len(), 4);
        assert!(pane.grips.iter().any(|info| info.grip == Grip::CurveLength { index: 1 }));
        assert_eq!(pane.cells.len(), 3);
        assert!(pane.cells[1].has_curve && !pane.cells[0].has_curve);
    }

    #[test]
    fn a_ground_profile_or_none_stays_view_only() {
        let p = temp("edit-ground-only");
        p.save_alignment(&line("Main", (0.0, 0.0), (0.0, 180.0))).unwrap();
        p.save_profile(&ground("EG", "Main", "Ground", vec![Pvi::new(0.0, 100.0), Pvi::new(180.0, 100.0)]))
            .unwrap();
        let mut pane = ProfilePane::open(&p, "Main");
        assert!(pane.designs.is_empty(), "a surface profile is not offered");
        assert!(pane.session.is_none());
        assert!(pane.grips.is_empty());
        // The ground is still drawn, with no design line.
        assert!(pane.ground.is_some() && pane.view.is_none());
        // Nothing is editable through the pane.
        assert!(!pane.delete_selected_pvi());
    }

    #[test]
    fn dragging_a_pvi_grip_previews_live_and_commits_one_undo_step() {
        let p = project_with_one_design("edit-drag-pvi");
        let mut pane = ProfilePane::open(&p, "Main");
        pane.fit(rect());
        let grip = Grip::Pvi { index: 1 };
        let at = grip_at(&pane, grip);
        assert!(pane.start_grip_drag(rect(), at), "the press grabs the grip");
        pane.update_grip_drag(rect(), pane.screen(rect(), 55.0, 103.0));

        let (station, elevation) = pvi(&pane, 1);
        assert!((station - 55.0).abs() < 1e-3, "{station}");
        assert!((elevation - 103.0).abs() < 1e-3, "{elevation}");
        assert!(pane.drag.as_ref().unwrap().values.is_some(), "the live readout has its values");
        assert!(!pane.session.as_ref().unwrap().can_undo(), "a preview is not an undo step yet");

        pane.finish_grip_drag();
        assert!(pane.has_unsaved());
        assert!(pane.session.as_ref().unwrap().can_undo(), "the release commits one step");
        pane.undo();
        assert_eq!(pvi(&pane, 1), (50.0, 102.0));
        pane.redo();
        assert!((pvi(&pane, 1).0 - 55.0).abs() < 1e-3);
    }

    #[test]
    fn dragging_a_curve_length_grip_changes_the_length_and_keeps_the_kind() {
        let p = project_with_one_design("edit-drag-curve");
        let mut pane = ProfilePane::open(&p, "Main");
        pane.fit(rect());
        let grip = Grip::CurveLength { index: 1 };
        assert!(pane.start_grip_drag(rect(), grip_at(&pane, grip)));
        // The curve-length grip reads the pointer's station only.
        pane.update_grip_drag(rect(), pane.screen(rect(), 65.0, 0.0));
        let values = pane.drag.as_ref().unwrap().values.expect("live values");
        assert!((values.curve_length.unwrap() - 30.0).abs() < 1e-3, "{values:?}");
        pane.finish_grip_drag();

        let curve = pane.view.as_ref().unwrap().pvis[1].pvi.curve.clone().expect("the curve stays");
        assert!((curve.length - 30.0).abs() < 1e-3, "{}", curve.length);
        assert_eq!(curve.kind, "Parabola");
        pane.undo();
        assert!((pane.view.as_ref().unwrap().pvis[1].pvi.curve.as_ref().unwrap().length - 20.0).abs() < 1e-3);
    }

    #[test]
    fn a_refused_drag_says_why_and_changes_nothing() {
        let p = project_with_one_design("edit-drag-refused");
        let mut pane = ProfilePane::open(&p, "Main");
        pane.fit(rect());
        let grip = Grip::Pvi { index: 1 };
        assert!(pane.start_grip_drag(rect(), grip_at(&pane, grip)));
        // PVI 2 is at station 100: the drag can't pass it.
        pane.update_grip_drag(rect(), pane.screen(rect(), 120.0, 102.0));
        let error = pane.drag.as_ref().unwrap().error.clone().expect("the refusal is shown");
        assert!(error.contains("pass"), "{error}");
        assert_eq!(pvi(&pane, 1), (50.0, 102.0), "the profile did not move");
        pane.finish_grip_drag();
        assert!(!pane.has_unsaved());
        assert!(!pane.session.as_ref().unwrap().can_undo());
    }

    #[test]
    fn the_add_pvi_tool_inserts_and_selects_a_pvi() {
        let p = project_with_one_design("edit-insert");
        let mut pane = ProfilePane::open(&p, "Main");
        assert!(pane.insert_pvi(70.0, 101.0));
        assert_eq!(pane.view.as_ref().unwrap().pvis.len(), 4);
        assert_eq!(pane.selected_pvi, Some(2), "the new PVI is selected");
        assert_eq!(pane.cells.len(), 4);
        assert!(pane.has_unsaved());
        pane.undo();
        assert_eq!(pane.view.as_ref().unwrap().pvis.len(), 3);

        // Past the profile's end but on the alignment: extends the profile.
        assert!(pane.insert_pvi(120.0, 99.0));
        let view = pane.view.as_ref().unwrap();
        assert_eq!((view.pvis.len(), view.pvis[3].pvi.station), (4, 120.0));
        assert_eq!(view.pvis[3].pvi.curve, None);
        pane.undo();
        assert_eq!(pane.view.as_ref().unwrap().pvis.len(), 3);

        // Off the alignment, and within 1 mm of the first PVI: refused, with
        // the reason.
        assert!(!pane.insert_pvi(200.0, 100.0));
        let error = pane.error.clone().expect("the refusal is shown");
        assert!(error.contains("off the alignment"), "{error}");
        assert!(!pane.insert_pvi(0.0005, 100.0));
        let error = pane.error.clone().expect("the refusal is shown");
        assert!(error.contains("already a PVI"), "{error}");
        assert_eq!(pane.view.as_ref().unwrap().pvis.len(), 3);
    }

    /// Hunt 5, answer 3c: Undo and Redo keep the selected PVI while it is
    /// still there, at its new place when one was added before it.
    #[test]
    fn undo_and_redo_keep_the_selected_pvi() {
        let p = project_with_one_design("edit-undo-keeps-pvi");
        let mut pane = ProfilePane::open(&p, "Main");
        assert!(pane.insert_pvi(20.0, 101.0));
        pane.selected_pvi = Some(3);
        pane.undo();
        assert_eq!(pane.selected_pvi, Some(2), "the PVI at 100 follows to its place");
        pane.redo();
        assert_eq!(pane.selected_pvi, Some(3));
        // The selected PVI is the one taken away by the Undo: no selection.
        pane.selected_pvi = Some(1);
        pane.undo();
        assert_eq!(pane.selected_pvi, None);
    }

    /// Add PVI past either profile end, on the alignment, makes a new first
    /// or last PVI and extends the profile; off the alignment it refuses.
    #[test]
    fn adding_a_pvi_past_the_profile_ends_extends_it() {
        let p = temp("edit-insert-ends");
        p.save_alignment(&line("Main", (0.0, 0.0), (0.0, 180.0))).unwrap();
        p.save_profile(&design("FG", "Main", vec![Pvi::new(20.0, 100.0), Pvi::new(80.0, 101.0)])).unwrap();
        let mut pane = ProfilePane::open(&p, "Main");
        assert!(pane.insert_pvi(5.0, 99.5));
        let view = pane.view.as_ref().unwrap();
        assert_eq!((view.pvis.len(), view.pvis[0].pvi.station), (3, 5.0));
        assert_eq!(view.pvis[0].pvi.curve, None);
        assert_eq!(pane.selected_pvi, Some(0));
        assert!(pane.insert_pvi(120.0, 102.0));
        let view = pane.view.as_ref().unwrap();
        assert_eq!((view.pvis.len(), view.pvis[3].pvi.station), (4, 120.0));
        assert_eq!(view.pvis[3].pvi.curve, None);
        pane.undo();
        pane.undo();
        assert_eq!(pane.view.as_ref().unwrap().pvis.len(), 2);

        // Off the alignment, and an end within 1 mm: refused, nothing changes.
        assert!(!pane.insert_pvi(200.0, 100.0));
        assert!(pane.error.as_deref().unwrap().contains("off the alignment"), "{:?}", pane.error);
        assert!(!pane.insert_pvi(20.0005, 100.0));
        assert!(pane.error.as_deref().unwrap().contains("already a PVI"), "{:?}", pane.error);
        assert_eq!(pane.view.as_ref().unwrap().pvis.len(), 2);
        assert!(!pane.has_unsaved());
    }

    #[test]
    fn deleting_a_pvi_keeps_at_least_two() {
        let p = project_with_one_design("edit-delete");
        let mut pane = ProfilePane::open(&p, "Main");
        assert!(!pane.delete_selected_pvi(), "nothing is selected");
        assert!(pane.error.as_deref().unwrap().contains("Select a PVI"));

        pane.selected_pvi = Some(1);
        assert!(pane.delete_selected_pvi());
        assert_eq!(pane.view.as_ref().unwrap().pvis.len(), 2);
        assert_eq!(pane.selected_pvi, None);

        pane.selected_pvi = Some(0);
        assert!(!pane.delete_selected_pvi());
        assert!(pane.error.as_deref().unwrap().contains("at least 2"));
        assert_eq!(pane.view.as_ref().unwrap().pvis.len(), 2);
    }

    #[test]
    fn adding_and_removing_a_curve() {
        let p = project_with_one_design("edit-curve-tools");
        let mut pane = ProfilePane::open(&p, "Main");
        pane.selected_pvi = Some(1);
        assert!(pane.remove_curve());
        assert!(pane.view.as_ref().unwrap().pvis[1].pvi.curve.is_none());
        assert!(pane.add_curve());
        let curve = pane.view.as_ref().unwrap().pvis[1].pvi.curve.clone().expect("a curve is added");
        assert!((curve.length - 50.0).abs() < 1e-9, "the longest that fits: {}", curve.length);
        assert_eq!(curve.kind, "Parabola");

        // The ends can't take a curve.
        pane.selected_pvi = Some(0);
        assert!(!pane.add_curve());
        assert!(pane.error.as_deref().unwrap().contains("first and last"), "{:?}", pane.error);
        // Nothing selected: the tool says so.
        pane.selected_pvi = None;
        assert!(!pane.remove_curve());
        assert!(pane.error.as_deref().unwrap().contains("Select a PVI"));
    }

    #[test]
    fn add_curve_takes_a_typed_length_or_k() {
        let p = project_with_one_design("edit-curve-typed");
        let mut pane = ProfilePane::open(&p, "Main");
        pane.selected_pvi = Some(1);
        // The fixture's middle PVI starts with a curve.
        assert!(pane.remove_curve());

        // A typed length is used as given, not the fitting default.
        assert!(pane.add_curve_with_length(30.0));
        let curve = pane.view.as_ref().unwrap().pvis[1].pvi.curve.clone().expect("a curve is added");
        assert!((curve.length - 30.0).abs() < 1e-9, "{}", curve.length);
        assert_eq!(curve.kind, "Parabola");

        // A length that doesn't fit the neighbours is refused, and nothing
        // changes.
        assert!(pane.remove_curve());
        assert!(!pane.add_curve_with_length(1000.0));
        assert!(pane.view.as_ref().unwrap().pvis[1].pvi.curve.is_none());

        // K gives the length from the grade change: the fixture's 8 % change
        // gives K 5 a 40 m curve.
        assert!(pane.add_curve_with_k(5.0));
        let curve = pane.view.as_ref().unwrap().pvis[1].pvi.curve.clone().expect("a curve is added");
        assert!((curve.k - 5.0).abs() < 1e-9, "{}", curve.k);
        assert!((curve.length - 40.0).abs() < 1e-6, "{}", curve.length);

        // Values that aren't a number above 0 are refused.
        assert!(!pane.add_curve_with_length(0.0));
        assert!(pane.error.as_deref().unwrap().contains("above 0"), "{:?}", pane.error);
    }

    #[test]
    fn the_add_curve_ask_reads_one_length_or_k() {
        let mut ask = CurveAsk::default();
        assert_eq!(ask.value(), Ok(None), "blank keeps the fitting default");
        ask.length = " 45 ".into();
        assert_eq!(ask.value(), Ok(Some(CurveValue::Length(45.0))));
        ask.length.clear();
        ask.k = "12.5".into();
        assert_eq!(ask.value(), Ok(Some(CurveValue::K(12.5))));
        ask.length = "30".into();
        assert!(ask.value().unwrap_err().contains("only one"));
        ask.k = "abc".into();
        ask.length.clear();
        assert!(ask.value().unwrap_err().contains("not a number"));
        ask.k = "-2".into();
        assert!(ask.value().unwrap_err().contains("above 0"));
    }

    #[test]
    fn the_curve_tools_say_why_they_can_t_run() {
        let p = project_with_one_design("edit-curve-reasons");
        let mut pane = ProfilePane::open(&p, "Main");
        assert_eq!(pane.add_curve_disabled(), Some("Select a PVI first"));
        assert_eq!(pane.remove_curve_disabled(), Some("Select a PVI first"));
        pane.selected_pvi = Some(0);
        assert!(pane.add_curve_disabled().unwrap().contains("first and last"));
        assert!(pane.remove_curve_disabled().unwrap().contains("no curve"));
        pane.selected_pvi = Some(1);
        // The fixture's middle PVI starts with a curve: Remove is the tool.
        assert!(pane.add_curve_disabled().unwrap().contains("already has a curve"));
        assert_eq!(pane.remove_curve_disabled(), None);
        assert!(pane.remove_curve());
        assert_eq!(pane.add_curve_disabled(), None);
        assert!(pane.remove_curve_disabled().unwrap().contains("no curve"));
    }

    #[test]
    fn typed_cells_move_and_shape_the_profile() {
        let p = project_with_one_design("edit-cells");
        let mut pane = ProfilePane::open(&p, "Main");
        assert!(pane.set_station(1, 55.0));
        assert!((pvi(&pane, 1).0 - 55.0).abs() < 1e-9);
        assert!(pane.set_elevation(1, 103.0));
        assert!((pvi(&pane, 1).1 - 103.0).abs() < 1e-9);
        assert!(pane.set_curve_length(1, 24.0));
        let curve = pane.view.as_ref().unwrap().pvis[1].pvi.curve.clone().unwrap();
        assert!((curve.length - 24.0).abs() < 1e-9, "{}", curve.length);
        assert!(pane.set_curve_k(1, 5.0));
        let curve = pane.view.as_ref().unwrap().pvis[1].pvi.curve.clone().unwrap();
        // K 5 over a grade change of 0.1212 is 60.6 m.
        assert!((curve.length - 60.606_060).abs() < 1e-3, "{}", curve.length);

        // A station past its neighbour is refused, and nothing moves.
        assert!(!pane.set_station(1, 120.0));
        assert!(pane.error.as_deref().unwrap().contains("pass"), "{:?}", pane.error);
        assert!((pvi(&pane, 1).0 - 55.0).abs() < 1e-9);
        // The cells go back to what the profile holds after a refusal.
        assert!((pane.cells[1].station - 55.0).abs() < 1e-9);
    }

    #[test]
    fn undo_and_redo_walk_the_session() {
        let p = project_with_one_design("edit-undo");
        let mut pane = ProfilePane::open(&p, "Main");
        assert!(!pane.session.as_ref().unwrap().can_undo());
        assert!(pane.set_elevation(1, 104.0));
        assert!(pane.insert_pvi(75.0, 101.0));
        assert_eq!(pane.view.as_ref().unwrap().pvis.len(), 4);
        pane.undo();
        assert_eq!(pane.view.as_ref().unwrap().pvis.len(), 3);
        pane.undo();
        assert!((pvi(&pane, 1).1 - 102.0).abs() < 1e-9);
        pane.redo();
        assert!((pvi(&pane, 1).1 - 104.0).abs() < 1e-9);
        pane.redo();
        assert_eq!(pane.view.as_ref().unwrap().pvis.len(), 4);
    }

    /// The screen rect of a painted text, so a test can click a widget the
    /// way the window draws it.
    fn painted_text_rect(output: &egui::FullOutput, text: &str) -> Option<Rect> {
        fn find(shape: &Shape, text: &str) -> Option<Rect> {
            match shape {
                Shape::Text(shape) if shape.galley.text() == text => {
                    Some(Rect::from_min_size(shape.pos, shape.galley.size()))
                }
                Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, text)),
                _ => None,
            }
        }
        output.shapes.iter().find_map(|clipped| find(&clipped.shape, text))
    }

    /// One headless frame of the profile's tools column.
    fn tools_frame(ctx: &egui::Context, pane: &mut ProfilePane, events: Vec<egui::Event>, time: f64) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(420.0, 760.0))),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            pane.action_buttons(ui, false, true);
        });
        output.textures_delta.clear();
        output
    }

    /// Click the button labelled `text` in the tools column: find where it
    /// was painted, then move, press and release over it.
    fn click_tools_text(ctx: &egui::Context, pane: &mut ProfilePane, text: &str, time: &mut f64) -> bool {
        let output = tools_frame(ctx, pane, Vec::new(), *time);
        *time += 1.0 / 60.0;
        let Some(rect) = painted_text_rect(&output, text) else { return false };
        let at = rect.center();
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        tools_frame(ctx, pane, vec![egui::Event::PointerMoved(at)], *time);
        *time += 1.0 / 60.0;
        tools_frame(ctx, pane, vec![button(true)], *time);
        *time += 1.0 / 60.0;
        tools_frame(ctx, pane, vec![button(false)], *time);
        *time += 1.0 / 60.0;
        true
    }

    /// One headless frame of the profile canvas, with its response made as
    /// the window makes it and its Labels box drawn.
    fn canvas_frame(ctx: &egui::Context, pane: &mut ProfilePane, events: Vec<egui::Event>, time: f64) {
        let input = egui::RawInput {
            screen_rect: Some(rect()),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let response =
                ui.interact(rect(), egui::Id::new("profile-canvas"), egui::Sense::click_and_drag());
            let painter = ui.painter().with_clip_rect(rect());
            pane.canvas(ui, &painter, rect(), &response, None);
        });
        output.textures_delta.clear();
    }

    /// One headless frame of the profile's action row with its PVI tools,
    /// as the window draws it over the profile.
    fn row_frame(ctx: &egui::Context, pane: &mut ProfilePane, events: Vec<egui::Event>, time: f64) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1400.0, 80.0))),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            ui.horizontal(|ui| {
                pane.action_buttons_with_tools(ui, false, true, Some(false));
            });
        });
        output.textures_delta.clear();
        output
    }

    /// Click the text `text` of the action row, as [`click_tools_text`]
    /// does in the tools column.
    fn click_row_text(ctx: &egui::Context, pane: &mut ProfilePane, text: &str, time: &mut f64) -> bool {
        let output = row_frame(ctx, pane, Vec::new(), *time);
        *time += 1.0 / 60.0;
        let Some(rect) = painted_text_rect(&output, text) else { return false };
        let at = rect.center();
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]] {
            row_frame(ctx, pane, events, *time);
            *time += 1.0 / 60.0;
        }
        true
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }
    }

    /// The one-design profile with a PVI past its end, so PVI 3 (station
    /// 100) is an interior PVI with no curve.
    fn pane_with_a_bare_pvi(tag: &str) -> ProfilePane {
        let p = project_with_one_design(tag);
        let mut pane = ProfilePane::open(&p, "Main");
        assert!(pane.insert_pvi(150.0, 101.0), "{:?}", pane.error);
        pane.select_pvi(2, false);
        assert!(pane.add_curve_disabled().is_none(), "{:?}", pane.add_curve_disabled());
        pane
    }

    #[test]
    fn the_curve_ask_is_in_the_action_row_and_enter_adds() {
        let mut pane = pane_with_a_bare_pvi("curve-ask-row");
        let ctx = egui::Context::default();
        let mut time = 0.0;
        // Closed: the row has no ask, and no strip hint.
        let output = row_frame(&ctx, &mut pane, Vec::new(), time);
        assert!(painted_text_rect(&output, "or K").is_none());
        assert_eq!(pane.tool_hint(), None);

        // Add curve opens the ask beside itself, in the same row, and
        // disarms a waiting Add PVI (one tool at a time).
        pane.adding = true;
        assert!(click_row_text(&ctx, &mut pane, "Add curve", &mut time), "Add curve was not painted");
        assert!(pane.curve_ask.is_some(), "the ask did not open");
        assert!(!pane.adding, "the ask left Add PVI armed");
        assert_eq!(pane.tool_hint(), Some(CURVE_ASK_HINT));
        let output = row_frame(&ctx, &mut pane, Vec::new(), time);
        time += 1.0 / 60.0;
        let button = painted_text_rect(&output, "Add curve").expect("the Add curve button");
        let length = painted_text_rect(&output, "Length").expect("the ask's Length label");
        let add = painted_text_rect(&output, "Add").expect("the ask's Add button");
        let remove = painted_text_rect(&output, "Remove curve").expect("the Remove curve button");
        assert!((length.center().y - button.center().y).abs() < 6.0, "the ask is not in the button's row: {length:?} {button:?}");
        assert!(button.right() < length.left() && add.right() < remove.left(), "the ask is not beside Add curve");
        let cancel = painted_text_rect(&output, "Cancel").expect("the ask's Cancel button");
        assert!(painted_text_rect(&output, "or K").is_some(), "the K field's label");
        assert!(add.right() < cancel.left() && cancel.right() < remove.left(), "{add:?} {cancel:?} {remove:?}");

        // The Length field has the keyboard: type, press Enter, and the
        // curve is in with the ask closed.
        row_frame(&ctx, &mut pane, vec![egui::Event::Text("12".into())], time);
        time += 1.0 / 60.0;
        assert_eq!(pane.curve_ask.as_ref().map(|ask| ask.length.as_str()), Some("12"), "the Length field did not take the keys");
        row_frame(&ctx, &mut pane, vec![key(egui::Key::Enter)], time);
        assert!(pane.curve_ask.is_none(), "Enter did not add: {:?}", pane.error);
        let curve = pane.view.as_ref().unwrap().pvis[2].pvi.curve.clone();
        assert!(curve.as_ref().is_some_and(|c| (c.length - 12.0).abs() < 1e-9), "{curve:?}");
    }

    #[test]
    fn esc_cancels_the_curve_ask_alone_and_save_closes_it() {
        let mut pane = pane_with_a_bare_pvi("curve-ask-esc");
        let ctx = egui::Context::default();
        canvas_frame(&ctx, &mut pane, Vec::new(), 0.0);
        pane.curve_ask = Some(CurveAsk { length: "12".into(), k: String::new() });
        canvas_frame(&ctx, &mut pane, vec![key(egui::Key::Escape)], 0.1);
        assert!(pane.curve_ask.is_none(), "Esc did not cancel the ask");
        assert_eq!(pane.selected_pvi, Some(2), "Esc dropped the PVI the ask was opened on");
        assert_eq!(pane.view.as_ref().unwrap().pvis[2].pvi.curve, None, "Esc added the curve");
        // A second Esc is the canvas's own: it clears the selection.
        canvas_frame(&ctx, &mut pane, vec![key(egui::Key::Escape)], 0.2);
        assert_eq!(pane.selected_pvi, None);

        // The window's Save closes an open ask (it calls this).
        pane.curve_ask = Some(CurveAsk::default());
        pane.close_curve_ask();
        assert!(pane.curve_ask.is_none());
        assert_eq!(pane.tool_hint(), None);
        assert_eq!(pane.error, None, "a blank ask closes without a word");
        // A typed value that was not added is named, not dropped silently.
        pane.curve_ask = Some(CurveAsk { length: String::new(), k: " 30 ".into() });
        pane.close_curve_ask();
        assert_eq!(pane.error.as_deref(), Some("Add curve closed for the save; the typed K 30 was not added."));
    }

    #[test]
    fn an_add_pvi_click_that_cannot_be_used_is_a_miss_on_the_strip() {
        let p = project_with_one_design("add-pvi-miss");
        let mut pane = ProfilePane::open(&p, "Main");
        let ctx = egui::Context::default();
        let mut time = 0.0;
        canvas_frame(&ctx, &mut pane, Vec::new(), time);
        time += 1.0 / 60.0;
        let pvis = pane.view.as_ref().unwrap().pvis.len();
        let click = |pane: &mut ProfilePane, at: Pos2, time: &mut f64| {
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]] {
                canvas_frame(&ctx, pane, events, *time);
                *time += 1.0 / 60.0;
            }
        };

        // Armed: the strip over the profile says what the tool waits for.
        pane.adding = true;
        assert_eq!(pane.tool_hint(), Some(ADD_PVI_HINT));
        // A click inside PVI 2's curve can't take a PVI: the tool stays
        // armed and the reason is on the strip, not in a box with Dismiss.
        let inside = pane.screen(rect(), 50.0, 102.0);
        click(&mut pane, inside, &mut time);
        assert!(pane.adding, "the miss disarmed Add PVI");
        assert_eq!(pane.view.as_ref().unwrap().pvis.len(), pvis, "the miss added a PVI");
        assert_eq!(pane.error, None, "the miss went to the side column's box");
        let reason = pane.strip.missed().expect("the strip holds the miss").to_owned();
        assert_eq!(pane.strip.shown(pane.tool_hint(), time).unwrap(), (reason.clone(), crate::tool_strip::Tone::Miss));
        assert_eq!(
            pane.strip.shown(pane.tool_hint(), time + 2.1).unwrap(),
            (ADD_PVI_HINT.to_owned(), crate::tool_strip::Tone::Hint),
            "two seconds on, the hint is back"
        );

        // The next click, on open profile, places the PVI and disarms.
        let open = pane.screen(rect(), 80.0, 101.0);
        click(&mut pane, open, &mut time);
        assert!(!pane.adding, "{:?}", pane.strip.missed());
        assert_eq!(pane.view.as_ref().unwrap().pvis.len(), pvis + 1);
        assert_eq!(pane.strip.missed(), None);
    }

    #[test]
    fn the_tools_undo_and_redo_buttons_work_the_session() {        let p = project_with_one_design("tools-undo");
        let mut pane = ProfilePane::open(&p, "Main");
        assert!(pane.set_elevation(1, 104.0));
        let ctx = egui::Context::default();
        let mut time = 0.0;
        assert!(click_tools_text(&ctx, &mut pane, "Undo", &mut time), "the Undo button was not painted");
        assert!((pvi(&pane, 1).1 - 102.0).abs() < 1e-9, "the Undo button did not undo");
        assert!(
            (pane.cells[1].elevation - 102.0).abs() < 1e-9,
            "the cells kept the typed value: {}",
            pane.cells[1].elevation
        );
        assert!(click_tools_text(&ctx, &mut pane, "Redo", &mut time), "the Redo button was not painted");
        assert!((pvi(&pane, 1).1 - 104.0).abs() < 1e-9, "the Redo button did not redo");
    }

    /// One headless frame of the PVI table at `size`.
    fn table_frame_in(
        ctx: &egui::Context,
        pane: &mut ProfilePane,
        project: &Project,
        size: egui::Vec2,
        events: Vec<egui::Event>,
        time: f64,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), size)),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let _ = project;
            pane.table(ui, "PVIs");
        });
        output.textures_delta.clear();
        output
    }

    fn table_frame(
        ctx: &egui::Context,
        pane: &mut ProfilePane,
        project: &Project,
        events: Vec<egui::Event>,
        time: f64,
    ) -> egui::FullOutput {
        table_frame_in(ctx, pane, project, vec2(720.0, 460.0), events, time)
    }

    /// Click the table text `text`: find where it was painted, then move,
    /// press and release over it.
    fn click_table_text(
        ctx: &egui::Context,
        pane: &mut ProfilePane,
        project: &Project,
        text: &str,
        time: &mut f64,
    ) -> bool {
        let output = table_frame(ctx, pane, project, Vec::new(), *time);
        *time += 1.0 / 60.0;
        let Some(rect) = painted_text_rect(&output, text) else { return false };
        let at = rect.center();
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        table_frame(ctx, pane, project, vec![egui::Event::PointerMoved(at)], *time);
        *time += 1.0 / 60.0;
        table_frame(ctx, pane, project, vec![button(true)], *time);
        *time += 1.0 / 60.0;
        table_frame(ctx, pane, project, vec![button(false)], *time);
        *time += 1.0 / 60.0;
        true
    }

    /// Click the table at `at` with the primary button over three frames.
    fn click_table_at(
        ctx: &egui::Context,
        pane: &mut ProfilePane,
        project: &Project,
        at: egui::Pos2,
        time: &mut f64,
    ) {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        table_frame(ctx, pane, project, vec![egui::Event::PointerMoved(at)], *time);
        *time += 1.0 / 60.0;
        table_frame(ctx, pane, project, vec![button(true)], *time);
        *time += 1.0 / 60.0;
        table_frame(ctx, pane, project, vec![button(false)], *time);
        *time += 1.0 / 60.0;
    }

    #[test]
    fn a_click_anywhere_in_a_pvi_row_selects_it() {
        let p = project_with_one_design("row-click");
        let mut pane = ProfilePane::open(&p, "Main");
        let ctx = egui::Context::default();
        let mut time = 0.0;
        // Let the table settle, so the click lands where the text was painted.
        table_frame(&ctx, &mut pane, &p, Vec::new(), time);
        time += 1.0 / 60.0;

        // The curve kind is a plain label with no widget of its own: the
        // row's background must take the click.
        assert!(click_table_text(&ctx, &mut pane, &p, "Parabola", &mut time), "the curve kind was not painted");
        assert_eq!(pane.selected_pvi, Some(1), "clicking the curve kind did not select its PVI");

        // A cell's own value selects the row too, and still starts editing.
        pane.selected_pvi = None;
        assert!(click_table_text(&ctx, &mut pane, &p, "0+050.00", &mut time), "the station was not painted");
        assert_eq!(pane.selected_pvi, Some(1), "clicking the station did not select its PVI");

        // The empty room to the right of the last column is the row
        // background's own click.
        pane.selected_pvi = None;
        let output = table_frame(&ctx, &mut pane, &p, Vec::new(), time);
        time += 1.0 / 60.0;
        let row = painted_text_rect(&output, "0+050.00").expect("the second row's station");
        click_table_at(&ctx, &mut pane, &p, pos2(650.0, row.center().y), &mut time);
        assert_eq!(pane.selected_pvi, Some(1), "clicking the row's empty room did not select it");
    }

    #[test]
    fn the_pvi_headings_stay_put_while_the_rows_scroll() {
        let p = temp("sticky-headings");
        let count = 40;
        p.save_alignment(&line("Main", (0.0, 0.0), (0.0, (count - 1) as f64 * 10.0))).unwrap();
        let pvis = (0..count).map(|i| Pvi::new(i as f64 * 10.0, 100.0 + (i % 5) as f64 * 0.1)).collect();
        p.save_profile(&design("FG", "Main", pvis)).unwrap();
        let mut pane = ProfilePane::open(&p, "Main");

        let ctx = egui::Context::default();
        let size = vec2(720.0, 260.0);
        let mut time = 0.0;
        // Two settling frames: the headings take their columns from the
        // first row's drawn cells.
        table_frame_in(&ctx, &mut pane, &p, size, Vec::new(), time);
        time += 1.0 / 60.0;
        let mut output = table_frame_in(&ctx, &mut pane, &p, size, Vec::new(), time);
        time += 1.0 / 60.0;
        let heading = painted_text_rect(&output, "Station").expect("the Station heading");
        let first_row = painted_text_rect(&output, "0+000.00").expect("the first row's station");
        assert!(
            painted_text_rect(&output, "0+300.00").is_none(),
            "later rows should start below the small table"
        );

        // The pointer goes over the rows and the wheel turns; egui smooths
        // the notch over a few frames.
        let over = pos2(300.0, 220.0);
        table_frame_in(&ctx, &mut pane, &p, size, vec![egui::Event::PointerMoved(over)], time);
        time += 1.0 / 60.0;
        for _ in 0..30 {
            table_frame_in(
                &ctx,
                &mut pane,
                &p,
                size,
                vec![egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, -40.0),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                }],
                time,
            );
            time += 1.0 / 60.0;
        }
        output = table_frame_in(&ctx, &mut pane, &p, size, Vec::new(), time);
        let moved_heading = painted_text_rect(&output, "Station").expect("the Station heading after scrolling");
        assert!(
            (moved_heading.top() - heading.top()).abs() < 0.5,
            "the heading moved from {:?} to {:?}",
            heading,
            moved_heading
        );
        // The rows moved up under it: the first is gone from the view and a
        // row from further down is now drawn.
        assert!(
            painted_text_rect(&output, "0+000.00").is_none(),
            "the first row did not scroll out of view (it was at {:?})",
            first_row
        );
        assert!(
            painted_text_rect(&output, "0+300.00").is_some(),
            "the rows did not scroll into view"
        );
    }

    #[test]
    fn a_narrow_pvi_table_scrolls_sideways_and_its_headings_follow() {
        let p = project_with_one_design("pvi-hscroll");
        let mut pane = ProfilePane::open(&p, "Main");
        let ctx = egui::Context::default();
        // Eight columns need more than this; K starts past the right edge.
        let size = vec2(420.0, 260.0);
        let mut time = 0.0;
        table_frame_in(&ctx, &mut pane, &p, size, Vec::new(), time);
        time += 1.0 / 60.0;
        let output = table_frame_in(&ctx, &mut pane, &p, size, Vec::new(), time);
        let k_heading = painted_text_rect(&output, "K").expect("the K heading");
        let station_heading = painted_text_rect(&output, "Station").expect("the Station heading");
        let first_station = painted_text_rect(&output, "0+000.00").expect("the first station");

        // The pointer goes over the table and the wheel turns sideways.
        let over = pos2(150.0, 200.0);
        table_frame_in(&ctx, &mut pane, &p, size, vec![egui::Event::PointerMoved(over)], time);
        time += 1.0 / 60.0;
        for _ in 0..12 {
            table_frame_in(
                &ctx,
                &mut pane,
                &p,
                size,
                vec![egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(-40.0, 0.0),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                }],
                time,
            );
            time += 1.0 / 60.0;
        }
        let output = table_frame_in(&ctx, &mut pane, &p, size, Vec::new(), time);
        let k_after = painted_text_rect(&output, "K").expect("the K heading after scrolling");
        let station_after = painted_text_rect(&output, "Station").expect("the Station heading after scrolling");
        let first_after = painted_text_rect(&output, "0+000.00").expect("the first station after scrolling");
        assert!(
            k_after.left() < k_heading.left() - 20.0,
            "the K heading did not follow the sideways scroll: {:?} -> {:?}",
            k_heading,
            k_after
        );
        // The headings keep their place over their columns: each moves by
        // the same amount as the rows.
        let heading_move = station_after.left() - station_heading.left();
        let row_move = first_after.left() - first_station.left();
        assert!(
            (heading_move - row_move).abs() < 0.5,
            "the headings moved {heading_move} but the rows {row_move}"
        );
        assert!(
            (k_after.left() - k_heading.left() - row_move).abs() < 0.5,
            "the K heading did not move with the rows"
        );
    }

    #[test]
    fn the_profile_shows_each_tangents_grade_between_its_pvis() {
        let p = project_with_one_design("grade-labels");
        let mut pane = ProfilePane::open(&p, "Main");
        pane.fit(rect());
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(
            egui::RawInput { screen_rect: Some(rect()), ..Default::default() },
            |ui| pane.paint(ui.painter(), rect(), None),
        );
        output.textures_delta.clear();
        // 100 m to 102 m over 50 m either side of the crest: +4 % in, -4 % out.
        let up = painted_text_rect(&output, "+4.00%").expect("the rising tangent's grade");
        let down = painted_text_rect(&output, "-4.00%").expect("the falling tangent's grade");
        assert!(up.center().x < down.center().x, "the labels are out of station order");

        // The weeding: a whole profile squeezed into a narrow plot keeps
        // some labels but not all — no label touches another.
        let narrow = Rect::from_min_size(pos2(0.0, 0.0), vec2(90.0, 120.0));
        pane.fit(narrow);
        let mut output = ctx.run_ui(
            egui::RawInput { screen_rect: Some(narrow), ..Default::default() },
            |ui| pane.paint(ui.painter(), narrow, None),
        );
        output.textures_delta.clear();
        let labels: Vec<Rect> = ["+4.00%", "-4.00%"]
            .iter()
            .filter_map(|text| painted_text_rect(&output, text))
            .collect();
        assert!(labels.len() < 2, "the crowded plot drew every grade: {labels:?}");
        assert!(!labels.is_empty(), "the crowded plot drew no grade at all");
    }

    #[test]
    fn the_profile_labels_checkbox_controls_the_box_grades_and_curve_labels() {
        let p = project_with_one_design("labels-checkbox");
        let mut pane = ProfilePane::open(&p, "Main");
        pane.select_pvi(1, false);
        pane.fit(rect());
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(
            egui::RawInput { screen_rect: Some(rect()), ..Default::default() },
            |ui| pane.paint(ui.painter(), rect(), None),
        );
        output.textures_delta.clear();
        assert!(painted_text_rect(&output, "STA: 0+050.00").is_some(), "the PVI box");
        assert!(painted_text_rect(&output, "+4.00%").is_some(), "a grade label");
        // L 20 m over a 8 % rise-then-fall: K = 20 / 8 = 2.5.
        assert!(painted_text_rect(&output, "L 20.00  K 2.50").is_some(), "the curve label");

        pane.show_labels = false;
        let mut output = ctx.run_ui(
            egui::RawInput { screen_rect: Some(rect()), ..Default::default() },
            |ui| pane.paint(ui.painter(), rect(), None),
        );
        output.textures_delta.clear();
        assert!(painted_text_rect(&output, "STA: 0+050.00").is_none(), "the box is off");
        assert!(painted_text_rect(&output, "+4.00%").is_none(), "grades are off");
        assert!(painted_text_rect(&output, "L 20.00  K 2.50").is_none(), "curve labels are off");
    }

    #[test]
    fn the_canvas_labels_box_takes_its_click_from_the_profile_and_its_add_pvi_tool() {
        let p = project_with_one_design("canvas-labels-box");
        let mut pane = ProfilePane::open(&p, "Main");
        let ctx = egui::Context::default();
        let at = labels_toggle::rect(rect()).center();
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mut time = 0.0;
        // Settle, so egui has the box's widget rect before the press.
        canvas_frame(&ctx, &mut pane, Vec::new(), time);
        time += 1.0 / 60.0;
        assert!(pane.show_labels);

        // A PVI is selected: the box's click toggles the labels, keeps the
        // selection (and the station its selection pinned) and adds nothing.
        pane.select_pvi(1, false);
        let pinned = pane.pinned;
        canvas_frame(&ctx, &mut pane, vec![egui::Event::PointerMoved(at)], time);
        time += 1.0 / 60.0;
        canvas_frame(&ctx, &mut pane, vec![button(true)], time);
        time += 1.0 / 60.0;
        canvas_frame(&ctx, &mut pane, vec![button(false)], time);
        time += 1.0 / 60.0;
        assert!(!pane.show_labels, "the box's click did not toggle the labels");
        assert_eq!(pane.selected_pvi, Some(1), "the box's click cleared the selected PVI");
        assert_eq!(pane.pinned, pinned, "the box's click pinned another station");
        let pvis = pane.view.as_ref().unwrap().pvis.len();

        // With Add PVI waiting, the box's click adds no PVI and leaves the
        // tool waiting.
        pane.adding = true;
        canvas_frame(&ctx, &mut pane, vec![egui::Event::PointerMoved(at)], time);
        time += 1.0 / 60.0;
        canvas_frame(&ctx, &mut pane, vec![button(true)], time);
        time += 1.0 / 60.0;
        canvas_frame(&ctx, &mut pane, vec![button(false)], time);
        assert!(pane.adding, "the box's click cancelled Add PVI");
        assert_eq!(pane.view.as_ref().unwrap().pvis.len(), pvis, "the box's click added a PVI");
    }

    #[test]
    fn a_drag_from_the_canvas_labels_box_does_not_pan_the_profile() {
        let p = project_with_one_design("canvas-labels-drag");
        let mut pane = ProfilePane::open(&p, "Main");
        let ctx = egui::Context::default();
        let at = labels_toggle::rect(rect()).center();
        let away = at + vec2(80.0, -40.0);
        let button = |pressed, pos| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mut time = 0.0;
        canvas_frame(&ctx, &mut pane, Vec::new(), time);
        time += 1.0 / 60.0;
        let center = pane.camera.center;
        canvas_frame(&ctx, &mut pane, vec![egui::Event::PointerMoved(at)], time);
        time += 1.0 / 60.0;
        canvas_frame(&ctx, &mut pane, vec![button(true, at)], time);
        time += 1.0 / 60.0;
        canvas_frame(&ctx, &mut pane, vec![egui::Event::PointerMoved(away)], time);
        time += 1.0 / 60.0;
        canvas_frame(&ctx, &mut pane, vec![button(false, away)], time);
        assert!((pane.camera.center.n - center.n).abs() < 1e-12, "the box's drag panned the profile");
        assert!((pane.camera.center.e - center.e).abs() < 1e-12, "the box's drag panned the profile");
        assert!(pane.show_labels, "the drag toggled the labels");
    }

    #[test]
    fn the_design_combo_asks_before_discarding_unsaved_edits() {
        let p = project_with_one_design("edit-switch");
        p.save_profile(&design("Building line", "Main", vec![Pvi::new(0.0, 99.0), Pvi::new(180.0, 99.0)])).unwrap();
        let mut pane = ProfilePane::open(&p, "Main");
        assert!(pane.has_choice());
        // The Choice's pick has no unsaved edits to ask about.
        pane.request_choose(&p, "FG");
        assert!(pane.switch_to.is_none());
        assert_eq!(pane.selected.as_deref(), Some("FG"));

        assert!(pane.set_elevation(1, 103.0));
        pane.request_choose(&p, "Building line");
        assert_eq!(pane.switch_to.as_deref(), Some("Building line"), "the ask is open");
        assert_eq!(pane.selected.as_deref(), Some("FG"), "nothing switched yet");
        assert!(pane.has_modal());

        // Cancel keeps the profile and its edits.
        pane.switch_to = None;
        assert_eq!(pane.selected.as_deref(), Some("FG"));
        assert!(pane.has_unsaved());

        // Discard's action switches to a fresh session.
        pane.request_choose(&p, "Building line");
        pane.switch_to = None;
        pane.choose(&p, "Building line");
        assert_eq!(pane.selected.as_deref(), Some("Building line"));
        assert!(!pane.has_unsaved());
    }

    #[test]
    fn new_design_profile_starts_on_an_alignment_with_none() {
        let p = temp("new-design-ground");
        p.save_alignment(&line("Main", (0.0, 0.0), (0.0, 180.0))).unwrap();
        p.save_profile(&ground("EG", "Main", "Ground", vec![Pvi::new(0.0, 101.0), Pvi::new(180.0, 104.0)])).unwrap();
        let mut pane = ProfilePane::open(&p, "Main");
        assert!(pane.designs.is_empty() && pane.view.is_none());
        pane.begin_new_design(&p);
        assert!(pane.new_design_open());
        assert_eq!(pane.new_design.as_ref().unwrap().0, "Main - FG 1");
        assert!(pane.create_design(&p));
        assert!(!pane.new_design_open());
        assert_eq!(pane.designs, ["Main - FG 1"]);
        assert_eq!(pane.selected.as_deref(), Some("Main - FG 1"));
        assert!(pane.session.is_some(), "open for editing");
        let stored = p.profiles("Main").into_iter().find(|q| q.name == "Main - FG 1").unwrap();
        assert_eq!(stored.source, Source::Layout);
        assert_eq!(stored.pvis.len(), 2);
        assert!(stored.pvis[0].station.abs() < 1e-9 && (stored.pvis[0].elevation - 101.0).abs() < 1e-6);
        assert!((stored.pvis[1].station - 180.0).abs() < 1e-6 && (stored.pvis[1].elevation - 104.0).abs() < 1e-6);
        // The next default name is free (the counter is case-insensitive).
        pane.begin_new_design(&p);
        assert_eq!(pane.new_design.as_ref().unwrap().0, "Main - FG 2");
        pane.type_new_design("main - fg 2");
        assert!(pane.create_design(&p));
        pane.begin_new_design(&p);
        assert_eq!(pane.new_design.as_ref().unwrap().0, "Main - FG 3");
        // Edits go through the usual session.
        assert!(pane.set_elevation(1, 110.0));
        assert!(pane.has_unsaved());
    }

    /// An alignment stationed from 1+000: the new profile's PVIs sit on
    /// its ends (1000 and 1180), not at 0 and its length, which would be
    /// off the alignment.
    #[test]
    fn new_design_profile_follows_the_alignments_start_station() {
        let p = temp("new-design-start-station");
        let mut data = line("Main", (0.0, 0.0), (0.0, 180.0));
        data.sta_start = Some(1000.0);
        p.save_alignment(&data).unwrap();
        p.save_profile(&ground("EG", "Main", "Ground", vec![Pvi::new(1000.0, 101.0), Pvi::new(1090.0, 102.0), Pvi::new(1180.0, 104.0)])).unwrap();
        let mut pane = ProfilePane::open(&p, "Main");
        pane.begin_new_design(&p);
        assert!(pane.create_design(&p), "{:?}", pane.new_design_error());
        let stored = p.profiles("Main").into_iter().find(|q| q.name == "Main - FG 1").unwrap();
        let at: Vec<(f64, f64)> = stored.pvis.iter().map(|v| (v.station, v.elevation)).collect();
        assert!((at[0].0 - 1000.0).abs() < 1e-9 && (at[0].1 - 101.0).abs() < 1e-6, "{at:?}");
        assert!((at[1].0 - 1180.0).abs() < 1e-6 && (at[1].1 - 104.0).abs() < 1e-6, "{at:?}");
        assert!(pane.session.is_some(), "open for editing");
    }

    #[test]
    fn new_design_profile_is_flat_at_zero_without_ground_and_refuses_bad_names() {
        let p = temp("new-design-flat");
        p.save_alignment(&line("Main", (0.0, 0.0), (0.0, 180.0))).unwrap();
        let mut pane = ProfilePane::open(&p, "Main");
        pane.begin_new_design(&p);
        pane.type_new_design("  ");
        assert!(!pane.create_design(&p));
        assert!(pane.new_design_error().is_some() && pane.new_design_open());
        pane.type_new_design("Road");
        assert!(pane.create_design(&p));
        let stored = &p.profiles("Main")[0];
        assert_eq!(stored.name, "Road");
        assert!(stored.pvis.iter().all(|v| v.elevation == 0.0));
        pane.begin_new_design(&p);
        pane.type_new_design("road");
        assert!(!pane.create_design(&p));
        assert!(pane.new_design_error().unwrap().contains("already"));
    }

    #[test]
    fn a_synthetic_drag_shows_live_values_for_a_screenshot() {
        let p = project_with_one_design("edit-preview");
        let mut pane = ProfilePane::open(&p, "Main");
        assert!(pane.start_preview_drag(1));
        let drag = pane.drag.as_ref().expect("the preview is open");
        assert!(drag.pointer.is_none());
        let values = drag.values.expect("live values");
        assert!((values.station.unwrap() - 52.0).abs() < 1e-9);
        assert!((values.elevation.unwrap() - 102.4).abs() < 1e-9);
        assert!((pvi(&pane, 1).0 - 52.0).abs() < 1e-9, "the profile follows the preview");
        assert!(!pane.session.as_ref().unwrap().can_undo());
        pane.finish_grip_drag();
        assert!(pane.session.as_ref().unwrap().can_undo());
    }

    /// A 180 m alignment with a ground line and a 4 m curve at station 50:
    /// its end lies 2 m from the PVI, under the crowding gap at fit.
    fn project_with_a_short_curve(tag: &str) -> Project {
        let p = temp(tag);
        p.save_alignment(&line("Main", (0.0, 0.0), (0.0, 180.0))).unwrap();
        p.save_profile(&ground("EG", "Main", "Ground", vec![Pvi::new(0.0, 100.0), Pvi::new(180.0, 100.0)]))
            .unwrap();
        p.save_profile(&design(
            "FG",
            "Main",
            vec![
                Pvi::new(0.0, 100.0),
                Pvi { station: 50.0, elevation: 102.0, curve: Some(VCurve::Parabola { length: Some(4.0), k: None }) },
                Pvi::new(100.0, 100.0),
            ],
        ))
        .unwrap();
        p
    }

    #[test]
    fn crowded_curve_grips_are_left_out() {
        let pvi = |index| Grip::Pvi { index };
        let curve = |index| Grip::CurveLength { index };
        let grips = [
            (pvi(0), pos2(100.0, 100.0)),
            (pvi(1), pos2(200.0, 100.0)),
            (curve(0), pos2(106.0, 100.0)), // 6 from a PVI
            (curve(1), pos2(216.0, 100.0)), // clear of both PVIs
            (curve(2), pos2(220.0, 100.0)), // 4 from the curve just kept
            (curve(3), pos2(236.0, 100.0)), // clear of everything kept
        ];
        assert_eq!(
            uncrowded_grips(&grips, None),
            vec![
                (pvi(0), pos2(100.0, 100.0)),
                (pvi(1), pos2(200.0, 100.0)),
                (curve(1), pos2(216.0, 100.0)),
                (curve(3), pos2(236.0, 100.0)),
            ]
        );
        // The grip being dragged is drawn even when crowded.
        assert!(uncrowded_grips(&grips, Some(curve(2))).contains(&(curve(2), pos2(220.0, 100.0))));
    }

    #[test]
    fn a_crowded_curve_grip_is_not_drawn_or_grabbed_until_zoomed() {
        let p = project_with_a_short_curve("grip-crowd");
        let mut pane = ProfilePane::open(&p, "Main");
        pane.fit(rect());
        let grip = Grip::CurveLength { index: 1 };
        let info = *pane.grips.iter().find(|info| info.grip == grip).expect("the curve end is a grip");
        let at = pane.screen(rect(), info.station, info.elevation);
        assert!(
            !pane.drawn_grips(rect()).iter().any(|(drawn, _)| drawn.grip == grip),
            "2 m from its PVI at fit is under the gap"
        );
        // A press on the hidden curve end grabs the PVI grip it sits on.
        assert_eq!(pane.grip_hit_test(rect(), at), Some(Grip::Pvi { index: 1 }));

        // Zoomed in, the curve end stands clear: drawn, and grabbable there.
        pane.camera.scale = 10.0;
        assert!(pane.drawn_grips(rect()).iter().any(|(drawn, _)| drawn.grip == grip));
        let at = pane.screen(rect(), info.station, info.elevation);
        assert_eq!(pane.grip_hit_test(rect(), at), Some(grip));
    }

    #[test]
    fn a_curve_value_keeps_the_curves_kind() {
        let circular = VCurve::Circular { length: None, radius: Some(100.0) };
        assert_eq!(
            curve_with_value(circular, CurveValue::Length(40.0), 0.0, -0.05).unwrap(),
            VCurve::Circular { length: Some(40.0), radius: None }
        );
        assert_eq!(
            curve_with_value(circular, CurveValue::K(2.0), 0.0, -0.05).unwrap(),
            VCurve::Circular { length: Some(10.0), radius: None }
        );
        let unsymmetric = VCurve::Unsymmetric { length_in: 10.0, length_out: 30.0 };
        assert_eq!(
            curve_with_value(unsymmetric, CurveValue::Length(80.0), 0.0, -0.05).unwrap(),
            VCurve::Unsymmetric { length_in: 20.0, length_out: 60.0 }
        );
        // K with no grade change gives no length.
        assert!(curve_with_value(circular, CurveValue::K(2.0), 0.02, 0.02).is_err());
        assert!(curve_with_value(circular, CurveValue::Length(0.0), 0.0, -0.05).is_err());
    }

    #[test]
    fn the_selected_pvi_does_not_need_the_pinned_marker() {
        let p = project_with_one_design("label-pin");
        let mut pane = ProfilePane::open(&p, "Main");
        pane.select_pvi(1, false);
        assert!(pane.pinned_is_selected_pvi(), "the ring and box mark its station");
        // A pin anywhere else keeps its white marker.
        pane.pinned = Some(10.0);
        assert!(!pane.pinned_is_selected_pvi());
        // No pin, or no selection: nothing to suppress.
        pane.pinned = None;
        assert!(!pane.pinned_is_selected_pvi());
        let station = pane.view.as_ref().unwrap().pvis[1].pvi.station;
        pane.selected_pvi = None;
        pane.pinned = Some(station);
        assert!(!pane.pinned_is_selected_pvi(), "without a selected PVI the marker stays");
    }

    #[test]
    fn pvi_label_matches_the_users_example() {
        assert_eq!(
            pvi_label_texts(50.676, 577.427),
            ("STA: 0+050.68".to_string(), "Elev: 577.427".to_string())
        );
        let at = pos2(200.0, 100.0);
        let layout = pvi_label_layout(at, vec2(70.0, 14.0), vec2(70.0, 14.0));
        // Four line heights up, the box centred over the PVI.
        assert_eq!(layout.leader, [at, pos2(200.0, 44.0)]);
        assert_eq!((layout.min.x + layout.max.x) / 2.0, 200.0);
        assert_eq!(layout.max.y, 44.0);
        // Both rotated lines start inside the bottom of the box, station
        // on the left, and fit across it.
        assert!(layout.sta_at.x < layout.elev_at.x && layout.elev_at.x < layout.max.x);
        assert!(layout.sta_at.y > layout.min.y && layout.sta_at.y < layout.max.y);
        assert_eq!(layout.sta_at.y, layout.elev_at.y);
        assert!(layout.elev_at.x + 14.0 <= layout.max.x);
    }

    /// Batch 12 (B25): the dropdown shows the profile's name only, under a
    /// `Profile` heading.
    #[test]
    fn the_profile_dropdown_shows_the_name_under_a_profile_heading() {
        let p = project_with_one_design("profile-dropdown-name");
        let mut pane = ProfilePane::open(&p, "Main");
        assert_eq!(pane.design_combo_text(), "FG");
        let ctx = egui::Context::default();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(420.0, 760.0))), ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| pane.design_combo(ui, &p));
        output.textures_delta.clear();
        let heading = painted_text_rect(&output, "Profile").expect("the Profile heading");
        let name = painted_text_rect(&output, "FG").expect("the dropdown shows FG");
        assert!(heading.bottom() <= name.top() + 1.0, "the heading is above the dropdown: {heading:?} {name:?}");
        assert!(painted_text_rect(&output, "FG (related profiles)").is_none());
        pane.selected = None;
        assert_eq!(pane.design_combo_text(), "No design profile");
    }
}

#[cfg(test)]
mod committed_tests {
    #[test]
    fn a_clicked_cell_reparsed_rounded_is_not_an_edit() {
        assert!(!super::differs(577.427, 577.42712, 3));
        assert!(super::differs(577.5, 577.42712, 3));
        assert!(!super::differs(1000.0, 1000.004, 2));
    }
}
