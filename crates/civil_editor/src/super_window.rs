// SPDX-License-Identifier: GPL-3.0-only
//! `civil-editor --superelevation --project <folder>`: the superelevation
//! window (VB6 plan step 5). It writes only on Save (the settings and the
//! balance choices, through [`civil_engine::history::apply_super`]) and on
//! Export CSV.
//!
//! It picks one of the project's alignments and shows what the engine's
//! whole-alignment balance ([`civil_engine::balance::balance_alignment`])
//! makes of it. The curve detail graph is always in the top part of the
//! window: one curve's left and right lane slope against station across its
//! transition, with its previous and next curves' slopes dashed at their own
//! stations, a station box giving the slopes there (the rule is balance1
//! `Command12`, balance1:1779-1808; see
//! [`civil_engine::balance::lane_slopes`]), and a vertical scale like the
//! profile editor's. Below it, in four tabs:
//!
//! * **Parameters**: the superelevation, balance and design-vehicle settings.
//!   Editing a value recomputes at once; nothing is saved but an Events CSV
//!   export, and the project's own superelevation file is only read for the
//!   starting values.
//! * **Curves**: each curve's stations, radius, side, Se, its drawn row's
//!   runout and runoff at entry and exit, widening (the simple SA, which
//!   drives, with the engine's AASHTO `Wc − N·w` beside it; a radius below
//!   the wheel base shows a dash, or its reason once a vehicle is set) and status.
//! * **Balance**: the clash list of neighbouring pairs, the buttons that
//!   choose how each curve and pair is balanced (see the design in
//!   `docs/super-balance-design.md`), and each balanced curve's runout,
//!   runoff, percent, begin and finish at both ends.
//! * **Events**: for each curve the stations where a lane slope changes, with
//!   the left and right slope there (graftran `Command2`, graftran:1573-1901;
//!   see [`civil_engine::balance::curve_events`]).
//!
//! The drainage reaches have their own window (`civil-editor --drainage`;
//! see [`crate::drainage_window`]).
//!
//! The graph's rows are the ones the corridor would use: the project's
//! balanced rows (each fallback keeping its plain row) or its plain rows,
//! with the hand overrides in `super/<alignment>.json`.

use std::path::PathBuf;

use civil_engine::alignment::Alignment;
use civil_engine::alignment::AlignmentData;
use civil_engine::balance::{
    alignment_curve_info, balance_alignment, curve_events, events_csv, plain_fallbacks_file, AlignmentBalance, BalanceSettings, CurveEvent, CurveInfo,
    CurveStatus, PairOutcome,
};
use civil_engine::format::format_station;
use civil_engine::project::Project;
use civil_engine::history;
use civil_engine::superelevation::{
    calculate_file, cross_slopes, BalanceMode, BalancePlan, CurveChoice, CurveSuper, PairChoice, PairFix, SuperFile, SuperelevationSettings,
    OVERRIDE_MATCH,
};
use civil_engine::superelevation::CurveOverride;
use civil_engine::widening::{widening, DesignVehicle, Widening};
use eframe::egui::{self, Align, Layout, RichText};

use crate::control::{self, Kind, Named as _};
use crate::drive::Driver;
use crate::screenshot;
use crate::theme;
use crate::save_dialog::{ReviewAction, ReviewLine, SaveDialog};
use crate::ui_kit;

/// The settings' number boxes are this wide.
const FIELD_WIDTH: f32 = 90.0;

/// The Parameters tab's groups (superelevation, balance, design vehicle),
/// each the width its widest label and box need: as many sit side by side as
/// the width holds, and the rest wrap below.
const PARAM_GROUP_WIDTHS: [f32; 3] = [330.0, 390.0, 300.0];

/// The curve detail graph's vertical scale: 1 % of slope is drawn as this
/// many metres of station, as the profile editor's exaggeration and
/// RD_SUPERVIEW's `VSCALE` do. `Fit` sets it to the value that fills the
/// graph, and the box changes it.
const DEFAULT_VSCALE: f64 = 10.0;
/// The Curves tab's list of curves shows this many pixels before it scrolls;
/// the by-station table below always has its eight rows.
const CURVES_LIST_HEIGHT: f32 = 130.0;
const MIN_VSCALE: f64 = 1.0;
const MAX_VSCALE: f64 = 100.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Parameters,
    Curves,
    Balance,
    Events,
}

/// One Undo step: the balance plan and the hand overrides before it.
type Snap = (BalancePlan, Vec<CurveOverride>);

/// What the balance made of the picked alignment under the current settings.
struct Computed {
    alignment: Alignment,
    curves: Vec<CurveInfo>,
    /// The balance, or why there is none.
    result: Result<AlignmentBalance, String>,
    /// The rows the corridor would use for these settings: the project's own
    /// choice of balanced rows (each curve falling back to its plain row where
    /// the rules say so) or the plain per-curve rows, with the project file's
    /// hand overrides.
    rows: Vec<CurveSuper>,
    /// The balance with no choices at all (every curve balanced, every clash
    /// fixed by the rules): which curves can be balanced, each pair's overlap
    /// and direction, whether or not the file's plan chooses them.
    auto: Result<AlignmentBalance, String>,
    /// Per curve: `None` when its row is balanced, else why it stays plain.
    fallback: Vec<Option<String>>,
    /// What the plan could not apply and the notes the engine gives.
    notes: Vec<String>,
    /// Indices into the plan's curve and pair choices that match nothing now.
    orphan_curves: Vec<usize>,
    orphan_pairs: Vec<usize>,
    /// Pairs (indices into `result`'s pairs) that clash and nothing fixed.
    unresolved: Vec<usize>,
}

/// The settings a [`Computed`] was made with; a change recomputes.
#[derive(Debug, Clone, PartialEq)]
struct Inputs {
    sup: SuperelevationSettings,
    bal: BalanceSettings,
    /// The design vehicle the widening uses; saved nowhere (the VB's
    /// ana1:1162, 1170-1174 defaults).
    veh: DesignVehicle,
    whole_metre: bool,
    /// The user's balance decisions (mode, curves, pairs, runoff reduction).
    /// The plan's `settings` and `whole_metre` are not kept here: they come
    /// from `bal` and `whole_metre` above when the file is made.
    plan: BalancePlan,
    /// The hand overrides (RD_SUPEREDIT's): read from the file at pick, edited
    /// in the by-station table, written by Save.
    overrides: Vec<CurveOverride>,
}

impl Inputs {
    /// The superelevation file these inputs describe: the window's settings
    /// and plan over the project file's overrides and formula. The balance
    /// is on when the project had it on or any choice is made, as
    /// [`history::apply_super`] writes it, so the window and a saved file
    /// make the same rows.
    fn file(&self, project_file: Option<&SuperFile>) -> SuperFile {
        let default = BalanceSettings::default();
        let bal = BalanceSettings { crown: default.crown, ..self.bal };
        let mut plan = self.plan.clone();
        plan.settings = (bal != default).then_some(bal);
        plan.whole_metre = self.whole_metre;
        SuperFile {
            settings: self.sup.clone(),
            overrides: self.overrides.clone(),
            formula: project_file.and_then(|f| f.formula),
            balance: project_file.is_some_and(|f| f.balance) || plan.choices() > 0,
            plan,
        }
    }
}

/// A drawn row's runout and runoff at entry and exit, in metres, computed
/// from its critical stations (see [`run_lengths`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RunLengths {
    pub runout_in: f64,
    pub runoff_in: f64,
    pub runout_out: f64,
    pub runoff_out: f64,
}

/// The runout and runoff of a drawn row at each end, from its own stations:
/// runout is the outside lane's turn from normal crown to level crown,
/// runoff the turn from level to full Se. A direct rotation is one ramp from
/// level to full, so its runout is 0; the hand overrides move the stations,
/// so these follow them.
pub fn run_lengths(c: &CurveSuper) -> RunLengths {
    let (runout_in, runoff_in) = if c.direct_entry {
        (0.0, c.begin_full_super - c.begin_normal_crown)
    } else {
        (c.level_crown - c.begin_normal_crown, c.begin_full_super - c.level_crown)
    };
    let (runout_out, runoff_out) = if c.direct_exit {
        (0.0, c.end_normal_crown - c.end_full_super)
    } else {
        (c.end_normal_crown - c.level_crown_out, c.level_crown_out - c.end_full_super)
    };
    // A station out of order (a damaged file) reads as no length.
    RunLengths { runout_in: runout_in.max(0.0), runoff_in: runoff_in.max(0.0), runout_out: runout_out.max(0.0), runoff_out: runoff_out.max(0.0) }
}

/// The graph's hover readout: the station under the pointer, the left and
/// right lane slopes there (percent, from the drawn row's own stations) and
/// the curve whose row gave them (0-based; the selected curve or a dashed
/// neighbour).
#[derive(Debug, Clone, Copy, PartialEq)]
struct HoverReadout {
    station: f64,
    left: f64,
    right: f64,
    curve: usize,
}

/// One row of the Curves tab, ready to show.
#[derive(Debug, Clone, PartialEq)]
pub struct CurveRow {
    pub number: usize,
    pub pc: f64,
    pub pt: f64,
    pub radius: f64,
    pub side: &'static str,
    /// Se in percent and the drawn row's run lengths; `None` for a spiral
    /// curve or a curve with no drawn row (below the crown).
    pub se: Option<f64>,
    pub runs: Option<RunLengths>,
    /// The engine's widening for this radius; `Err` is the reason to show in
    /// the cell (a radius below the wheel base, …).
    pub widening: Result<Widening, String>,
    pub status: String,
}

/// One curve's widening (the simple SA and the AASHTO `Wc − N·w` beside it)
/// from the engine, with its reason for a cell when there is none.
pub fn curve_widening(radius: f64, sup: &SuperelevationSettings, veh: &DesignVehicle) -> Result<Widening, String> {
    widening(veh, radius, sup.lanes_rotated, sup.design_speed_kmh, sup.lane_width).map_err(|e| {
        let text = e.to_string();
        // The column's heading says what it is; keep the reason short.
        text.strip_prefix("widening: ").unwrap_or(&text).to_owned()
    })
}

/// The Curves tab's rows: the engine's curves with their displayed stations
/// and the run lengths of the row the corridor would draw (`rows`), so a
/// project's plain fallback and its hand overrides show in the numbers.
pub fn curve_rows(a: &Alignment, curves: &[CurveInfo], balance: &AlignmentBalance, rows: &[CurveSuper], sup: &SuperelevationSettings, veh: &DesignVehicle) -> Vec<CurveRow> {
    curves
        .iter()
        .zip(&balance.curves)
        .enumerate()
        .map(|(k, (info, status))| {
            let (se, text) = match status {
                CurveStatus::Balanced(b) => {
                    let text = if b.se <= 0.0 {
                        "Balanced: no superelevation (normal crown)"
                    } else if b.clash_in || b.clash_out {
                        "Balanced: transitions still overlap a neighbour"
                    } else {
                        "Balanced"
                    };
                    (Some(b.se), text)
                }
                CurveStatus::Spiral => (None, "Spiral: not balanced"),
            };
            CurveRow {
                number: k + 1,
                pc: a.internal_to_station(info.start),
                pt: a.internal_to_station(info.end),
                radius: info.radius,
                side: if info.left { "Left" } else { "Right" },
                se,
                runs: curve_row(rows, info.start).map(run_lengths),
                widening: curve_widening(info.radius, sup, veh),
                status: text.to_owned(),
            }
        })
        .collect()
}

/// A pair's outcome in words, a refusal's reason included.
pub fn outcome_text(outcome: &PairOutcome) -> String {
    match outcome {
        PairOutcome::NoClash => "No clash".to_owned(),
        PairOutcome::FixedSameDirection => "Clash fixed (same direction)".to_owned(),
        PairOutcome::FixedDirectRotation => "Clash fixed (direct rotation)".to_owned(),
        PairOutcome::Skipped => "Clash left alone (the rules do not fix this pair)".to_owned(),
        // The engine's message starts "balance: "; the Refused label says it.
        PairOutcome::Refused(why) => format!("Refused: {}", why.strip_prefix("balance: ").unwrap_or(why)),
    }
}

/// The line under the action row for one pair of neighbouring curves, in
/// plain words (the Clash list keeps the short `outcome_text`).
pub fn pair_line(first: usize, second: usize, outcome: &PairOutcome) -> String {
    let (a, b) = (first + 1, second + 1);
    match outcome {
        PairOutcome::NoClash => format!("Curves {a} and {b} do not overlap"),
        PairOutcome::FixedSameDirection => format!("Curves {a} and {b} overlap: fixed by sharing the tangent between them"),
        PairOutcome::FixedDirectRotation => format!("Curves {a} and {b} overlap: fixed by rotating straight across"),
        PairOutcome::Skipped => format!("Curves {a} and {b} overlap: left as they are (the rules do not fix this pair)"),
        // The engine's message starts "balance: ".
        PairOutcome::Refused(why) => format!("Curves {a} and {b} overlap: not fixed ({})", why.strip_prefix("balance: ").unwrap_or(why)),
    }
}

/// The Station box's examples: the alignment's own start station as it is
/// written (`1+000`) and as plain metres (`1000`), so the placeholder is a
/// station that is on this alignment.
pub fn station_examples(start: f64) -> (String, String) {
    let decimals = if (start - start.round()).abs() < 5e-4 { 0 } else { 2 };
    (format_station(start, decimals), format!("{start:.decimals$}"))
}

/// The Curves tab's `SA (m)` cell: the text, whether it is an error, and the
/// hover text. A radius the widening has no answer for is a fault only when
/// the user set the design vehicle; with the default vehicle (every row of
/// an urban street) the cell is a dash with the reason on hover.
pub fn sa_cell(widening: &Result<Widening, String>, vehicle_set: bool) -> (String, bool, Option<String>) {
    match widening {
        Ok(w) => (format!("{:.2}", w.simple), false, None),
        Err(why) if vehicle_set => (why.clone(), true, None),
        Err(why) => ("—".to_owned(), false, Some(format!("No widening: {why} (the default design vehicle; set yours on the Parameters tab)"))),
    }
}

/// A station typed as `1+334.5` or plain metres `1334.5`.
pub fn parse_station(text: &str) -> Option<f64> {
    let t = text.trim().replace(',', ".");
    let v = match t.split_once('+') {
        Some((k, m)) => k.trim().parse::<f64>().ok()? * 1000.0 + m.trim().parse::<f64>().ok()?,
        None => t.parse::<f64>().ok()?,
    };
    v.is_finite().then_some(v)
}

/// Samples of one row: station, left lane slope, right lane slope.
pub type RowSamples = Vec<(f64, f64, f64)>;

/// Where the curve detail diagram samples one row: `n + 1` points over its
/// transition, returning the station and the two lanes' slopes (left, right)
/// *of that row alone*. A neighbouring row's slopes are its own even where
/// two transitions overlap, so an overlap shows as two lines.
pub fn row_samples(sup: &SuperelevationSettings, row: &CurveSuper, n: usize) -> RowSamples {
    let (from, to) = (row.begin_normal_crown, row.end_normal_crown);
    (0..=n)
        .map(|i| {
            let x = from + (to - from) * i as f64 / n as f64;
            let (left, right) = cross_slopes(std::slice::from_ref(row), sup, x);
            (x, left, right)
        })
        .collect()
}

/// The row of `rows` that belongs to an alignment curve starting at
/// `start`; `None` when the curve stays at normal crown (it has no row).
pub fn curve_row(rows: &[CurveSuper], start: f64) -> Option<&CurveSuper> {
    rows.iter().find(|r| (r.start - start).abs() < 1e-6)
}

/// The curves drawn dashed around curve `k`: the one before and the one
/// after it. The first and last curves have one neighbour.
/// The curves drawn dashed when curve `k` is shown with `mate` (the other
/// curve of the selected pair, drawn solid beside it): each one's previous
/// and next curve, except the two themselves.
fn dashed_indices(k: usize, mate: Option<usize>, count: usize) -> Vec<usize> {
    let mut out = neighbour_indices(k, count);
    if let Some(m) = mate {
        out.extend(neighbour_indices(m, count));
    }
    out.retain(|j| *j != k && Some(*j) != mate);
    out.sort_unstable();
    out.dedup();
    out
}

/// The other curve of the selected clash pair when curve `k` belongs to it.
fn pair_mate(sel_pair: Option<usize>, k: usize, count: usize) -> Option<usize> {
    let i = sel_pair?;
    let m = if k == i {
        i + 1
    } else if k == i + 1 {
        i
    } else {
        return None;
    };
    (m < count).then_some(m)
}

fn neighbour_indices(k: usize, count: usize) -> Vec<usize> {
    let mut around = Vec::new();
    if k > 0 {
        around.push(k - 1);
    }
    if k + 1 < count {
        around.push(k + 1);
    }
    around
}

/// The two lanes of one row at a station, as outside and inside of its curve
/// (`left_curve` says which way it turns, as [`lane_names`] does).
fn row_lanes_at(sup: &SuperelevationSettings, row: &CurveSuper, x: f64, left_curve: bool) -> Option<(f64, f64)> {
    if !(x >= row.begin_normal_crown && x <= row.end_normal_crown) {
        return None;
    }
    let (left, right) = cross_slopes(std::slice::from_ref(row), sup, x);
    Some(if left_curve { (right, left) } else { (left, right) })
}

/// Every curve's events in order, with the curve's number (1-based). A spiral
/// curve, a curve without Se and a combination the VB skips have none.
pub fn event_rows(balance: &AlignmentBalance, crown: f64) -> Vec<(usize, CurveEvent)> {
    let mut rows = Vec::new();
    for (k, status) in balance.curves.iter().enumerate() {
        if let CurveStatus::Balanced(b) = status {
            rows.extend(curve_events(b, crown).into_iter().map(|e| (k + 1, e)));
        }
    }
    rows
}

/// Which lane is on which side for a curve turning left or right: a right
/// curve's outside lane is the left one.
fn lane_names(left_curve: bool) -> (&'static str, &'static str) {
    if left_curve { ("right", "left") } else { ("left", "right") }
}

fn compute(alignment: Alignment, inputs: &Inputs, project_file: Option<&SuperFile>) -> Computed {
    let curves = alignment_curve_info(&alignment);
    let file = inputs.file(project_file);
    // What the plan makes of the curves (the balance shown), always with the
    // balance on: the project's own switch only decides the drawn rows.
    let shown = SuperFile { balance: true, ..file.clone() };
    let (result, fallback, notes, orphan_curves, orphan_pairs, unresolved) = match plain_fallbacks_file(&alignment, &shown) {
        Ok(found) => (Ok(found.balance), found.fallback, found.notes, found.plan.orphan_curves, found.plan.orphan_pairs, found.unresolved),
        Err(e) => (Err(e.clone()), vec![Some(e); curves.len()], Vec::new(), Vec::new(), Vec::new(), Vec::new()),
    };
    let default = BalanceSettings { crown: BalanceSettings::default().crown, ..inputs.bal };
    let auto = balance_alignment(&alignment, &inputs.sup, &default, inputs.whole_metre).map_err(|e| e.to_string());
    let rows = corridor_rows(&alignment, inputs, project_file);
    Computed { alignment, curves, result, rows, auto, fallback, notes, orphan_curves, orphan_pairs, unresolved }
}

/// The rows the corridor would draw for `inputs`: the project's balanced rows
/// (each fallback keeping its plain row) or the plain rows, with the project
/// file's hand overrides. `project_file` is `None` when the alignment has no
/// super file, so its rows are plain, as the corridor would have none.
fn corridor_rows(a: &Alignment, inputs: &Inputs, project_file: Option<&SuperFile>) -> Vec<CurveSuper> {
    calculate_file(a, &inputs.file(project_file)).0
}

pub struct SuperApp {
    project: Project,
    names: Vec<String>,
    picked: Option<usize>,
    /// The picked alignment's data failed to build: why.
    load_error: Option<String>,
    /// The picked alignment's superelevation file exists but cannot be read:
    /// why. The settings shown are the defaults, and this window never writes
    /// the file, so nothing of it is lost.
    super_error: Option<String>,
    computed: Option<Computed>,
    /// The picked alignment's project switch (`super/<a>.json` `balance`) and,
    /// when it is on, each curve's reason for keeping the plain row there
    /// (`None` = the project row is balanced). Read at pick; never written.
    project_balance: bool,
    project_plain: Vec<Option<String>>,
    /// The project's saved super file, kept for its switch and its hand
    /// overrides: the detail graph draws the rows the corridor would use.
    /// `None` when the alignment has no file or it cannot be read.
    project_file: Option<SuperFile>,
    /// The alignment as the window read it, for Save's stale check.
    picked_data: Option<AlignmentData>,
    /// Undo and Redo of the balance choices: the plan before each step.
    /// In-window only; cleared when another alignment is picked or after Save.
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    /// The clash list's selected pair (index of its first curve).
    sel_pair: Option<usize>,
    /// The "Reduce runoff (%)" box.
    reduce_box: f64,
    /// "Balance all" asked to replace saved choices: waits for a second press.
    confirm_all: bool,
    /// The last Save's result, shown in the title bar.
    save_note: Option<String>,
    /// The Save review that is open: what the write changes and the
    /// corridors it marks out of date (hunt 5, answer 3d).
    review: Option<SaveDialog>,
    /// The close ask's Save opened the review: where its write goes on to.
    after_save: Option<LeaveTo>,
    inputs: Inputs,
    /// What `computed` was made with.
    computed_with: Option<Inputs>,
    tab: Tab,
    /// How many Parameters groups fit side by side, as last laid out (0
    /// until the tab is drawn): read by a driven run's state line.
    param_cols: usize,
    /// The hover readout last drawn in the graph, for a driven run's state
    /// line: the station under the pointer, both lanes and the curve whose
    /// row gave them (the selected one, or a dashed neighbour).
    hover: Option<HoverReadout>,
    /// The Curve detail graph: the curve (index), the station typed in the
    /// box, the vertical scale in station metres per % of slope, whether that
    /// scale is fitted to the graph, and whether the neighbouring curves are
    /// drawn dashed.
    detail_curve: usize,
    detail_station: String,
    /// The by-station table's cell being typed in: row and text.
    station_edit: Option<(usize, String)>,
    /// Why the last station typed in the by-station table was refused (it
    /// would put the curve's critical stations out of order, as
    /// RD_SUPEREDIT's apply refuses it), shown over the table.
    station_error: Option<String>,
    vscale: f64,
    vscale_fit: bool,
    neighbours: bool,
    /// The Events tab's Export: the file waiting for an overwrite answer, and
    /// the last result line.
    export_confirm: Option<PathBuf>,
    export_note: Option<String>,
    screenshot: Option<screenshot::Task>,
    drive: Option<Driver>,
    close_now: bool,
    /// The ask that is open: what the answer goes on to.
    leave: Option<LeaveTo>,
    /// What the Open menu last did: the window it started, or why not.
    open_note: Option<Result<String, String>>,
}

/// What the window was asked to do while it had edits that are not saved:
/// it waits for the Save, Discard edits or Cancel ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LeaveTo {
    /// Close the window (its Close button, or the title bar's X).
    Close,
    /// Show the alignment at this place in the list.
    Pick(usize),
}

/// The curve shown after ← (`back`) or → (`on`), of `count` curves: one
/// step, stopping at the first and the last.
fn step_curve(current: usize, count: usize, back: bool, on: bool) -> usize {
    if count == 0 {
        return current;
    }
    let current = current.min(count - 1);
    if back {
        current.saturating_sub(1)
    } else if on {
        (current + 1).min(count - 1)
    } else {
        current
    }
}

impl SuperApp {
    /// Open on `project`'s alignments. `pick` selects one at once.
    pub fn new(cc: &eframe::CreationContext<'_>, folder: PathBuf, pick: Option<&str>, shot: Option<screenshot::Task>) -> Self {
        theme::apply(&cc.egui_ctx);
        let name = folder.file_name().and_then(|n| n.to_str()).unwrap_or("project").to_owned();
        let project = Project::new(&name, &folder);
        let mut app = Self::with_project(project, shot);
        if let Some(name) = pick {
            app.pick_named(name);
        }
        app
    }

    /// Test seam (the window hunt): the window on `project`, `pick` opened.
    #[cfg(test)]
    pub(crate) fn hunt_open(project: Project, pick: Option<&str>) -> Self {
        let mut app = Self::with_project(project, None);
        if let Some(name) = pick {
            app.pick_named(name);
        }
        app
    }

    fn with_project(project: Project, screenshot: Option<screenshot::Task>) -> Self {
        let names = project.alignments().into_iter().filter_map(|a| a.name).collect();
        Self {
            project,
            names,
            picked: None,
            load_error: None,
            super_error: None,
            computed: None,
            project_balance: false,
            project_plain: Vec::new(),
            project_file: None,
            picked_data: None,
            undo: Vec::new(),
            redo: Vec::new(),
            sel_pair: None,
            reduce_box: 10.0,
            confirm_all: false,
            save_note: None,
            review: None,
            after_save: None,
            inputs: Inputs {
                sup: SuperelevationSettings::default(),
                bal: BalanceSettings::default(),
                veh: DesignVehicle::default(),
                whole_metre: false,
                plan: BalancePlan::default(),
                overrides: Vec::new(),
            },
            computed_with: None,
            tab: Tab::Parameters,
            param_cols: 0,
            hover: None,
            detail_curve: 0,
            detail_station: String::new(),
            station_edit: None,
            station_error: None,
            vscale: DEFAULT_VSCALE,
            vscale_fit: true,
            neighbours: true,
            export_confirm: None,
            export_note: None,
            screenshot,
            drive: None,
            close_now: false,
            leave: None,
            open_note: None,
        }
    }

    pub fn start_drive(&mut self, driver: Driver) {
        self.drive = Some(driver);
    }

    /// Close, or show another alignment: at once with nothing unsaved,
    /// otherwise the ask opens first. Hunt 5: both dropped the balance
    /// edits without a word (picking the shown alignment again too).
    fn request(&mut self, to: LeaveTo) {
        if to == LeaveTo::Pick(self.picked.unwrap_or(usize::MAX)) {
            // The alignment already shown: nothing to do, edits kept.
            return;
        }
        if self.dirty() {
            self.leave = Some(to);
        } else {
            self.go(to);
        }
    }

    fn go(&mut self, to: LeaveTo) {
        match to {
            LeaveTo::Close => self.close_now = true,
            LeaveTo::Pick(k) => self.pick(k),
        }
    }

    /// The ask's answer. Save opens the Save review, as the Save button
    /// does; its write goes on (a refusal stays in the review, and the
    /// review's Cancel stays, edits kept). Discard edits goes on without
    /// writing; Cancel stays.
    fn answer_leave(&mut self, answer: ui_kit::Leave) {
        let Some(to) = self.leave.take() else { return };
        match answer {
            ui_kit::Leave::Save => {
                self.start_save();
                if self.review.is_some() {
                    self.after_save = Some(to);
                }
            }
            ui_kit::Leave::Discard => self.go(to),
            ui_kit::Leave::Cancel => {}
        }
    }

    fn pick_named(&mut self, name: &str) {
        if let Some(k) = self.names.iter().position(|n| n == name || n.replace(' ', "_") == name) {
            self.pick(k);
        } else {
            self.load_error = Some(format!("No alignment named '{name}' in this project"));
        }
    }

    /// Pick alignment `k`: its superelevation settings are read from the
    /// project, or are the defaults when it has no super file (never the ones
    /// edited for the alignment before). An unreadable file is reported, and
    /// the defaults are shown as a guess. The balance settings and the
    /// whole-metre switch are kept. Nothing is written back.
    fn pick(&mut self, k: usize) {
        self.picked = Some(k);
        self.export_confirm = None;
        self.export_note = None;
        self.load_error = None;
        self.super_error = None;
        self.computed = None;
        self.computed_with = None;
        self.project_balance = false;
        self.project_plain.clear();
        self.project_file = None;
        self.picked_data = None;
        self.undo.clear();
        self.redo.clear();
        self.sel_pair = None;
        self.confirm_all = false;
        self.detail_curve = 0;
        self.station_edit = None;
        self.station_error = None;
        self.detail_station.clear();
        let name = self.names[k].clone();
        let data = self.project.alignment(&name);
        self.picked_data = data.as_ref().ok().cloned();
        match data.and_then(|d| Alignment::new(&d).map_err(|e| format!("'{name}' doesn't build: {e}"))) {
            Ok(alignment) => {
                // A file that exists but cannot be read is not "no
                // superelevation": say so, rather than showing the defaults
                // as if they were the project's.
                match self.project.read_super_file(&name) {
                    Ok(file) => {
                        self.project_balance = file.as_ref().is_some_and(|f| f.balance);
                        self.inputs.sup = file.as_ref().map_or_else(SuperelevationSettings::default, |f| f.settings.clone());
                        // The boxes start from the file: its balance settings,
                        // whole-metre flag and the plan's decisions.
                        let plan = file.as_ref().map(|f| f.plan.clone()).unwrap_or_default();
                        self.inputs.bal = plan.settings.unwrap_or_default();
                        self.inputs.whole_metre = plan.whole_metre;
                        self.reduce_box = plan.reduce_pct.filter(|p| *p > 0.0).unwrap_or(10.0);
                        self.inputs.plan = BalancePlan { settings: None, whole_metre: false, ..plan };
                        self.inputs.overrides = file.as_ref().map(|f| f.overrides.clone()).unwrap_or_default();
                        self.project_file = file;
                    }
                    Err(e) => {
                        // The defaults on screen are a guess. This window
                        // does not write the file, so it is left as it is.
                        self.super_error = Some(e);
                        self.inputs.sup = SuperelevationSettings::default();
                        self.inputs.bal = BalanceSettings::default();
                        self.inputs.whole_metre = false;
                        self.inputs.plan = BalancePlan::default();
                        self.inputs.overrides = Vec::new();
                    }
                }
                self.computed = Some(compute(alignment, &self.inputs, self.project_file.as_ref()));
                self.computed_with = Some(self.inputs.clone());
                self.sync_plain();
            }
            Err(error) => self.load_error = Some(error),
        }
    }

    /// Recompute when a setting changed since the last time.
    fn refresh(&mut self) {
        if self.computed_with.as_ref() == Some(&self.inputs) {
            return;
        }
        if let Some(old) = self.computed.take() {
            self.computed = Some(compute(old.alignment, &self.inputs, self.project_file.as_ref()));
            self.computed_with = Some(self.inputs.clone());
            self.sync_plain();
        }
    }

    /// The Curves tab's "Project row" column and the state line follow the
    /// working plan: a curve's row is plain when the balance is off or the
    /// plan leaves it so.
    fn sync_plain(&mut self) {
        let on = self.working_file().balance;
        self.project_plain = match (&self.computed, on) {
            (Some(c), true) => c.fallback.clone(),
            _ => Vec::new(),
        };
    }

    /// The file the window would save now.
    fn working_file(&self) -> SuperFile {
        self.inputs.file(self.project_file.as_ref())
    }

    /// What Save would change: the working file against the one read.
    fn dirty(&self) -> bool {
        if self.picked.is_none() || self.computed.is_none() {
            return false;
        }
        // No file yet: the defaults are what is "saved".
        self.working_file() != self.project_file.clone().unwrap_or_default()
    }

    fn can_save(&self) -> bool {
        self.dirty() && self.super_error.is_none() && self.load_error.is_none() && self.picked_data.is_some()
    }

    /// The Save button, Ctrl+S and the close ask's Save: open the review of
    /// what the write changes, with the corridors it marks out of date and
    /// their rebuild ticks. Nothing is written until its Save.
    fn start_save(&mut self) {
        if !self.can_save() {
            return;
        }
        let Some(k) = self.picked else { return };
        let name = self.names[k].clone();
        let new = self.working_file();
        let old = self.project_file.clone().unwrap_or_default();
        let mut lines = Vec::new();
        if new.settings != old.settings {
            lines.push(ReviewLine::plain("The superelevation settings change."));
        }
        if new.plan != old.plan || new.balance != old.balance {
            let (was, now) = (old.plan.choices(), new.plan.choices());
            lines.push(ReviewLine::plain(if was == now {
                format!("The balance choices change ({}).", civil_engine::format::plural(now, "choice"))
            } else {
                format!("Balance choices: from {was} to {now}.")
            }));
        }
        if new.overrides != old.overrides {
            lines.push(ReviewLine::plain(format!("Curve overrides: from {} to {}.", old.overrides.len(), new.overrides.len())));
        }
        if lines.is_empty() {
            lines.push(ReviewLine::plain("The superelevation file changes."));
        }
        let mut dialog = SaveDialog::new(
            format!("Save the superelevation of '{name}'"),
            "Writes the project's superelevation file (a version-history save: Restore puts the old one back). The corridors that use the alignment are marked out of date.",
        );
        dialog.section("Changes", lines);
        dialog.set_corridors(&self.project.dir, &civil_engine::save_review::users_of_alignment(&self.project, &name));
        self.review = Some(dialog);
    }

    /// The review's Save: store the rebuild ticks and write. A refusal
    /// stays in the review; a write goes on where the close ask was going.
    fn finish_review(&mut self) {
        let Some(dialog) = &mut self.review else { return };
        if let Err(e) = dialog.store_corridor_ticks(&self.project.dir) {
            dialog.error = Some(e);
            return;
        }
        self.save();
        if self.dirty() {
            let why = self.save_note.clone().unwrap_or_else(|| "Not saved".to_owned());
            if let Some(dialog) = &mut self.review {
                dialog.error = Some(why);
            }
            return;
        }
        self.review = None;
        if let Some(to) = self.after_save.take() {
            self.go(to);
        }
    }

    /// Write the working settings and plan with [`history::apply_super`]: one
    /// history entry (Restore puts the old file back), the corridors using the
    /// alignment marked out of date. Then the window reads the file again.
    fn save(&mut self) {
        if !self.can_save() {
            return;
        }
        let (Some(k), Some(data)) = (self.picked, self.picked_data.clone()) else { return };
        let name = self.names[k].clone();
        let new = self.working_file();
        let label = format!("Superelevation of '{name}' saved from the superelevation window");
        match history::apply_super(&self.project, &name, self.project_file.as_ref(), &data, &new, &label) {
            Ok(done) => {
                let (curve, tab) = (self.detail_curve, self.tab);
                self.pick(k);
                self.detail_curve = curve.min(self.computed.as_ref().map_or(0, |c| c.curves.len().saturating_sub(1)));
                self.tab = tab;
                self.save_note = Some(format!("Saved {} balance choices to '{}'", done.applied.file.plan.choices(), done.applied.name));
            }
            Err(e) => self.save_note = Some(format!("Not saved: {e}")),
        }
    }

    /// Run `f` on the plan as one undoable step.
    /// `manual`: first turn an automatic file into explicit choices, as part
    /// of the same step (one Undo undoes both).
    fn change(&mut self, manual: bool, f: impl FnOnce(&mut BalancePlan)) {
        let before = (self.inputs.plan.clone(), self.inputs.overrides.clone());
        if manual {
            self.make_manual();
        }
        f(&mut self.inputs.plan);
        if self.inputs.plan != before.0 {
            self.undo.push(before);
            self.redo.clear();
        }
        self.confirm_all = false;
    }

    fn undo_step(&mut self) {
        if let Some((plan, overrides)) = self.undo.pop() {
            self.redo.push((std::mem::replace(&mut self.inputs.plan, plan), std::mem::replace(&mut self.inputs.overrides, overrides)));
        }
    }

    fn redo_step(&mut self) {
        if let Some((plan, overrides)) = self.redo.pop() {
            self.undo.push((std::mem::replace(&mut self.inputs.plan, plan), std::mem::replace(&mut self.inputs.overrides, overrides)));
        }
    }

    /// Turn an automatic file's current state into explicit manual choices,
    /// with no change in the rows (design §Review 2): each balanced curve a
    /// choice, each fixed pair its fix, a pair the rules left alone `leave`.
    /// A project with the balance off starts from no choices (plain rows).
    fn make_manual(&mut self) {
        if self.inputs.plan.mode == BalanceMode::Manual {
            return;
        }
        let on = self.working_file().balance;
        let Some(c) = &self.computed else { return };
        let mut plan = self.inputs.plan.clone();
        plan.mode = BalanceMode::Manual;
        if on {
            if let Ok(b) = &c.result {
                for (i, st) in b.curves.iter().enumerate() {
                    if matches!(st, CurveStatus::Balanced(_)) && !plan.curves.iter().any(|x| (x.curve_start - c.curves[i].start).abs() <= OVERRIDE_MATCH) {
                        plan.curves.push(CurveChoice { curve_start: c.curves[i].start, pct_in: None, pct_out: None });
                    }
                }
                for p in &b.pairs {
                    let (f, g) = (c.curves[p.first].start, c.curves[p.second].start);
                    if plan.pairs.iter().any(|x| (x.first_start - f).abs() <= OVERRIDE_MATCH) {
                        continue;
                    }
                    let fix = match p.outcome {
                        PairOutcome::FixedSameDirection => Some(PairFix::ShareTangent),
                        PairOutcome::FixedDirectRotation => Some(PairFix::DirectRotation),
                        PairOutcome::Skipped | PairOutcome::Refused(_) => Some(PairFix::Leave),
                        PairOutcome::NoClash => None,
                    };
                    if let Some(fix) = fix {
                        plan.pairs.push(PairChoice { first_start: f, second_start: g, fix, forced: false });
                    }
                }
            }
        }
        self.inputs.plan = plan;
    }

    /// Whether the pair starting at curve `first` turns one way (`true`) or
    /// opposite ways; `None` when it is no pair of balanceable curves. Share
    /// tangent is for the first, Direct rotation for the second.
    fn pair_same(&self, first: usize) -> Option<bool> {
        let c = self.computed.as_ref()?;
        let p = c.auto.as_ref().ok()?.pairs.iter().find(|p| p.first == first)?;
        Some(c.curves[p.first].left == c.curves[p.second].left)
    }

    /// Whether curve `k` can be balanced at all (not a spiral curve).
    fn balanceable(&self, k: usize) -> bool {
        self.computed.as_ref().is_some_and(|c| matches!(c.auto.as_ref().ok().and_then(|b| b.curves.get(k)), Some(CurveStatus::Balanced(_))))
    }

    /// "Balance this curve": the curve is balanced by the VB's search again
    /// (its typed percents, if any, are cleared).
    fn balance_this_curve(&mut self) {
        let k = self.detail_curve;
        let Some(start) = self.computed.as_ref().and_then(|c| c.curves.get(k).map(|i| i.start)) else { return };
        if !self.balanceable(k) {
            return;
        }
        self.change(true, |p| {
            p.curves.retain(|x| (x.curve_start - start).abs() > OVERRIDE_MATCH);
            p.curves.push(CurveChoice { curve_start: start, pct_in: None, pct_out: None });
        });
    }

    /// "Balance all": every curve balanced, no typed percents and no pair
    /// choices. With saved choices it asks first (a second press confirms).
    fn balance_all(&mut self) {
        let Some(c) = &self.computed else { return };
        if self.inputs.plan.choices() > 0 && !self.confirm_all {
            self.confirm_all = true;
            return;
        }
        let starts: Vec<f64> = (0..c.curves.len()).filter(|k| self.balanceable(*k)).map(|k| c.curves[k].start).collect();
        self.change(true, |p| {
            p.curves = starts.iter().map(|s| CurveChoice { curve_start: *s, pct_in: None, pct_out: None }).collect();
            p.pairs.clear();
        });
    }

    /// Choose `fix` for the selected pair; both of its curves are balanced
    /// too (a fix needs both).
    fn fix_pair(&mut self, fix: PairFix) {
        let Some(i) = self.sel_pair else { return };
        // The buttons are disabled the same way: a tangent is shared only
        // by a pair turning one way, a direct rotation only by opposite ones.
        match (fix, self.pair_same(i)) {
            (_, None) | (PairFix::ShareTangent, Some(false)) | (PairFix::DirectRotation, Some(true)) => return,
            _ => {}
        }
        let Some(c) = &self.computed else { return };
        let (Some(a), Some(b)) = (c.curves.get(i), c.curves.get(i + 1)) else { return };
        let (f, g) = (a.start, b.start);
        let forced = fix == PairFix::DirectRotation
            && c.auto.as_ref().ok().and_then(|bal| bal.pairs.iter().find(|p| p.first == i)).is_some_and(|p| p.overlap < self.inputs.bal.direct_overlap_min);
        self.change(true, |p| {
            for s in [f, g] {
                if !p.curves.iter().any(|x| (x.curve_start - s).abs() <= OVERRIDE_MATCH) {
                    p.curves.push(CurveChoice { curve_start: s, pct_in: None, pct_out: None });
                }
            }
            p.pairs.retain(|x| (x.first_start - f).abs() > OVERRIDE_MATCH);
            p.pairs.push(PairChoice { first_start: f, second_start: g, fix, forced });
        });
    }

    /// "Apply reduction": every runoff is cut by the box's percent after the
    /// balance (0 removes the reduction).
    fn apply_reduction(&mut self) {
        let v = self.reduce_box;
        self.change(false, |p| p.reduce_pct = (v > 0.0 && v < 100.0).then_some(v));
    }

    /// Remove the choices that match nothing now (the curve moved or went).
    fn discard_orphans(&mut self) {
        let Some(c) = &self.computed else { return };
        let (oc, op) = (c.orphan_curves.clone(), c.orphan_pairs.clone());
        self.change(false, |p| {
            let mut n = 0;
            p.curves.retain(|_| {
                n += 1;
                !oc.contains(&(n - 1))
            });
            let mut n = 0;
            p.pairs.retain(|_| {
                n += 1;
                !op.contains(&(n - 1))
            });
        });
    }

    /// "Start from calculated rows": no choices, every row plain.
    fn start_from_plain(&mut self) {
        self.change(false, |p| *p = BalancePlan { mode: BalanceMode::Manual, ..Default::default() });
    }

    /// One line of what the window shows now: the alignment, the first
    /// curve's Se and each pair's outcome. A driven run prints it at the end.
    fn state_line(&self) -> String {
        let name = self.picked.map_or("-".to_owned(), |k| self.names[k].clone());
        let Some(Computed { result: Ok(b), .. }) = &self.computed else { return format!("super-window: {name} | no balance") };
        let se = match b.curves.first() {
            Some(CurveStatus::Balanced(c)) => format!("{:.2}", c.se),
            _ => "-".to_owned(),
        };
        let pairs: Vec<String> = b.pairs.iter().map(|p| outcome_text(&p.outcome)).collect();
        let detail = match (&self.computed, parse_station(&self.detail_station)) {
            (Some(c), Some(st)) if !c.curves.is_empty() && !c.rows.is_empty() => {
                let k = self.detail_curve.min(c.curves.len() - 1);
                let info = &c.curves[k];
                let x = c.alignment.station_to_internal(st);
                curve_row(&c.rows, info.start)
                    .and_then(|row| row_lanes_at(&self.inputs.sup, row, x, info.left))
                    .map_or("none".to_owned(), |(outside, inside)| format!("{outside:.2}/{inside:.2}"))
            }
            _ => "-".to_owned(),
        };
        let events = event_rows(b, self.inputs.sup.normal_crown).len();
        let widen = match &self.computed {
            Some(c) => c.curves.first().map_or("-".to_owned(), |info| {
                match curve_widening(info.radius, &self.inputs.sup, &self.inputs.veh) {
                    Ok(w) => format!("{:.2}/{:.2}", w.simple, w.aashto),
                    Err(why) => format!("refused: {why}"),
                }
            }),
            None => "-".to_owned(),
        };
        let export = if self.export_confirm.is_some() {
            "asked"
        } else if self.export_note.as_deref().is_some_and(|n| n.starts_with("Wrote")) {
            "wrote"
        } else {
            "-"
        };
        let super_file = if self.super_error.is_some() { "unreadable" } else { "ok" };
        let project = if self.super_error.is_some() {
            "unknown"
        } else if self.project_balance {
            "balanced"
        } else {
            "plain"
        };
        // The first curve's drawn run lengths (runout/runoff, in/out) and
        // the graph's hover readout, for the driven runs' checks.
        let runs = self.computed.as_ref().and_then(|c| c.curves.first().and_then(|info| curve_row(&c.rows, info.start))).map(run_lengths);
        let runs = runs.map_or("-".to_owned(), |r| format!("{:.2}/{:.2}/{:.2}/{:.2}", r.runout_in, r.runoff_in, r.runout_out, r.runoff_out));
        let hover = match (&self.hover, &self.computed) {
            (Some(h), Some(c)) => format!("{} left {:.2} right {:.2} curve {}", format_station(c.alignment.internal_to_station(h.station), 2), h.left, h.right, h.curve + 1),
            _ => "-".to_owned(),
        };
        format!(
            "super-window: {name} | project {project} | plain {} | speed {} | se1 {se} | runs1 {runs} | widen {widen} | pairs [{}] | detail curve {} lanes {detail} | hover {hover} | vscale {vscale:.3} | neighbours {neighbours} | events {events} | export {export} | params {params} | super file {super_file} | choices {choices} mode {mode} | dirty {dirty} | undo {undo} redo {redo} | overrides {overrides}",
            self.project_plain.iter().filter(|w| w.is_some()).count(),
            self.inputs.sup.design_speed_kmh,
            pairs.join("; "),
            self.detail_curve + 1,
            vscale = self.vscale,
            neighbours = if self.neighbours { "on" } else { "off" },
            params = self.param_cols,
            choices = self.inputs.plan.choices(),
            mode = if self.inputs.plan.mode == BalanceMode::Manual { "manual" } else { "auto" },
            dirty = self.dirty(),
            undo = self.undo.len(),
            redo = self.redo.len(),
            overrides = self.inputs.overrides.len()
        )
    }

    /// The window's keys, the set every editor window has: Ctrl+S saves;
    /// Ctrl+Z and Ctrl+Y (Ctrl+Shift+Z) undo and redo a balance choice;
    /// F fits the graph's scale; ← → (PgUp PgDn) show the previous and the
    /// next curve. The single keys do nothing while a text field has the
    /// keyboard.
    fn keyboard(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) {
            self.start_save();
            return;
        }
        // Ctrl+Z and Ctrl+Y (or Ctrl+Shift+Z): the Undo and Redo buttons.
        let (undo, redo) = ctx.input(|i| {
            (
                i.modifiers.command && !i.modifiers.shift && i.key_pressed(egui::Key::Z),
                i.modifiers.command && (i.key_pressed(egui::Key::Y) || (i.modifiers.shift && i.key_pressed(egui::Key::Z))),
            )
        });
        if undo {
            self.undo_step();
            return;
        }
        if redo {
            self.redo_step();
            return;
        }
        if !ui_kit::plain_keys_allowed(ctx) {
            return;
        }
        let (fit, back, on) = ctx.input(|i| {
            let plain = i.modifiers.is_none();
            (
                plain && i.key_pressed(egui::Key::F),
                plain && (i.key_pressed(egui::Key::ArrowLeft) || i.key_pressed(egui::Key::PageUp)),
                plain && (i.key_pressed(egui::Key::ArrowRight) || i.key_pressed(egui::Key::PageDown)),
            )
        });
        if fit {
            self.vscale_fit = true;
        }
        let count = self.computed.as_ref().map_or(0, |c| c.curves.len());
        self.detail_curve = step_curve(self.detail_curve, count, back, on);
    }

    fn title_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui_kit::window_title(ui, ui_kit::window_name::SUPER);
            let current = self.picked.map(|k| self.names[k].clone()).unwrap_or_else(|| "Pick an alignment".to_owned());
            let mut choice = None;
            egui::ComboBox::from_id_salt("super-alignment").selected_text(current).width(150.0).show_ui(ui, |ui| {
                for (k, name) in self.names.iter().enumerate() {
                    if ui.selectable_label(self.picked == Some(k), name).named(name).clicked() {
                        choice = Some(k);
                    }
                }
            });
            if let Some(k) = choice {
                self.request(LeaveTo::Pick(k));
            }
            // The alignment's other windows: the same menu in every window.
            if let Some(k) = self.picked {
                let name = self.names[k].clone();
                let corridors = crate::open_window::corridors_on(&self.project, &name);
                if let Some(window) = ui_kit::open_menu(ui, &[crate::open_window::Sibling::Superelevation], !corridors.is_empty()) {
                    self.open_note = Some(crate::open_window::open_sibling(window, &self.project.dir, &name, corridors.first().map(String::as_str), None));
                }
                if let Some(Err(why)) = &self.open_note {
                    ui.label(RichText::new(why).size(theme::font::SMALL).color(theme::WARNING));
                }
            }
            // The curve, the neighbours and the scale of the graph below.
            let count = self.computed.as_ref().map_or(0, |c| c.curves.len());
            if count > 0 {
                self.detail_curve = self.detail_curve.min(count - 1);
                let mut chosen = None;
                egui::ComboBox::from_id_salt("detail-curve")
                    .selected_text(format!("Curve {} of {count}", self.detail_curve + 1))
                    .width(120.0)
                    .show_ui(ui, |ui| {
                        for j in 0..count {
                            if ui.selectable_label(self.detail_curve == j, format!("Curve {} of {count}", j + 1)).named(&format!("Curve {} of {count}", j + 1)).clicked() {
                                chosen = Some(j);
                            }
                        }
                    });
                if let Some(j) = chosen {
                    self.detail_curve = j;
                }
                let neighbours = ui.checkbox(&mut self.neighbours, "Neighbours");
                control::seen_value(neighbours, "Neighbours", Kind::Button, || self.neighbours.to_string())
                    .on_hover_text("Draw the previous and next curves' lane slopes dashed, at their true stations");
                ui.label("Vertical scale");
                let changed = ui
                    .add(egui::DragValue::new(&mut self.vscale).range(MIN_VSCALE..=MAX_VSCALE).speed(0.25).suffix("×"))
                    .on_hover_text("Station metres per % of slope")
                    .changed();
                if changed {
                    self.vscale_fit = false;
                }
                if ui.button("Fit (F)").named("Fit").on_hover_text("Set the scale that fills the graph (F)").clicked() {
                    self.vscale_fit = true;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Close").named("Close").clicked() {
                    self.request(LeaveTo::Close);
                }
                if let Some(error) = &self.super_error {
                    // The tab rows keep their place (a driven script clicks
                    // them); the reason is here and in full on Parameters.
                    ui.label(RichText::new("Super file unreadable").size(theme::font::SMALL).color(theme::DANGER))
                        .on_hover_text(format!("{error}. The settings shown are the defaults, not the project's; the file is left untouched."));
                }
                let saved = self.save_note.as_deref().is_some_and(|n| n.starts_with("Saved"));
                let hint = if let Some(note) = &self.save_note {
                    note.clone()
                } else if self.dirty() {
                    "Unsaved changes".to_owned()
                } else if self.picked.is_some() {
                    self.project_line()
                } else {
                    String::new()
                };
                ui.label(RichText::new(hint).size(theme::font::SMALL).color(if saved { ui_kit::Tone::Success.color() } else { theme::TEXT_DIM })).on_hover_text(
                    "Balanced / Not balanced: what the project's saved superelevation file makes of this alignment's rows. \
                     Nothing is written until you press Save (the settings and balance choices) or Export CSV (a file).",
                );
            });
        });
    }

    fn parameters_tab(&mut self, ui: &mut egui::Ui) {
        // Three groups side by side when the width holds them, in equal
        // columns, the rest wrapped below: all the fields fit the usual
        // divider position without scrolling at the usual window size.
        let avail = ui.available_width();
        let mut start = 0;
        while start < PARAM_GROUP_WIDTHS.len() {
            let mut count = 1;
            let mut widest = PARAM_GROUP_WIDTHS[start];
            while start + count < PARAM_GROUP_WIDTHS.len() {
                let w = widest.max(PARAM_GROUP_WIDTHS[start + count]);
                // An equal split must hold the row's widest group.
                if (count + 1) as f32 * w > avail {
                    break;
                }
                widest = w;
                count += 1;
            }
            if start == 0 {
                self.param_cols = count;
            }
            if start > 0 {
                ui.add_space(theme::space::LG);
            }
            let from = start;
            ui.columns(count, |cols| {
                for (j, col) in cols.iter_mut().enumerate() {
                    match from + j {
                        0 => self.super_params_group(col),
                        1 => self.balance_params_group(col),
                        _ => self.vehicle_params_group(col),
                    }
                }
            });
            start += count;
        }
        ui.add_space(theme::space::SM);
        ui.label(
            RichText::new(
                "The balance uses the normal crown above, not a crown of its own. The Curves tab's widening uses the \
                 design vehicle, the lanes rotated, the design speed and the lane width. Save writes the superelevation and \
                 balance settings; the design vehicle is not saved.",
            )
            .size(theme::font::SMALL)
            .color(theme::TEXT_DIM),
        );
        if let Some(error) = &self.super_error {
            // At the end, so the settings keep their places; the top bar
            // marks it on every tab.
            ui.add_space(theme::space::SM);
            ui.label(
                RichText::new(format!(
                    "The project's superelevation file cannot be read ({error}); the values above are the defaults, \
                     not the project's, and the file is left as it is."
                ))
                .color(theme::DANGER),
            );
        }
    }

    /// The Parameters tab's design settings: speed, e and crown.
    fn super_params_group(&mut self, ui: &mut egui::Ui) {
        let sup = &mut self.inputs.sup;
        ui.label(ui_kit::heading("Superelevation"));
        egui::Grid::new("super-params").num_columns(2).spacing([theme::space::LG, theme::space::XXS]).show(ui, |ui| {
            number(ui, "Design speed (km/h)", &mut sup.design_speed_kmh, 10.0..=200.0, 1.0);
            number(ui, "Maximum e (%)", &mut sup.e_max, 0.0..=20.0, 0.1);
            number(ui, "Normal crown (%)", &mut sup.normal_crown, 0.0..=10.0, 0.1);
            number(ui, "Lane width (m)", &mut sup.lane_width, 0.5..=10.0, 0.1);
            ui.label("Lanes rotated");
            ui.add(egui::DragValue::new(&mut sup.lanes_rotated).range(1..=8));
            ui.end_row();
            number(ui, "Runoff on the tangent", &mut sup.runoff_on_tangent, 0.0..=1.0, 0.01);
            number(ui, "Maximum rollover (%)", &mut sup.max_rollover, 0.0..=20.0, 0.1);
        });
    }

    /// The Parameters tab's balance settings.
    fn balance_params_group(&mut self, ui: &mut egui::Ui) {
        let bal = &mut self.inputs.bal;
        ui.label(ui_kit::heading("Balance"));
        egui::Grid::new("balance-params").num_columns(2).spacing([theme::space::LG, theme::space::XXS]).show(ui, |ui| {
            number(ui, "Search starts (% of runoff outside)", &mut bal.pct_min, 0.0..=100.0, 0.5);
            number(ui, "Search limit (%)", &mut bal.pct_max, 0.0..=100.0, 0.5);
            number(ui, "Search step (%)", &mut bal.pct_step, 0.1..=10.0, 0.1);
            number(ui, "Full-Se share to reach (%)", &mut bal.full_share_min, 0.0..=100.0, 0.5);
            number(ui, "Smallest overlap to rotate directly (m)", &mut bal.direct_overlap_min, 0.0..=200.0, 1.0);
            ui.label("Scale the second curve's runoff twice");
            let r = ui.checkbox(&mut bal.scale_second_twice, "");
            control::seen_value(r, "Scale the second curve's runoff twice", Kind::Button, || bal.scale_second_twice.to_string());
            ui.end_row();
            ui.label("Runoff in whole metres");
            let r = ui.checkbox(&mut self.inputs.whole_metre, "");
            control::seen_value(r, "Runoff in whole metres", Kind::Button, || self.inputs.whole_metre.to_string());
            ui.end_row();
        });
    }

    /// The Parameters tab's design vehicle, which the widening uses.
    fn vehicle_params_group(&mut self, ui: &mut egui::Ui) {
        let veh = &mut self.inputs.veh;
        ui.label(RichText::new("Design vehicle (widening)").strong()).on_hover_text("Not saved: the widening uses these only while the window is open");
        egui::Grid::new("vehicle-params").num_columns(2).spacing([theme::space::LG, theme::space::XXS]).show(ui, |ui| {
            number(ui, "Track width u (m)", &mut veh.track_width, 0.0..=10.0, 0.01);
            number(ui, "Wheel base L (m)", &mut veh.wheel_base, 0.1..=50.0, 0.01);
            number(ui, "Front overhang A (m)", &mut veh.front_overhang, 0.0..=10.0, 0.01);
            number(ui, "Tractor length (m)", &mut veh.tractor_length, 0.0..=30.0, 0.01);
            number(ui, "Lateral clearance C (m)", &mut veh.clearance, 0.0..=5.0, 0.01);
        });
    }

    fn curves_tab(&mut self, ui: &mut egui::Ui) {
        let Some(c) = &self.computed else { return };
        let balance = match &c.result {
            Ok(b) => b,
            Err(e) => return error_line(ui, e),
        };
        let rows = curve_rows(&c.alignment, &c.curves, balance, &c.rows, &self.inputs.sup, &self.inputs.veh);
        if rows.is_empty() {
            ui_kit::empty_state(ui, "This alignment has no curves.", "Superelevation is applied on curves; pick another alignment.");
            return;
        }
        ui.label(RichText::new("Curves (hover for what the columns mean)").size(theme::font::SMALL).color(theme::TEXT_DIM)).on_hover_text(
                "Runout and runoff are the drawn row's lengths in metres at each end: runout from normal crown to level crown, \
                 runoff on to full Se (a direct rotation has no runout). Widening: the simple SA drives; the AASHTO result \
                 (Wc − N·w) is shown beside it. N is the lanes rotated, at the design speed and lane width; a radius below \
                 the wheel base has none: a dash with the reason on hover, or the reason in red once you set the design \
                 vehicle on Parameters. Click a row to show that curve in the graph above.",
        );
        ui.add_space(theme::space::XS);
        let mut picked: Option<usize> = None;
        // The default vehicle is nobody's choice: its refusals are not faults.
        let vehicle_set = self.inputs.veh != DesignVehicle::default();
        egui::ScrollArea::both().id_salt("super-curves-scroll").max_height(CURVES_LIST_HEIGHT).auto_shrink([false, true]).show(ui, |ui| {
            egui::Grid::new("super-curves").num_columns(if self.project_plain.is_empty() { 13 } else { 14 }).striped(true).spacing([theme::space::LG, theme::space::XS]).show(ui, |ui| {
                for h in ["#", "PC station", "PT station", "R (m)", "Side", "Se (%)", "Runout in", "Runoff in", "Runout out", "Runoff out", "SA (m)", "AASHTO (m)", "Status"] {
                    ui.label(ui_kit::col_head(h));
                }
                if !self.project_plain.is_empty() {
                    ui.label(ui_kit::heading("Project row"));
                }
                ui.end_row();
                control::table("Curves", &["#", "PC station", "PT station", "R (m)", "Side", "Se (%)"], || {
                    rows.iter()
                        .map(|r| {
                            vec![
                                r.number.to_string(),
                                format_station(r.pc, 2),
                                format_station(r.pt, 2),
                                format!("{:.3}", r.radius),
                                r.side.to_string(),
                                r.se.map_or("—".to_owned(), |v| format!("{v:.2}")),
                            ]
                        })
                        .collect()
                });
                for r in &rows {
                    let k = r.number - 1;
                    let selected = self.detail_curve == k;
                    let mut cell = |ui: &mut egui::Ui, text: RichText| -> egui::Response {
                        let response = ui.add(egui::Button::selectable(selected, text));
                        if response.clicked() {
                            picked = Some(k);
                        }
                        response
                    };
                    cell(ui, RichText::new(r.number.to_string())).named(&format!("Curve row {}", r.number));
                    cell(ui, RichText::new(format_station(r.pc, 2)));
                    cell(ui, RichText::new(format_station(r.pt, 2)));
                    cell(ui, RichText::new(format!("{:.3}", r.radius)));
                    cell(ui, RichText::new(r.side));
                    cell(ui, RichText::new(r.se.map_or("—".to_owned(), |v| format!("{v:.2}"))));
                    for v in [r.runs.map(|x| x.runout_in), r.runs.map(|x| x.runoff_in), r.runs.map(|x| x.runout_out), r.runs.map(|x| x.runoff_out)] {
                        cell(ui, RichText::new(v.map_or("—".to_owned(), |v| format!("{v:.2}"))));
                    }
                    let (sa, fault, why) = sa_cell(&r.widening, vehicle_set);
                    let sa = cell(ui, if fault { RichText::new(sa).color(theme::DANGER) } else { RichText::new(sa) });
                    if let Some(why) = why {
                        sa.on_hover_text(why);
                    }
                    cell(ui, RichText::new(r.widening.as_ref().map_or("—".to_owned(), |w| format!("{:.2}", w.aashto))));
                    cell(ui, RichText::new(&r.status));
                    if !self.project_plain.is_empty() {
                        match self.project_plain.get(k).and_then(|w| w.as_deref()) {
                            Some(why) => {
                                cell(ui, RichText::new("plain").color(theme::DANGER)).on_hover_text(why);
                            }
                            None => {
                                cell(ui, RichText::new("balanced"));
                            }
                        };
                    }
                    ui.end_row();
                }
            });
        });
        if let Some(k) = picked.take() {
            self.detail_curve = k;
        }
        self.stations_table(ui);
        // Why each plain row is plain (the project's rule, not this window's balance).
        for (k, why) in self.project_plain.iter().enumerate() {
            if let Some(why) = why {
                let why = why.strip_prefix("balance: ").unwrap_or(why);
                ui.label(RichText::new(format!("Curve {}: the project row is plain: {why}", k + 1)).size(theme::font::SMALL).color(theme::TEXT_DIM));
            }
        }
    }

    /// "Superelevation by station": the picked curve's eight critical stations
    /// with both lane slopes there. A station cell is typed: it becomes a hand
    /// override exactly as RD_SUPEREDIT's (a value equal to the calculated one
    /// is none), marked in the last column, which has a Clear for that row.
    /// Undo, Redo and Save cover them like the balance choices.
    fn stations_table(&mut self, ui: &mut egui::Ui) {
        let Some(c) = &self.computed else { return };
        let Some(info) = c.curves.get(self.detail_curve) else { return };
        ui.add_space(theme::space::XS);
        ui.label(ui_kit::heading("Superelevation by station"));
        if let Some(e) = &self.station_error {
            error_line(ui, e);
        }
        let Some(row) = curve_row(&c.rows, info.start) else {
            ui.label(RichText::new("This curve needs no superelevation: the lanes keep the crown.").size(theme::font::SMALL).color(theme::TEXT_DIM));
            return;
        };
        const NAMES: [&str; 8] =
            ["Begin Normal Crown", "Level Crown", "Reverse Crown", "Begin Full Super", "End Full Super", "Reverse Crown Out", "Level Crown Out", "End Normal Crown"];
        let (curve, start) = (self.detail_curve, info.start);
        let mut set: Option<(usize, f64)> = None;
        let mut clear: Option<usize> = None;
        let mut typing = self.station_edit.clone();
        egui::Grid::new("super-by-station").num_columns(6).striped(true).spacing([theme::space::XL, theme::space::XXS]).show(ui, |ui| {
            for h in ["Curve", "Critical station", "Station", "Left lane %", "Right lane %", "Override"] {
                ui.label(ui_kit::col_head(h));
            }
            ui.end_row();
            control::table("By station", &["Curve", "Critical station", "Station", "Left lane %", "Right lane %", "Override"], || {
                row.stations()
                    .iter()
                    .enumerate()
                    .map(|(i, x)| {
                        let (left, right) = cross_slopes(std::slice::from_ref(row), &self.inputs.sup, *x);
                        vec![
                            (curve + 1).to_string(),
                            NAMES[i].to_owned(),
                            format_station(c.alignment.internal_to_station(*x), 2),
                            format!("{left:.2}"),
                            format!("{right:.2}"),
                            if row.overridden[i] { "Override" } else { "–" }.to_owned(),
                        ]
                    })
                    .collect()
            });
            for (i, x) in row.stations().iter().enumerate() {
                let (left, right) = cross_slopes(std::slice::from_ref(row), &self.inputs.sup, *x);
                ui.label((curve + 1).to_string());
                ui.label(NAMES[i]);
                let shown = format_station(c.alignment.internal_to_station(*x), 2);
                let mut text = match &typing {
                    Some((j, t)) if *j == i => t.clone(),
                    _ => shown.clone(),
                };
                let r = ui.add_sized([96.0, 20.0], egui::TextEdit::singleline(&mut text).id_salt(("station-cell", curve, i)));
                let r = control::seen_value(r, &format!("Station {}.{}", curve + 1, NAMES[i]), Kind::Field, || text.clone());
                if r.changed() || r.has_focus() {
                    typing = Some((i, text.clone()));
                }
                if r.lost_focus() {
                    typing = None;
                    if text.trim() != shown {
                        if let Some(v) = parse_station(&text) {
                            set = Some((i, c.alignment.station_to_internal(v)));
                        }
                    }
                }
                ui.label(format!("{left:.2}"));
                ui.label(format!("{right:.2}"));
                if row.overridden[i] {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Override").color(theme::PRIMARY));
                        if ui.small_button("Clear").named(&format!("Clear override {}.{}", curve + 1, NAMES[i])).on_hover_text("Go back to the calculated station").clicked() {
                            clear = Some(i);
                        }
                    });
                } else {
                    ui.label("–");
                }
                ui.end_row();
            }
        });
        self.station_edit = typing;
        if let Some((i, v)) = set {
            self.set_station(start, i, Some(v));
        }
        if let Some(i) = clear {
            self.set_station(start, i, None);
        }
    }

    /// Pin station `k` of the curve starting at `start` to `value` (internal
    /// station), or clear its override (`None`). A value within 1 mm of the
    /// calculated one is no override, as in [`overrides_from_table`]. One
    /// undoable step.
    fn set_station(&mut self, start: f64, k: usize, value: Option<f64>) {
        let Some(c) = &self.computed else { return };
        let calculated = {
            let file = SuperFile { overrides: Vec::new(), ..self.working_file() };
            curve_row(&calculate_file(&c.alignment, &file).0, start).map(|r| r.stations()[k])
        };
        let value = value.filter(|v| calculated.is_none_or(|c| (v - c).abs() > 0.001));
        // Build the list the change would make first.
        let mut candidate = self.inputs.overrides.clone();
        let at = candidate.iter().position(|o| (o.curve_start - start).abs() <= OVERRIDE_MATCH);
        match (at, value) {
            (Some(j), v) => {
                candidate[j].stations[k] = v;
                if candidate[j].is_empty() {
                    candidate.remove(j);
                }
            }
            (None, Some(v)) => {
                let mut o = CurveOverride { curve_start: start, ..Default::default() };
                o.stations[k] = Some(v);
                candidate.push(o);
            }
            (None, None) => {}
        }
        // A station that would put the curve's critical stations out of order
        // is refused here, as RD_SUPEREDIT's apply refuses it: the engine
        // would drop the whole override with a warning, leaving a file entry
        // the table shows as calculated and cannot clear.
        if value.is_some() {
            let base = {
                let mut file = SuperFile { overrides: candidate.clone(), ..self.working_file() };
                file.overrides.retain(|o| (o.curve_start - start).abs() > OVERRIDE_MATCH);
                calculate_file(&c.alignment, &file).0
            };
            let Some(mut row) = curve_row(&base, start).cloned() else {
                self.station_error = Some("Not changed: this curve has no superelevation row to edit.".to_owned());
                return;
            };
            if let Some(o) = candidate.iter().find(|o| (o.curve_start - start).abs() <= OVERRIDE_MATCH) {
                let a = &c.alignment;
                let shown = |x: f64| format_station(a.internal_to_station(x), 2);
                if let Err(e) = civil_engine::superelevation::apply_override(&mut row, o, &shown) {
                    self.station_error = Some(format!("Not changed: {e}."));
                    return;
                }
            }
        }
        self.station_error = None;
        if candidate != self.inputs.overrides {
            let before = (self.inputs.plan.clone(), self.inputs.overrides.clone());
            self.inputs.overrides = candidate;
            self.undo.push(before);
            self.redo.clear();
        }
    }

    /// What the project's saved switch makes of this alignment's rows.
    fn project_line(&self) -> String {
        if self.super_error.is_some() {
            // The file cannot be read: its switch is not known, not off.
            "Balance unknown (super file unreadable)".to_owned()
        } else if self.project_balance {
            "Balanced".to_owned()
        } else {
            "Not balanced".to_owned()
        }
    }

    /// The curve detail graph: always in the top part of the window, whatever
    /// tab is open below. One curve is drawn solid; when the box is on, the
    /// previous and next curves' lane slopes are dashed at their own stations,
    /// so an overlap or the tangent between them shows. The vertical scale is
    /// in station metres per % of slope, as the profile editor's exaggeration
    /// and RD_SUPERVIEW's `VSCALE`; `Fit` fills the graph with it.
    fn detail_pane(&mut self, ui: &mut egui::Ui) {
        self.hover = None;
        if let Some(error) = &self.load_error {
            error_line(ui, error);
            return;
        }
        let Some(c) = &self.computed else {
            if self.names.is_empty() { ui_kit::empty_state(ui, "This project has no alignments.", "Create or import an alignment, then open this window again.") } else { ui_kit::empty_state(ui, "Pick an alignment above.", "") }
            return;
        };
        if c.curves.is_empty() {
            ui_kit::empty_state(ui, "This alignment has no curves.", "Superelevation is applied on curves; pick another alignment.");
            return;
        }
        let count = c.curves.len();
        self.detail_curve = self.detail_curve.min(count - 1);
        // The action row over the graph: Save, Undo, Redo (one set, none in
        // the Balance tab) and the station box.
        let (mut do_save, mut do_undo, mut do_redo) = (false, false, false);
        let (can_save, can_undo, can_redo) = (self.can_save(), !self.undo.is_empty(), !self.redo.is_empty());
        let (example, example_plain) = station_examples(c.alignment.internal_to_station(0.0));
        ui.horizontal(|ui| {
            do_save = ui
                .add_enabled(can_save, ui_kit::save_button("Save", can_save)).named("Save")
                .on_hover_text("Review, then write the settings and balance choices to the project's superelevation file (Restore can put the old one back)")
                .clicked();
            do_undo = ui.add_enabled(can_undo, egui::Button::new("Undo")).named("Undo").on_hover_text("Undo the last balance choice (Ctrl+Z)").clicked();
            do_redo = ui.add_enabled(can_redo, egui::Button::new("Redo")).named("Redo").on_hover_text("Redo (Ctrl+Y)").clicked();
            ui.separator();
            ui.label("Station");
            let r = ui.add(egui::TextEdit::singleline(&mut self.detail_station).desired_width(110.0).hint_text(example.as_str()));
            control::seen_value(r, "Detail station", Kind::Field, || self.detail_station.clone());
        });
        if do_save {
            self.start_save();
        }
        if do_undo {
            self.undo_step();
        }
        if do_redo {
            self.redo_step();
        }
        // These may have recomputed: read the picture again.
        self.refresh();
        let Some(c) = &self.computed else { return };
        let k = self.detail_curve;
        let info = &c.curves[k];
        let Some(row) = curve_row(&c.rows, info.start) else {
            ui.add_space(theme::space::SM);
            ui.label("This curve needs no superelevation (below the crown): the lanes keep the crown.");
            return;
        };
        // The pair this curve belongs to, so a refusal or a fix is explained here too.
        if let Ok(balance) = &c.result {
            for p in balance.pairs.iter().filter(|p| p.first == k || p.second == k) {
                let text = pair_line(p.first, p.second, &p.outcome);
                if matches!(p.outcome, PairOutcome::Refused(_)) {
                    ui.label(RichText::new(text).color(theme::DANGER));
                } else {
                    ui.label(RichText::new(text).color(theme::TEXT_DIM));
                }
            }
        }
        let a = &c.alignment;
        let typed = parse_station(&self.detail_station).map(|st| a.station_to_internal(st));
        let at = typed.and_then(|x| row_lanes_at(&self.inputs.sup, row, x, info.left));
        if self.detail_station.trim().is_empty() {
            ui.label("Type a station to read the slopes there.");
        } else if typed.is_none() {
            ui.label(RichText::new(format!("Station not understood: use {example} or {example_plain}")).color(theme::DANGER));
        } else if let Some((outside, inside)) = at {
            ui.label(format!(
                "At {}: left lane {:.2} %, right lane {:.2} % (Se {:.2} %)",
                civil_engine::format::station_as_typed(a.internal_to_station(typed.unwrap_or(0.0)), &self.detail_station),
                if info.left { inside } else { outside },
                if info.left { outside } else { inside },
                row.e_design
            ));
        } else {
            ui.label("That station is outside this curve's transition.");
        }
        ui.add_space(theme::space::SM);
        // The neighbours the box asks for: the curve before and the one after,
        // each drawn from its own row at its own stations.
        let mate = pair_mate(self.sel_pair, k, count);
        let mate_draw: Option<(usize, RowSamples)> =
            mate.and_then(|m| curve_row(&c.rows, c.curves[m].start).map(|r| (m, row_samples(&self.inputs.sup, r, 160))));
        let mut neighbour_draw: Vec<(usize, RowSamples)> = Vec::new();
        if self.neighbours {
            for j in dashed_indices(k, mate, count) {
                if let Some(r) = curve_row(&c.rows, c.curves[j].start) {
                    neighbour_draw.push((j, row_samples(&self.inputs.sup, r, 160)));
                }
            }
        }
        let (mut x0, mut x1) = (row.begin_normal_crown, row.end_normal_crown);
        for j in neighbour_draw.iter().map(|(j, _)| j).chain(mate_draw.iter().map(|(j, _)| j)) {
            if let Some(r) = curve_row(&c.rows, c.curves[*j].start) {
                x0 = x0.min(r.begin_normal_crown);
                x1 = x1.max(r.end_normal_crown);
            }
        }
        let samples = row_samples(&self.inputs.sup, row, 240);
        let mut max_abs = self.inputs.sup.normal_crown.abs();
        for (_, l, r) in &samples {
            max_abs = max_abs.max(l.abs()).max(r.abs());
        }
        for (_, s) in neighbour_draw.iter().chain(mate_draw.iter()) {
            for (_, l, r) in s {
                max_abs = max_abs.max(l.abs()).max(r.abs());
            }
        }
        let height = (ui.available_height() - 40.0).max(140.0);
        let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 2.0, theme::PANEL);
        let plot = rect.shrink2(egui::vec2(64.0, 34.0));
        let span = (x1 - x0).max(1e-9);
        let top = (max_abs * 1.15).max(1.0);
        // Fit: the scale at which the worst slope fills the plot's height at
        // the horizontal scale that fills its width. A typed scale keeps the
        // drawing fitted (`min` below) and changes how steep it looks.
        let x_fill = f64::from(plot.width()) / span;
        if self.vscale_fit {
            let fitted = ((f64::from(plot.height()) / (2.0 * top)) / x_fill).clamp(MIN_VSCALE, MAX_VSCALE);
            // The box above was drawn this frame with the old value; ask for
            // one more frame so it shows the fitted scale at once.
            if (fitted - self.vscale).abs() > 1e-6 {
                self.vscale = fitted;
                ui.ctx().request_repaint();
            }
        }
        let vscale = self.vscale;
        let x_scale = x_fill.min(f64::from(plot.height()) / (2.0 * top * vscale));
        let px = |x: f64| plot.center().x + ((x - (x0 + x1) / 2.0) * x_scale) as f32;
        let py = |y: f64| plot.center().y - (y * x_scale * vscale) as f32;
        let font = egui::FontId::proportional(theme::font::TINY);
        let (left, right) = (px(x0), px(x1));
        painter.line_segment([egui::pos2(left, py(0.0)), egui::pos2(right, py(0.0))], egui::Stroke::new(1.0, theme::DIVIDER));
        let mut ticks = vec![-max_abs, -self.inputs.sup.normal_crown, self.inputs.sup.normal_crown, max_abs];
        ticks.sort_by(f64::total_cmp);
        ticks.dedup_by(|p, q| (*p - *q).abs() < 1e-9);
        for v in ticks {
            painter.text(egui::pos2(left - 6.0, py(v)), egui::Align2::RIGHT_CENTER, format!("{v:.2}"), font.clone(), theme::TEXT_DIM);
            painter.line_segment([egui::pos2(left - 3.0, py(v)), egui::pos2(left, py(v))], egui::Stroke::new(1.0, theme::TEXT_DIM));
        }
        painter.text(egui::pos2(rect.left() + 6.0, rect.top() + 4.0), egui::Align2::LEFT_TOP, "slope %", font.clone(), theme::TEXT_DIM);
        for (x, label) in [(row.begin_normal_crown, "begin"), (info.start, "PC"), (info.end, "PT"), (row.end_normal_crown, "finish")] {
            let sx = px(x);
            painter.line_segment([egui::pos2(sx, plot.top()), egui::pos2(sx, plot.bottom())], egui::Stroke::new(1.0, theme::DIVIDER));
            let up = label == "PC" || label == "PT";
            let anchor = if up { egui::pos2(sx, plot.bottom() + 4.0) } else { egui::pos2(sx, plot.bottom() + 16.0) };
            painter.text(anchor, egui::Align2::CENTER_TOP, format!("{label} {}", format_station(a.internal_to_station(x), 2)), font.clone(), theme::TEXT_DIM);
        }
        // Neighbours first, dashed and dim, so the selected curve stands out.
        for (j, neighbour_samples) in &neighbour_draw {
            let left_curve = c.curves[*j].left;
            for (lane, color) in [(0usize, theme::PRIMARY), (1, theme::WARNING)] {
                let points: Vec<egui::Pos2> = neighbour_samples
                    .iter()
                    .map(|(x, l, r)| {
                        let (outside, inside) = if left_curve { (*r, *l) } else { (*l, *r) };
                        egui::pos2(px(*x), py(if lane == 0 { outside } else { inside }))
                    })
                    .collect();
                painter.extend(egui::Shape::dashed_line(&points, egui::Stroke::new(1.5, color.gamma_multiply(0.55)), 6.0, 4.0));
            }
        }
        // The selected curve and, when it is in the selected clash pair, its
        // mate: both solid.
        let solid: Vec<(&RowSamples, bool)> = std::iter::once((&samples, info.left)).chain(mate_draw.iter().map(|(m, s)| (s, c.curves[*m].left))).collect();
        for (samples, left_curve) in solid {
            for (lane, color) in [(0usize, theme::PRIMARY), (1, theme::WARNING)] {
                let points: Vec<egui::Pos2> = samples
                    .iter()
                    .map(|(x, l, r)| {
                        let (outside, inside) = if left_curve { (*r, *l) } else { (*l, *r) };
                        egui::pos2(px(*x), py(if lane == 0 { outside } else { inside }))
                    })
                    .collect();
                painter.add(egui::Shape::line(points, egui::Stroke::new(2.0, color)));
            }
        }
        if let (Some(x), Some((outside, inside))) = (typed, at) {
            let sx = px(x);
            painter.line_segment([egui::pos2(sx, plot.top()), egui::pos2(sx, plot.bottom())], egui::Stroke::new(1.0, theme::TEXT));
            painter.circle_filled(egui::pos2(sx, py(outside)), 3.5, theme::PRIMARY);
            painter.circle_filled(egui::pos2(sx, py(inside)), 3.5, theme::WARNING);
        }
        // The hover readout: the station under the pointer and both lanes'
        // slopes from the row drawn there — the solid row first, so an
        // overlap reads the solid line, then a dashed neighbour at its own
        // stations. Blank off the drawn transitions and outside the graph.
        if let Some(p) = response.hover_pos().filter(|p| plot.contains(*p)) {
            let x = (x0 + x1) / 2.0 + f64::from(p.x - plot.center().x) / x_scale;
            let mut rows: Vec<(usize, &CurveSuper)> = vec![(k, row)];
            if let Some(r) = mate.and_then(|m| curve_row(&c.rows, c.curves[m].start).map(|r| (m, r))) {
                rows.push(r);
            }
            if self.neighbours {
                for j in dashed_indices(k, mate, count) {
                    if let Some(r) = curve_row(&c.rows, c.curves[j].start) {
                        rows.push((j, r));
                    }
                }
            }
            if let Some((j, r)) = rows.into_iter().find(|(_, r)| x >= r.begin_normal_crown && x <= r.end_normal_crown) {
                let (left, right) = cross_slopes(std::slice::from_ref(r), &self.inputs.sup, x);
                self.hover = Some(HoverReadout { station: x, left, right, curve: j });
                let sx = px(x);
                painter.line_segment([egui::pos2(sx, plot.top()), egui::pos2(sx, plot.bottom())], egui::Stroke::new(1.0, theme::TEXT_DIM));
                let (outside, inside) = if c.curves[j].left { (right, left) } else { (left, right) };
                painter.circle_filled(egui::pos2(sx, py(outside)), 3.0, theme::PRIMARY);
                painter.circle_filled(egui::pos2(sx, py(inside)), 3.0, theme::WARNING);
                let mut text = format!("{}  left {:.2} %  right {:.2} %", format_station(a.internal_to_station(x), 2), left, right);
                if j != k && Some(j) != mate {
                    text += &format!("  curve {} (dashed)", j + 1);
                }
                let galley = painter.layout_no_wrap(text, font.clone(), theme::TEXT);
                let size = galley.size() + egui::vec2(10.0, 6.0);
                let mut min = egui::pos2(p.x + 14.0, p.y - size.y - 10.0);
                min.x = min.x.clamp(rect.left() + 4.0, (rect.right() - size.x - 4.0).max(rect.left() + 4.0));
                min.y = min.y.clamp(rect.top() + 4.0, (rect.bottom() - size.y - 4.0).max(rect.top() + 4.0));
                let card = egui::Rect::from_min_size(min, size);
                painter.rect_filled(card, 3.0, theme::CANVAS);
                painter.rect_stroke(card, 3.0, egui::Stroke::new(1.0, theme::DIVIDER), egui::StrokeKind::Inside);
                painter.galley(egui::pos2(min.x + 5.0, min.y + 3.0), galley, theme::TEXT);
            }
        }
        ui.horizontal(|ui| {
            let (outside_name, inside_name) = lane_names(info.left);
            ui.label(RichText::new(format!("Outside lane ({outside_name})")).color(theme::PRIMARY));
            ui.label(RichText::new(format!("Inside lane ({inside_name})")).color(theme::WARNING));
            if !neighbour_draw.is_empty() {
                ui.label(RichText::new("Previous / next curves dashed").size(theme::font::SMALL).color(theme::TEXT_DIM));
            }
        });
    }

    fn events_tab(&mut self, ui: &mut egui::Ui) {
        self.export_row(ui);
        let Some(c) = &self.computed else { return };
        let balance = match &c.result {
            Ok(b) => b,
            Err(e) => return error_line(ui, e),
        };
        if balance.curves.is_empty() {
            ui_kit::empty_state(ui, "This alignment has no curves.", "Superelevation is applied on curves; pick another alignment.");
            return;
        }
        let rows = event_rows(balance, self.inputs.sup.normal_crown);
        ui.label(
            RichText::new("Where each curve's lane slopes change (graftran Command2). Slopes are percent, left and right of the centreline.")
                .size(theme::font::SMALL)
                .color(theme::TEXT_DIM),
        );
        ui.add_space(theme::space::XS);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Grid::new("events").num_columns(4).striped(true).spacing([theme::space::XL, theme::space::XS]).show(ui, |ui| {
                for h in ["Curve", "Station", "Left %", "Right %"] {
                    ui.label(ui_kit::col_head(h));
                }
                ui.end_row();
                control::table("Events", &["Curve", "Station", "Left %", "Right %"], || {
                    rows.iter()
                        .map(|(k, e)| {
                            vec![
                                k.to_string(),
                                format_station(c.alignment.internal_to_station(e.station), 2),
                                format!("{:.2}", e.left),
                                format!("{:.2}", e.right),
                            ]
                        })
                        .collect()
                });
                for (k, e) in &rows {
                    ui.label(k.to_string());
                    ui.label(format_station(c.alignment.internal_to_station(e.station), 2));
                    ui.label(format!("{:.2}", e.left));
                    ui.label(format!("{:.2}", e.right));
                    ui.end_row();
                }
            });
            // Curves that give no events, so a missing number is explained.
            for (k, status) in balance.curves.iter().enumerate() {
                match status {
                    CurveStatus::Spiral => {
                        ui.label(RichText::new(format!("Curve {}: spiral, not balanced", k + 1)).color(theme::TEXT_DIM));
                    }
                    CurveStatus::Balanced(b) if curve_events(b, self.inputs.sup.normal_crown).is_empty() => {
                        let why = if b.se <= 0.0 { "no superelevation" } else { "no transition to list" };
                        ui.label(RichText::new(format!("Curve {}: {why}", k + 1)).color(theme::TEXT_DIM));
                    }
                    CurveStatus::Balanced(_) => {}
                }
            }
        });
    }

    /// The Export button: `super/<alignment>-events.csv` for the parameters
    /// on screen. An existing file is overwritten only after asking.
    fn export_row(&mut self, ui: &mut egui::Ui) {
        let rows = match self.computed.as_ref().map(|c| &c.result) {
            Some(Ok(b)) => event_rows(b, self.inputs.sup.normal_crown),
            _ => Vec::new(),
        };
        let Some(k) = self.picked else { return };
        let path = self.project.super_events_path(&self.names[k]);
        ui.horizontal(|ui| {
            if self.export_confirm.is_some() {
                let asked = self.export_confirm.clone().unwrap_or_else(|| path.clone());
                ui.label(RichText::new(format!("{} exists. Overwrite?", asked.display())).color(theme::WARNING));
                if ui.button("Overwrite").named("Overwrite").clicked() {
                    self.export_confirm = None;
                    self.export_events(&asked);
                }
                if ui.button("Cancel").named("Cancel").clicked() {
                    self.export_confirm = None;
                    self.export_note = Some("Export cancelled; nothing written.".to_owned());
                }
            } else {
                let enabled = !rows.is_empty();
                if ui.add_enabled(enabled, egui::Button::new("Export CSV")).named("Export CSV").on_hover_text(path.display().to_string()).clicked() {
                    if path.exists() {
                        self.export_confirm = Some(path.clone());
                    } else {
                        self.export_events(&path);
                    }
                }
                if let Some(n) = &self.export_note {
                    ui.label(RichText::new(n).size(theme::font::SMALL).color(theme::TEXT_DIM));
                }
            }
        });
        ui.add_space(theme::space::XS);
    }

    fn export_events(&mut self, path: &std::path::Path) {
        let Some(c) = &self.computed else { return };
        let Ok(b) = &c.result else { return };
        let csv = events_csv(&event_rows(b, self.inputs.sup.normal_crown), |s| c.alignment.internal_to_station(s));
        let result = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(path, csv))
            .map_err(|e| format!("Export failed: {e}"));
        self.export_note = Some(match result {
            Ok(()) => format!("Wrote {}", path.display()),
            Err(e) => e,
        });
    }

    /// One clash-list row's status: what the rules or the user's choice make
    /// of the pair of curves `i` and `i + 1`.
    fn pair_status(&self, c: &Computed, i: usize, overlap: f64) -> (String, bool) {
        if overlap <= 0.0 {
            return ("No clash".to_owned(), false);
        }
        let result_pair = c.result.as_ref().ok().and_then(|b| b.pairs.iter().position(|p| p.first == i));
        if self.inputs.plan.mode == BalanceMode::Auto {
            return match result_pair.and_then(|n| c.result.as_ref().ok().map(|b| &b.pairs[n].outcome)) {
                Some(o) => (outcome_text(o), matches!(o, PairOutcome::Refused(_))),
                None => ("Clash".to_owned(), false),
            };
        }
        let start = c.curves[i].start;
        let choice = self.inputs.plan.pairs.iter().find(|x| (x.first_start - start).abs() <= OVERRIDE_MATCH);
        match (choice, result_pair) {
            (Some(ch), Some(n)) => {
                let o = c.result.as_ref().ok().map(|b| &b.pairs[n].outcome);
                match o {
                    Some(PairOutcome::Refused(_)) => (outcome_text(o.unwrap()), true),
                    _ => (
                        match ch.fix {
                            PairFix::DirectRotation if ch.forced => "Direct rotation (forced)",
                            PairFix::DirectRotation => "Direct rotation",
                            PairFix::ShareTangent => "Share tangent",
                            PairFix::Leave => "Left plain",
                        }
                        .to_owned(),
                        false,
                    ),
                }
            }
            (Some(ch), None) if ch.fix == PairFix::Leave => ("Left plain".to_owned(), false),
            (None, Some(n)) if c.unresolved.contains(&n) => ("Clash, not resolved".to_owned(), true),
            _ => ("Clash (curves not balanced)".to_owned(), false),
        }
    }

    fn balance_tab(&mut self, ui: &mut egui::Ui) {
        let Some(c) = &self.computed else { return };
        let balance = match &c.result {
            Ok(b) => b,
            Err(e) => return error_line(ui, e),
        };
        let Ok(auto) = &c.auto else { return };
        if balance.curves.is_empty() {
            ui_kit::empty_state(ui, "This alignment has no curves.", "Superelevation is applied on curves; pick another alignment.");
            return;
        }
        // Clash list rows: every neighbouring pair of balanceable curves.
        struct Row {
            first: usize,
            text: String,
            same: bool,
            overlap: f64,
            status: String,
            bad: bool,
        }
        let rows: Vec<Row> = auto
            .pairs
            .iter()
            .map(|p| {
                let (status, bad) = self.pair_status(c, p.first, p.overlap);
                Row {
                    first: p.first,
                    text: format!("{} – {}", p.first + 1, p.second + 1),
                    same: c.curves[p.first].left == c.curves[p.second].left,
                    overlap: p.overlap,
                    status,
                    bad,
                }
            })
            .collect();
        let sta = |x: f64| format_station(c.alignment.internal_to_station(x), 2);
        let manual = self.inputs.plan.mode == BalanceMode::Manual;
        let chosen = |k: usize| self.inputs.plan.curves.iter().any(|x| (x.curve_start - c.curves[k].start).abs() <= OVERRIDE_MATCH);
        let (can_curve, mut clicked_pair) = (self.balanceable(self.detail_curve), None);
        let sel = self.sel_pair;
        let sel_same = sel.and_then(|i| self.pair_same(i));
        let confirm = self.confirm_all;
        let orphans = c.orphan_curves.len() + c.orphan_pairs.len();
        let mut action: Option<&str> = None;
        let mut reduce = self.reduce_box;
        let total = ui.available_width();
        let left_w = (total - 440.0).clamp(300.0, 820.0);
        egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(left_w);
                    ui.label(ui_kit::heading("Clash list"));
                    egui::Grid::new("balance-clashes").num_columns(4).striped(true).spacing([theme::space::XL, theme::space::XS]).show(ui, |ui| {
                        for h in ["Pair", "Directions", "Overlap (m)", "Status"] {
                            ui.label(ui_kit::col_head(h));
                        }
                        ui.end_row();
                        control::table("Clash list", &["Pair", "Directions", "Overlap (m)", "Status"], || {
                            rows.iter()
                                .map(|r| {
                                    vec![
                                        r.text.clone(),
                                        if r.same { "Same" } else { "Opposite" }.to_owned(),
                                        if r.overlap > 0.0 { format!("{:.2}", r.overlap) } else { "–".to_owned() },
                                        r.status.clone(),
                                    ]
                                })
                                .collect()
                        });
                        for r in &rows {
                            let selected = sel == Some(r.first);
                            let name = format!("Clash row {}", r.first + 1);
                            let mut cell = |ui: &mut egui::Ui, text: RichText, name: Option<&str>| {
                                let response = ui.add(egui::Button::selectable(selected, text));
                                let response = match name {
                                    Some(n) => response.named(n),
                                    None => response,
                                };
                                if response.clicked() {
                                    clicked_pair = Some(r.first);
                                }
                            };
                            cell(ui, RichText::new(&r.text), Some(&name));
                            cell(ui, RichText::new(if r.same { "Same" } else { "Opposite" }), None);
                            cell(ui, RichText::new(if r.overlap > 0.0 { format!("{:.2}", r.overlap) } else { "–".to_owned() }), None);
                            let t = RichText::new(&r.status);
                            cell(ui, if r.bad { t.color(theme::DANGER) } else { t }, None);
                            ui.end_row();
                        }
                    });
                    if rows.is_empty() {
                        ui.label("No pair of balanceable curves.");
                    }
                });
                ui.vertical(|ui| {
                    egui::Grid::new("balance-buttons").num_columns(2).spacing([theme::space::MD, theme::space::MD]).show(ui, |ui| {
                        if ui.add_enabled(can_curve, egui::Button::new("Balance this curve")).named("Balance this curve").on_hover_text("Balance the curve in the graph by the VB's search").clicked() {
                            action = Some("curve");
                        }
                        let all = if confirm { "Replace choices?" } else { "Balance all" };
                        if ui.add(egui::Button::new(all)).named(all).on_hover_text("Balance every curve; clears typed percents and pair choices (asks when there are choices)").clicked() {
                            action = Some("all");
                        }
                        ui.end_row();
                        if ui
                            .add_enabled(sel_same == Some(false), egui::Button::new("Direct rotation")).named("Direct rotation")
                            .on_hover_text("Selected pair turns opposite ways: rotate straight from one curve's full Se to the other's")
                            .clicked()
                        {
                            action = Some("direct");
                        }
                        if ui
                            .add_enabled(sel_same == Some(true), egui::Button::new("Share tangent")).named("Share tangent")
                            .on_hover_text("Selected pair turns the same way: share the tangent between the two runoffs")
                            .clicked()
                        {
                            action = Some("share");
                        }
                        ui.end_row();
                        if ui.add_enabled(sel_same.is_some(), egui::Button::new("Leave plain")).named("Leave plain").on_hover_text("Selected pair keeps its plain rows").clicked() {
                            action = Some("leave");
                        }
                        if ui.add(egui::Button::new("Reset to Calculated")).named("Start from calculated rows").on_hover_text("Drop every balance choice: every row is the calculated one again (Undo brings the choices back)").clicked() {
                            action = Some("plain");
                        }
                        ui.end_row();
                        ui.horizontal(|ui| {
                            ui.label("Reduce runoff (%)");
                            ui.add_sized([60.0, 22.0], egui::DragValue::new(&mut reduce).range(0.0..=99.0).speed(0.5));
                        });
                        if ui.add(egui::Button::new("Apply reduction")).named("Apply reduction").on_hover_text("Cut every runoff by this percent after the balance; 0 removes it").clicked() {
                            action = Some("reduce");
                        }
                        ui.end_row();
                        if orphans > 0 && ui.add(egui::Button::new(format!("Discard {orphans} unmatched"))).named("Discard unmatched").on_hover_text("Remove the saved choices that match no curve now").clicked() {
                            action = Some("orphans");
                        }
                    });
                });
            });
            ui.add_space(theme::space::MD);
            // What the plan did not apply, and how many curves stay plain.
            let plain = (0..balance.curves.len()).filter(|k| matches!(balance.curves[*k], CurveStatus::Spiral) && matches!(auto.curves.get(*k), Some(CurveStatus::Balanced(_)))).count();
            if manual && plain > 0 {
                ui.label(RichText::new(format!(
                    "{} {} not balanced: {} stay plain. Select a curve and press Balance this curve.",
                    civil_engine::format::plural(plain, "curve"),
                    civil_engine::format::one_or(plain, "is", "are"),
                    civil_engine::format::one_or(plain, "its rows", "their rows")
                )).size(theme::font::SMALL).color(theme::TEXT_DIM));
            }
            for note in &c.notes {
                ui.label(RichText::new(note).size(theme::font::SMALL).color(theme::WARNING));
            }
            if !c.unresolved.is_empty() {
                ui.label(RichText::new("Transitions overlap and the pair is not resolved.").size(theme::font::SMALL).color(theme::DANGER));
            }
            ui.add_space(theme::space::XS);
            ui.label(ui_kit::heading("Balance results"));
            egui::Grid::new("balance-ends").num_columns(7).striped(true).spacing([theme::space::LG, theme::space::XS]).show(ui, |ui| {
                for h in ["#", "End", "Runout", "Runoff", "%", "Begins / finishes", "Clash"] {
                    ui.label(ui_kit::col_head(h));
                }
                ui.end_row();
                control::table("Balance results", &["#", "End", "Runout", "Runoff", "%", "Begins / finishes", "Clash"], || {
                    let mut out = Vec::new();
                    for (k, status) in balance.curves.iter().enumerate() {
                        match status {
                            CurveStatus::Spiral => {
                                let balanceable = matches!(auto.curves.get(k), Some(CurveStatus::Balanced(_)));
                                let text = if balanceable && !chosen(k) { "Not balanced: plain row" } else { "Spiral: not balanced" };
                                out.push(vec![(k + 1).to_string(), text.to_owned()]);
                            }
                            CurveStatus::Balanced(b) => {
                                for (end, ro, rf, pct, at, clash) in [
                                    ("Entry", b.rout_in, b.roff_in, b.pct_in, b.begin, b.clash_in),
                                    ("Exit", b.rout_out, b.roff_out, b.pct_out, b.finish, b.clash_out),
                                ] {
                                    out.push(vec![
                                        (k + 1).to_string(),
                                        end.to_owned(),
                                        format!("{ro:.2}"),
                                        format!("{rf:.2}"),
                                        format!("{pct:.2}"),
                                        sta(at),
                                        if clash { "overlaps its neighbour" } else { "" }.to_owned(),
                                    ]);
                                }
                            }
                        }
                    }
                    out
                });
                for (k, status) in balance.curves.iter().enumerate() {
                    match status {
                        CurveStatus::Spiral => {
                            ui.label((k + 1).to_string());
                            let balanceable = matches!(auto.curves.get(k), Some(CurveStatus::Balanced(_)));
                            ui.label(if balanceable && !chosen(k) { "Not balanced: plain row" } else { "Spiral: not balanced" });
                            ui.end_row();
                        }
                        CurveStatus::Balanced(b) => {
                            end_row(ui, k + 1, "Entry", b.rout_in, b.roff_in, b.pct_in, &sta(b.begin), b.clash_in);
                            end_row(ui, k + 1, "Exit", b.rout_out, b.roff_out, b.pct_out, &sta(b.finish), b.clash_out);
                        }
                    }
                }
            });
        });
        self.reduce_box = reduce;
        if let Some(i) = clicked_pair {
            // The graph shows the pair: both curves solid, their neighbours dashed.
            self.sel_pair = Some(i);
            self.detail_curve = i;
            self.neighbours = true;
        }
        match action {
            Some("curve") => self.balance_this_curve(),
            Some("all") => self.balance_all(),
            Some("direct") => self.fix_pair(PairFix::DirectRotation),
            Some("share") => self.fix_pair(PairFix::ShareTangent),
            Some("leave") => self.fix_pair(PairFix::Leave),
            Some("plain") => self.start_from_plain(),
            Some("reduce") => self.apply_reduction(),
            Some("orphans") => self.discard_orphans(),
            _ => {}
        }
    }

    /// The lower part of the window: the tab row, then the selected tab's
    /// content, above the graph that is always shown. The divider between
    /// them is dragged like the alignment editor's table divider.
    fn tabs_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for (tab, label) in [
                (Tab::Parameters, "Parameters"),
                (Tab::Curves, "Curves"),
                (Tab::Balance, "Balance"),
                (Tab::Events, "Events"),
            ] {
                if control::seen_value(ui.add(egui::Button::selectable(self.tab == tab, label)), label, Kind::Tab, || (self.tab == tab).to_string()).clicked() {
                    self.tab = tab;
                }
            }
        });
        ui.add_space(theme::space::XS);
        if let Some(error) = &self.load_error {
            error_line(ui, error);
        } else if self.picked.is_none() {
            if self.names.is_empty() { ui_kit::empty_state(ui, "This project has no alignments.", "Create or import an alignment, then open this window again.") } else { ui_kit::empty_state(ui, "Pick an alignment above.", "") }
        } else {
            egui::ScrollArea::vertical().id_salt("super-tab-scroll").auto_shrink([false, false]).show(ui, |ui| match self.tab {
                Tab::Parameters => self.parameters_tab(ui),
                Tab::Curves => self.curves_tab(ui),
                Tab::Balance => self.balance_tab(ui),
                Tab::Events => self.events_tab(ui),
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn end_row(ui: &mut egui::Ui, number: usize, end: &str, rout: f64, roff: f64, pct: f64, station: &str, clash: bool) {
    ui.label(number.to_string());
    ui.label(end);
    ui.label(format!("{rout:.2}"));
    ui.label(format!("{roff:.2}"));
    ui.label(format!("{pct:.2}"));
    ui.label(station);
    if clash {
        ui.label(RichText::new("overlaps its neighbour").color(theme::WARNING));
    } else {
        ui.label("");
    }
    ui.end_row();
}

/// A labelled number box in a two-column grid.
fn number(ui: &mut egui::Ui, label: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>, speed: f64) {
    ui.label(label);
    let response = ui.add_sized(
        [FIELD_WIDTH, 22.0],
        egui::DragValue::new(value).range(range).speed(speed).max_decimals(3),
    );
    control::seen_value(response, label, Kind::Field, || value.to_string());
    ui.end_row();
}

fn error_line(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).color(theme::DANGER));
}

impl eframe::App for SuperApp {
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
            // What a driven run ended on, for the check script to read.
            println!("{}", self.state_line());
        }
        // The window's own close (its title bar X) asks about unsaved
        // edits; it closes at once when there are none.
        if ctx.input(|input| input.viewport().close_requested()) && !self.close_now {
            self.request(LeaveTo::Close);
            if !self.close_now {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
        if self.leave.is_none() && self.review.is_none() {
            self.keyboard(&ctx);
        }
        egui::Panel::top("super-title")
            .frame(theme::title_frame())
            .show(ui, |ui| self.title_bar(ui));
        egui::Panel::bottom("super-lower")
            .resizable(true)
            // The mockup's split: the graph about 45% of the window.
            .default_size((ui.available_height() * 0.55).max(280.0))
            .size_range(150.0..=ui.available_height() * 0.85)
            .frame(theme::dock_frame())
            .show(ui, |ui| self.tabs_panel(ui));
        // The lower tabs' edits reach the graph in the same frame it is drawn.
        self.refresh();
        egui::CentralPanel::default()
            .frame(theme::content_frame())
            .show(ui, |ui| self.detail_pane(ui));
        if let Some(to) = self.leave {
            let (title, hint) = match to {
                LeaveTo::Close => ("Close Edit Superelevation?".to_owned(), "Save opens the Save review; its Save writes the superelevation file, then the window closes. Discard edits closes without writing."),
                LeaveTo::Pick(k) => (format!("Show '{}'?", self.names[k]), "Save opens the Save review; its Save writes the superelevation file, then shows the other alignment. Discard edits shows it without writing."),
            };
            let name = self.picked.map(|k| self.names[k].clone()).unwrap_or_default();
            if let Some(answer) = ui_kit::leave_ask(&ctx, &title, &format!("The superelevation of '{name}' has edits that are not saved."), hint) {
                self.answer_leave(answer);
            }
        }
        if let Some(dialog) = &mut self.review {
            match dialog.show(&ctx) {
                ReviewAction::Save => self.finish_review(),
                ReviewAction::Cancel => {
                    self.review = None;
                    self.after_save = None;
                }
                ReviewAction::None => {}
            }
        }
        if self.close_now {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::AlignmentData;
    use civil_engine::Point;

    fn align(pis: &[Pi]) -> Alignment {
        Alignment::new(&AlignmentData { coord_geom: from_pis(pis).unwrap(), ..Default::default() }).unwrap()
    }

    /// Right on R 400, then left on R 400 after a short tangent.
    fn s_bend() -> Alignment {
        align(&s_bend_pis())
    }

    pub fn s_bend_pis() -> Vec<Pi> {
        vec![
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(500.0, 0.0), Some(400.0)),
            Pi::new(Point::new(800.0, 300.0), Some(400.0)),
            Pi::new(Point::new(1300.0, 300.0), None),
        ]
    }

    fn inputs() -> Inputs {
        Inputs { sup: SuperelevationSettings::default(), bal: BalanceSettings::default(), veh: DesignVehicle::default(), whole_metre: false, plan: BalancePlan::default(), overrides: Vec::new() }
    }

    #[test]
    fn rows_show_the_engines_curves() {
        let i = inputs();
        let c = compute(s_bend(), &i, None);
        let b = c.result.as_ref().unwrap();
        let rows = curve_rows(&c.alignment, &c.curves, b, &c.rows, &i.sup, &i.veh);
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].side, rows[1].side), ("Right", "Left"));
        assert!((rows[0].radius - 400.0).abs() < 1e-6);
        let CurveStatus::Balanced(first) = &b.curves[0] else { panic!("balanced") };
        assert_eq!(rows[0].se, Some(first.se));
        // The run lengths are the drawn row's (with no project file, the
        // plain row: the balance's whole-metre runoff is not what it draws).
        let drawn = curve_row(&c.rows, c.curves[0].start).expect("a plain row");
        let runs = rows[0].runs.unwrap();
        assert!((runs.runout_in - (drawn.level_crown - drawn.begin_normal_crown)).abs() < 1e-9, "{runs:?}");
        assert!((runs.runoff_in - (drawn.begin_full_super - drawn.level_crown)).abs() < 1e-9, "{runs:?}");
        assert!((runs.runout_out - (drawn.end_normal_crown - drawn.level_crown_out)).abs() < 1e-9, "{runs:?}");
        assert!((runs.runoff_out - (drawn.level_crown_out - drawn.end_full_super)).abs() < 1e-9, "{runs:?}");
        assert!(runs.runout_in > 0.0 && runs.runoff_in > 0.0 && runs.runout_out > 0.0 && runs.runoff_out > 0.0);
        assert!(rows[0].pc < rows[0].pt && rows[0].pt < rows[1].pc);
        assert_eq!(rows[0].status, "Balanced");
    }

    #[test]
    fn widening_comes_from_the_engine_with_its_reason() {
        let i = inputs();
        let c = compute(s_bend(), &i, None);
        let b = c.result.as_ref().unwrap();
        let rows = curve_rows(&c.alignment, &c.curves, b, &c.rows, &i.sup, &i.veh);
        // Hand values (tools/widening_vb.py): R 400, N 1 (lanes rotated),
        // V 80, w 3.6 gives simple raw 0.582148, under 0.6, so SA is 0, and
        // AASHTO 0.302148.
        for r in &rows {
            assert!((r.radius - 400.0).abs() < 1e-6);
            let w = r.widening.as_ref().unwrap();
            assert_eq!(w.simple, 0.0);
            assert!((w.aashto - 0.302148).abs() < 1e-5, "{}", w.aashto);
        }
        // At 60 km/h the sharp Refused curve (R 150) gets SA 0.976303 and
        // AASHTO 0.696303.
        let mut slow = i.clone();
        slow.sup.design_speed_kmh = 60.0;
        let w = curve_widening(150.0, &slow.sup, &slow.veh).unwrap();
        assert!((w.simple - 0.976303).abs() < 1e-5, "{}", w.simple);
        assert!((w.aashto - 0.696303).abs() < 1e-5, "{}", w.aashto);
        // R < L: the reason the Curves tab puts in the cell.
        let e = curve_widening(10.0, &i.sup, &i.veh).unwrap_err();
        assert_eq!(e, "radius is smaller than the wheel base");
        // And the state line carries the first curve's pair.
        let dir = civil_engine::test_support::TempDir::new("super-window-widen");
        let mut app = SuperApp::with_project(Project::new("p", dir.path()), None);
        app.computed = Some(compute(s_bend(), &app.inputs, None));
        app.computed_with = Some(app.inputs.clone());
        assert!(app.state_line().contains("widen 0.00/0.30"), "{}", app.state_line());
    }

    #[test]
    fn a_new_setting_recomputes_the_numbers() {
        let before = compute(s_bend(), &inputs(), None);
        let mut changed = inputs();
        changed.sup.design_speed_kmh = 60.0;
        let after = compute(before.alignment.clone(), &changed, None);
        let se = |c: &Computed| match &c.result.as_ref().unwrap().curves[0] {
            CurveStatus::Balanced(b) => (b.se, b.roff_in),
            CurveStatus::Spiral => panic!("balanced"),
        };
        // A lower design speed on the same radius needs less superelevation.
        assert!(se(&after).0 < se(&before).0, "{:?} vs {:?}", se(&after), se(&before));
        assert_ne!(se(&after).1, se(&before).1);
    }

    #[test]
    fn the_app_recomputes_only_when_an_input_changed() {
        let dir = civil_engine::test_support::TempDir::new("super-window");
        let mut app = SuperApp::with_project(Project::new("p", dir.path()), None);
        app.computed = Some(compute(s_bend(), &app.inputs, None));
        app.computed_with = Some(app.inputs.clone());
        let before = app.computed.as_ref().unwrap().result.clone().unwrap();
        app.refresh();
        assert_eq!(app.computed.as_ref().unwrap().result.clone().unwrap(), before);
        app.inputs.sup.e_max = 4.0;
        app.refresh();
        assert_ne!(app.computed.as_ref().unwrap().result.clone().unwrap(), before);
        assert_eq!(app.computed_with.as_ref(), Some(&app.inputs));
    }

    #[test]
    fn the_project_switch_and_its_plain_curves_are_shown_not_written() {
        use civil_engine::superelevation::SuperFile;
        let dir = civil_engine::test_support::TempDir::new("super-window-switch");
        let project = Project::new("p", dir.path());
        for name in ["On", "Off"] {
            let data = AlignmentData { name: Some(name.to_owned()), coord_geom: from_pis(&refused_pis()).unwrap(), ..Default::default() };
            project.save_alignment(&data).unwrap();
        }
        let settings = SuperelevationSettings { design_speed_kmh: 60.0, ..Default::default() };
        for (name, balance) in [("On", true), ("Off", false)] {
            let file = SuperFile { settings: settings.clone(), balance, ..Default::default() };
            std::fs::create_dir_all(project.super_path(name).parent().unwrap()).unwrap();
            std::fs::write(project.super_path(name), serde_json::to_string(&file).unwrap()).unwrap();
        }
        let before = std::fs::read(project.super_path("On")).unwrap();
        let mut app = SuperApp::with_project(project, None);
        app.pick_named("On");
        assert!(app.project_balance);
        assert_eq!(app.project_line(), "Balanced");
        // The Refused pair: both curves keep the plain row, with the reason.
        assert_eq!(app.project_plain.len(), 2);
        assert!(app.project_plain.iter().all(|w| w.as_deref().is_some_and(|w| !w.is_empty())), "{:?}", app.project_plain);
        app.pick_named("Off");
        assert!(!app.project_balance && app.project_plain.is_empty());
        assert_eq!(app.project_line(), "Not balanced");
        // Editing a setting in the window does not touch the project's file.
        app.pick_named("On");
        app.inputs.sup.design_speed_kmh = 80.0;
        app.refresh();
        assert_eq!(app.project.load_super_file("On").unwrap().settings.design_speed_kmh, 60.0);
        let after = std::fs::read(app.project.super_path("On")).unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn an_unreadable_super_file_is_shown_not_silently_defaulted() {
        let dir = civil_engine::test_support::TempDir::new("super-window-damaged");
        let project = Project::new("p", dir.path());
        for name in ["A", "B"] {
            let data = AlignmentData { name: Some(name.to_owned()), coord_geom: from_pis(&s_bend_pis()).unwrap(), ..Default::default() };
            project.save_alignment(&data).unwrap();
        }
        std::fs::create_dir_all(project.super_path("A").parent().unwrap()).unwrap();
        std::fs::write(project.super_path("A"), "{not json").unwrap();
        let before = std::fs::read(project.super_path("A")).unwrap();
        let mut app = SuperApp::with_project(project, None);
        app.pick_named("A");
        let e = app.super_error.as_deref().unwrap();
        assert!(e.contains("super/A.json"), "{e}");
        assert_eq!(app.inputs.sup, SuperelevationSettings::default());
        assert!(app.state_line().contains("super file unreadable"), "{}", app.state_line());
        assert!(app.project_line().contains("unknown"), "the switch is unknown, not off: {}", app.project_line());
        // Editing a setting and recomputing does not touch the file.
        app.inputs.sup.design_speed_kmh = 60.0;
        app.refresh();
        assert_eq!(std::fs::read(app.project.super_path("A")).unwrap(), before);
        // An alignment with no file has nothing to report.
        app.pick_named("B");
        assert!(app.super_error.is_none());
        assert!(app.state_line().contains("super file ok"), "{}", app.state_line());
    }

    #[test]
    fn picking_an_alignment_without_a_super_file_resets_the_super_settings() {
        let dir = civil_engine::test_support::TempDir::new("super-window-pick");
        let project = Project::new("p", dir.path());
        for name in ["A", "B"] {
            let data = AlignmentData { name: Some(name.to_owned()), coord_geom: from_pis(&s_bend_pis()).unwrap(), ..Default::default() };
            project.save_alignment(&data).unwrap();
        }
        let mut app = SuperApp::with_project(project, None);
        app.pick_named("A");
        app.inputs.sup.design_speed_kmh = 60.0;
        app.inputs.bal.crown = 3.0;
        app.inputs.whole_metre = true;
        app.pick_named("B");
        // The boxes start from the file (none here): the defaults.
        assert_eq!(app.inputs.sup, SuperelevationSettings::default());
        assert_eq!(app.inputs.bal, BalanceSettings::default());
        assert!(!app.inputs.whole_metre);
    }

    #[test]
    fn stations_typed_either_way_parse() {
        assert_eq!(parse_station("1+334.5"), Some(1334.5));
        assert_eq!(parse_station(" 1334,5 "), Some(1334.5));
        assert_eq!(parse_station("0+120.50"), Some(120.5));
        assert_eq!(parse_station("abc"), None);
        assert_eq!(parse_station(""), None);
    }

    #[test]
    fn the_event_rows_follow_the_engines_events_and_slopes() {
        use civil_engine::balance::lane_slopes;
        let c = compute(s_bend(), &inputs(), None);
        let b = c.result.as_ref().unwrap();
        let crown = inputs().sup.normal_crown;
        let rows = event_rows(b, crown);
        // Each balanced curve of the S Bend gives its events, numbered from 1.
        assert!(rows.iter().any(|r| r.0 == 1) && rows.iter().any(|r| r.0 == 2));
        for (k, e) in &rows {
            let CurveStatus::Balanced(cb) = &b.curves[k - 1] else { panic!("balanced") };
            let l = lane_slopes(cb, crown, e.station).unwrap();
            // Curve 1 turns right (left lane outside), curve 2 left.
            let (left, right) = if cb.dir == civil_engine::balance::CurveDirection::Right { (l.outside, l.inside) } else { (l.inside, l.outside) };
            assert!((e.left - left).abs() < 1e-9 && (e.right - right).abs() < 1e-9);
        }
        // A refused alignment lists the curves' plain shapes.
        let r = compute(refused_alignment(), &Inputs { sup: SuperelevationSettings { design_speed_kmh: 60.0, ..inputs().sup }, ..inputs() }, None);
        let rb = r.result.as_ref().unwrap();
        assert!(!event_rows(rb, inputs().sup.normal_crown).is_empty());
    }

    #[test]
    fn the_detail_samples_follow_the_rows_lane_slopes() {
        let c = compute(s_bend(), &inputs(), None);
        let crown = inputs().sup.normal_crown;
        let row = curve_row(&c.rows, c.curves[0].start).expect("the first curve has a row");
        let pts = row_samples(&inputs().sup, row, 100);
        assert_eq!(pts.len(), 101);
        assert_eq!((pts[0].0, pts[100].0), (row.begin_normal_crown, row.end_normal_crown));
        // Starts and ends at the crown on the outside lane (the right lane,
        // for this right curve; the samples are (left, right)).
        let outside = |p: &(f64, f64, f64)| if c.curves[0].left { p.2 } else { p.1 };
        assert!((outside(&pts[0]) + crown).abs() < 1e-9 && (outside(&pts[100]) + crown).abs() < 1e-9);
        let top = pts.iter().map(outside).fold(f64::MIN, f64::max);
        assert!((top - row.e_design).abs() < 1e-9, "{top} vs {}", row.e_design);
        // The outside lane is the left one for a right curve.
        assert_eq!(lane_names(false), ("left", "right"));
        // The rows are the plain ones when the project has no balanced file.
        let plain = corridor_rows(&c.alignment, &inputs(), None);
        assert_eq!(plain.len(), 2);
        assert!(plain[0].e_design > 0.0);
    }

    #[test]
    fn the_rows_follow_the_projects_balance_switch_and_overrides() {
        let a = s_bend();
        let i = inputs();
        // A file with its switch on uses the balanced rows; the same file
        // with it off uses the plain per-curve rows.
        let on = SuperFile { settings: i.sup.clone(), balance: true, ..Default::default() };
        let off = SuperFile { settings: i.sup.clone(), balance: false, ..Default::default() };
        let balanced = corridor_rows(&a, &i, Some(&on));
        let plain = corridor_rows(&a, &i, Some(&off));
        assert_eq!(balanced.len(), plain.len());
        assert_eq!(balanced, civil_engine::balance::calculate_balanced(&a, &i.sup).0);
        assert_eq!(plain, civil_engine::superelevation::calculate(&a, &i.sup).0);
        // A hand override of the first curve's e reaches the rows, as it
        // does in the corridor: the window starts from the project's
        // overrides and keeps them in its inputs.
        let curve_start = balanced[0].start;
        let with = Inputs { overrides: vec![civil_engine::superelevation::CurveOverride { curve_start, e_design: Some(7.5), ..Default::default() }], ..i.clone() };
        let rows = corridor_rows(&a, &with, Some(&on));
        assert!((rows[0].e_design - 7.5).abs() < 1e-9, "{}", rows[0].e_design);
        // A settings change is reflected in the rows: a slower design speed
        // needs less superelevation.
        let mut slow = i;
        slow.sup.design_speed_kmh = 60.0;
        let slower = corridor_rows(&a, &slow, Some(&off));
        assert!(slower[0].e_design < plain[0].e_design, "{} vs {}", slower[0].e_design, plain[0].e_design);
    }

    #[test]
    fn the_neighbour_stations_are_the_curves_before_and_after() {
        // The first curve has only the second as its neighbour, the second
        // only the first; three curves would give the middle one both.
        assert_eq!(neighbour_indices(0, 2), vec![1]);
        assert_eq!(neighbour_indices(1, 2), vec![0]);
        assert_eq!(neighbour_indices(1, 3), vec![0, 2]);
        assert!(neighbour_indices(0, 1).is_empty());
    }

    #[test]
    fn picking_another_alignment_drops_a_pending_export() {
        let dir = civil_engine::test_support::TempDir::new("super-pick");
        let mut app = SuperApp::with_project(Project::new("t", dir.path()), None);
        app.names = vec!["A".into(), "B".into()];
        app.picked = Some(0);
        app.export_confirm = Some(dir.join("super/A-events.csv"));
        app.export_note = Some("Wrote x".into());
        app.pick(1);
        assert!(app.export_confirm.is_none() && app.export_note.is_none());
    }

    #[test]
    fn a_refused_pair_shows_its_reason() {
        // A nearly straight left curve (no Se), then a sharp left one 10 m on.
        // At 60 km/h the R 2000 curve is 1.42% design e, below the 1.5%
        // normal-crown limit, so it has no transition and the pair is refused
        // (at 80 km/h Method 5 gives it reverse crown and the pair is fixed).
        let a = refused_alignment();
        let mut i = inputs();
        i.sup.design_speed_kmh = 60.0;
        let c = compute(a, &i, None);
        let b = c.result.as_ref().unwrap();
        let Some(PairOutcome::Refused(why)) = b.pairs.first().map(|p| p.outcome.clone()) else {
            panic!("expected a refusal, got {:?}", b.pairs);
        };
        let text = outcome_text(&PairOutcome::Refused(why.clone()));
        assert!(text.starts_with("Refused: ") && text.len() > "Refused: ".len(), "{text}");
        assert!(!text.starts_with("Refused: balance: "), "{text}");
    }

    /// The pair the Balance tab shows as Refused (also the drive test's, at
    /// 60 km/h).
    pub fn refused_alignment() -> Alignment {
        align(&refused_pis())
    }

    pub fn refused_pis() -> Vec<Pi> {
        // R 2000 turning 6° (1.42% design e at 60 km/h: normal crown), a 10 m
        // tangent, then R 150 turning 40° the same way.
        vec![
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(300.0, 0.0), Some(2000.0)),
            Pi::new(Point::new(468.47, 17.71), Some(150.0)),
            Pi::new(Point::new(607.41, 161.58), None),
        ]
    }

    /// North 500 m, then two 45° R 200 curves `tangent` m apart (`+1` right,
    /// `-1` left), then 300 m straight: the engine tests' clashing pair.
    fn two_curves_data(first: f64, second: f64, tangent: f64) -> AlignmentData {
        let t45 = 200.0 * std::f64::consts::FRAC_PI_8.tan();
        let d = 2.0 * t45 + tangent;
        let a1 = first * std::f64::consts::FRAC_PI_4;
        let a2 = a1 + second * std::f64::consts::FRAC_PI_4;
        let (n2, e2) = (500.0 + d * a1.cos(), d * a1.sin());
        let pis = [
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(500.0, 0.0), Some(200.0)),
            Pi::new(Point::new(n2, e2), Some(200.0)),
            Pi::new(Point::new(n2 + 300.0 * a2.cos(), e2 + 300.0 * a2.sin()), None),
        ];
        AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }
    }

    /// An app on a project holding the clashing pair `A`, picked.
    fn clash_app(tag: &str, file: Option<SuperFile>) -> (SuperApp, civil_engine::test_support::TempDir) {
        let dir = civil_engine::test_support::TempDir::new(tag);
        let project = Project::new("p", dir.path());
        project.save_alignment(&two_curves_data(1.0, -1.0, 20.0)).unwrap();
        if let Some(f) = file {
            std::fs::create_dir_all(project.super_path("A").parent().unwrap()).unwrap();
            std::fs::write(project.super_path("A"), serde_json::to_string(&f).unwrap()).unwrap();
        }
        let mut app = SuperApp::with_project(project, None);
        app.pick_named("A");
        (app, dir)
    }

    #[test]
    fn a_curve_choice_undoes_redoes_and_marks_the_window_unsaved() {
        let (mut app, _dir) = clash_app("super-win-choice", None);
        assert!(!app.dirty());
        assert_eq!(app.inputs.plan.mode, BalanceMode::Auto);
        app.detail_curve = 0;
        app.balance_this_curve();
        app.refresh();
        assert_eq!(app.inputs.plan.mode, BalanceMode::Manual);
        assert_eq!(app.inputs.plan.choices(), 1);
        assert!(app.dirty() && app.can_save());
        // The balance is on once a choice exists: the rows are balanced.
        assert!(app.working_file().balance);
        app.undo_step();
        app.refresh();
        assert_eq!(app.inputs.plan.choices(), 0);
        assert!(!app.dirty(), "undone to the file as read");
        app.redo_step();
        assert_eq!(app.inputs.plan.choices(), 1);
        // A new step drops the redo stack.
        app.undo_step();
        app.balance_all();
        assert!(app.redo.is_empty());
    }

    #[test]
    fn a_pair_fix_balances_both_curves_and_resolves_the_clash() {
        let (mut app, _dir) = clash_app("super-win-pair", None);
        app.sel_pair = Some(0);
        app.fix_pair(PairFix::DirectRotation);
        app.refresh();
        let plan = &app.inputs.plan;
        assert_eq!((plan.curves.len(), plan.pairs.len()), (2, 1));
        assert_eq!(plan.pairs[0].fix, PairFix::DirectRotation);
        let c = app.computed.as_ref().unwrap();
        let b = c.result.as_ref().unwrap();
        assert_eq!(b.pairs[0].outcome, PairOutcome::FixedDirectRotation);
        assert!(c.unresolved.is_empty());
        // The clash list says what was chosen.
        let overlap = c.auto.as_ref().unwrap().pairs[0].overlap;
        assert!(overlap > 0.0);
        assert_eq!(app.pair_status(c, 0, overlap).0, "Direct rotation");
        // Sharing the tangent replaces the choice for the same pair.
        app.fix_pair(PairFix::Leave);
        assert_eq!(app.inputs.plan.pairs.len(), 1);
        assert_eq!(app.inputs.plan.pairs[0].fix, PairFix::Leave);
    }

    #[test]
    fn balance_all_asks_before_it_replaces_choices() {
        let (mut app, _dir) = clash_app("super-win-all", None);
        app.balance_all();
        assert_eq!(app.inputs.plan.curves.len(), 2, "no choices yet: no question");
        app.sel_pair = Some(0);
        app.fix_pair(PairFix::DirectRotation);
        assert_eq!(app.inputs.plan.pairs.len(), 1);
        app.balance_all();
        assert!(app.confirm_all, "the second press confirms");
        assert_eq!(app.inputs.plan.pairs.len(), 1, "nothing changed yet");
        app.balance_all();
        assert!(!app.confirm_all);
        assert!(app.inputs.plan.pairs.is_empty(), "pair choices are cleared");
    }

    #[test]
    fn the_reduction_box_sets_and_clears_the_global_percent() {
        let (mut app, _dir) = clash_app("super-win-reduce", None);
        app.reduce_box = 10.0;
        app.apply_reduction();
        assert_eq!(app.inputs.plan.reduce_pct, Some(10.0));
        assert!(app.dirty());
        app.reduce_box = 0.0;
        app.apply_reduction();
        assert_eq!(app.inputs.plan.reduce_pct, None);
        assert!(!app.dirty());
    }

    #[test]
    fn an_automatic_file_becomes_manual_choices_without_changing_its_rows() {
        let file = SuperFile { balance: true, ..Default::default() };
        let (mut app, _dir) = clash_app("super-win-manual", Some(file));
        let before = app.computed.as_ref().unwrap().rows.clone();
        assert!(!before.is_empty());
        app.make_manual();
        app.refresh();
        assert_eq!(app.inputs.plan.mode, BalanceMode::Manual);
        assert!(app.inputs.plan.choices() >= 2, "{:?}", app.inputs.plan);
        assert_eq!(app.computed.as_ref().unwrap().rows, before);
    }

    /// An app on the pair `A` made of `first` and `second` (`+1` right, `-1`
    /// left) `tangent` m apart.
    fn pair_app(tag: &str, first: f64, second: f64, tangent: f64) -> (SuperApp, civil_engine::test_support::TempDir) {
        let dir = civil_engine::test_support::TempDir::new(tag);
        let project = Project::new("p", dir.path());
        project.save_alignment(&two_curves_data(first, second, tangent)).unwrap();
        let mut app = SuperApp::with_project(project, None);
        app.pick_named("A");
        (app, dir)
    }

    fn rows(app: &SuperApp) -> Vec<CurveSuper> {
        app.computed.as_ref().unwrap().rows.clone()
    }

    #[test]
    fn leave_plain_keeps_the_pair_unfixed_and_says_so() {
        let (mut app, _dir) = clash_app("super-win-leave", None);
        app.sel_pair = Some(0);
        app.fix_pair(PairFix::Leave);
        app.refresh();
        assert_eq!(app.inputs.plan.pairs[0].fix, PairFix::Leave);
        let c = app.computed.as_ref().unwrap();
        assert_ne!(c.result.as_ref().unwrap().pairs[0].outcome, PairOutcome::FixedDirectRotation);
        let overlap = c.auto.as_ref().unwrap().pairs[0].overlap;
        assert_eq!(app.pair_status(c, 0, overlap).0, "Left plain");
        // The curves are balanced one by one; the clash between them is not fixed.
        assert!(app.inputs.plan.curves.len() == 2 && app.dirty());
    }

    #[test]
    fn start_from_calculated_rows_drops_every_choice_and_undo_brings_them_back() {
        let (mut app, _dir) = clash_app("super-win-plainstart", None);
        app.sel_pair = Some(0);
        app.fix_pair(PairFix::DirectRotation);
        app.refresh();
        let chosen = app.inputs.plan.clone();
        let balanced = rows(&app);
        app.start_from_plain();
        app.refresh();
        assert_eq!(app.inputs.plan.mode, BalanceMode::Manual);
        assert_eq!(app.inputs.plan.choices(), 0);
        let plain = calculate_file(&app.computed.as_ref().unwrap().alignment, &SuperFile { balance: false, settings: app.inputs.sup.clone(), ..Default::default() }).0;
        assert_eq!(rows(&app), plain, "every row is the calculated one");
        assert_ne!(rows(&app), balanced);
        app.undo_step();
        app.refresh();
        assert_eq!(app.inputs.plan, chosen);
        assert_eq!(rows(&app), balanced);
    }

    #[test]
    fn a_direct_rotation_under_the_minimum_overlap_is_forced_and_warns() {
        // Find a tangent where the pair overlaps by less than the VB's 15 m.
        let min = BalanceSettings::default().direct_overlap_min;
        let mut found = None;
        for t in (0..400).map(|t| f64::from(t) * 0.5) {
            let (app, dir) = pair_app("super-win-forced", 1.0, -1.0, t);
            let overlap = app.computed.as_ref().unwrap().auto.as_ref().unwrap().pairs.first().map(|p| p.overlap);
            if overlap.is_some_and(|o| o > 0.0 && o < min) {
                found = Some((app, dir));
                break;
            }
        }
        let (mut app, _dir) = found.expect("a tangent with a small overlap");
        app.sel_pair = Some(0);
        app.fix_pair(PairFix::DirectRotation);
        app.refresh();
        assert!(app.inputs.plan.pairs[0].forced, "the choice records that it is forced");
        let c = app.computed.as_ref().unwrap();
        assert_eq!(c.result.as_ref().unwrap().pairs[0].outcome, PairOutcome::FixedDirectRotation);
        assert!(c.notes.iter().any(|n| n.contains("direct rotation forced")), "{:?}", c.notes);
        let overlap = c.auto.as_ref().unwrap().pairs[0].overlap;
        assert_eq!(app.pair_status(c, 0, overlap).0, "Direct rotation (forced)");
    }

    #[test]
    fn share_tangent_and_direct_rotation_fit_only_their_own_pairs() {
        // Opposite directions: no Share tangent.
        let (mut opposite, _d1) = pair_app("super-win-opp", 1.0, -1.0, 20.0);
        opposite.sel_pair = Some(0);
        assert_eq!(opposite.pair_same(0), Some(false));
        opposite.fix_pair(PairFix::ShareTangent);
        assert!(opposite.inputs.plan.pairs.is_empty() && !opposite.dirty(), "refused: nothing chosen");
        opposite.fix_pair(PairFix::DirectRotation);
        assert_eq!(opposite.inputs.plan.pairs.len(), 1);
        // Same direction: no Direct rotation.
        let (mut same, _d2) = pair_app("super-win-same", 1.0, 1.0, 20.0);
        same.sel_pair = Some(0);
        assert_eq!(same.pair_same(0), Some(true));
        same.fix_pair(PairFix::DirectRotation);
        assert!(same.inputs.plan.pairs.is_empty(), "refused");
        same.fix_pair(PairFix::ShareTangent);
        assert_eq!(same.inputs.plan.pairs.len(), 1);
        // Leave plain fits both; a curve with no pair has no state.
        assert_eq!(same.pair_same(5), None);
    }

    #[test]
    fn the_selected_pair_draws_both_curves_solid_and_only_the_outer_neighbours_dashed() {
        assert_eq!(pair_mate(Some(1), 1, 4), Some(2));
        assert_eq!(pair_mate(Some(1), 2, 4), Some(1));
        assert_eq!(pair_mate(Some(1), 0, 4), None, "a curve outside the pair shows alone");
        assert_eq!(pair_mate(None, 1, 4), None);
        assert_eq!(pair_mate(Some(3), 3, 4), None, "no curve after the last");
        assert_eq!(dashed_indices(1, Some(2), 4), vec![0, 3]);
        assert_eq!(dashed_indices(2, Some(1), 4), vec![0, 3]);
        assert_eq!(dashed_indices(1, None, 4), vec![0, 2]);
    }

    #[test]
    fn a_typed_station_is_a_hand_override_that_undoes_clears_and_saves() {
        let (mut app, _dir) = clash_app("super-win-override", None);
        let start = app.computed.as_ref().unwrap().curves[0].start;
        let calc = curve_row(&rows(&app), start).unwrap().stations();
        assert!(!app.dirty());
        // Pin the Level Crown (cell 1) 3 m later.
        app.set_station(start, 1, Some(calc[1] + 3.0));
        app.refresh();
        let row = curve_row(&rows(&app), start).unwrap().clone();
        assert!((row.stations()[1] - (calc[1] + 3.0)).abs() < 1e-9);
        assert!(row.overridden[1] && !row.overridden[0]);
        assert!(app.dirty() && app.can_save());
        // The value it already has is no override.
        app.set_station(start, 2, Some(curve_row(&rows(&app), start).unwrap().stations()[2]));
        assert_eq!(app.inputs.overrides.len(), 1);
        // Undo and Redo.
        app.undo_step();
        app.refresh();
        assert!(app.inputs.overrides.is_empty() && !app.dirty());
        app.redo_step();
        app.refresh();
        assert_eq!(app.inputs.overrides.len(), 1);
        // Save keeps it, and the window read back marks it.
        app.save();
        assert!(app.save_note.as_deref().is_some_and(|n| n.starts_with("Saved")), "{:?}", app.save_note);
        let saved = app.project.read_super_file("A").unwrap().unwrap();
        assert_eq!(saved.overrides.len(), 1);
        assert_eq!(saved.overrides[0].stations[1], Some(calc[1] + 3.0));
        assert!(!app.dirty() && curve_row(&rows(&app), start).unwrap().overridden[1]);
        // Clear goes back to the calculated station: unsaved, then saved.
        app.set_station(start, 1, None);
        app.refresh();
        assert!(app.inputs.overrides.is_empty() && app.dirty());
        assert!((curve_row(&rows(&app), start).unwrap().stations()[1] - calc[1]).abs() < 1e-9);
        app.save();
        assert!(app.project.read_super_file("A").unwrap().unwrap().overrides.is_empty());
    }

    /// A station that would put the curve's critical stations out of order is
    /// refused where it is typed (#2476): the engine drops such an override
    /// with a warning, so accepting it would save an entry the table shows as
    /// calculated and offers no Clear for. The valid edit still works.
    #[test]
    fn an_out_of_order_station_is_refused_and_kept_out_of_the_file() {
        let (mut app, _dir) = clash_app("super-win-bad-order", None);
        let start = app.computed.as_ref().unwrap().curves[0].start;
        let calc = curve_row(&rows(&app), start).unwrap().stations();
        // Begin normal crown after level crown: out of order.
        app.set_station(start, 0, Some(calc[1] + 1.0));
        assert!(app.inputs.overrides.is_empty(), "the bad station is not stored: {:?}", app.inputs.overrides);
        assert!(!app.dirty(), "nothing to save");
        let e = app.station_error.clone().unwrap_or_default();
        assert!(e.starts_with("Not changed:") && e.contains("critical stations must be in order"), "{e}");
        // A valid station clears the message and is stored as before.
        app.set_station(start, 1, Some(calc[1] + 3.0));
        app.refresh();
        assert!(app.station_error.is_none());
        assert_eq!(app.inputs.overrides.len(), 1);
        let current = rows(&app);
        let row = curve_row(&current, start).unwrap();
        assert!(row.overridden[1] && (row.stations()[1] - (calc[1] + 3.0)).abs() < 1e-9);
    }

    #[test]
    fn save_writes_the_plan_records_history_and_rereads_it() {
        let (mut app, _dir) = clash_app("super-win-save", None);
        app.sel_pair = Some(0);
        app.fix_pair(PairFix::DirectRotation);
        app.inputs.sup.design_speed_kmh = 70.0;
        app.refresh();
        app.save();
        let note = app.save_note.clone().unwrap_or_default();
        assert!(note.starts_with("Saved"), "{note}");
        let stored = app.project.read_super_file("A").unwrap().unwrap();
        assert!(stored.balance);
        assert_eq!(stored.plan.mode, BalanceMode::Manual);
        assert_eq!((stored.plan.curves.len(), stored.plan.pairs.len()), (2, 1));
        assert_eq!(stored.settings.design_speed_kmh, 70.0);
        // The window read it again: clean, undo history gone, same choices.
        assert!(!app.dirty() && app.undo.is_empty());
        assert_eq!(app.inputs.plan.choices(), 3);
        assert_eq!(app.project_file.as_ref(), Some(&stored));
        // One history entry holds the old (absent) file for Restore.
        assert_eq!(history::saves(&app.project).len(), 1);
    }

    #[test]
    fn an_unreadable_file_disables_save() {
        let (mut app, _dir) = clash_app("super-win-damaged", None);
        std::fs::create_dir_all(app.project.super_path("A").parent().unwrap()).unwrap();
        std::fs::write(app.project.super_path("A"), "{not json").unwrap();
        app.pick_named("A");
        assert!(app.super_error.is_some());
        app.balance_all();
        app.inputs.sup.design_speed_kmh = 60.0;
        assert!(!app.can_save());
        app.save();
        assert_eq!(std::fs::read(app.project.super_path("A")).unwrap(), b"{not json");
    }

    #[test]
    fn save_refuses_a_file_changed_behind_the_window() {
        let (mut app, _dir) = clash_app("super-win-stale", None);
        app.balance_all();
        // RD_SUPERELEV writes the file while the window is open.
        let other = SuperFile { balance: true, ..Default::default() };
        std::fs::create_dir_all(app.project.super_path("A").parent().unwrap()).unwrap();
        std::fs::write(app.project.super_path("A"), serde_json::to_string(&other).unwrap()).unwrap();
        app.save();
        let note = app.save_note.clone().unwrap_or_default();
        assert!(note.starts_with("Not saved") && note.contains("open it again"), "{note}");
        assert!(app.dirty(), "the edits stay");
    }

    #[test]
    fn the_arrow_keys_step_one_curve_and_stop_at_the_ends() {
        assert_eq!(step_curve(0, 3, false, true), 1);
        assert_eq!(step_curve(2, 3, false, true), 2, "stops at the last curve");
        assert_eq!(step_curve(1, 3, true, false), 0);
        assert_eq!(step_curve(0, 3, true, false), 0, "stops at the first curve");
        assert_eq!(step_curve(1, 3, false, false), 1);
        assert_eq!(step_curve(7, 3, false, false), 2, "a stale index is brought back in range");
        assert_eq!(step_curve(0, 0, false, true), 0, "no curves: nothing to step");
    }

    /// Batch 12 (B14): the pair's line under the action row says what
    /// happened to which curves, with no `Pair` or `Clash` of the window's
    /// own.
    #[test]
    fn the_pair_line_names_the_curves_in_plain_words() {
        assert_eq!(pair_line(0, 1, &PairOutcome::FixedDirectRotation), "Curves 1 and 2 overlap: fixed by rotating straight across");
        assert_eq!(pair_line(0, 1, &PairOutcome::FixedSameDirection), "Curves 1 and 2 overlap: fixed by sharing the tangent between them");
        assert_eq!(pair_line(2, 3, &PairOutcome::NoClash), "Curves 3 and 4 do not overlap");
        assert_eq!(pair_line(0, 1, &PairOutcome::Refused("balance: no room".into())), "Curves 1 and 2 overlap: not fixed (no room)");
        for o in [PairOutcome::NoClash, PairOutcome::FixedSameDirection, PairOutcome::FixedDirectRotation, PairOutcome::Skipped, PairOutcome::Refused("balance: x".into())] {
            let line = pair_line(4, 5, &o);
            assert!(line.starts_with("Curves 5 and 6 "), "{line}");
            assert!(!line.contains("Clash") && !line.contains("Pair") && !line.contains("balance:"), "{line}");
        }
    }

    /// The Station box's placeholder is a station on this alignment (its
    /// start), in both ways a station can be typed.
    #[test]
    fn the_station_placeholder_is_the_alignments_start() {
        assert_eq!(station_examples(1000.0), ("1+000".to_owned(), "1000".to_owned()));
        assert_eq!(station_examples(0.0), ("0+000".to_owned(), "0".to_owned()));
        assert_eq!(station_examples(1234.56), ("1+234.56".to_owned(), "1234.56".to_owned()));
        for start in [0.0, 1000.0, 1234.56, 25.5] {
            let (written, plain) = station_examples(start);
            assert_eq!(parse_station(&written), Some(start), "{written}");
            assert_eq!(parse_station(&plain), Some(start), "{plain}");
        }
    }

    /// The SA cell of a curve the widening has no answer for: a dash with
    /// the reason on hover under the default vehicle, the reason in the
    /// cell once the user set one.
    #[test]
    fn the_sa_cell_is_a_dash_until_a_design_vehicle_is_set() {
        let i = inputs();
        let refused = curve_widening(10.0, &i.sup, &i.veh);
        let (text, fault, hover) = sa_cell(&refused, false);
        assert_eq!((text.as_str(), fault), ("—", false));
        assert!(hover.as_deref().is_some_and(|h| h.contains("radius is smaller than the wheel base") && h.contains("Parameters")), "{hover:?}");
        let (text, fault, hover) = sa_cell(&refused, true);
        assert_eq!((text.as_str(), fault, hover), ("radius is smaller than the wheel base", true, None));
        // A curve with a widening reads the same either way.
        let mut slow = i.clone();
        slow.sup.design_speed_kmh = 60.0;
        let ok = curve_widening(150.0, &slow.sup, &slow.veh);
        assert_eq!(sa_cell(&ok, false), ("0.98".to_owned(), false, None));
        assert_eq!(sa_cell(&ok, true), ("0.98".to_owned(), false, None));
    }

    /// Hunt 5: Close, the window's own close and a pick in the alignment
    /// list (even of the alignment shown) dropped the balance edits without
    /// asking. They ask now: Cancel stays, Discard edits goes on without
    /// writing, Save writes first.
    #[test]
    fn closing_or_switching_with_unsaved_edits_asks_first() {
        use crate::hunt5_tests::{has, Headless};
        let (mut app, _dir) = clash_app("super-win-leave", None);
        // A second alignment to switch to.
        let mut other = two_curves_data(1.0, -1.0, 20.0);
        other.name = Some("B".into());
        app.project.save_alignment(&other).unwrap();
        app.names.push("B".into());
        let mut h = Headless::new();
        h.settle(&mut app, 3);
        app.detail_curve = 0;
        app.balance_this_curve();
        app.refresh();
        assert!(app.dirty());

        // Picking the alignment already shown keeps the edits, no ask.
        app.request(LeaveTo::Pick(app.picked.unwrap()));
        assert!(app.leave.is_none() && app.dirty() && !app.undo.is_empty());
        // Another alignment: the ask, and Cancel stays on this one.
        app.request(LeaveTo::Pick(1));
        assert_eq!(app.leave, Some(LeaveTo::Pick(1)));
        h.settle(&mut app, 3);
        assert!(h.reads("Show 'B'?") && h.reads("The superelevation of 'A' has edits that are not saved."), "{:?}", h.texts);
        h.drive(&mut app, "press Close ask: Cancel").unwrap();
        assert!(app.leave.is_none() && app.dirty() && app.picked == Some(0));

        // The window's own close: held, asked; Esc is Cancel.
        h.close(&mut app);
        assert_eq!(app.leave, Some(LeaveTo::Close));
        assert!(!app.close_now && !h.closed && has("Close ask: Save"));
        h.drive(&mut app, "key escape").unwrap();
        assert!(app.leave.is_none() && app.dirty() && !app.close_now);

        // Save, then the other alignment: written, and B is shown clean.
        app.request(LeaveTo::Pick(1));
        h.drive(&mut app, "press Close ask: Save").unwrap();
        // The review first (answer 3d): nothing written yet, and its Cancel
        // stays on A with the edits.
        assert!(app.review.is_some() && app.picked == Some(0) && app.dirty());
        assert!(app.project.read_super_file("A").unwrap().is_none(), "the review writes nothing");
        assert!(h.reads("Balance choices: from 0 to 1."), "{:?}", h.texts);
        h.drive(&mut app, "press Review: Cancel").unwrap();
        assert!(app.review.is_none() && app.picked == Some(0) && app.dirty());
        app.request(LeaveTo::Pick(1));
        h.drive(&mut app, "press Close ask: Save\npress Review: Save").unwrap();
        assert_eq!(app.picked, Some(1));
        assert!(!app.dirty());
        assert_eq!(app.project.read_super_file("A").unwrap().unwrap().plan.choices(), 1, "the choice was written");
        assert!(app.project.read_super_file("B").unwrap().is_none());

        // Discard edits on the Close button: closed, nothing written.
        app.detail_curve = 0;
        app.balance_this_curve();
        app.refresh();
        assert!(app.dirty());
        h.drive(&mut app, "press Close\npress Close ask: Discard edits").unwrap();
        assert!(app.close_now && h.closed);
        assert!(app.project.read_super_file("B").unwrap().is_none(), "Discard edits writes nothing");
    }
}
