// SPDX-License-Identifier: GPL-3.0-only
//! The composer's Corridor tab: a project corridor's parameters, after the
//! Parameters tab of Civil 3D's Corridor Properties.
//!
//! Needs the project (`--project`). The right column lists the project's
//! corridors; `RD_CORREDIT` opens the window here with one picked. The view
//! is one scrolling page of framed panels, top to bottom:
//!
//! - Corridor: its baseline alignment, profile, daylight surface and
//!   default frequency, each chosen from the project's own lists;
//! - Regions: one row per region in station order (start, end, assembly,
//!   frequency, a summary of its targets). Regions stay contiguous: a typed
//!   end moves the next region's start, Add region splits the picked region
//!   (or fills an uncovered stretch, shown as a row with its own button),
//!   Delete gives the stretch to the region before;
//! - Selected region: a section placed at a station kept inside the region,
//!   with the edits as they stand;
//! - Targets: a table, one row per generic slot of the region's assembly
//!   and side, with its station ranges and the line each follows;
//! - Parameter overrides of the region.
//!
//! The region edits are `civil_engine::corridor_region_edit`'s. Everything
//! is held in the window until Save, which goes through
//! `history::apply_corridor_parameters`: the engine checks the lot as the
//! build does and refuses with the reason, writes the corridor as a
//! version-history save and marks it out of date, so OCS rebuilds a ticked
//! corridor. Revert puts back what was opened.

use std::collections::HashMap;

use crate::control::{self, Kind, Named as _};
use civil_engine::alignment::Alignment;
use civil_engine::corridor::{CorridorData, ParamOverride, Region, Side};
use civil_engine::corridor_plan::{placed_shape_codes, ShapeCode};
use civil_engine::corridor_region_edit as region_edit;
use civil_engine::corridor_region_edit::FirstBy;
use civil_engine::corridor_style::{code_key, CorridorStyles, HatchShow};
use civil_engine::corridor_slot_edit::{ProjectLines, SlotRegion};
use civil_engine::corridor_slots::{SlotLine, SlotMap, SlotRange};
use civil_engine::history::{self, CorridorParameters};
use civil_engine::project::Project;
use civil_engine::project_assemblies::PieceParameter;
use civil_engine::subassembly::{ParameterValue, TargetKind};
use eframe::egui::{self, Color32, RichText};

use super::assembly::{paint_section, section_bounds};
use super::{param_types, ComposerApp, Status, UnsavedClick, FIT_MARGIN};
use crate::camera::Camera;
use civil_engine::corridor::Placed;
use crate::theme;
use crate::ui_kit;

/// The save's label in the project's version history.
const HISTORY_LABEL: &str = "Composer: corridor parameters";

/// What changing a region's assembly keeps, said on the combo.
const ASSEMBLY_CHANGE_NOTE: &str = "Changing the assembly keeps the target ranges of the slots the new assembly also has \
(the same piece number, slot name, side and kind) and drops the others. The region's parameter overrides belong to the \
old assembly's pieces and are dropped too. The status line names what was dropped; nothing is written until Save.";

/// The Corridor tab's state.
#[derive(Default)]
pub(super) struct CorridorState {
    project: Option<Project>,
    /// The project's corridors, by name.
    names: Vec<String>,
    /// The project's assembly copies, for a region's assembly.
    assemblies: Vec<String>,
    open: Option<OpenCorridor>,
    lines: ProjectLines,
    /// The region the cards show, an index into the open corridor's regions.
    region: usize,
    ask: Option<Ask>,
    preview: Preview,
    /// The station typed for Split region.
    split_text: String,
    /// The text of a box being typed in, by the box's name; it becomes the
    /// value when the box is left (Enter, Tab or a click elsewhere).
    typing: HashMap<String, String>,
    /// The selected region as the drawing outlines it (F1.7): the live
    /// file, kept while a corridor is open.
    live: crate::region_live::RegionWriter,
    /// The selected region's Swap a piece row, while it is open (F4.7).
    swap: Option<SwapPick>,
}

/// **Swap a piece for this region**: the region and assembly it was opened
/// for, the assembly's pieces by subassembly name, and what is chosen.
#[derive(Debug, Clone, PartialEq)]
struct SwapPick {
    region: usize,
    assembly: String,
    pieces: Vec<String>,
    piece: usize,
    with: String,
}

impl SwapPick {
    fn piece_label(&self, i: usize) -> String {
        format!("{}  {}", i + 1, self.pieces.get(i).map_or("", String::as_str))
    }

    /// The name the new assembly gets, before numbering.
    fn new_name(&self) -> String {
        format!("{} \u{2013} {}", self.assembly, self.with)
    }
}

/// What happens to corridor `name` now that it is marked out of date
/// (F2): rebuilt by an open drawing, or waiting, and for what.
fn rebuild_line(dir: &std::path::Path, name: &str) -> String {
    if !civil_engine::update::auto_rebuild_on(dir) {
        "Auto rebuild is paused: it is marked out of date and waits for Resume or Rebuild now.".to_owned()
    } else if civil_engine::update::corridor_rebuilds(dir, name) {
        "It is out of date: OCS rebuilds it now when the drawing is open.".to_owned()
    } else {
        format!("It is marked out of date; its own auto rebuild is off, so it waits for {} in OCS.", crate::ocs_path::REBUILD.label())
    }
}

impl Preview {
    /// Place the corridor at `station` again if the station or the corridor
    /// (saved or not) differ from what the section was made from. Returns
    /// whether it did. `unset` names a range with no line chosen yet. Reads
    /// the project, writes nothing.
    fn update(&mut self, project: &Project, data: &CorridorData, unset: Option<String>, station: f64, bounds: (f64, f64)) -> bool {
        let stale = self.made_from.as_ref().is_none_or(|(s, b, d)| *s != station || *b != bounds || d != data);
        if stale {
            self.placed = Some(if let Some(at) = unset {
                Err(format!("No line chosen for {at}: pick one to place the section."))
            } else if station < bounds.0 - 1e-6 || station > bounds.1 + 1e-6 {
                Err(format!(
                    "Station {} is outside this region ({} to {}); pick the region it lies in",
                    civil_engine::format::format_station(station, 2),
                    civil_engine::format::format_station(bounds.0, 2),
                    civil_engine::format::format_station(bounds.1, 2)
                ))
            } else {
                project.corridor_preview(data, station).map(|s| s.placed)
            });
            self.made_from = Some((station, bounds, data.clone()));
        }
        stale
    }

    /// Region `k`'s first station with a section, read from the project
    /// once per region, ends, alignment and profile.
    fn first_for(&mut self, project: &Project, open: &OpenCorridor, k: usize) -> Option<(f64, FirstBy)> {
        let (lo, hi) = open.bounds(k);
        let key = (k, lo, hi, open.edit.alignment.clone(), open.edit.profile.clone());
        if let Some((made, first)) = &self.first {
            if *made == key {
                return *first;
            }
        }
        let first = region_first(project, open, k);
        self.first = Some((key, first));
        first
    }
}

/// Region `k`'s first station where the corridor has a section: its start,
/// moved inside the profile's range. `None` when the alignment or the
/// profile cannot be read, or the profile covers none of the region.
fn region_first(project: &Project, open: &OpenCorridor, k: usize) -> Option<(f64, FirstBy)> {
    let a = open.alignment.as_ref().ok()?;
    let r = open.edit.regions.get(k)?;
    let profile = project.profiles(&open.edit.alignment).into_iter().find(|q| q.name.eq_ignore_ascii_case(&open.edit.profile))?.profile().ok()?;
    region_edit::first_station_in(a, &profile, r)
}

/// ◀ on the section preview: one `step` back from `station`, stopping on
/// the region's first section when the profile starts inside the region
/// (`first`). Returns the station and whether it was stopped there.
fn step_back(station: f64, step: f64, first: Option<(f64, FirstBy)>) -> (f64, bool) {
    match first {
        Some((f, FirstBy::ProfileStart)) if station >= f - 1e-6 && station - step < f - 1e-6 => (f, true),
        _ => (station - step, false),
    }
}

/// The section preview: the station asked for and the section placed there.
#[derive(Default)]
struct Preview {
    /// `None` is the picked region's first station with a section (its
    /// start, moved inside the profile's range).
    station: Option<f64>,
    /// [`Preview::first_for`]'s last answer and what it was read for.
    first: Option<((usize, f64, f64, String, String), Option<(f64, FirstBy)>)>,
    /// Why ◀ stopped, shown under the station row until the station moves.
    note: Option<String>,
    /// What `placed` was made from: the station, the picked region's ends
    /// and the corridor with the edits.
    made_from: Option<(f64, (f64, f64), CorridorData)>,
    /// The section, or why there is none.
    placed: Option<Result<Placed, String>>,
    camera: Option<Camera>,
    touched: bool,
    fit_size: egui::Vec2,
    /// The wheel zooms the preview: it was clicked, and the pointer has not
    /// left it since. Otherwise the wheel scrolls the page (see
    /// [`preview_wheel_zoom`]).
    wheel_armed: bool,
}

/// Whether the preview keeps the wheel after this frame: a press in it arms
/// it, and it stays armed until the pointer leaves.
fn preview_wheel_armed(armed: bool, over: bool, pressed_in: bool) -> bool {
    over && (armed || pressed_in)
}

/// What a wheel turn does to the section preview this frame: the zoom
/// factor, or `None` when the turn is the page's (it scrolls). The preview
/// sits in the middle of a page taller than the window, so a plain wheel
/// over it scrolls on; it zooms with Ctrl held (egui hands that over as
/// `zoom`, with no scroll) or once the preview was clicked (`armed`).
fn preview_wheel_zoom(over: bool, armed: bool, scroll_y: f32, zoom: f32) -> Option<f64> {
    if !over {
        None
    } else if zoom != 1.0 && zoom.is_finite() && zoom > 0.0 {
        Some(f64::from(zoom))
    } else if armed && scroll_y != 0.0 {
        Some((f64::from(scroll_y) * 0.004).exp())
    } else {
        None
    }
}

/// A corridor opened in the tab.
struct OpenCorridor {
    /// As the file had it when opened or last saved: what Save checks the
    /// file against, and what keeps everything the tab does not edit.
    stored: CorridorData,
    /// With the edits. Its regions are every region in station order; a
    /// corridor with none stored is one region over its whole length.
    edit: CorridorParameters,
    /// As opened or last saved.
    saved: CorridorParameters,
    /// The baseline `edit` names, built; or why it cannot be.
    alignment: Result<Alignment, String>,
    /// What the project's copy of an assembly offers (its slots, pieces and
    /// sides), by lower-case name, read once.
    info: HashMap<String, SlotRegion>,
    /// An assembly's Subassembly Parameters, by lower-case name, read once.
    params: HashMap<String, Result<Vec<PieceParameter>, String>>,
    /// The last answer of [`ComposerApp::corridor_problem`] and what it
    /// judged, so the project is not read again every frame.
    problem: Option<(CorridorParameters, Option<String>)>,
    /// Which shapes its plan hatch shows (F3.4, `corridor-styles.json`),
    /// with the edits, and as opened or last saved.
    hatch: HatchShow,
    hatch_saved: HatchShow,
    /// Its regions' shape codes (their assemblies placed on their own), for
    /// the Plan hatch ticks, with the regions they were read for: read on
    /// first show and again once a region edit changes those.
    shape_codes: Option<(Vec<Region>, Vec<ShapeCode>)>,
}

impl OpenCorridor {
    fn name(&self) -> &str {
        &self.stored.name
    }

    /// The corridor as Save would write it.
    fn data(&self) -> Result<CorridorData, String> {
        let a = self.alignment.as_ref().map_err(Clone::clone)?;
        Ok(self.edit.put_into(&self.stored, a))
    }

    /// The stations of region `k`.
    fn bounds(&self, k: usize) -> (f64, f64) {
        self.edit.regions.get(k).map_or((0.0, 100.0), |r| (r.start, r.end))
    }
}

/// What the unsaved-edits ask goes on to do.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Ask {
    Close,
    Open(String),
}

/// One slot as the cards list it: its piece, name, side and kind.
#[derive(Debug, Clone, PartialEq)]
struct SlotKey {
    piece: usize,
    slot: String,
    mirrored: bool,
    kind: TargetKind,
}

/// One row of the regions table.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Row {
    /// A region, by its index.
    Region(usize),
    /// A stretch of the alignment no region covers.
    Gap(f64, f64),
}

/// What a click or a typed value in the regions table asks for.
enum Act {
    Pick(usize),
    Add,
    /// Fill the uncovered stretch starting at this station.
    Fill(f64),
    Split(String),
    Merge,
    Delete,
    Start(usize, String),
    End(usize, String),
    Assembly(usize, String),
    Frequency(usize, String),
}

/// The plan hatch choice a set of ticks (code, on) makes: those codes, or
/// None with nothing ticked.
fn hatch_of_ticks(ticks: &[(String, bool)]) -> HatchShow {
    let on: Vec<String> = ticks.iter().filter(|(_, on)| *on).map(|(c, _)| code_key(c)).collect();
    if on.is_empty() {
        HatchShow::None
    } else {
        HatchShow::Custom(on)
    }
}

/// **Custom** pressed while `show` is a preset: the shapes it shows now, as
/// a Custom choice to tick from. With nothing shown it stays as it is (an
/// empty Custom is None).
fn custom_from(codes: &[ShapeCode], show: &HatchShow) -> Option<HatchShow> {
    let ticks: Vec<(String, bool)> = codes.iter().map(|c| (c.code.clone(), show.shows(&c.code, c.top))).collect();
    Some(hatch_of_ticks(&ticks)).filter(|h| *h != HatchShow::None)
}

impl CorridorState {
    fn dirty(&self) -> bool {
        self.open.as_ref().is_some_and(|o| o.edit != o.saved || o.hatch != o.hatch_saved)
    }

    fn map_mut(&mut self, region: usize) -> Option<&mut SlotMap> {
        self.open.as_mut()?.edit.regions.get_mut(region).map(|r| &mut r.slots)
    }

    /// The picked region's index, kept inside the list.
    fn picked(&self) -> usize {
        let n = self.open.as_ref().map_or(0, |o| o.edit.regions.len());
        self.region.min(n.saturating_sub(1))
    }

    /// What the project's copy of `assembly` offers: its slots, pieces and
    /// sides, or the note saying why it has none.
    fn info(&mut self, assembly: &str) -> SlotRegion {
        let (Some(project), Some(open)) = (&self.project, self.open.as_mut()) else {
            return SlotRegion {
                index: None,
                start: None,
                end: None,
                assembly: assembly.to_owned(),
                uses: Vec::new(),
                pieces: Vec::new(),
                piece_sides: Vec::new(),
                slots: SlotMap::default(),
                note: None,
            };
        };
        open.info.entry(assembly.to_lowercase()).or_insert_with(|| project.slot_region(None, None, None, assembly, &SlotMap::default())).clone()
    }

    /// The Subassembly Parameters of `assembly`, read once.
    fn params(&mut self, assembly: &str) -> Result<Vec<PieceParameter>, String> {
        let (Some(project), Some(open)) = (&self.project, self.open.as_mut()) else { return Ok(Vec::new()) };
        open.params.entry(assembly.to_lowercase()).or_insert_with(|| project.assembly_parameters(assembly).map_err(|e| e.to_string())).clone()
    }
}

/// The slots of a region, one per (piece, name, mirrored copy).
fn slot_keys(region: &SlotRegion) -> Vec<SlotKey> {
    let mut out: Vec<SlotKey> = Vec::new();
    for u in &region.uses {
        if !out.iter().any(|k| k.piece == u.piece && k.slot == u.slot && k.mirrored == u.mirrored) {
            out.push(SlotKey { piece: u.piece, slot: u.slot.clone(), mirrored: u.mirrored, kind: u.kind });
        }
    }
    out.sort_by(|a, b| (a.piece, a.mirrored, &a.slot).cmp(&(b.piece, b.mirrored, &b.slot)));
    out
}

/// The side a slot's points sit on.
fn slot_side(region: &SlotRegion, key: &SlotKey) -> Side {
    let side = region.piece_sides.get(key.piece.wrapping_sub(1)).copied().unwrap_or(Side::Right);
    match (side, key.mirrored) {
        (s, false) => s,
        (Side::Left, true) => Side::Right,
        (Side::Right, true) => Side::Left,
    }
}

/// A slot's kind in a word, for the targets table.
fn kind_short(kind: TargetKind) -> &'static str {
    match kind {
        TargetKind::Offset => "Width",
        TargetKind::Elevation => "Elevation",
        TargetKind::Surface => "Ground",
    }
}

fn kind_label(kind: TargetKind) -> &'static str {
    match kind {
        TargetKind::Offset => "width, follows an alignment",
        TargetKind::Elevation => "elevation, follows a profile",
        TargetKind::Surface => "ground, follows a surface",
    }
}

fn profile_label(alignment: &str, profile: &str) -> String {
    format!("{alignment} / {profile}")
}

/// A station or a value as the boxes show it: up to three decimals, no
/// trailing zeros.
fn num(v: f64) -> String {
    let t = format!("{v:.3}");
    let t = t.trim_end_matches('0').trim_end_matches('.');
    if t == "-0" { "0".to_owned() } else { t.to_owned() }
}

/// The number typed in a box (a decimal comma is a point), if it is one.
fn typed_number(text: &str) -> Option<f64> {
    text.trim().replace(',', ".").parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Why `frequency` can't be a corridor's or a region's spacing: the same
/// bound and words as the plugin's `FREQ=` (`civil_engine::corridor::
/// MIN_FREQUENCY`, 0.5 m). Only a value being set is checked: a corridor
/// saved with a smaller spacing still opens, shows it and saves.
fn frequency_problem(frequency: f64) -> Option<String> {
    let least = civil_engine::corridor::MIN_FREQUENCY;
    if !(frequency > 0.0) || !frequency.is_finite() {
        return Some("The frequency must be a positive number".to_owned());
    }
    (frequency < least - 1e-9).then(|| format!("Frequency {frequency}: sections can't be closer than {least} m apart. Give {least} or more."))
}

/// A typed frequency box as metres. `blank` ends the "not a number"
/// message with what an empty box does, where it does something.
fn typed_frequency(text: &str, blank: &str) -> Result<f64, String> {
    let f = typed_number(text).filter(|f| *f > 0.0).ok_or_else(|| format!("'{}' is not a frequency: type a positive number of metres{blank}.", text.trim()))?;
    frequency_problem(f).map_or(Ok(f), Err)
}

/// The line a new range starts with: none chosen yet, so the combo reads
/// "(choose a line)" and Save refuses it until one is picked. The engine's
/// slot code has no unset line, so an empty name stands in for one in the
/// window and never reaches a save.
fn unset_line(kind: TargetKind) -> SlotLine {
    match kind {
        TargetKind::Offset => SlotLine::Alignment { alignment: String::new() },
        TargetKind::Elevation => SlotLine::Profile { alignment: String::new(), profile: String::new() },
        TargetKind::Surface => SlotLine::Surface { surface: String::new() },
    }
}

/// Whether `line` names a line: a range just added has none chosen.
fn line_is_set(line: &SlotLine) -> bool {
    match line {
        SlotLine::Alignment { alignment } => !alignment.trim().is_empty(),
        SlotLine::Profile { alignment, profile } => !alignment.trim().is_empty() && !profile.trim().is_empty(),
        SlotLine::Surface { surface } => !surface.trim().is_empty(),
        SlotLine::Edge { edge } => !edge.trim().is_empty(),
    }
}

/// Whether the project offers a line of `kind` at all: a new range starts
/// with none chosen, but there must be one to pick.
fn require_lines(lines: &ProjectLines, kind: TargetKind) -> Result<(), String> {
    let any = match kind {
        TargetKind::Offset => !lines.alignments.is_empty(),
        TargetKind::Elevation => !lines.profiles.is_empty(),
        TargetKind::Surface => !lines.surfaces.is_empty(),
    };
    if any {
        return Ok(());
    }
    Err(match kind {
        TargetKind::Offset => "The project has no alignment to follow",
        TargetKind::Elevation => "The project has no profile to follow",
        TargetKind::Surface => "The project has no surface to follow",
    }
    .to_owned())
}

/// The first range (saved or not) with no line chosen yet, in the panel's
/// words: the slot, its piece, the mirrored copy and, with several regions,
/// its region.
fn unset_line_slot(regions: &[Region]) -> Option<String> {
    for (i, region) in regions.iter().enumerate() {
        if let Some(r) = region.slots.ranges.iter().find(|r| !line_is_set(&r.line)) {
            let mirrored = if r.mirrored { " (mirrored copy)" } else { "" };
            let region = if regions.len() > 1 { format!(", region {}", i + 1) } else { String::new() };
            return Some(format!("'{}' of piece {}{mirrored}{region}", r.slot, r.piece));
        }
    }
    None
}

/// Each region's colour and that colour's name (SPEC F1 A13): its
/// assembly's, the same as its boundary lines, label and outline in the
/// drawing and its row in Civil Properties.
fn region_colors(regions: &[Region]) -> Vec<(Color32, &'static str)> {
    let names: Vec<&str> = regions.iter().map(|r| r.assembly.as_str()).collect();
    civil_engine::region_color::indices(&names)
        .into_iter()
        .map(|i| {
            let [r, g, b] = civil_engine::region_color::PALETTE[i];
            (Color32::from_rgb(r, g, b), civil_engine::region_color::NAMES[i])
        })
        .collect()
}

/// The regions table's rows: the regions and the gaps between them, in
/// station order. Without the alignment there are no gaps to tell.
fn table_rows(regions: &[Region], a: Option<&Alignment>) -> Vec<Row> {
    let at = |s: f64| a.map_or(s, |a| a.station_to_internal(s));
    let mut rows: Vec<(f64, Row)> = regions.iter().enumerate().map(|(k, r)| (at(r.start), Row::Region(k))).collect();
    if let Some(a) = a {
        rows.extend(region_edit::gaps(regions, a).into_iter().map(|(s, e)| (at(s), Row::Gap(s, e))));
    }
    rows.sort_by(|x, y| x.0.total_cmp(&y.0));
    rows.into_iter().map(|(_, row)| row).collect()
}

/// A region's targets in a few words, for the table (how many of its
/// assembly's slots follow a line), and the same said in full for the hover.
fn targets_summary(region: &Region, info: &SlotRegion) -> (String, String) {
    let keys = slot_keys(info);
    let plural = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    if keys.is_empty() {
        return if region.slots.ranges.is_empty() {
            ("no target slots".to_owned(), "This region's assembly has no target slots.".to_owned())
        } else {
            (format!("{} unused", plural(region.slots.ranges.len(), "range")), "These ranges name slots the assembly does not have: delete them under Targets.".to_owned())
        };
    }
    let is_set = |k: &SlotKey| region.slots.ranges.iter().any(|r| r.piece == k.piece && r.slot == k.slot && r.mirrored == k.mirrored);
    let set = keys.iter().filter(|k| is_set(k)).count();
    let orphans = region.slots.ranges.iter().filter(|r| is_orphan(r, &keys)).count();
    let mut text = match set {
        0 => format!("{}, as designed", plural(keys.len(), "slot")),
        n => format!("{n} of {} set", plural(keys.len(), "slot")),
    };
    if orphans > 0 {
        text.push_str(&format!(", {orphans} unused"));
    }
    if !region.overrides.is_empty() {
        text.push_str(&format!(", {}", plural(region.overrides.len(), "override")));
    }
    let mut full: Vec<String> = keys
        .iter()
        .map(|k| format!("{} (piece {}{}): {}", k.slot, k.piece, if k.mirrored { ", mirror" } else { "" }, if is_set(k) { "follows a line" } else { "as designed" }))
        .collect();
    if orphans > 0 {
        full.push(format!("{} the assembly no longer uses", plural(orphans, "range")));
    }
    if !region.overrides.is_empty() {
        full.push(plural(region.overrides.len(), "parameter override"));
    }
    (text, full.join("\n"))
}

/// A text box that takes its edit when it is left (Enter, Tab, a click
/// elsewhere): `Some(text)` then, if it says something other than `shown`.
/// Esc leaves it without taking the edit. While it is typed in, the text is
/// kept in `typing` under `name`.
///
/// The box is never narrower than `width`: in a grid a text box otherwise
/// takes the column's width of the frame before, which starts at 40 px and
/// clips a station.
fn commit_box(ui: &mut egui::Ui, typing: &mut HashMap<String, String>, name: &str, shown: &str, hint: &str, width: f32) -> Option<String> {
    let mut text = typing.get(name).cloned().unwrap_or_else(|| shown.to_owned());
    let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(width).min_size(egui::vec2(width + 8.0, 0.0)).hint_text(hint));
    if r.changed() {
        typing.insert(name.to_owned(), text.clone());
    }
    let (left, focused) = (r.lost_focus(), r.has_focus());
    let escaped = left && ui.input(|i| i.key_pressed(egui::Key::Escape));
    let value = text.clone();
    control::seen_value(r, name, Kind::Field, || value);
    if left {
        typing.remove(name).filter(|t| !escaped && t.trim() != shown)
    } else {
        if !focused {
            typing.remove(name);
        }
        None
    }
}

/// A station as the boxes, headings and messages of this tab show it:
/// `1+020.00`, the one station format (workflow pass A7, B16), with a
/// table's two decimals so every box of a column has the same form. A box
/// reads it back either way, `1+020.5` or `1020.5`.
fn sta(v: f64) -> String {
    civil_engine::format::format_station(v, 2)
}

/// The width a station box needs to show the longest of `stations` whole.
fn station_width(ui: &egui::Ui, stations: impl Iterator<Item = f64>) -> f32 {
    let widest = stations.map(|v| sta(v).len()).max().unwrap_or(0).max(8);
    let glyph = ui.painter().layout_no_wrap("0".to_owned(), egui::TextStyle::Body.resolve(ui.style()), theme::TEXT).size().x;
    widest as f32 * glyph + 18.0
}

/// One part of the view in its own framed panel: a heading (`title`, with
/// `tag` after it in plain text), a line under it, an optional `note`, then
/// the body.
fn panel<R>(ui: &mut egui::Ui, title: &str, tag: &str, note: &str, body: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.add_space(theme::space::LG);
    // The same frame and heading as the Subassembly tab's sections.
    super::section::frame()
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(super::section::heading(title));
                if !tag.is_empty() {
                    ui.add_space(theme::space::SM);
                    ui.label(RichText::new(tag).size(theme::font::BODY).strong());
                }
            });
            ui.separator();
            if !note.is_empty() {
                ui.label(RichText::new(note).size(theme::font::SMALL).color(theme::TEXT_DIM));
                ui.add_space(theme::space::XS);
            }
            body(ui)
        })
        .inner
}

/// A column heading of a table.
fn column_heading(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(theme::font::SMALL).strong().color(theme::TEXT_DIM));
}

/// What Add region will do as things stand, for its tooltip.
fn add_plan_text(plan: &Result<region_edit::AddPlan, String>, regions: &[Region]) -> String {
    match plan {
        Ok(region_edit::AddPlan::Fill { start, end, like }) => {
            let like = like.and_then(|k| regions.get(k).map(|r| format!(", with the assembly ('{}'), frequency and targets of region {}", r.assembly, k + 1))).unwrap_or_default();
            format!("Adds a region over the uncovered stretch {} to {}{like}.", sta(*start), sta(*end))
        }
        Ok(region_edit::AddPlan::Split { region, at }) => {
            let (end, assembly) = regions.get(*region).map_or((0.0, ""), |r| (r.end, r.assembly.as_str()));
            format!(
                "Splits the selected region {n} at station {at}: the new region {m} runs from {at} to {end} and copies its assembly ('{assembly}'), frequency, targets and overrides. Then type its stations or pick another assembly.",
                n = region + 1,
                m = region + 2,
                at = sta(*at),
                end = sta(end),
            )
        }
        Err(why) => why.clone(),
    }
}

impl ComposerApp {
    /// Show region `region`. The section preview's station moves into it
    /// (the nearest of its ends when it was outside).
    fn corridor_pick_region(&mut self, region: usize) {
        self.corridor.region = region;
        if let Some(open) = &self.corridor.open {
            self.corridor.preview.station = Some(region_edit::preview_station(&open.edit.regions, region, self.corridor.preview.station));
        }
    }

    /// F1.5 `--station`: show the open corridor's region at `station` (the
    /// nearest one when no region holds it) with the section there.
    pub(super) fn corridor_select_station(&mut self, station: f64) {
        let Some(open) = &self.corridor.open else { return };
        let regions = &open.edit.regions;
        let away = |r: &Region| if station < r.start { r.start - station } else if station > r.end { station - r.end } else { 0.0 };
        let Some(k) = (0..regions.len()).min_by(|&a, &b| away(&regions[a]).total_cmp(&away(&regions[b]))) else { return };
        let (lo, hi) = (regions[k].start, regions[k].end);
        self.corridor_pick_region(k);
        self.corridor.preview.station = Some(station.clamp(lo.min(hi), hi.max(lo)));
    }

    /// F1.7: the selected region as the drawing outlines it, with the edits
    /// as they stand: its stations, its colour and how far its section
    /// reaches each side (the section shown, when it is this region's).
    /// `None` with no corridor open or no baseline.
    fn corridor_live_state(&self) -> Option<(std::path::PathBuf, crate::region_live::RegionState)> {
        let project = self.corridor.project.as_ref()?;
        let open = self.corridor.open.as_ref()?;
        open.alignment.as_ref().ok()?;
        let k = self.corridor.picked();
        let r = open.edit.regions.get(k)?;
        let default = civil_engine::region_live::DEFAULT_HALF_WIDTH;
        let pv = &self.corridor.preview;
        let shown_here = pv.made_from.as_ref().is_some_and(|(_, b, _)| *b == (r.start, r.end));
        let (left, right) = match (&pv.placed, shown_here) {
            (Some(Ok(placed)), true) if !placed.points.is_empty() => {
                let lo = placed.points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
                let hi = placed.points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
                ((-lo).max(0.0), hi.max(0.0))
            }
            _ => (default, default),
        };
        let (left, right) = if left + right < 1e-6 || !(left + right).is_finite() { (default, default) } else { (left, right) };
        let state = crate::region_live::RegionState {
            corridor: open.name().to_owned(),
            alignment: open.edit.alignment.clone(),
            number: k + 1,
            assembly: r.assembly.clone(),
            start: r.start,
            end: r.end,
            left,
            right,
            color: civil_engine::region_color::of_regions(&open.edit.regions, "").get(k).copied()?,
        };
        Some((project.dir.clone(), state))
    }

    /// F1.7: keep the live region file saying what is selected now; it goes
    /// when no corridor is open and when the composer closes.
    pub(super) fn corridor_publish_live(&mut self, ctx: &egui::Context, closing: bool) {
        let state = if closing { None } else { self.corridor_live_state() };
        let wait = self.corridor.live.publish(std::time::Instant::now(), state.as_ref().map(|(dir, s)| (dir.as_path(), s.clone())));
        if let Some(wait) = wait {
            ctx.request_repaint_after(wait);
        }
    }

    /// F1.5: the selected region's assembly on the Assembly tab.
    pub(super) fn corridor_edit_region_assembly(&mut self) {
        let Some(name) = self.corridor.open.as_ref().and_then(|o| o.edit.regions.get(self.corridor.region)).map(|r| r.assembly.clone()) else { return };
        if let Err(e) = self.assembly_open_named(&name) {
            self.status = Some(Status::error(e));
        }
    }

    /// Open the Swap a piece row for the selected region: its assembly's
    /// pieces, the first one picked.
    fn corridor_swap_begin(&mut self) {
        let k = self.corridor.picked();
        let (Some(project), Some(open)) = (&self.corridor.project, &self.corridor.open) else { return };
        let Some(assembly) = open.edit.regions.get(k).map(|r| r.assembly.clone()) else { return };
        match project.load_assembly_copy(&assembly) {
            Ok((file, _)) if !file.pieces.is_empty() => {
                let pieces = file.pieces.iter().map(|p| p.subassembly.clone()).collect();
                self.corridor.swap = Some(SwapPick { region: k, assembly: file.name, pieces, piece: 0, with: String::new() });
            }
            Ok(_) => self.status = Some(Status::error(format!("Assembly '{assembly}' has no pieces to swap."))),
            Err(e) => self.status = Some(Status::error(format!("Assembly '{assembly}': {e}"))),
        }
    }

    /// The subassemblies a piece can be swapped for: the library's and the
    /// project's own copies, by name.
    fn corridor_swap_choices(&self) -> Vec<String> {
        let mut names = self.assembly_library_subassemblies();
        if let Some(project) = &self.corridor.project {
            for n in project.subassembly_copies() {
                if !names.iter().any(|have| have.eq_ignore_ascii_case(&n)) {
                    names.push(n);
                }
            }
        }
        names.sort_by_key(|n| n.to_lowercase());
        names
    }

    /// F4.7 **Swap a piece for this region** (D4): region `k`'s assembly
    /// with piece `piece` (from 0) swapped for subassembly `with` becomes a
    /// new assembly `<assembly> – <with>` (numbered if taken), in the
    /// project and, so it can be edited, in the library; region `k` alone
    /// takes it. With no other unsaved edits the corridor is saved at
    /// once, which marks it out of date: an open drawing rebuilds it
    /// unless auto rebuild is paused (F2). With other edits it waits for
    /// Save with them. Returns whether the region has the new assembly.
    pub(super) fn corridor_swap_piece(&mut self, k: usize, piece: usize, with: &str) -> bool {
        let (Some(project), Some(open)) = (&self.corridor.project, &self.corridor.open) else { return false };
        let Some(assembly) = open.edit.regions.get(k).map(|r| r.assembly.clone()) else { return false };
        let corridor = open.name().to_owned();
        let dir = project.dir.clone();
        let was_dirty = self.corridor.dirty();
        let made = match project.swap_piece_for_region(&self.library, &assembly, piece, with) {
            Ok(made) => made,
            Err(e) => {
                self.status = Some(Status::error(format!("Not swapped: {e}")));
                return false;
            }
        };
        let name = made.file.name.clone();
        // In the library too when it has every piece, so Edit this assembly
        // opens it. The project's copy is what the corridor builds with.
        let have = self.assembly_library_subassemblies();
        // A reused assembly is not written again: the library's copy may
        // have been edited since.
        let in_library = if made.reused {
            self.library.join("assemblies").join(format!("{name}.json")).is_file()
        } else {
            made.file.pieces.iter().all(|p| have.iter().any(|h| h.eq_ignore_ascii_case(&p.subassembly))) && made.file.save(&self.library.join("assemblies").join(format!("{name}.json"))).is_ok()
        };
        // The lists (the library's assemblies, the project's copies) take
        // the new assembly; an open corridor with edits keeps them.
        self.assembly_refresh();
        // One piece changed, the others are the same pieces with the same
        // numbers: the region's overrides stay where the new assembly has
        // that parameter on that piece (the swapped piece's same-named
        // ones too, as the swap carries its values, D1). Kept only if the
        // assembly still places with them.
        let was: Vec<ParamOverride> = self.corridor.open.as_ref().and_then(|o| o.edit.regions.get(k)).map(|r| r.overrides.clone()).unwrap_or_default();
        let keep: Vec<ParamOverride> = match self.corridor.project.as_ref().map(|p| (p, p.assembly_parameters(&name))) {
            Some((project, Ok(params))) => {
                let fits: Vec<ParamOverride> = was.iter().filter(|o| params.iter().any(|q| q.piece == o.piece && q.name == o.name)).cloned().collect();
                let others: Vec<ParamOverride> = fits.iter().filter(|o| o.piece != piece + 1).cloned().collect();
                [fits, others].into_iter().find(|set| project.resolve_assembly_variant(&name, set).is_ok()).unwrap_or_default()
            }
            _ => Vec::new(),
        };
        if !self.corridor_set_assembly_keeping(k, &name, &keep) {
            return false;
        }
        let dropped = self.status.take().map(|s| s.text).filter(|t| !t.contains("all still fit"));
        let mut text = if made.reused {
            // The same swap was made before: no `… 2` beside it.
            format!(
                "Region {} of corridor '{corridor}' uses the assembly '{name}', reused: the project already had '{assembly}' with '{}' swapped for '{}', so no new assembly was made. '{assembly}' and the other regions are as they were.",
                k + 1,
                made.old,
                made.new
            )
        } else {
            format!(
                "Region {} of corridor '{corridor}' uses the new assembly '{name}' ('{}' swapped for '{}'); '{assembly}' and the other regions are as they were.",
                k + 1,
                made.old,
                made.new
            )
        };
        for u in &made.unmatched {
            match &u.now {
                Some(now) => text.push_str(&format!(" Check piece {}: it attached to {}, now to {now}.", u.piece, u.was)),
                None => text.push_str(&format!(" Check piece {}: it still attaches to {}.", u.piece, u.was)),
            }
        }
        if let Some(d) = dropped {
            text.push_str(&format!(" {d}"));
        }
        if !in_library {
            text.push_str(if made.reused { " That assembly is in the project only." } else { " The new assembly is in the project only." });
        }
        self.corridor.swap = None;
        if was_dirty {
            text.push_str(" Not saved yet: Save writes it with your other edits.");
            self.status = Some(Status::info(text));
        } else if self.corridor_request_save() {
            text.push_str(&format!(" Saved. {}", rebuild_line(&dir, &corridor)));
            self.status = Some(Status::info(text));
        } else {
            // The save's own refusal says why; the edit stays for Save.
            let why = self.status.take().map(|s| s.text).unwrap_or_default();
            self.status = Some(Status::error(format!("{text} {why}")));
        }
        true
    }

    /// Give the tab the project it reads corridors from.
    pub(super) fn corridor_set_project(&mut self, project: Option<Project>) {
        self.corridor.project = project;
        self.corridor.open = None;
        self.corridor_refresh();
    }

    /// `--corridor`: open the project's corridor `name` (any case) at
    /// once. Says so when the project has none by that name.
    pub(super) fn corridor_start(&mut self, name: &str) {
        let Some(project) = &self.corridor.project else {
            self.status = Some(Status::error(format!("Cannot open corridor '{name}': the composer was started without a project (--project).")));
            return;
        };
        match self.corridor.names.iter().find(|n| n.eq_ignore_ascii_case(name)).cloned() {
            Some(stored) => self.corridor_open(&stored),
            None => {
                let have = if self.corridor.names.is_empty() { format!("none; create one in OCS: {}", crate::ocs_path::CREATE_CORRIDOR.path()) } else { self.corridor.names.join(", ") };
                self.status = Some(Status::error(format!("Project '{}' has no corridor '{name}' (corridors: {have}).", project.name)));
            }
        }
    }

    /// Re-read the project's corridors, lines and assemblies.
    pub(super) fn corridor_refresh(&mut self) {
        match &self.corridor.project {
            Some(p) => {
                self.corridor.names = p.corridors().into_iter().map(|c| c.name).collect();
                self.corridor.lines = p.slot_lines();
                self.corridor.assemblies = p.assembly_copies();
            }
            None => {
                self.corridor.names.clear();
                self.corridor.lines = ProjectLines::default();
                self.corridor.assemblies.clear();
            }
        }
        // The open corridor's slots come from the assembly copies, which
        // may have changed: with no edits to lose, read it again.
        if !self.corridor.dirty() {
            if let Some(name) = self.corridor.open.as_ref().map(|o| o.name().to_owned()) {
                let region = self.corridor.region;
                if self.corridor.names.contains(&name) {
                    // A quiet reopen: keep the caller's status unless it fails.
                    let before = self.status.take();
                    self.corridor_open(&name);
                    if !self.status.as_ref().is_some_and(|s| s.error) {
                        self.status = before;
                    }
                    self.corridor.region = region;
                    self.corridor.region = self.corridor.picked();
                } else {
                    self.corridor.open = None;
                }
            }
        } else if let Some(open) = self.corridor.open.as_mut() {
            // With edits, only what was read from the assemblies is dropped.
            open.info.clear();
            open.params.clear();
            open.problem = None;
        }
    }

    /// The open corridor's name, for the window's title.
    pub(super) fn corridor_open_name(&self) -> Option<String> {
        self.corridor.open.as_ref().map(|open| open.stored.name.clone())
    }

    pub(super) fn corridor_dirty(&self) -> bool {
        self.corridor.dirty()
    }

    pub(super) fn corridor_ask_open(&self) -> bool {
        self.corridor.ask.is_some()
    }

    pub(super) fn corridor_can_save(&self) -> bool {
        self.corridor.dirty()
    }

    /// On the way to closing: with unsaved edits, open the ask.
    pub(super) fn corridor_close_asked(&mut self) -> bool {
        if !self.corridor.dirty() {
            return false;
        }
        self.corridor.ask = Some(Ask::Close);
        true
    }

    /// While the ask is open, Enter saves and Esc cancels.
    pub(super) fn corridor_ask_key(&mut self, ui: &egui::Ui) -> bool {
        if self.corridor.ask.is_none() {
            return false;
        }
        let (enter, escape) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
        if enter {
            self.corridor_click_ask(UnsavedClick::Save);
        } else if escape {
            self.corridor_click_ask(UnsavedClick::Cancel);
        }
        true
    }

    /// A corridor in the list was clicked: ask first when there are edits.
    fn corridor_request_open(&mut self, name: String) {
        if self.corridor.dirty() {
            self.corridor.ask = Some(Ask::Open(name));
        } else {
            self.corridor_open(&name);
        }
    }

    /// The project's alignment `name`, built; or why it cannot be.
    fn corridor_alignment(project: &Project, name: &str) -> Result<Alignment, String> {
        let data = project.alignment_stored(name)?;
        Alignment::new(&data).map_err(|e| format!("Alignment '{name}': {e}"))
    }

    fn corridor_open(&mut self, name: &str) {
        let Some(project) = &self.corridor.project else { return };
        let loaded = project.corridor_stored(name).and_then(|data| {
            let a = Self::corridor_alignment(project, &data.alignment)?;
            Ok((data, a))
        });
        let hatch = CorridorStyles::load(&project.dir).hatch_of(name);
        match loaded {
            Ok((data, a)) => {
                let edit = CorridorParameters::of(&data, &a);
                self.status = Some(Status::info(format!("Opened corridor '{}'", data.name)));
                self.corridor.region = 0;
                self.corridor.preview = Preview::default();
                self.corridor.typing.clear();
                self.corridor.split_text.clear();
                self.corridor.open = Some(OpenCorridor {
                    stored: data,
                    saved: edit.clone(),
                    edit,
                    alignment: Ok(a),
                    info: HashMap::new(),
                    params: HashMap::new(),
                    problem: None,
                    hatch_saved: hatch.clone(),
                    hatch,
                    shape_codes: None,
                });
                // The preview opens on the first station with a section.
                if let (Some(project), Some(open)) = (&self.corridor.project, &self.corridor.open) {
                    self.corridor.preview.station = self.corridor.preview.first_for(project, open, 0).map(|f| f.0);
                }
            }
            Err(error) => self.status = Some(Status::error(format!("Cannot open corridor '{name}': {error}"))),
        }
    }

    /// Save: the engine checks the corridor as the build does and refuses
    /// with the reason; a saved corridor is reopened from the file. Returns
    /// whether it saved.
    pub(super) fn corridor_request_save(&mut self) -> bool {
        let (Some(project), Some(open)) = (&self.corridor.project, &self.corridor.open) else {
            self.status = Some(Status::error("Open a corridor before saving."));
            return false;
        };
        let name = open.name().to_owned();
        // Ctrl+S with a value still being typed: it is not in the edits yet,
        // and a save without it would drop it without a word.
        if let Some(typed) = self.corridor.typing.keys().min() {
            self.status = Some(Status::error(format!("Not saved: '{typed}' is still being typed. Press Enter in the box to take the value (Esc drops it), then Save.")));
            return false;
        }
        // A range just added has no line: say which slot, before the engine's
        // own checks would report a line the project does not have.
        if let Some(at) = unset_line_slot(&open.edit.regions) {
            self.status = Some(Status::error(format!(
                "Cannot save corridor '{name}': no line chosen for {at}. Pick the line from the project's lists first."
            )));
            return false;
        }
        // The plan hatch choice goes in first: the save marks the corridor
        // out of date, and its rebuild draws the hatches with it.
        if open.hatch != open.hatch_saved {
            let mut styles = CorridorStyles::load(&project.dir);
            styles.set_hatch(&name, open.hatch.clone());
            if let Err(e) = styles.save(&project.dir) {
                self.status = Some(Status::error(format!("Cannot save corridor '{name}': the plan hatch choice could not be written: {e}")));
                return false;
            }
        }
        match history::apply_corridor_parameters(project, &open.stored, &open.edit, HISTORY_LABEL) {
            Ok(_) => {
                let region = self.corridor.region;
                self.corridor_open(&name);
                self.corridor.region = region;
                self.corridor.region = self.corridor.picked();
                // The regions may use other assemblies now (Used by).
                self.assembly_forget_uses();
                self.status = Some(Status::info(format!(
                    "Saved corridor '{name}'. It is out of date: OCS rebuilds it when it is open and the corridor is ticked, otherwise press {} there.",
                    crate::ocs_path::REBUILD.label()
                )));
                true
            }
            Err(error) => {
                self.status = Some(Status::error(format!("Cannot save corridor '{name}': {error}")));
                false
            }
        }
    }

    /// Put the open corridor back as opened or last saved.
    fn corridor_revert(&mut self) {
        let Some(project) = &self.corridor.project else { return };
        if let Some(open) = self.corridor.open.as_mut() {
            open.edit = open.saved.clone();
            open.hatch = open.hatch_saved.clone();
            open.alignment = Self::corridor_alignment(project, &open.edit.alignment);
        }
        self.corridor.typing.clear();
        self.corridor.region = self.corridor.picked();
    }

    pub(super) fn corridor_click_ask(&mut self, click: UnsavedClick) {
        let Some(next) = self.corridor.ask.clone() else { return };
        match click {
            UnsavedClick::Cancel => self.corridor.ask = None,
            UnsavedClick::Discard => {
                self.corridor.ask = None;
                self.corridor_revert();
                self.corridor_leave(next);
            }
            UnsavedClick::Save => {
                if self.corridor_request_save() {
                    self.corridor.ask = None;
                    self.corridor_leave(next);
                }
            }
        }
    }

    fn corridor_leave(&mut self, next: Ask) {
        match next {
            Ask::Close => self.request_close(),
            Ask::Open(name) => self.corridor_open(&name),
        }
    }

    /// Run a region edit on the open corridor's regions. `f` gets a copy and
    /// the baseline, and answers the region to pick and a note; a refusal
    /// changes nothing and is shown. Returns whether it was done.
    fn corridor_edit_regions(&mut self, f: impl FnOnce(&mut Vec<Region>, &Alignment) -> Result<(Option<usize>, Option<String>), String>) -> bool {
        let Some(open) = self.corridor.open.as_mut() else { return false };
        let a = match &open.alignment {
            Ok(a) => a,
            Err(e) => {
                self.status = Some(Status::error(format!("{e}. Choose a baseline alignment first.")));
                return false;
            }
        };
        let mut regions = open.edit.regions.clone();
        match f(&mut regions, a) {
            Ok((pick, note)) => {
                open.edit.regions = regions;
                self.corridor.typing.clear();
                if let Some(k) = pick {
                    self.corridor_pick_region(k);
                }
                self.corridor.region = self.corridor.picked();
                self.status = note.map(Status::info);
                true
            }
            Err(why) => {
                self.status = Some(Status::error(why));
                false
            }
        }
    }

    /// The assembly a region gets when there is none to copy.
    fn corridor_fallback_assembly(&self) -> String {
        self.corridor
            .open
            .as_ref()
            .and_then(|o| o.edit.regions.first().map(|r| r.assembly.clone()))
            .or_else(|| self.corridor.assemblies.first().cloned())
            .unwrap_or_default()
    }

    /// Add region: fills the first stretch no region covers; with none, the
    /// picked region is split at the preview's station (when inside it, else
    /// at its mid-station) and the new part is picked.
    fn corridor_add_region(&mut self) -> bool {
        let fallback = self.corridor_fallback_assembly();
        let selected = self.corridor.picked();
        let station = self.corridor.preview.station;
        self.corridor_edit_regions(|regions, a| {
            let (k, plan) = region_edit::add_region(regions, a, selected, station, &fallback)?;
            let r = &regions[k];
            let note = match plan {
                region_edit::AddPlan::Fill { .. } => format!("Added region {}: {} to {}, assembly '{}'.", k + 1, sta(r.start), sta(r.end), r.assembly),
                region_edit::AddPlan::Split { region, at } => format!(
                    "Region {} split at {}: the new region {} ({} to {}) is a copy of it. Type its stations or pick its assembly.",
                    region + 1,
                    sta(at),
                    k + 1,
                    sta(r.start),
                    sta(r.end)
                ),
            };
            Ok((Some(k), Some(note)))
        })
    }

    /// Add region here: fill the uncovered stretch that starts at `start`.
    fn corridor_fill_gap(&mut self, start: f64) -> bool {
        let fallback = self.corridor_fallback_assembly();
        self.corridor_edit_regions(|regions, a| {
            let k = region_edit::fill_gap(regions, a, start, &fallback)?;
            let r = &regions[k];
            Ok((Some(k), Some(format!("Added region {}: {} to {}, assembly '{}'.", k + 1, sta(r.start), sta(r.end), r.assembly))))
        })
    }

    /// Split region at station: the region holding `station` becomes two.
    fn corridor_split(&mut self, station: f64) -> bool {
        self.corridor_edit_regions(|regions, a| {
            let k = region_edit::split_at(regions, a, station)?;
            Ok((Some(k), Some(format!("Split at {}: both parts keep the assembly, targets and overrides.", sta(station)))))
        })
    }

    /// Delete region `k`: its stretch goes to the region before it (the
    /// first one's to the region after it), so no gap appears.
    fn corridor_delete_region(&mut self, k: usize) -> bool {
        self.corridor_edit_regions(|regions, _| {
            let heir = region_edit::delete_region(regions, k)?;
            let r = &regions[heir];
            Ok((Some(heir), Some(format!("Deleted region {}: region {} now runs {} to {}.", k + 1, heir + 1, sta(r.start), sta(r.end)))))
        })
    }

    /// Merge region `k` with the one after it.
    fn corridor_merge_next(&mut self, k: usize) -> bool {
        self.corridor_edit_regions(|regions, _| {
            let dropped = region_edit::merge_with_next(regions, k)?;
            let r = &regions[k];
            let mut note = format!("Merged into {} to {} with assembly '{}'.", sta(r.start), sta(r.end), r.assembly);
            if let Some(lost) = dropped.note() {
                note.push(' ');
                note.push_str(&lost);
            }
            Ok((Some(k), Some(note)))
        })
    }

    /// Move region `k`'s start; the previous region's end follows it.
    /// Refused with the reason, changing nothing.
    fn corridor_move_start(&mut self, k: usize, start: f64) -> bool {
        self.corridor_edit_regions(|regions, a| {
            region_edit::move_start(regions, a, k, start)?;
            Ok((Some(k), None))
        })
    }

    /// Move region `k`'s end; the next region's start follows it.
    fn corridor_move_end(&mut self, k: usize, end: f64) -> bool {
        self.corridor_edit_regions(|regions, a| {
            region_edit::move_end(regions, a, k, end)?;
            Ok((Some(k), None))
        })
    }

    /// Give region `k` the project's assembly `name`: the target ranges that
    /// still fit are kept, the rest and the overrides dropped and named.
    fn corridor_set_assembly(&mut self, k: usize, name: &str) -> bool {
        self.corridor_set_assembly_keeping(k, name, &[])
    }

    /// [`Self::corridor_set_assembly`], with the overrides in `keep` (of
    /// the region's own) staying: the new assembly has those parameters on
    /// those pieces (a region swap changes one piece only).
    fn corridor_set_assembly_keeping(&mut self, k: usize, name: &str, keep: &[ParamOverride]) -> bool {
        let Some(project) = &self.corridor.project else { return false };
        let uses = match project.resolve_assembly_copy(name) {
            Ok((_, uses)) => uses,
            Err(e) => {
                self.status = Some(Status::error(format!("Assembly '{name}': {e}")));
                return false;
            }
        };
        self.corridor_edit_regions(|regions, _| {
            let r = regions.get_mut(k).ok_or("No such region")?;
            let (slots, overrides) = region_edit::set_assembly(r, name, &uses);
            let (kept, overrides): (Vec<ParamOverride>, Vec<ParamOverride>) = overrides.into_iter().partition(|o| keep.contains(o));
            r.overrides = kept;
            let note = region_edit::dropped_note(&slots, &overrides).unwrap_or_else(|| format!("Region {} uses assembly '{name}' now; its targets all still fit.", k + 1));
            Ok((None, Some(note)))
        })
    }

    /// Set region `k`'s own frequency; `None` follows the corridor's.
    fn corridor_set_frequency(&mut self, k: usize, frequency: Option<f64>) -> bool {
        if let Some(why) = frequency.and_then(frequency_problem) {
            self.status = Some(Status::error(if why.ends_with('.') { why } else { format!("{why} (blank follows the corridor's).") }));
            return false;
        }
        self.corridor_edit_regions(|regions, _| {
            regions.get_mut(k).ok_or("No such region")?.frequency = frequency;
            Ok((None, None))
        })
    }

    /// Change the baseline alignment. The profile is kept when the new
    /// alignment has one of that name, else none is chosen; a corridor of
    /// one region over the whole old baseline covers the whole new one.
    fn corridor_set_alignment(&mut self, name: &str) {
        let Some(project) = &self.corridor.project else { return };
        let Some(open) = self.corridor.open.as_mut() else { return };
        if open.edit.alignment == name {
            return;
        }
        let built = Self::corridor_alignment(project, name);
        let mut note = format!("Baseline is '{name}' now.");
        let whole = match (&open.alignment, open.edit.regions.as_slice()) {
            (Ok(old), [r]) => (r.start - old.sta_start).abs() < 1e-6 && (r.end - old.built_sta_end()).abs() < 1e-3,
            _ => false,
        };
        if let (true, Ok(new)) = (whole, &built) {
            let r = &mut open.edit.regions[0];
            (r.start, r.end) = (new.sta_start, new.built_sta_end());
            note.push_str(&format!(" The region covers it whole ({} to {}).", sta(r.start), sta(r.end)));
        } else {
            note.push_str(" The regions keep their stations: check them against the new alignment.");
        }
        open.edit.alignment = name.to_owned();
        let has = |p: &str| self.corridor.lines.profiles.iter().any(|(a, pr)| a == name && pr.eq_ignore_ascii_case(p));
        if !has(&open.edit.profile) {
            open.edit.profile = String::new();
            note.push_str(" Choose its profile.");
        }
        self.status = Some(match &built {
            Ok(_) => Status::info(note),
            Err(e) => Status::error(e.clone()),
        });
        open.alignment = built;
        self.corridor.preview.station = None;
        self.corridor.typing.clear();
    }

    pub(super) fn corridor_unsaved_modal(&mut self, ctx: &egui::Context) {
        let Some(next) = self.corridor.ask.clone() else { return };
        let name = self.corridor.open.as_ref().map(|o| o.name().to_owned()).unwrap_or_default();
        let heading = match &next {
            Ask::Close => "Close the composer?".to_owned(),
            Ask::Open(other) => format!("Open corridor '{other}'?"),
        };
        let mut click = None;
        egui::Modal::new(egui::Id::new("composer-corridor-unsaved")).show(ctx, |ui| {
            ui.set_min_width(470.0);
            ui.label(ui_kit::dialog_title(heading));
            ui.label(
                RichText::new(format!("Corridor '{name}' has edits that are not saved. Save them, discard them, or stay."))
                    .size(theme::font::SMALL)
                    .color(theme::TEXT_DIM),
            );
            ui.add_space(theme::space::LG);
            ui.horizontal(|ui| {
                if ui.add(ui_kit::primary_button("Save")).named("Unsaved ask: Save").clicked() {
                    click = Some(UnsavedClick::Save);
                }
                if ui.button("Discard edits").named("Unsaved ask: Discard edits").clicked() {
                    click = Some(UnsavedClick::Discard);
                }
                if ui.button("Cancel").named("Unsaved ask: Cancel").clicked() {
                    click = Some(UnsavedClick::Cancel);
                }
            });
        });
        if let Some(click) = click {
            self.corridor_click_ask(click);
        }
    }

    /// The open corridor's shape codes: each region's assembly (with its
    /// overrides) placed on its own, merged. They follow the regions as
    /// edited (another assembly for a region, a region added).
    pub(super) fn corridor_shape_codes(&mut self) -> Vec<ShapeCode> {
        let (Some(project), Some(open)) = (&self.corridor.project, self.corridor.open.as_mut()) else { return Vec::new() };
        if let Some((regions, c)) = &open.shape_codes {
            if *regions == open.edit.regions {
                return c.clone();
            }
        }
        let placed: Vec<Placed> = open
            .edit
            .regions
            .iter()
            .filter_map(|r| project.resolve_assembly_variant(&r.assembly, &r.overrides).ok())
            .filter_map(|(asm, _)| asm.place(None).ok())
            .collect();
        let codes = placed_shape_codes(&placed);
        open.shape_codes = Some((open.edit.regions.clone(), codes.clone()));
        codes
    }

    /// Set the open corridor's plan hatch choice (the Plan hatch panel).
    pub(super) fn corridor_set_hatch(&mut self, show: HatchShow) {
        if let Some(open) = self.corridor.open.as_mut() {
            open.hatch = show;
        }
    }

    /// **Plan hatch**: which shapes this corridor hatches in plan, the same
    /// choice as RD_CORRHATCH; Save writes it with the corridor's edits.
    fn corridor_hatch_panel(&mut self, ui: &mut egui::Ui) {
        let codes = self.corridor_shape_codes();
        let Some(open) = self.corridor.open.as_ref() else { return };
        let show = open.hatch.clone();
        ui.label(RichText::new("Plan hatch").size(theme::font::BODY).strong());
        let mut set: Option<HatchShow> = None;
        ui.horizontal_wrapped(|ui| {
            for (label, preset) in [("Top", HatchShow::Top), ("All", HatchShow::All), ("None", HatchShow::None)] {
                if ui.selectable_label(show == preset, label).named(&format!("Plan hatch: {label}")).clicked() {
                    set = Some(preset);
                }
            }
            let custom = matches!(show, HatchShow::Custom(_));
            // Custom starts from the ticks as they stand.
            if ui.selectable_label(custom, "Custom").named("Plan hatch: Custom").on_hover_text("Tick the shapes below").clicked() && !custom {
                set = custom_from(&codes, &show);
            }
        });
        if codes.is_empty() {
            ui.label(RichText::new("Its assemblies have no shapes.").size(theme::font::SMALL).color(theme::TEXT_DIM));
        }
        let mut ticks: Vec<(String, bool)> = codes.iter().map(|c| (c.code.clone(), show.shows(&c.code, c.top))).collect();
        let mut changed = false;
        for (c, (code, on)) in codes.iter().zip(ticks.iter_mut()) {
            let label = format!("{code}{}", if c.top { "" } else { " (under the top)" });
            if ui.checkbox(on, label).named(&format!("Plan hatch shape: {code}")).changed() {
                changed = true;
            }
        }
        if changed {
            set = Some(hatch_of_ticks(&ticks));
        }
        ui.label(RichText::new("Colours come from each subassembly's shapes (Subassembly tab). Save redraws the hatches with the corridor.").size(theme::font::TINY).color(theme::TEXT_DIM));
        if let Some(show) = set {
            self.corridor_set_hatch(show);
        }
    }

    /// The right panel: the corridor list, Save and Revert, and what Save
    /// would refuse.
    pub(super) fn corridor_tools(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Corridor").size(theme::font::BODY).strong());
        let Some(project) = &self.corridor.project else {
            ui.label(
                RichText::new(format!(
                    "The Corridor tab needs a project. Open it from OCS while a project is open ({}, or {}), or start it with --project.",
                    crate::ocs_path::COMPOSER.path(),
                    crate::ocs_path::EDIT_CORRIDOR.path()
                ))
                    .size(theme::font::SMALL)
                    .color(theme::TEXT_DIM),
            );
            self.corridor_status(ui);
            return;
        };
        ui.label(RichText::new(format!("Project: {}", project.name)).size(theme::font::SMALL).color(theme::TEXT_DIM));
        if ui.button("Refresh").named("Refresh").on_hover_text("Read the project's corridors, lines and assemblies again").clicked() {
            self.corridor_refresh();
        }
        if self.corridor.names.is_empty() {
            ui.label(RichText::new(format!("The project has no corridors. Create one in OCS: {}.", crate::ocs_path::CREATE_CORRIDOR.path())).size(theme::font::SMALL).color(theme::TEXT_DIM));
        }
        let current = self.corridor.open.as_ref().map(|o| o.name().to_owned());
        let mut pick: Option<String> = None;
        for name in &self.corridor.names {
            if ui.add(egui::Button::selectable(current.as_deref() == Some(name.as_str()), name)).named(&format!("Open corridor: {name}")).clicked() {
                pick = Some(name.clone());
            }
        }
        if let Some(name) = pick {
            if current.as_deref() != Some(name.as_str()) {
                self.corridor_request_open(name);
            }
        }
        if self.corridor.open.is_none() {
            self.corridor_status(ui);
            return;
        }
        ui.separator();
        let dirty = self.corridor.dirty();
        ui.horizontal(|ui| {
            if ui.add_enabled(dirty, egui::Button::new("Save")).named("Save").on_hover_text("Ctrl+S").on_disabled_hover_text("No edits to save").clicked() {
                self.corridor_request_save();
            }
            if ui.add_enabled(dirty, egui::Button::new("Discard Edits")).named("Discard Edits").named("Revert").on_hover_text("Put back what was opened or last saved").on_disabled_hover_text("No edits to discard").clicked() {
                self.corridor_revert();
            }
        });
        if dirty {
            ui.label(RichText::new("Unsaved edits. Save writes them as one version-history save and marks the corridor out of date.").size(theme::font::TINY).color(theme::TEXT_DIM));
        }
        ui.separator();
        self.corridor_hatch_panel(ui);
        if let Some(problem) = self.corridor_problem() {
            ui.label(RichText::new(problem).size(theme::font::SMALL).color(theme::DANGER));
        }
        self.corridor_status(ui);
    }

    /// The status line under the buttons.
    fn corridor_status(&self, ui: &mut egui::Ui) {
        if let Some(status) = &self.status {
            ui.add_space(theme::space::XS);
            let color = if status.error { theme::DANGER } else { theme::TEXT_DIM };
            ui.label(RichText::new(&status.text).size(theme::font::SMALL).color(color));
        }
    }

    /// Why Save would refuse the open corridor as it stands, if it would.
    /// The project is read again only when the edits changed.
    fn corridor_problem(&mut self) -> Option<String> {
        let (project, open) = (self.corridor.project.as_ref()?, self.corridor.open.as_mut()?);
        if let Some(at) = unset_line_slot(&open.edit.regions) {
            return Some(format!("No line chosen for {at}: pick one, then Save."));
        }
        if let Some((judged, answer)) = &open.problem {
            if *judged == open.edit {
                return answer.clone();
            }
        }
        let answer = history::corridor_parameters_problem(project, &open.stored.name, &open.edit);
        open.problem = Some((open.edit.clone(), answer.clone()));
        answer
    }

    /// The centre: the corridor's own parameters, the regions table, and
    /// for the picked region the section, its target cards and overrides.
    pub(super) fn corridor_canvas(&mut self, ui: &mut egui::Ui) {
        egui::Frame::NONE.inner_margin(egui::Margin::symmetric(16, 0)).show(ui, |ui| {
            if self.corridor.open.is_none() {
                ui.add_space(theme::space::LG);
                ui.label(RichText::new("Pick a corridor on the right to see and edit its parameters: its baseline, its regions, their assemblies, targets and overrides.").color(theme::TEXT_DIM));
                return;
            }
            // A box that went away while it was typed in (its region was
            // deleted, say) never reports that it was left.
            if ui.ctx().memory(|m| m.focused()).is_none() {
                self.corridor.typing.clear();
            }
            // Fields and buttons get an outline, so a box reads as a box.
            ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::new(1.0, theme::DIVIDER);
            egui::ScrollArea::vertical().id_salt("composer-corridor-page").auto_shrink([false, false]).show(ui, |ui| {
                // Room for the scroll bar.
                ui.set_width((ui.available_width() - 12.0).max(200.0));
                self.corridor_header(ui);
                self.corridor_regions_table(ui);
                self.corridor_preview(ui);
                self.corridor_region_detail(ui);
                ui.add_space(theme::space::LG);
            });
            // An edit lands after the preview was drawn this frame: draw
            // once more so the section shows it at once.
            let moved = match (&self.corridor.open, &self.corridor.preview.made_from) {
                (Some(open), Some((_, _, made))) => open.data().is_ok_and(|now| *made != now),
                _ => false,
            };
            if moved {
                ui.ctx().request_repaint();
            }
        });
    }

    /// The corridor's name and its own parameters: baseline, profile,
    /// daylight surface and default frequency, from the project's lists.
    fn corridor_header(&mut self, ui: &mut egui::Ui) {
        let Some(open) = &self.corridor.open else { return };
        let name = open.name().to_owned();
        let (alignment, profile, surface, frequency) = (open.edit.alignment.clone(), open.edit.profile.clone(), open.edit.surface.clone(), open.edit.frequency);
        let alignment_error = open.alignment.as_ref().err().cloned();
        let lines = self.corridor.lines.clone();
        let mut new_alignment: Option<String> = None;
        let mut new_profile: Option<String> = None;
        let mut new_surface: Option<Option<String>> = None;
        let mut new_frequency: Option<String> = None;
        let typing = &mut self.corridor.typing;
        panel(ui, "Corridor", &name, "", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.label("Baseline");
            let combo = egui::ComboBox::from_id_salt("corridor-baseline").selected_text(&alignment).width(150.0).show_ui(ui, |ui| {
                for a in &lines.alignments {
                    if ui.selectable_label(*a == alignment, a).named(&format!("Baseline: {a}")).clicked() {
                        new_alignment = Some(a.clone());
                    }
                }
            });
            control::seen_value(combo.response.on_hover_text("The alignment the corridor runs along"), "Baseline", Kind::Button, || alignment.clone());
            ui.add_space(theme::space::LG);
            ui.label("Profile");
            let shown = if profile.is_empty() { "(choose a profile)".to_owned() } else { profile.clone() };
            let combo = egui::ComboBox::from_id_salt("corridor-profile").selected_text(&shown).width(130.0).show_ui(ui, |ui| {
                for (_, p) in lines.profiles.iter().filter(|(a, _)| *a == alignment) {
                    if ui.selectable_label(p.eq_ignore_ascii_case(&profile), p).named(&format!("Profile: {p}")).clicked() {
                        new_profile = Some(p.clone());
                    }
                }
            });
            control::seen_value(combo.response.on_hover_text("The baseline's design profile"), "Profile", Kind::Button, || shown.clone());
            ui.add_space(theme::space::LG);
            ui.label("Daylight surface");
            let shown = surface.clone().unwrap_or_else(|| "(none)".to_owned());
            let combo = egui::ComboBox::from_id_salt("corridor-surface").selected_text(&shown).width(130.0).show_ui(ui, |ui| {
                if ui.selectable_label(surface.is_none(), "(none)").named("Daylight surface: (none)").clicked() {
                    new_surface = Some(None);
                }
                for s in &lines.surfaces {
                    if ui.selectable_label(surface.as_deref() == Some(s.as_str()), s).named(&format!("Daylight surface: {s}")).clicked() {
                        new_surface = Some(Some(s.clone()));
                    }
                }
            });
            control::seen_value(combo.response.on_hover_text("The surface the daylight and other surface rules of the assemblies reach for"), "Daylight surface", Kind::Button, || shown.clone());
            ui.add_space(theme::space::LG);
            ui.label("Frequency").on_hover_text("The distance between sections, 0.5 m or more; a region may have its own");
            new_frequency = commit_box(ui, typing, "Corridor frequency", &num(frequency), "", 64.0);
            ui.label(RichText::new("m").color(theme::TEXT_DIM));
        });
        if let Some(e) = alignment_error {
            ui.label(RichText::new(e).size(theme::font::SMALL).color(theme::DANGER));
        }
        });
        if let Some(a) = new_alignment {
            self.corridor_set_alignment(&a);
        }
        let Some(open) = self.corridor.open.as_mut() else { return };
        if let Some(p) = new_profile {
            open.edit.profile = p;
        }
        if let Some(s) = new_surface {
            open.edit.surface = s;
        }
        if let Some(text) = new_frequency {
            match typed_frequency(&text, "") {
                Ok(f) => open.edit.frequency = f,
                Err(why) => self.status = Some(Status::error(why)),
            }
        }
    }

    /// The regions table and the buttons over it.
    fn corridor_regions_table(&mut self, ui: &mut egui::Ui) {
        let Some(open) = &self.corridor.open else { return };
        let regions = open.edit.regions.clone();
        let rows = table_rows(&regions, open.alignment.as_ref().ok());
        let selected = self.corridor.picked();
        let preview_at = region_edit::preview_station(&regions, selected, self.corridor.preview.station);
        let plan = match &open.alignment {
            Ok(a) => region_edit::add_plan(&regions, a, selected, Some(preview_at)).map_err(String::from),
            Err(e) => Err(format!("{e}. Choose a baseline alignment first.")),
        };
        let add_tip = add_plan_text(&plan, &regions);
        let default_frequency = open.edit.frequency;
        let assemblies = self.corridor.assemblies.clone();
        let summaries: Vec<(String, String)> = regions
            .iter()
            .map(|r| {
                let info = self.corridor.info(&r.assembly);
                targets_summary(r, &info)
            })
            .collect();
        let mut act: Option<Act> = None;
        let colors = region_colors(&regions);
        let header = ["#", "Start", "End", "Assembly", "Frequency (m)", "Targets"];
        // What a script reads: the cells, then each region's colour by name.
        control::table("Regions", &["#", "Start", "End", "Assembly", "Frequency (m)", "Targets", "Colour"], || {
            rows.iter()
                .map(|row| match row {
                    Row::Gap(s, e) => vec![String::new(), sta(*s), sta(*e), "(not covered)".to_owned(), String::new(), String::new(), String::new()],
                    Row::Region(k) => {
                        let r = &regions[*k];
                        vec![(k + 1).to_string(), sta(r.start), sta(r.end), r.assembly.clone(), r.frequency.map(num).unwrap_or_default(), summaries[*k].0.clone(), colors[*k].1.to_owned()]
                    }
                })
                .collect()
        });
        let gap_count = rows.iter().filter(|r| matches!(r, Row::Gap(..))).count();
        let station_w = station_width(ui, regions.iter().flat_map(|r| [r.start, r.end]));
        let split_text = &mut self.corridor.split_text;
        let typing = &mut self.corridor.typing;
        panel(ui, &format!("Regions ({})", regions.len()), "", "Click a row to select it. Type stations to move boundaries; neighbours follow. A row's colour is the region's in the drawing.", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                if ui.button("Add region").named("Add region").on_hover_text(&add_tip).clicked() {
                    act = Some(Act::Add);
                }
                ui.add_space(theme::space::SM);
                ui.separator();
                ui.add_space(theme::space::SM);
                ui.label("Split at station");
                let shown = sta(preview_at);
                let id = ui.make_persistent_id("corridor-split-station");
                let focused = ui.memory(|m| m.has_focus(id));
                // Left alone, the box follows the section preview's station.
                let mut text = if split_text.is_empty() && !focused { shown.clone() } else { split_text.clone() };
                let r = ui
                    .add(egui::TextEdit::singleline(&mut text).id(id).desired_width(station_w).min_size(egui::vec2(station_w + 8.0, 0.0)).hint_text("station"))
                    .on_hover_text("The station to split at. It follows the section preview's station until you type another.");
                let entered = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if r.gained_focus() && split_text.is_empty() {
                    *split_text = shown.clone();
                } else if r.lost_focus() && text.trim() == shown {
                    split_text.clear();
                } else if r.changed() {
                    *split_text = text.clone();
                }
                let typed = text.clone();
                control::seen_value(r, "Split station", Kind::Field, || typed.clone());
                if ui.button("Split").named("Split region").on_hover_text("Cut the region holding that station in two; both parts keep its assembly, frequency, targets and overrides").clicked() || entered {
                    act = Some(Act::Split(typed));
                }
                ui.add_space(theme::space::SM);
                ui.separator();
                ui.add_space(theme::space::SM);
                if ui
                    .add_enabled(selected + 1 < regions.len(), egui::Button::new("Merge with next"))
                    .named("Merge with next")
                    .on_hover_text("Join the selected region and the one after it into one, with the selected region's assembly, frequency and overrides")
                    .on_disabled_hover_text("The selected region is the last one")
                    .clicked()
                {
                    act = Some(Act::Merge);
                }
                let delete_tip = if selected > 0 {
                    format!("Remove the selected region {}. Its stretch goes to region {} before it, which keeps its own assembly and targets; no gap is left.", selected + 1, selected)
                } else {
                    "Remove the selected region 1. Its stretch goes to the region after it, which keeps its own assembly and targets; no gap is left.".to_owned()
                };
                if ui
                    .add_enabled(regions.len() > 1, egui::Button::new("Delete region"))
                    .named("Delete region")
                    .on_hover_text(delete_tip)
                    .on_disabled_hover_text("This is the only region: a corridor needs at least one")
                    .clicked()
                {
                    act = Some(Act::Delete);
                }
            });
            ui.add_space(theme::space::MD);
            egui::ScrollArea::vertical().id_salt("composer-corridor-regions").max_height(230.0).auto_shrink([false, true]).show(ui, |ui| {
                egui::Grid::new("composer-corridor-regions-grid").num_columns(header.len()).spacing([theme::space::LG, theme::space::SM]).show(ui, |ui| {
                    for h in header {
                        column_heading(ui, h);
                    }
                    ui.end_row();
                    let mut gap_n = 0;
                    for row in &rows {
                        match *row {
                            Row::Gap(s, e) => {
                                gap_n += 1;
                                let warn = |t: String| RichText::new(t).color(theme::WARNING);
                                ui.label(warn("\u{2014}".to_owned()));
                                ui.label(warn(sta(s)));
                                ui.label(warn(sta(e)));
                                ui.label(warn("Not covered: no corridor here".to_owned())).on_hover_text("No region covers this stretch of the alignment, so no corridor is built on it.");
                                let name = if gap_count > 1 { format!("Add region here ({gap_n})") } else { "Add region here".to_owned() };
                                if ui
                                    .button("Add region here")
                                    .named(&name)
                                    .on_hover_text(format!("Adds a region from {} to {}, like the region before it (same assembly, frequency and targets)", sta(s), sta(e)))
                                    .clicked()
                                {
                                    act = Some(Act::Fill(s));
                                }
                                ui.label("");
                            }
                            Row::Region(k) => {
                                let (r, n) = (&regions[k], k + 1);
                                // The selected row's band, painted under its cells once its size is known.
                                let band = ui.painter().add(egui::Shape::Noop);
                                // The region's colour, as drawn: a chip, then its number.
                                let (color, color_name) = colors[k];
                                let (chip, first) = ui
                                    .horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = theme::space::SM;
                                        let (chip, _) = ui.allocate_exact_size(egui::vec2(6.0, ui.spacing().interact_size.y), egui::Sense::hover());
                                        ui.painter().rect_filled(chip, 2.0, color);
                                        let first = ui
                                            .add(egui::Button::selectable(selected == k, RichText::new(format!("  {n}  ")).color(color).strong()))
                                            .named(&format!("Region {n}"))
                                            .on_hover_text(format!("Select this region: its section, targets and overrides are shown below. Its lines and label in the drawing are {color_name}, the colour of assembly '{}'.", r.assembly));
                                        (chip, first)
                                    })
                                    .inner;
                                if first.clicked() {
                                    act = Some(Act::Pick(k));
                                }
                                if let Some(t) = commit_box(ui, typing, &format!("Region {n} start"), &sta(r.start), "", station_w) {
                                    act = Some(Act::Start(k, t));
                                }
                                if let Some(t) = commit_box(ui, typing, &format!("Region {n} end"), &sta(r.end), "", station_w) {
                                    act = Some(Act::End(k, t));
                                }
                                let mut picked: Option<String> = None;
                                let combo = egui::ComboBox::from_id_salt(("corridor-region-assembly", k)).selected_text(&r.assembly).width(190.0).show_ui(ui, |ui| {
                                    for a in &assemblies {
                                        if ui.selectable_label(a.eq_ignore_ascii_case(&r.assembly), a).named(&format!("Region {n} assembly: {a}")).clicked() {
                                            picked = Some(a.clone());
                                        }
                                    }
                                });
                                control::seen_value(combo.response.on_hover_text(ASSEMBLY_CHANGE_NOTE), &format!("Region {n} assembly"), Kind::Button, || r.assembly.clone());
                                if let Some(a) = picked.filter(|a| *a != r.assembly) {
                                    act = Some(Act::Assembly(k, a));
                                }
                                let own = r.frequency.map(num).unwrap_or_default();
                                if let Some(t) = commit_box(ui, typing, &format!("Region {n} frequency"), &own, &num(default_frequency), 84.0) {
                                    act = Some(Act::Frequency(k, t));
                                }
                                let last = ui.label(RichText::new(&summaries[k].0).size(theme::font::SMALL).color(theme::TEXT_DIM)).on_hover_text(&summaries[k].1);
                                let row_rect = egui::Rect::from_x_y_ranges(chip.left()..=last.rect.right().max(chip.left()), first.rect.y_range()).expand(3.0);
                                if selected == k {
                                    // The selected row's band is its own colour, faint.
                                    ui.painter().set(band, egui::Shape::rect_filled(row_rect, 4.0, color.gamma_multiply(0.18)));
                                } else if act.is_none() && ui.rect_contains_pointer(row_rect) && ui.input(|i| i.pointer.primary_clicked()) {
                                    // A click anywhere on the row selects it.
                                    act = Some(Act::Pick(k));
                                }
                            }
                        }
                        ui.end_row();
                    }
                });
            });
        });
        let station = |text: &str| crate::station_check::parse_station(text).ok_or_else(|| format!("'{}' is not a station: type one such as 1+250.5 or 1250.5.", text.trim()));
        let done = match act {
            None => Ok(()),
            Some(Act::Pick(k)) => {
                self.corridor_pick_region(k);
                Ok(())
            }
            Some(Act::Add) => {
                self.corridor_add_region();
                Ok(())
            }
            Some(Act::Fill(start)) => {
                self.corridor_fill_gap(start);
                Ok(())
            }
            Some(Act::Split(text)) => station(&text).map(|s| {
                if self.corridor_split(s) {
                    self.corridor.split_text.clear();
                }
            }),
            Some(Act::Merge) => {
                self.corridor_merge_next(selected);
                Ok(())
            }
            Some(Act::Delete) => {
                self.corridor_delete_region(selected);
                Ok(())
            }
            Some(Act::Start(k, text)) => station(&text).map(|s| {
                self.corridor_move_start(k, s);
            }),
            Some(Act::End(k, text)) => station(&text).map(|e| {
                self.corridor_move_end(k, e);
            }),
            Some(Act::Assembly(k, name)) => {
                self.corridor_set_assembly(k, &name);
                Ok(())
            }
            Some(Act::Frequency(k, text)) => {
                if text.trim().is_empty() {
                    self.corridor_set_frequency(k, None);
                    Ok(())
                } else {
                    typed_frequency(&text, ", or leave it blank for the corridor's").map(|f| {
                        self.corridor_set_frequency(k, Some(f));
                    })
                }
            }
        };
        if let Err(why) = done {
            self.status = Some(Status::error(why));
        }
    }

    /// The section at the station asked for, with the edits as they stand.
    /// The station is kept inside the picked region.
    fn corridor_preview(&mut self, ui: &mut egui::Ui) {
        let swap_choices = if self.corridor.swap.is_some() { self.corridor_swap_choices() } else { Vec::new() };
        let (Some(project), Some(open)) = (&self.corridor.project, &self.corridor.open) else { return };
        let region = self.corridor.picked();
        let (lo, hi) = open.bounds(region);
        let regions = &open.edit.regions;
        let step = regions.get(region).and_then(|r| r.frequency).unwrap_or(open.edit.frequency).max(0.001);
        let assembly = regions.get(region).map_or("", |r| r.assembly.as_str());
        let data = open.data();
        let unset = unset_line_slot(regions);
        let pv = &mut self.corridor.preview;
        // A corridor just opened shows the road: the first station of the
        // region where its profile has a grade, not a blank before it.
        let first = pv.first_for(project, open, region);
        let wanted = pv.station.or(first.map(|f| f.0));
        let mut station = region_edit::preview_station(regions, region, wanted);
        let (was, mut held) = (station, false);
        let profile_name = open.edit.profile.clone();
        let tag = format!("{} to {}  \u{00b7}  assembly '{assembly}'", sta(lo), sta(hi));
        let mut edit_assembly = false;
        // F4.7: the Swap a piece row, kept only for the region and
        // assembly it was opened for.
        let mut swap = self.corridor.swap.clone().filter(|s| s.region == region && s.assembly.eq_ignore_ascii_case(assembly));
        let (mut swap_begin, mut swap_do, mut swap_cancel) = (false, false, false);
        // The Section Viewer on this corridor's alignment, at the station
        // shown here: the whole cross section with the surfaces.
        let mut section_viewer = false;
        let viewer_target = (project.dir.clone(), open.stored.alignment.clone());
        panel(ui, &format!("Selected region {}", region + 1), &tag, "", |ui| {
            ui.horizontal(|ui| {
                if ui
                    .button("Edit this assembly")
                    .named("Edit this assembly")
                    .on_hover_text("Open this region's assembly on the Assembly tab (from the library; Update brings the edits into the project)")
                    .clicked()
                {
                    edit_assembly = true;
                }
                if ui
                    .button("Section Viewer")
                    .named("Section Viewer")
                    .on_hover_text("Open the Section Viewer at this station: the saved corridor with the surfaces, at any station along the alignment (OCS: Analyze \u{203a} Cross Sections \u{203a} Edit)")
                    .clicked()
                {
                    section_viewer = true;
                }
                if ui
                    .add_enabled(swap.is_none(), egui::Button::new("Swap a piece for this region\u{2026}"))
                    .named("Swap a piece for this region")
                    .on_hover_text("Make a new assembly from this region's with one piece swapped, and give it to this region only. The other regions keep theirs.")
                    .clicked()
                {
                    swap_begin = true;
                }
            });
            if let Some(s) = swap.as_mut() {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Swap");
                    let shown = s.piece_label(s.piece);
                    let combo = egui::ComboBox::from_id_salt("corridor-swap-piece").selected_text(shown.clone()).width(150.0).show_ui(ui, |ui| {
                        for i in 0..s.pieces.len() {
                            let label = s.piece_label(i);
                            if ui.selectable_label(s.piece == i, &label).named(&format!("Swap piece: {label}")).clicked() {
                                s.piece = i;
                            }
                        }
                    });
                    control::seen_value(combo.response, "Swap piece", Kind::Button, || shown);
                    ui.label("for");
                    let current = s.pieces.get(s.piece).cloned().unwrap_or_default();
                    if s.with.eq_ignore_ascii_case(&current) {
                        s.with.clear();
                    }
                    let shown = if s.with.is_empty() { "(choose a subassembly)".to_owned() } else { s.with.clone() };
                    let combo = egui::ComboBox::from_id_salt("corridor-swap-with").selected_text(shown.clone()).width(170.0).show_ui(ui, |ui| {
                        for n in swap_choices.iter().filter(|n| !n.eq_ignore_ascii_case(&current)) {
                            ui.selectable_value(&mut s.with, n.clone(), n).named(&format!("Swap for: {n}"));
                        }
                    });
                    control::seen_value(combo.response, "Swap for", Kind::Button, || shown);
                    let go = ui
                        .add_enabled(!s.with.is_empty(), ui_kit::primary_button("Swap"))
                        .named("Swap piece: Swap")
                        .on_disabled_hover_text("Choose the subassembly to put in");
                    swap_do = go.clicked();
                    swap_cancel = ui.button("Cancel").named("Swap piece: Cancel").clicked();
                });
                let note = if s.with.is_empty() {
                    format!("Makes a new assembly for region {} only; '{}' and the other regions stay as they are.", region + 1, s.assembly)
                } else {
                    format!("Makes assembly '{}' for region {} only; '{}' and the other regions stay as they are.", s.new_name(), region + 1, s.assembly)
                };
                ui.label(RichText::new(note).size(theme::font::SMALL).color(theme::TEXT_DIM));
            }
            ui.horizontal(|ui| {
                ui.label("Section at station");
                if ui.button("\u{25c0}").named("\u{25c0}").on_hover_text("One interval back").clicked() {
                    (station, held) = step_back(station, step, first);
                }
                // Shown and typed as every station of this tab (`0+030.32`;
                // hunt 5: this one box read `30.32`); a plain number is read too.
                let r = ui.add(
                    egui::DragValue::new(&mut station)
                        .speed(step * 0.1)
                        .range(lo.min(hi)..=hi.max(lo))
                        .custom_formatter(|v, _| sta(v))
                        .custom_parser(|text| crate::station_check::parse_station(text)),
                );
                control::seen_value(r, "Section station", Kind::Field, || sta(station));
                if ui.button("\u{25b6}").named("\u{25b6}").on_hover_text("One interval on").clicked() {
                    station += step;
                }
                if ui.button("Fit").named("Fit").on_hover_text("Fit the section in the view").clicked() {
                    pv.touched = false;
                }
                if hi > lo {
                    ui.label(RichText::new(sta(lo)).size(theme::font::TINY).color(theme::TEXT_DIM));
                    ui.spacing_mut().slider_width = (ui.available_width() - 110.0).clamp(100.0, 460.0);
                    let mut slid = station.clamp(lo, hi);
                    if ui.add(egui::Slider::new(&mut slid, lo..=hi).show_value(false)).on_hover_text("Slide along the selected region").changed() {
                        station = slid;
                    }
                    ui.label(RichText::new(sta(hi)).size(theme::font::TINY).color(theme::TEXT_DIM));
                }
            });
            station = region_edit::preview_station(regions, region, Some(station));
            pv.station = Some(station);
            if held {
                pv.note = Some(format!("First section of this region: the profile '{profile_name}' starts here. Slide or type a station to go before it."));
            } else if station != was {
                pv.note = None;
            }
            if let Some(note) = &pv.note {
                ui.label(RichText::new(note).size(theme::font::SMALL).color(theme::WARNING));
            }
            let stale = match &data {
                Ok(data) => pv.update(project, data, unset, station, (lo, hi)),
                Err(why) => {
                    pv.placed = Some(Err(why.clone()));
                    pv.made_from = None;
                    false
                }
            };
            ui.add_space(theme::space::XS);
            let (response, painter) = ui.allocate_painter(egui::vec2(ui.available_width(), 190.0), egui::Sense::click_and_drag());
            let rect = response.rect;
            control::seen(response.clone(), "Section canvas", Kind::Canvas);
            painter.rect_filled(rect, 4.0, theme::CANVAS);
            let painter = painter.with_clip_rect(rect);
            match &pv.placed {
                Some(Ok(placed)) => {
                    let bounds = section_bounds(placed);
                    if pv.camera.is_none() || (!pv.touched && (stale || rect.size() != pv.fit_size)) {
                        pv.camera = Some(Camera::fit_capped(bounds, rect, FIT_MARGIN));
                        pv.fit_size = rect.size();
                    }
                    let Some(mut camera) = pv.camera else { return };
                    if response.dragged_by(egui::PointerButton::Middle) || response.dragged_by(egui::PointerButton::Primary) {
                        camera.pan(response.drag_delta());
                        pv.touched = true;
                    }
                    // The wheel is the page's unless Ctrl is held or the
                    // preview was clicked (and the pointer is still in it).
                    let over = response.hovered() || response.dragged();
                    pv.wheel_armed = preview_wheel_armed(pv.wheel_armed, over, response.clicked() || response.drag_started());
                    let (scroll, zoom) = ui.input(|input| (input.smooth_scroll_delta().y, input.zoom_delta()));
                    if let (Some(factor), Some(pointer)) = (preview_wheel_zoom(over, pv.wheel_armed, scroll, zoom), response.hover_pos()) {
                        camera.zoom_at(pointer, factor, rect);
                        pv.touched = true;
                    }
                    if over && pv.wheel_armed {
                        // The wheel zooms the section now; the page does not scroll with it.
                        ui.input_mut(|input| input.smooth_scroll_delta = egui::Vec2::ZERO);
                    }
                    pv.camera = Some(camera);
                    paint_section(&painter, camera, rect, placed);
                    if !pv.wheel_armed {
                        painter.text(
                            rect.right_bottom() - egui::vec2(8.0, 6.0),
                            egui::Align2::RIGHT_BOTTOM,
                            "Click, or hold Ctrl, to zoom with the wheel",
                            egui::FontId::proportional(theme::font::TINY),
                            theme::TEXT_DIM,
                        );
                    }
                }
                Some(Err(why)) => {
                    let galley = painter.layout(why.clone(), egui::FontId::proportional(theme::font::LABEL), theme::WARNING, rect.width() - 32.0);
                    painter.galley(rect.center() - galley.size() / 2.0, galley, theme::WARNING);
                }
                None => {}
            }
        });
        self.corridor.swap = if swap_cancel { None } else { swap.clone() };
        if swap_begin {
            self.corridor_swap_begin();
        }
        if let (true, Some(s)) = (swap_do, swap) {
            self.corridor_swap_piece(s.region, s.piece, &s.with);
        }
        if edit_assembly {
            self.corridor_edit_region_assembly();
        }
        if section_viewer {
            let (dir, alignment) = viewer_target;
            self.status = Some(match crate::open_window::open_section_viewer(&dir, &alignment, self.corridor.preview.station) {
                Ok(done) => Status::info(done),
                Err(why) => Status::error(why),
            });
        }
    }

    /// The picked region's targets (one row per slot of its assembly and
    /// station range) and its parameter overrides, a panel each.
    fn corridor_region_detail(&mut self, ui: &mut egui::Ui) {
        let Some(open) = &self.corridor.open else { return };
        let region = self.corridor.picked();
        let Some(r) = open.edit.regions.get(region).cloned() else { return };
        let bounds = open.bounds(region);
        let lines = self.corridor.lines.clone();
        let info = self.corridor.info(&r.assembly);
        let keys = slot_keys(&info);
        let mut status: Option<Status> = None;
        let tag = format!("region {}  \u{00b7}  assembly '{}'", region + 1, r.assembly);
        panel(ui, "Targets", &tag, "Each slot follows a line over a station range. Outside every range its points stay as designed.", |ui| {
            if let Some(note) = &info.note {
                ui.label(RichText::new(note).color(theme::WARNING));
            }
            if keys.is_empty() && info.note.is_none() {
                ui.label(RichText::new("This assembly has no target slots.").size(theme::font::SMALL).color(theme::TEXT_DIM));
            }
            self.corridor_targets(ui, region, &info, &keys, &lines, bounds, &mut status);
            self.orphan_card(ui, region, &keys);
        });
        panel(
            ui,
            "Parameter overrides",
            &tag,
            "The region's own values for its assembly's Subassembly Parameters (a lane width, a slope). Blank is the assembly's value. A value holds over the whole region: split it for another value along it.",
            |ui| self.corridor_overrides(ui, region, &r, &mut status),
        );
        if status.is_some() {
            self.status = status;
        }
    }

    /// The picked region's own values for the Subassembly Parameters of its
    /// assembly: a box per parameter, blank for the assembly's value.
    fn corridor_overrides(&mut self, ui: &mut egui::Ui, k: usize, region: &Region, status: &mut Option<Status>) {
        let params = match self.corridor.params(&region.assembly) {
            Ok(p) => p,
            Err(e) => {
                ui.label(RichText::new(format!("The assembly's parameters cannot be read: {e}")).size(theme::font::SMALL).color(theme::WARNING));
                return;
            }
        };
        if params.is_empty() {
            ui.label(RichText::new("This assembly's subassemblies have no Subassembly Parameters to override.").size(theme::font::SMALL).color(theme::TEXT_DIM));
            return;
        }
        let header = ["Piece", "Subassembly", "Parameter", "Assembly value", "Override", ""];
        control::table("Overrides", &header, || {
            params
                .iter()
                .map(|p| {
                    let o = region_edit::override_of(region, p.piece, &p.name).map_or(String::new(), |v| p.definition.shown(&v));
                    vec![p.piece.to_string(), p.subassembly.clone(), p.name.clone(), p.shown(), o, String::new()]
                })
                .collect()
        });
        let mut change: Option<(usize, String, Option<ParameterValue>)> = None;
        let typing = &mut self.corridor.typing;
        ui.add_space(theme::space::XS);
        egui::Grid::new("composer-corridor-overrides").striped(true).num_columns(header.len()).spacing([theme::space::LG, theme::space::SM]).show(ui, |ui| {
            for h in header {
                column_heading(ui, h);
            }
            ui.end_row();
            for p in &params {
                ui.label(format!("{}{}", p.piece, if p.mirrored { " (and mirror)" } else { "" }));
                ui.label(&p.subassembly);
                ui.label(&p.name);
                ui.label(RichText::new(p.shown()).monospace());
                let now = region_edit::override_of(region, p.piece, &p.name);
                let label = format!("Override {} {}", p.piece, p.name);
                if param_types::has_widget(p.definition.kind) {
                    // A tick or a dropdown: picking the assembly's own value
                    // still overrides it; Reset goes back to following it.
                    let current = now.clone().unwrap_or_else(|| p.written.clone());
                    let id = egui::Id::new(("composer-corridor-override", p.piece, p.name.as_str()));
                    if let Some(v) = param_types::value_widget(ui, id, &label, &p.definition, &current) {
                        change = Some((p.piece, p.name.clone(), Some(v)));
                    }
                } else {
                    let shown = now.as_ref().map_or(String::new(), |v| p.definition.shown(v));
                    if let Some(text) = commit_box(ui, typing, &label, &shown, "-", 90.0) {
                        if text.trim().is_empty() {
                            change = Some((p.piece, p.name.clone(), None));
                        } else {
                            match p.definition.read_override(&text) {
                                Ok(v) => change = Some((p.piece, p.name.clone(), Some(v))),
                                Err(e) => *status = Some(Status::error(e)),
                            }
                        }
                    }
                }
                if ui.add_enabled(now.is_some(), egui::Button::new("Reset")).named(&format!("Reset {} {}", p.piece, p.name)).on_hover_text("Back to the assembly's value").clicked() {
                    change = Some((p.piece, p.name.clone(), None));
                }
                ui.end_row();
            }
        });
        if let Some((piece, name, value)) = change {
            self.corridor_set_override(k, piece, &name, value);
        }
    }

    /// Set (`Some`) or clear (`None`) region `k`'s override of parameter
    /// `name` of piece `piece`.
    fn corridor_set_override(&mut self, k: usize, piece: usize, name: &str, value: Option<ParameterValue>) {
        if let Some(r) = self.corridor.open.as_mut().and_then(|o| o.edit.regions.get_mut(k)) {
            region_edit::set_override(r, piece, name, value);
        }
        self.corridor.typing.remove(&format!("Override {piece} {name}"));
    }

    /// The targets table: a row per slot of the region's assembly (a mirrored
    /// piece has a row for each side) and, for a slot with several station
    /// ranges, a row per further range.
    #[allow(clippy::too_many_arguments)]
    fn corridor_targets(&mut self, ui: &mut egui::Ui, region: usize, info: &SlotRegion, keys: &[SlotKey], lines: &ProjectLines, bounds: (f64, f64), status: &mut Option<Status>) {
        if keys.is_empty() {
            return;
        }
        let Some(map) = self.corridor.map_mut(region) else { return };
        let header = ["Slot", "Piece", "Side", "Kind", "From station", "To station", "Follows", "", ""];
        let mut delete: Option<usize> = None;
        let mut add: Option<SlotKey> = None;
        egui::Grid::new(("composer-corridor-targets", region)).striped(true).num_columns(header.len()).spacing([theme::space::LG, theme::space::SM]).show(ui, |ui| {
            for h in header {
                column_heading(ui, h);
            }
            ui.end_row();
            for key in keys {
                let piece = info.pieces.get(key.piece.wrapping_sub(1)).map_or("", String::as_str);
                let side = match (slot_side(info, key), key.mirrored) {
                    (Side::Left, false) => "Left",
                    (Side::Right, false) => "Right",
                    (Side::Left, true) => "Left (mirror)",
                    (Side::Right, true) => "Right (mirror)",
                };
                let mine: Vec<usize> = map.ranges.iter().enumerate().filter(|(_, x)| x.piece == key.piece && x.slot == key.slot && x.mirrored == key.mirrored).map(|(i, _)| i).collect();
                for n in 0..mine.len().max(1) {
                    if n == 0 {
                        ui.label(RichText::new(&key.slot).strong());
                        let short: String = if piece.chars().count() > 24 { piece.chars().take(23).chain(['\u{2026}']).collect() } else { piece.to_owned() };
                        ui.label(format!("{}  {short}", key.piece)).on_hover_text(format!("Piece {} of the assembly: {piece}", key.piece));
                        ui.label(side);
                        ui.label(kind_short(key.kind)).on_hover_text(kind_label(key.kind));
                    } else {
                        for _ in 0..4 {
                            ui.label("");
                        }
                    }
                    match mine.get(n) {
                        Some(&i) => {
                            let range = &mut map.ranges[i];
                            let r = ui.add(egui::DragValue::new(&mut range.start).speed(1.0).fixed_decimals(2).custom_formatter(|v, _| sta(v)).custom_parser(crate::station_check::parse_station));
                            control::seen_value(r, &format!("Range {} start", i + 1), Kind::Field, || range.start.to_string());
                            let r = ui.add(egui::DragValue::new(&mut range.end).speed(1.0).fixed_decimals(2).custom_formatter(|v, _| sta(v)).custom_parser(crate::station_check::parse_station));
                            control::seen_value(r, &format!("Range {} end", i + 1), Kind::Field, || range.end.to_string());
                            line_combo(ui, &mut range.line, lines, &format!("Range {} line", i + 1), (region, i));
                            if ui.button("Remove").named(&format!("Delete range {}", i + 1)).on_hover_text("Remove this station range; the slot's points stay as designed there").clicked() {
                                delete = Some(i);
                            }
                        }
                        None => {
                            ui.label(RichText::new("as designed").color(theme::TEXT_DIM)).on_hover_text("No range yet: the slot's points stay where the assembly puts them");
                            for _ in 0..3 {
                                ui.label("");
                            }
                        }
                    }
                    if n == 0 {
                        if ui.button("Add range").named("Add range").on_hover_text(format!("A new station range for '{}', after its last one; then pick the line it follows", key.slot)).clicked() {
                            add = Some(key.clone());
                        }
                    } else {
                        ui.label("");
                    }
                    ui.end_row();
                }
            }
        });
        if let Some(i) = delete {
            map.ranges.remove(i);
        }
        if let Some(key) = add {
            if let Err(e) = add_range(map, &key, lines, bounds) {
                *status = Some(Status::error(e));
            }
        }
    }
}

/// Whether no slot of `keys` is the one `r` names.
fn is_orphan(r: &SlotRange, keys: &[SlotKey]) -> bool {
    !keys.iter().any(|k| k.piece == r.piece && k.slot == r.slot && k.mirrored == r.mirrored)
}

impl ComposerApp {
    /// Ranges whose slot the assembly no longer uses: the engine refuses
    /// them on Save, so they get a card of their own to be deleted from.
    fn orphan_card(&mut self, ui: &mut egui::Ui, region: usize, keys: &[SlotKey]) {
        let Some(map) = self.corridor.map_mut(region) else { return };
        let orphan = |r: &SlotRange| is_orphan(r, keys);
        if !map.ranges.iter().any(orphan) {
            return;
        }
        ui.add_space(theme::space::MD);
        let mut delete: Option<usize> = None;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("No longer used by the assembly").strong().color(theme::WARNING));
            ui.label(
                RichText::new("These ranges name a slot the assembly does not have. Save refuses them: delete them.")
                    .size(theme::font::TINY)
                    .color(theme::TEXT_DIM),
            );
            for (i, range) in map.ranges.iter().enumerate() {
                if !orphan(range) {
                    continue;
                }
                ui.push_id(("orphan", region, i), |ui| {
                    ui.horizontal(|ui| {
                        let mirrored = if range.mirrored { ", mirrored copy" } else { "" };
                        ui.label(format!(
                            "{} (piece {}{mirrored}): {:.2} to {:.2}",
                            range.slot, range.piece, range.start, range.end
                        ));
                        if ui.button("Delete").named(&format!("Delete unused range {}", i + 1)).on_hover_text("Remove this range").clicked() {
                            delete = Some(i);
                        }
                    });
                });
            }
        });
        if let Some(i) = delete {
            map.ranges.remove(i);
        }
    }
}

/// Add a range to `key`'s slot, after its last one (or from the region's
/// start). It starts with no line chosen: Save refuses it until one is
/// picked, so a Save can't silently follow the project's first line.
fn add_range(map: &mut SlotMap, key: &SlotKey, lines: &ProjectLines, bounds: (f64, f64)) -> Result<(), String> {
    require_lines(lines, key.kind)?;
    let last = map
        .ranges
        .iter()
        .filter(|x| x.piece == key.piece && x.slot == key.slot && x.mirrored == key.mirrored)
        .map(|x| x.end)
        .fold(f64::MIN, f64::max);
    let start = if last > bounds.0 && last < bounds.1 { last } else { bounds.0 };
    map.ranges.push(SlotRange {
        piece: key.piece,
        slot: key.slot.clone(),
        mirrored: key.mirrored,
        start,
        end: bounds.1,
        line: unset_line(key.kind),
    });
    Ok(())
}

/// The combo box that picks the line a range follows; the choices are the
/// project's own, of the range's kind. A range just added has no line, and
/// reads "(choose a line)" until one is picked.
fn line_combo(ui: &mut egui::Ui, line: &mut SlotLine, lines: &ProjectLines, name: &str, salt: (usize, usize)) {
    let text = if line_is_set(line) {
        match line {
            SlotLine::Alignment { alignment } => alignment.clone(),
            SlotLine::Profile { alignment, profile } => profile_label(alignment, profile),
            SlotLine::Surface { surface } => surface.clone(),
            // An edge grip's drag in the drawing (`corridor_edge`).
            SlotLine::Edge { edge } => format!("Edge line {edge} (dragged)"),
        }
    } else {
        "(choose a line)".to_owned()
    };
    let shown = text.clone();
    let combo = egui::ComboBox::from_id_salt(("corridor-range-line", salt)).selected_text(text).width(180.0).show_ui(ui, |ui| match line {
        SlotLine::Alignment { alignment } => {
            for a in &lines.alignments {
                ui.selectable_value(alignment, a.clone(), a).named(&format!("{name}: {a}"));
            }
        }
        SlotLine::Profile { alignment, profile } => {
            for (a, p) in &lines.profiles {
                let picked = a == alignment && p == profile;
                if ui.selectable_label(picked, profile_label(a, p)).named(&format!("{name}: {}", profile_label(a, p))).clicked() {
                    *alignment = a.clone();
                    *profile = p.clone();
                }
            }
        }
        SlotLine::Surface { surface } => {
            for s in &lines.surfaces {
                ui.selectable_value(surface, s.clone(), s).named(&format!("{name}: {s}"));
            }
        }
        // An edge line is made by dragging, not chosen here; an alignment
        // can take its place.
        SlotLine::Edge { .. } => {
            let mut picked = None;
            for a in &lines.alignments {
                if ui.selectable_label(false, a).named(&format!("{name}: {a}")).clicked() {
                    picked = Some(a.clone());
                }
            }
            if let Some(alignment) = picked {
                *line = SlotLine::Alignment { alignment };
            }
        }
    });
    control::seen_value(combo.response, name, Kind::Button, || shown);
}

#[cfg(test)]
mod tests {
    use super::*;

    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::AlignmentData;
    use civil_engine::corridor::ParamOverride;
    use civil_engine::profile::{ProfileData, Pvi, Source};
    use civil_engine::subassembly::{
        AssemblyFile, LinkTemplate, Mark, ParamValue, Parameter, ParameterValue, Piece, PointTemplate, RuleTemplate, Subassembly, TargetDef, ASSEMBLY_VERSION, VERSION,
    };
    use civil_engine::test_support::TempDir;
    use civil_engine::Point;
    use std::path::{Path, PathBuf};

    /// A lane whose edge is the `Edge` slot. `width` is a number, or the
    /// name of the Subassembly Parameter `W` (3 m).
    fn lane(name: &str, width: ParamValue) -> Subassembly {
        let parameters = match &width {
            ParamValue::Name(n) => vec![Parameter::new(n.clone(), ParameterValue::Number(3.0))],
            ParamValue::Number(_) => Vec::new(),
        };
        let edge = PointTemplate { rme: Vec::new(),
            name: "E".into(),
            codes: vec!["ETW".into()],
            line_by_name: false,
            from: None,
            rule: RuleTemplate::WidthSlope { width, slope: ParamValue::Number(-2.0) },
            reverse: false,
            superelevation: false,
            shoulder: false,
            target: Some("Edge".into()),
            elevation_target: None,
            mark: Mark::Always,
            auxiliary: false,
        };
        Subassembly {
            version: VERSION,
            name: name.into(),
            side: Side::Right,
            parameters,
            targets: vec![TargetDef { name: "Edge".into(), kind: TargetKind::Offset }],
            geometry: Vec::new(),
            points: vec![edge],
            links: vec![LinkTemplate { rme: Vec::new(), from: "Origin".into(), to: "E".into(), codes: vec!["Top".into()], mark: Mark::Always, auxiliary: false }],
            shapes: Vec::new(),
            logic: None,
        }
    }

    fn alignment(proj: &Project, name: &str, x: f64, length: f64) {
        let pis = [Pi::new(Point::new(x, 0.0), None), Pi::new(Point::new(x, length), None)];
        proj.save_alignment(&AlignmentData { name: Some(name.into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    }

    /// A project with assemblies Road (a mirrored Lane, 3.5 m a side) and
    /// Narrow (one PLane on the right, its width the parameter W = 3),
    /// alignments Main, Edge and Edge L with a profile FG each, and two
    /// corridors of Road on Main.
    fn app(root: &Path) -> ComposerApp {
        let proj = Project::new("job", root.join("job"));
        let dir = proj.dir.join("composer");
        lane("Lane", ParamValue::Number(3.5)).save(&dir.join("subassemblies").join("Lane.json")).unwrap();
        lane("PLane", ParamValue::Name("W".into())).save(&dir.join("subassemblies").join("PLane.json")).unwrap();
        let piece = Piece { subassembly: "Lane".into(), side: None, attach: None, values: Vec::new(), mirror: true };
        AssemblyFile { version: ASSEMBLY_VERSION, name: "Road".into(), pieces: vec![piece] }.save(&dir.join("assemblies").join("Road.json")).unwrap();
        let piece = Piece { subassembly: "PLane".into(), side: None, attach: None, values: Vec::new(), mirror: false };
        AssemblyFile { version: ASSEMBLY_VERSION, name: "Narrow".into(), pieces: vec![piece] }.save(&dir.join("assemblies").join("Narrow.json")).unwrap();
        for (name, x) in [("Main", 0.0), ("Edge", -5.0), ("Edge L", 6.0)] {
            alignment(&proj, name, x, 100.0);
            proj.save_profile(&ProfileData {
                name: "FG".into(),
                alignment: name.into(),
                desc: None,
                source: Source::Layout,
                pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(100.0, 10.0)],
                gaps: vec![],
                offset_of: None,
                superimposed_of: None,
            })
            .unwrap();
        }
        for name in ["Main Road", "Side Road"] {
            let c: CorridorData = serde_json::from_value(serde_json::json!({
                "name": name, "alignment": "Main", "profile": "FG", "assembly": "Road", "frequency": 10.0
            }))
            .unwrap();
            std::fs::create_dir_all(proj.dir.join("corridor")).unwrap();
            std::fs::write(proj.corridor_path(name), serde_json::to_string_pretty(&c).unwrap()).unwrap();
        }
        let mut app = ComposerApp::assemble(root.join("lib"), None);
        app.set_project(Some(proj.dir.clone()));
        app
    }

    fn opened(app: &ComposerApp) -> &OpenCorridor {
        app.corridor.open.as_ref().unwrap()
    }

    /// The open corridor's regions as (start, end, assembly).
    fn spans(app: &ComposerApp) -> Vec<(f64, f64, String)> {
        opened(app).edit.regions.iter().map(|r| (r.start, r.end, r.assembly.clone())).collect()
    }

    fn span(start: f64, end: f64, assembly: &str) -> (f64, f64, String) {
        (start, end, assembly.to_owned())
    }

    #[test]
    fn the_selected_region_is_published_for_the_drawing_and_goes_on_close() {
        use civil_engine::region_live::{live_region_with, region_path};
        let root = TempDir::new("cor-tab-live");
        let mut app = app(root.path());
        let dir = project(&app).dir.clone();
        let ctx = egui::Context::default();
        app.corridor_publish_live(&ctx, false);
        assert!(!region_path(&dir).exists(), "no corridor open, no file");
        app.corridor_open("Main Road");
        assert!(app.corridor_split(40.0));
        app.corridor_pick_region(1);
        app.corridor_publish_live(&ctx, false);
        let live = live_region_with(&dir, |_| true).expect("the live file");
        assert_eq!((live.corridor.as_str(), live.number, live.assembly.as_str(), live.start, live.end), ("Main Road", 2, "Road", 40.0, 100.0));
        assert_eq!(live.color, civil_engine::region_color::of_regions(&opened(&app).edit.regions, "")[1]);
        assert!(live.left > 0.0 && live.right > 0.0);
        // The unsaved split is what the drawing outlines; closing removes it.
        app.corridor_publish_live(&ctx, true);
        assert!(!region_path(&dir).exists());
    }

    #[test]
    fn the_regions_table_uses_the_drawing_s_region_colours() {
        let region = |assembly: &str| Region { start: 0.0, end: 1.0, assembly: assembly.to_owned(), frequency: None, slots: SlotMap::default(), overrides: Vec::new() };
        let regions = [region("Road"), region("Wide"), region("Road")];
        let colors = region_colors(&regions);
        // The drawing asks the same place (`corrstyle::region_spans`).
        let drawn = civil_engine::region_color::of_regions(&regions, "");
        for (k, (c, name)) in colors.iter().enumerate() {
            assert_eq!([c.r(), c.g(), c.b()], drawn[k]);
            assert!(civil_engine::region_color::NAMES.contains(name));
        }
        assert_eq!(colors[0], colors[2], "same assembly, same colour");
        assert_ne!(colors[0].0, colors[1].0);
    }

    /// The project as another program has it.
    fn project(app: &ComposerApp) -> Project {
        let p = app.corridor.project.as_ref().unwrap();
        Project::new(p.name.clone(), p.dir.clone())
    }

    /// The slots of the first region's assembly.
    fn keys(app: &mut ComposerApp) -> Vec<SlotKey> {
        let assembly = opened(app).edit.regions[0].assembly.clone();
        slot_keys(&app.corridor.info(&assembly))
    }

    fn add(app: &mut ComposerApp, key: &SlotKey) {
        let lines = app.corridor.lines.clone();
        let bounds = opened(app).bounds(0);
        add_range(app.corridor.map_mut(0).unwrap(), key, &lines, bounds).unwrap();
    }

    /// Pick `line` for range `index` of the first region, as the card's combo
    /// does (a range just added has none).
    fn pick_line(app: &mut ComposerApp, index: usize, line: SlotLine) {
        app.corridor.map_mut(0).unwrap().ranges[index].line = line;
    }

    fn edge() -> SlotLine {
        SlotLine::Alignment { alignment: "Edge".into() }
    }

    /// The signed offsets (left-most, right-most) of the preview's section at
    /// `station` of the picked region; right of travel is positive.
    fn reach(app: &mut ComposerApp, station: f64) -> Result<(f64, f64), String> {
        let picked = app.corridor.picked();
        let (project, open) = (app.corridor.project.as_ref().unwrap(), app.corridor.open.as_ref().unwrap());
        let data = open.data()?;
        app.corridor.preview.update(project, &data, unset_line_slot(&open.edit.regions), station, open.bounds(picked));
        match app.corridor.preview.placed.as_ref().unwrap() {
            Ok(placed) => Ok(placed.points.iter().fold((0.0, 0.0), |(lo, hi): (f64, f64), p| (lo.min(p.1), hi.max(p.1)))),
            Err(why) => Err(why.clone()),
        }
    }

    fn tree(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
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

    fn status(app: &ComposerApp) -> (bool, &str) {
        let s = app.status.as_ref().expect("a status");
        (s.error, s.text.as_str())
    }

    #[test]
    fn the_preview_follows_an_unsaved_range_and_writes_nothing() {
        let root = TempDir::new("cor-tab-preview");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        let before = tree(&root.path().join("job"));
        let (l, r) = reach(&mut app, 50.0).unwrap();
        assert!((l + 3.5).abs() < 1e-6 && (r - 3.5).abs() < 1e-6, "{l} {r}");
        let key = keys(&mut app)[0].clone();
        add(&mut app, &key);
        pick_line(&mut app, 0, edge());
        assert!(app.corridor_dirty());
        // The range is not saved, yet the section already follows it.
        let (l, r) = reach(&mut app, 50.0).unwrap();
        // Edge lies 5 right of travel: the right edge goes there, the left stays.
        assert!((l + 3.5).abs() < 1e-6 && (r - 5.0).abs() < 1e-6, "{l} {r}");
        assert_eq!(tree(&root.path().join("job")), before);
    }

    /// 2026-11-29 (workflow pass, B4): a corridor whose profile starts a
    /// little into the alignment opens on its first section, not on a blank
    /// preview with "no grade at station"; ◀ stops there.
    #[test]
    fn the_preview_opens_on_the_first_station_with_a_section() {
        let root = TempDir::new("cor-tab-preview-first");
        let mut app = app(root.path());
        project(&app)
            .save_profile(&ProfileData {
                name: "FG".into(),
                alignment: "Main".into(),
                desc: None,
                source: Source::Layout,
                pvis: vec![Pvi::new(1.2304, 10.0), Pvi::new(100.0, 10.0)],
                gaps: vec![],
                offset_of: None,
                superimposed_of: None,
            })
            .unwrap();
        app.corridor_open("Main Road");
        let station = app.corridor.preview.station.unwrap();
        assert!((station - 1.231).abs() < 1e-9, "{station}");
        assert!(reach(&mut app, station).is_ok(), "the road is drawn on open");
        assert!(reach(&mut app, 0.0).unwrap_err().contains("no grade"), "the region's start has none");
        let (project, open) = (app.corridor.project.as_ref().unwrap(), app.corridor.open.as_ref().unwrap());
        let first = region_first(project, open, 0);
        assert_eq!(first.map(|f| f.1), Some(FirstBy::ProfileStart));
        // ◀ on it stays; from past it, it lands on it; before it, it runs free.
        assert_eq!(step_back(station, 10.0, first), (station, true));
        assert_eq!(step_back(station + 4.0, 10.0, first), (station, true));
        assert_eq!(step_back(station + 14.0, 10.0, first), (station + 4.0, false));
        assert_eq!(step_back(1.0, 0.5, first), (0.5, false));
        // A profile from the region's start: an ordinary step back.
        assert_eq!(step_back(0.0, 10.0, Some((0.0, FirstBy::RegionStart))), (-10.0, false));
        assert_eq!(step_back(5.0, 10.0, None), (-5.0, false));
        // --station keeps its own station.
        app.corridor_select_station(62.5);
        assert_eq!(app.corridor.preview.station, Some(62.5));
        // A corridor whose profile covers its start opens on the start.
        let root = TempDir::new("cor-tab-preview-first-start");
        let mut app = super::tests::app(root.path());
        app.corridor_open("Main Road");
        assert_eq!(app.corridor.preview.station, Some(0.0));
    }

    #[test]
    fn a_station_outside_the_region_says_why() {
        let root = TempDir::new("cor-tab-preview-bad");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        let why = reach(&mut app, 400.0).unwrap_err();
        assert!(why.contains("outside"), "{why}");
        assert!(reach(&mut app, 50.0).is_ok());
    }

    #[test]
    fn a_station_in_another_region_says_so_and_a_new_region_starts_at_its_own_start() {
        let root = TempDir::new("cor-tab-preview-two");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        assert!(app.corridor_split(50.0));
        assert_eq!(app.corridor.picked(), 1, "the split picks its second part");
        app.corridor_pick_region(0);
        let why = reach(&mut app, 75.0).unwrap_err();
        assert!(why.contains("outside this region"), "{why}");
        app.corridor.preview.station = Some(20.0);
        app.corridor_pick_region(1);
        assert_eq!(app.corridor.preview.station, Some(50.0), "the preview station moves into the picked region");
        assert!(reach(&mut app, 75.0).is_ok());
        app.corridor.preview.station = Some(80.0);
        app.corridor_pick_region(1);
        assert_eq!(app.corridor.preview.station, Some(80.0), "picking the same region keeps the station");
        app.corridor_pick_region(0);
        assert_eq!(app.corridor.preview.station, Some(50.0), "clamped to the nearer end");
    }

    #[test]
    fn without_a_project_nothing_opens_and_the_tab_has_no_corridors() {
        let root = TempDir::new("cor-tab-none");
        let mut app = ComposerApp::assemble(root.path().join("lib"), None);
        app.corridor_open("Main Road");
        assert!(app.corridor.open.is_none() && app.corridor.names.is_empty() && !app.corridor_dirty());
        // RD_CORREDIT without a project says what is missing.
        app.start_on(None, Some("Main Road"), None);
        assert_eq!(app.tab, crate::composer::Tab::Corridor);
        let (error, text) = status(&app);
        assert!(error && text.contains("--project"), "{text}");
    }

    /// FP_CEPA's Grama has no stored `length`; its new ranges used to end at a
    /// made-up 100 m, so a slot silently stopped there (Hunt 31).
    #[test]
    fn a_long_alignment_without_a_stored_length_gives_the_region_its_real_end() {
        let root = TempDir::new("cor-tab-long");
        let mut app = app(root.path());
        let proj = project(&app);
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 250.0), None)];
        let data = AlignmentData { name: Some("Main".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
        assert!(data.length.is_none(), "the stored alignment has no length");
        proj.save_alignment(&data).unwrap();
        app.corridor_open("Main Road");
        assert_eq!(opened(&app).bounds(0), (0.0, 250.0));
    }

    #[test]
    fn opening_a_corridor_lists_its_parameters_its_region_and_one_slot_per_side() {
        let root = TempDir::new("cor-tab-open");
        let mut app = app(root.path());
        assert_eq!(app.corridor.names, ["Main Road", "Side Road"]);
        assert_eq!(app.corridor.assemblies, ["Narrow", "Road"]);
        app.corridor_open("Main Road");
        let edit = opened(&app).edit.clone();
        assert_eq!((edit.alignment.as_str(), edit.profile.as_str(), edit.surface.as_deref(), edit.frequency), ("Main", "FG", None, 10.0));
        assert_eq!(spans(&app), [span(0.0, 100.0, "Road")], "a corridor with no stored regions is one region over the alignment");
        assert_eq!(table_rows(&edit.regions, opened(&app).alignment.as_ref().ok()), [Row::Region(0)]);
        let k = keys(&mut app);
        assert_eq!(k.len(), 2, "the piece and its mirrored copy: {k:?}");
        let info = app.corridor.info("Road");
        let sides: Vec<Side> = k.iter().map(|key| slot_side(&info, key)).collect();
        assert_eq!(sides, [Side::Right, Side::Left]);
        assert_eq!(targets_summary(&edit.regions[0], &info).0, "2 slots, as designed");
        assert!(!app.corridor_dirty());
        assert!(app.corridor_problem().is_none());
    }

    #[test]
    fn adding_a_range_is_unsaved_and_save_writes_it_as_a_history_entry() {
        let root = TempDir::new("cor-tab-save");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        let right = keys(&mut app)[0].clone();
        add(&mut app, &right);
        assert!(app.corridor_dirty());
        // It starts with no line: Save refuses it until one is picked.
        assert!(app.corridor_problem().unwrap().contains("No line chosen"), "{:?}", app.corridor_problem());
        assert!(!app.corridor_request_save());
        pick_line(&mut app, 0, edge());
        assert!(app.corridor_problem().is_none());
        let info = app.corridor.info("Road");
        assert_eq!(targets_summary(&opened(&app).edit.regions[0], &info).0, "1 of 2 slots set");
        assert!(app.corridor_request_save());
        assert!(!app.corridor_dirty(), "reopened from the file");
        let saved = project(&app).corridor_stored("Main Road").unwrap();
        assert!(saved.regions.is_empty(), "one region over the whole corridor stays a corridor without regions");
        assert_eq!(saved.slots.ranges.len(), 1);
        let r = &saved.slots.ranges[0];
        assert_eq!((r.start, r.end, &r.line), (0.0, 100.0, &SlotLine::Alignment { alignment: "Edge".into() }));
        assert_eq!(history::saves(&project(&app)).len(), 1);
        assert_eq!(civil_engine::corridor_state::out_of_date(&project(&app).dir).len(), 1);
        assert!(!app.status.as_ref().unwrap().error, "{:?}", app.status);
    }

    /// The Corridor tab judges its own file: clean on open and after a
    /// refresh, on after an edit, off after the save (Ctrl+S and the title
    /// bar go through `request_save_active`).
    #[test]
    fn the_corridor_tab_offers_save_only_with_edits() {
        let root = TempDir::new("cor-tab-save-dirty");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        app.tab = crate::composer::Tab::Corridor;
        assert!(!app.corridor_can_save() && !app.active_has_edits(), "a freshly opened corridor is clean");
        app.refresh();
        assert!(!app.corridor_can_save(), "a refresh alone is not an edit");
        let right = keys(&mut app)[0].clone();
        add(&mut app, &right);
        assert!(app.corridor_can_save() && app.active_has_edits());
        pick_line(&mut app, 0, edge());
        assert!(app.request_save_active());
        assert!(!app.corridor_can_save() && !app.active_has_edits(), "saved: clean again");
    }

    #[test]
    fn a_range_with_no_line_chosen_stops_save_and_names_the_slot() {
        let root = TempDir::new("cor-tab-unset");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        let right = keys(&mut app)[0].clone();
        add(&mut app, &right);
        // Add range starts with no line, not the project's first alignment.
        assert!(!line_is_set(&app.corridor.map_mut(0).unwrap().ranges[0].line));
        // Save refuses, naming the slot and its piece.
        assert!(!app.corridor_request_save());
        let (error, text) = status(&app);
        assert!(error && text.contains(&right.slot) && text.contains("piece 1"), "{text}");
        assert!(app.corridor_problem().unwrap().contains(&right.slot));
        assert!(app.corridor_dirty(), "the edits stay");
        assert!(history::saves(&project(&app)).is_empty());
        // Picking the line lets it save.
        pick_line(&mut app, 0, edge());
        assert!(app.corridor_problem().is_none());
        assert!(app.corridor_request_save());

        // The mirrored copy's card names it as such.
        let left = keys(&mut app)[1].clone();
        add(&mut app, &left);
        let problem = app.corridor_problem().unwrap();
        assert!(problem.contains("mirrored copy") && problem.contains(&left.slot), "{problem}");
    }

    #[test]
    fn a_range_the_engine_refuses_keeps_the_edits_and_says_why() {
        let root = TempDir::new("cor-tab-refuse");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        let right = keys(&mut app)[0].clone();
        add(&mut app, &right);
        pick_line(&mut app, 0, edge());
        app.corridor.map_mut(0).unwrap().ranges[0].end = -5.0;
        assert!(app.corridor_problem().unwrap().contains("start must be below the end"));
        assert!(!app.corridor_request_save());
        let (error, text) = status(&app);
        assert!(error && text.contains("start must be below the end"), "{text}");
        assert!(app.corridor_dirty(), "the edits stay");
        assert!(history::saves(&project(&app)).is_empty());
    }

    #[test]
    fn two_ranges_of_a_slot_follow_on_and_may_not_overlap() {
        let root = TempDir::new("cor-tab-two");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        let left = keys(&mut app)[1].clone();
        add(&mut app, &left);
        pick_line(&mut app, 0, edge());
        app.corridor.map_mut(0).unwrap().ranges[0].end = 40.0;
        add(&mut app, &left);
        pick_line(&mut app, 1, edge());
        let ranges = app.corridor.map_mut(0).unwrap().ranges.clone();
        assert_eq!((ranges[1].start, ranges[1].end), (40.0, 100.0), "the next range starts where the last ended");
        assert!(ranges.iter().all(|r| r.mirrored));
        assert!(app.corridor_problem().is_none());
        app.corridor.map_mut(0).unwrap().ranges[1].start = 30.0;
        assert!(app.corridor_problem().unwrap().contains("overlapping"));
    }

    #[test]
    fn the_unsaved_ask_comes_on_close_and_on_opening_another_corridor() {
        let root = TempDir::new("cor-tab-ask");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        let right = keys(&mut app)[0].clone();
        add(&mut app, &right);
        pick_line(&mut app, 0, edge());
        app.request_close();
        assert!(app.corridor_ask_open() && !app.close_now);
        app.corridor_click_ask(UnsavedClick::Cancel);
        assert!(!app.corridor_ask_open() && app.corridor_dirty());
        app.corridor_request_open("Side Road".into());
        assert_eq!(app.corridor.ask, Some(Ask::Open("Side Road".into())));
        app.corridor_click_ask(UnsavedClick::Discard);
        assert_eq!(opened(&app).name(), "Side Road");
        assert!(!app.corridor_dirty());
        // Save in the close ask writes, then closes.
        app.corridor_open("Main Road");
        add(&mut app, &right);
        pick_line(&mut app, 0, edge());
        app.request_close();
        app.corridor_click_ask(UnsavedClick::Save);
        assert!(app.close_now);
        assert_eq!(project(&app).corridor_stored("Main Road").unwrap().slots.ranges.len(), 1);
    }

    #[test]
    fn an_old_assembly_corridor_says_it_has_no_slots_and_a_project_without_lines_refuses_a_range() {
        let root = TempDir::new("cor-tab-old");
        let mut app = app(root.path());
        let proj = project(&app);
        let mut c = proj.corridor_stored("Side Road").unwrap();
        c.assembly = "Old".into();
        std::fs::write(proj.corridor_path("Side Road"), serde_json::to_string(&c).unwrap()).unwrap();
        app.corridor_open("Side Road");
        let info = app.corridor.info("Old");
        assert!(slot_keys(&info).is_empty() && info.note.as_deref().unwrap().contains("not a composer assembly"));
        assert_eq!(targets_summary(&opened(&app).edit.regions[0], &info).0, "no target slots");
        // Save would refuse it: the tab says so, and another assembly mends it.
        assert!(app.corridor_problem().unwrap().contains("'Old'"), "{:?}", app.corridor_problem());
        assert!(app.corridor_set_assembly(0, "Road"));
        assert!(app.corridor_problem().is_none());
        let key = SlotKey { piece: 1, slot: "Edge".into(), mirrored: false, kind: TargetKind::Surface };
        assert_eq!(require_lines(&ProjectLines::default(), key.kind).unwrap_err(), "The project has no surface to follow");
    }

    #[test]
    fn a_range_of_a_slot_the_assembly_dropped_can_be_deleted_so_save_works() {
        let root = TempDir::new("cor-tab-orphan");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        let right = keys(&mut app)[0].clone();
        add(&mut app, &right);
        pick_line(&mut app, 0, edge());
        let mut gone = app.corridor.map_mut(0).unwrap().ranges[0].clone();
        gone.slot = "Gone".into();
        app.corridor.map_mut(0).unwrap().ranges.push(gone);
        assert!(app.corridor_problem().is_some(), "refused while the orphan is there");
        let ks = keys(&mut app);
        let info = app.corridor.info("Road");
        assert_eq!(targets_summary(&opened(&app).edit.regions[0], &info).0, "1 of 2 slots set, 1 unused");
        let idx: Vec<usize> =
            app.corridor.map_mut(0).unwrap().ranges.iter().enumerate().filter(|(_, r)| is_orphan(r, &ks)).map(|(i, _)| i).collect();
        assert_eq!(idx, [1]);
        app.corridor.map_mut(0).unwrap().ranges.remove(1);
        assert!(app.corridor_problem().is_none());
        assert!(app.corridor_request_save());
    }

    #[test]
    fn refresh_rereads_the_open_corridor_unless_it_has_edits() {
        let root = TempDir::new("cor-tab-refresh");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        let right = keys(&mut app)[0].clone();
        // Another writer stores a range behind the tab's back.
        let project = project(&app);
        let mut stored = project.corridor_stored("Main Road").unwrap();
        add_range(&mut stored.slots, &right, &app.corridor.lines, (0.0, 100.0)).unwrap();
        stored.slots.ranges[0].line = edge();
        history::apply_corridor_slots(&project, &stored, "test").unwrap();
        app.corridor_refresh();
        assert_eq!(opened(&app).edit.regions[0].slots.ranges.len(), 1, "reread");
        // With edits, Refresh leaves them alone.
        app.corridor.map_mut(0).unwrap().ranges[0].end = 50.0;
        app.corridor_refresh();
        assert_eq!(opened(&app).edit.regions[0].slots.ranges[0].end, 50.0);
    }

    #[test]
    fn quiet_reopen_keeps_the_callers_status() {
        let root = TempDir::new("cor-tab-status");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        app.status = Some(Status::info("Saved x.csv"));
        app.corridor_refresh();
        assert_eq!(app.status, Some(Status::info("Saved x.csv")));
    }

    /// RD_CORREDIT's start: the Corridor tab with the named corridor open.
    #[test]
    fn the_window_starts_on_the_corridor_tab_with_the_named_corridor() {
        use crate::composer::{StartTab, Tab};
        let root = TempDir::new("cor-tab-start");
        let mut app = app(root.path());
        assert_eq!(app.tab, Tab::Subassembly);
        app.start_on(Some(StartTab::Corridor), Some("side road"), None);
        assert_eq!(app.tab, Tab::Corridor);
        assert_eq!(opened(&app).name(), "Side Road", "the name is matched in any case");
        // A name the project lacks says so and lists what there is.
        let mut other = self::app(&root.path().join("other"));
        other.start_on(None, Some("Ramp"), None);
        assert_eq!(other.tab, Tab::Corridor);
        assert!(other.corridor.open.is_none());
        let (error, text) = status(&other);
        assert!(error && text.contains("no corridor 'Ramp'") && text.contains("Main Road, Side Road"), "{text}");
        // --tab alone only picks the tab.
        other.start_on(Some(StartTab::Assembly), None, None);
        assert_eq!(other.tab, Tab::Assembly);
    }

    #[test]
    fn a_split_is_saved_as_two_regions_and_revert_puts_back_what_was_opened() {
        let root = TempDir::new("cor-tab-split");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        let before = tree(&root.path().join("job"));
        assert!(app.corridor_split(40.0));
        assert_eq!(spans(&app), [span(0.0, 40.0, "Road"), span(40.0, 100.0, "Road")]);
        assert!(app.corridor_set_frequency(1, Some(5.0)));
        assert!(app.corridor_dirty());
        // Revert: the one region again, nothing written.
        app.corridor_revert();
        assert_eq!(spans(&app), [span(0.0, 100.0, "Road")]);
        assert!(!app.corridor_dirty());
        assert_eq!(tree(&root.path().join("job")), before);

        // Again, and Save: the file has the two regions, the second with its own frequency.
        assert!(app.corridor_split(40.0));
        assert!(app.corridor_set_frequency(1, Some(5.0)));
        assert!(app.corridor_problem().is_none());
        assert!(app.corridor_request_save(), "{:?}", app.status);
        let file: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(project(&app).corridor_path("Main Road")).unwrap()).unwrap();
        assert_eq!(
            file,
            serde_json::json!({
                "name": "Main Road", "alignment": "Main", "profile": "FG", "assembly": "Road", "frequency": 10.0,
                "regions": [
                    { "start": 0.0, "end": 40.0, "assembly": "Road" },
                    { "start": 40.0, "end": 100.0, "assembly": "Road", "frequency": 5.0 }
                ]
            })
        );
        assert!(!app.corridor_dirty(), "reopened from the file");
        assert_eq!(spans(&app).len(), 2);
        assert_eq!(app.corridor.picked(), 1, "the picked region stays picked");
        assert_eq!(history::saves(&project(&app)).len(), 1);
        assert_eq!(civil_engine::corridor_state::out_of_date(&project(&app).dir).len(), 1);
        // Revert after the save goes back to what was saved, not further.
        assert!(app.corridor_set_frequency(0, Some(2.0)));
        app.corridor_revert();
        assert_eq!(opened(&app).edit.regions[1].frequency, Some(5.0));
        assert_eq!(opened(&app).edit.regions[0].frequency, None);
        // Sections closer than 0.5 m are refused, in the plugin's words
        // (FREQ=, 6aab6d2); 0.5 itself is taken.
        assert!(!app.corridor_set_frequency(1, Some(0.49)));
        assert_eq!(app.status.as_ref().unwrap().text, "Frequency 0.49: sections can't be closer than 0.5 m apart. Give 0.5 or more.");
        assert_eq!(opened(&app).edit.regions[1].frequency, Some(5.0), "nothing changed");
        assert!(app.corridor_set_frequency(1, Some(0.5)));
        assert_eq!(opened(&app).edit.regions[1].frequency, Some(0.5));
        // A blank frequency follows the corridor's; zero is refused.
        assert!(app.corridor_set_frequency(1, None));
        assert_eq!(opened(&app).edit.regions[1].frequency, None);
        assert!(!app.corridor_set_frequency(1, Some(0.0)));
        // The typed boxes (the corridor's and a region's) read the same way.
        assert_eq!(typed_frequency("0,01", "").unwrap_err(), "Frequency 0.01: sections can't be closer than 0.5 m apart. Give 0.5 or more.");
        assert_eq!(typed_frequency("0.5", ""), Ok(0.5));
        assert_eq!(typed_frequency("-2", "").unwrap_err(), "'-2' is not a frequency: type a positive number of metres.");
        assert_eq!(typed_frequency("x", ", or leave it blank for the corridor's").unwrap_err(), "'x' is not a frequency: type a positive number of metres, or leave it blank for the corridor's.");
        assert!(status(&app).0);
    }

    #[test]
    fn a_split_at_an_edge_or_off_the_corridor_is_refused_and_says_why() {
        let root = TempDir::new("cor-tab-split-bad");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        assert!(!app.corridor_split(0.0));
        let (error, text) = status(&app);
        assert!(error && text.contains("edge of a region"), "{text}");
        assert!(!app.corridor_split(180.0));
        assert!(status(&app).1.contains("No region holds"), "{}", status(&app).1);
        assert!(!app.corridor_dirty());
    }

    #[test]
    fn add_region_splits_the_picked_region_and_delete_hands_its_stretch_back() {
        let root = TempDir::new("cor-tab-add");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        assert!(!app.corridor_delete_region(0), "the last region stays");
        assert!(status(&app).1.contains("at least one region"));
        // Nothing is uncovered: Add region splits the picked region at its
        // mid-station (the preview is at its start) and picks the new part.
        assert!(app.corridor_add_region());
        assert_eq!(spans(&app), [span(0.0, 50.0, "Road"), span(50.0, 100.0, "Road")]);
        assert_eq!(app.corridor.picked(), 1);
        assert_eq!(app.corridor.preview.station, Some(50.0), "the preview is in the new region");
        let (error, text) = status(&app);
        assert!(!error && text.contains("split at 0+050.00"), "{text}");
        // With the preview inside the picked region, the split is there.
        app.corridor.preview.station = Some(80.0);
        assert!(app.corridor_add_region());
        assert_eq!(spans(&app), [span(0.0, 50.0, "Road"), span(50.0, 80.0, "Road"), span(80.0, 100.0, "Road")]);
        assert_eq!(app.corridor.picked(), 2);
        // Delete gives the stretch to the region before it: no gap.
        assert!(app.corridor_delete_region(1));
        assert_eq!(spans(&app), [span(0.0, 80.0, "Road"), span(80.0, 100.0, "Road")]);
        assert_eq!(app.corridor.picked(), 0);
        assert!(status(&app).1.contains("region 1 now runs 0+000.00 to 0+080.00"), "{}", status(&app).1);
        // The first one's goes to the next.
        assert!(app.corridor_delete_region(0));
        assert_eq!(spans(&app), [span(0.0, 100.0, "Road")]);
        let rows = table_rows(&opened(&app).edit.regions, opened(&app).alignment.as_ref().ok());
        assert_eq!(rows, [Row::Region(0)]);
    }

    #[test]
    fn a_shortened_last_region_leaves_an_uncovered_row_that_add_region_fills() {
        let root = TempDir::new("cor-tab-gap");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        assert!(app.corridor_split(40.0));
        assert!(app.corridor_move_end(1, 70.0));
        assert_eq!(spans(&app), [span(0.0, 40.0, "Road"), span(40.0, 70.0, "Road")]);
        let rows = |app: &ComposerApp| table_rows(&opened(app).edit.regions, opened(app).alignment.as_ref().ok());
        assert_eq!(rows(&app), [Row::Region(0), Row::Region(1), Row::Gap(70.0, 100.0)]);
        // A corridor with an uncovered stretch saves: it has no corridor there.
        assert!(app.corridor_problem().is_none());
        assert!(app.corridor_request_save(), "{:?}", app.status);
        let saved = project(&app).corridor_stored("Main Road").unwrap();
        assert_eq!(saved.regions.iter().map(|r| (r.start, r.end)).collect::<Vec<_>>(), [(0.0, 40.0), (40.0, 70.0)]);
        // The preview stays inside the picked region.
        app.corridor.preview.station = Some(90.0);
        app.corridor_pick_region(1);
        assert_eq!(app.corridor.preview.station, Some(70.0));
        // Add region fills it, like the region before it, and picks it.
        app.corridor_pick_region(0);
        assert!(app.corridor_add_region());
        assert_eq!(spans(&app), [span(0.0, 40.0, "Road"), span(40.0, 70.0, "Road"), span(70.0, 100.0, "Road")]);
        assert_eq!(app.corridor.picked(), 2);
        assert_eq!(rows(&app), [Row::Region(0), Row::Region(1), Row::Region(2)]);
        // The row's own button does the same for the stretch it names.
        assert!(app.corridor_move_start(0, 10.0));
        assert_eq!(rows(&app), [Row::Gap(0.0, 10.0), Row::Region(0), Row::Region(1), Row::Region(2)]);
        assert!(!app.corridor_fill_gap(50.0), "no uncovered stretch starts there");
        assert!(app.corridor_fill_gap(0.0));
        assert_eq!(spans(&app)[..2], [span(0.0, 10.0, "Road"), span(10.0, 40.0, "Road")]);
        assert_eq!(app.corridor.picked(), 0);
    }

    #[test]
    fn a_typed_end_moves_the_next_regions_start_and_a_bad_one_is_refused() {
        let root = TempDir::new("cor-tab-bounds");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        assert!(app.corridor_split(40.0));
        let two = spans(&app);
        // Past the next region's end, off the alignment, and out of order.
        assert!(!app.corridor_move_end(0, 100.0));
        let (error, text) = status(&app);
        assert!(error && text.contains("Merge with next"), "{text}");
        assert!(!app.corridor_move_end(1, 150.0));
        assert!(status(&app).1.contains("past the end of the alignment"), "{}", status(&app).1);
        assert!(!app.corridor_move_end(1, 35.0));
        assert!(status(&app).1.contains("the end must be after the start"), "{}", status(&app).1);
        assert!(!app.corridor_move_start(0, -5.0));
        assert!(status(&app).1.contains("before the alignment's start"), "{}", status(&app).1);
        assert_eq!(spans(&app), two, "a refusal changes nothing");
        // The neighbour follows: no gap from a typed station.
        assert!(app.corridor_move_end(0, 50.0));
        assert_eq!(spans(&app), [span(0.0, 50.0, "Road"), span(50.0, 100.0, "Road")]);
        assert!(app.corridor_move_start(1, 30.0));
        assert_eq!(spans(&app), [span(0.0, 30.0, "Road"), span(30.0, 100.0, "Road")]);
        assert!(app.corridor_problem().is_none());
    }

    #[test]
    fn an_assembly_change_keeps_the_targets_that_fit_and_a_merge_names_what_it_drops() {
        let root = TempDir::new("cor-tab-assembly");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        // Both sides follow Edge over the whole corridor, then it is split.
        let ks = keys(&mut app);
        add(&mut app, &ks[0]);
        pick_line(&mut app, 0, edge());
        add(&mut app, &ks[1]);
        pick_line(&mut app, 1, edge());
        assert!(app.corridor_split(40.0));
        assert_eq!(opened(&app).edit.regions[1].slots.ranges.len(), 2, "both parts keep the targets");
        // Narrow has the right lane only: the right side's range fits, the
        // mirrored copy's does not and is named.
        assert!(app.corridor_set_assembly(1, "Narrow"));
        assert_eq!(spans(&app)[1], span(40.0, 100.0, "Narrow"));
        let kept = opened(&app).edit.regions[1].slots.ranges.clone();
        assert_eq!(kept.len(), 1);
        assert!(!kept[0].mirrored);
        let (error, text) = status(&app);
        assert!(!error && text.contains("slot 'Edge' of piece 1 mirrored") && text.contains("Dropped"), "{text}");
        assert_eq!(opened(&app).edit.regions[0].slots.ranges.len(), 2, "the other region is untouched");
        assert!(app.corridor_problem().is_none());
        // An assembly the project lacks is refused.
        assert!(!app.corridor_set_assembly(1, "Nope"));
        assert!(status(&app).0);
        // The section in the second region is the narrow one, following Edge on the right.
        app.corridor_pick_region(1);
        let (l, r) = reach(&mut app, 70.0).unwrap();
        assert!(l.abs() < 1e-6 && (r - 5.0).abs() < 1e-6, "{l} {r}");

        // Merge with next: one region with the first one's assembly; the
        // second one's own targets are not carried over.
        assert!(!app.corridor_merge_next(1), "the last region has no next");
        assert!(status(&app).1.contains("no region after"), "{}", status(&app).1);
        assert!(app.corridor_merge_next(0));
        assert_eq!(spans(&app), [span(0.0, 100.0, "Road")]);
        let (error, text) = status(&app);
        assert!(!error && text.contains("Merged into 0+000.00 to 0+100.00") && text.contains("Not carried over"), "{text}");
        assert_eq!(opened(&app).edit.regions[0].slots.ranges.len(), 2);
        assert!(app.corridor_problem().is_none());
    }

    #[test]
    fn a_regions_parameter_override_is_placed_checked_and_saved() {
        let root = TempDir::new("cor-tab-override");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        assert!(app.corridor.params("Road").unwrap().is_empty(), "Road's lane has no parameters");
        assert!(app.corridor_set_assembly(0, "Narrow"));
        let params = app.corridor.params("Narrow").unwrap();
        assert_eq!(params.iter().map(|p| (p.piece, p.name.as_str(), p.value)).collect::<Vec<_>>(), [(1, "W", 3.0)]);
        let (_, r) = reach(&mut app, 50.0).unwrap();
        assert!((r - 3.0).abs() < 1e-6, "{r}");
        app.corridor_set_override(0, 1, "W", Some(4.5.into()));
        let (_, r) = reach(&mut app, 50.0).unwrap();
        assert!((r - 4.5).abs() < 1e-6, "the section follows the override before any save: {r}");
        let info = app.corridor.info("Narrow");
        assert!(targets_summary(&opened(&app).edit.regions[0], &info).0.ends_with("1 override"));
        // A parameter the assembly lacks is refused by name.
        app.corridor_set_override(0, 1, "Nope", Some(1.0.into()));
        assert!(app.corridor_problem().unwrap().contains("Nope"), "{:?}", app.corridor_problem());
        assert!(!app.corridor_request_save());
        app.corridor_set_override(0, 1, "Nope", None);
        assert!(app.corridor_problem().is_none());
        assert!(app.corridor_request_save(), "{:?}", app.status);
        let saved = project(&app).corridor_stored("Main Road").unwrap();
        assert_eq!(saved.regions.len(), 1, "a region with an override is stored as a region");
        assert_eq!(saved.regions[0].assembly, "Narrow");
        assert_eq!(saved.regions[0].overrides, [ParamOverride { piece: 1, name: "W".into(), value: 4.5.into() }]);
        // Reopened with it; clearing it is an edit again.
        assert_eq!(opened(&app).edit.regions[0].overrides.len(), 1);
        app.corridor_set_override(0, 1, "W", None);
        assert!(app.corridor_dirty());
    }

    #[test]
    fn the_baseline_profile_surface_and_frequency_are_checked_and_saved() {
        let root = TempDir::new("cor-tab-header");
        let mut app = app(root.path());
        alignment(&project(&app), "Long", 20.0, 250.0);
        app.corridor_refresh();
        app.corridor_open("Main Road");
        // A baseline with no profile of that name: none is chosen, and Save says so.
        app.corridor_set_alignment("Long");
        assert_eq!(spans(&app), [span(0.0, 250.0, "Road")], "the one region covers the new baseline whole");
        assert_eq!(opened(&app).edit.profile, "");
        assert!(app.corridor_problem().unwrap().contains("No profile of 'Long' is chosen"), "{:?}", app.corridor_problem());
        assert!(!app.corridor_request_save());
        // One that has it keeps it.
        app.corridor_set_alignment("Main");
        app.corridor_revert();
        app.corridor_set_alignment("Edge");
        assert_eq!((opened(&app).edit.alignment.as_str(), opened(&app).edit.profile.as_str()), ("Edge", "FG"));
        assert_eq!(spans(&app), [span(0.0, 100.0, "Road")]);
        assert!(app.corridor_problem().is_none());
        // A surface and a frequency the project cannot take.
        app.corridor.open.as_mut().unwrap().edit.surface = Some("Nope".into());
        assert!(app.corridor_problem().unwrap().contains("no surface 'Nope'"));
        app.corridor.open.as_mut().unwrap().edit.surface = None;
        app.corridor.open.as_mut().unwrap().edit.frequency = 0.0;
        assert!(app.corridor_problem().unwrap().contains("frequency must be a positive number"));
        app.corridor.open.as_mut().unwrap().edit.frequency = 20.0;
        assert!(app.corridor_request_save(), "{:?}", app.status);
        let saved = project(&app).corridor_stored("Main Road").unwrap();
        assert_eq!((saved.alignment.as_str(), saved.profile.as_str(), saved.frequency), ("Edge", "FG", 20.0));
        assert!(saved.regions.is_empty() && saved.assembly == "Road");
        // With several regions the stations are kept and checked against the new baseline.
        alignment(&project(&app), "Short", 30.0, 60.0);
        app.corridor_refresh();
        assert!(app.corridor_split(50.0));
        app.corridor_set_alignment("Short");
        assert!(status(&app).1.contains("keep their stations"), "{}", status(&app).1);
        assert!(app.corridor_problem().is_some());
    }

    /// The file changed while the tab had edits: Save writes nothing and says to refresh.
    #[test]
    fn a_corridor_changed_behind_the_tab_is_not_overwritten() {
        let root = TempDir::new("cor-tab-stale");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        assert!(app.corridor_split(40.0));
        let proj = project(&app);
        let mut stored = proj.corridor_stored("Main Road").unwrap();
        stored.frequency = 25.0;
        std::fs::write(proj.corridor_path("Main Road"), serde_json::to_string(&stored).unwrap()).unwrap();
        assert!(!app.corridor_request_save());
        let (error, text) = status(&app);
        assert!(error && text.contains("was changed since"), "{text}");
        assert!(app.corridor_dirty(), "the edits stay");
        assert_eq!(proj.corridor_stored("Main Road").unwrap().frequency, 25.0);
        assert!(proj.corridor_stored("Main Road").unwrap().regions.is_empty());
        assert!(history::saves(&proj).is_empty());
    }

    /// Every text one headless frame of the tab paints, with where it starts.
    fn painted(app: &mut ComposerApp, size: egui::Vec2) -> Vec<(String, egui::Pos2)> {
        fn collect(shape: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
            match shape {
                egui::Shape::Text(t) => out.push((t.galley.text().to_owned(), t.pos)),
                egui::Shape::Vec(list) => list.iter().for_each(|s| collect(s, out)),
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        let mut out = Vec::new();
        // Twice: the first frame only sizes things.
        for _ in 0..2 {
            let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), size)), ..Default::default() };
            let mut output = ctx.run_ui(raw, |ui| {
                egui::Panel::right("tools").default_size(268.0).show(ui, |ui| app.corridor_tools(ui));
                egui::CentralPanel::default().show(ui, |ui| app.corridor_canvas(ui));
            });
            output.textures_delta.clear();
            out.clear();
            output.shapes.iter().for_each(|clipped| collect(&clipped.shape, &mut out));
        }
        out
    }

    /// The tab as a frame draws it: the corridor's own parameters on top,
    /// the regions table with its gap row, then the picked region's section,
    /// targets and overrides, top to bottom, and Save and Revert on the right.
    #[test]
    fn a_frame_shows_the_parameters_the_regions_and_the_picked_regions_detail() {
        let root = TempDir::new("cor-tab-frame");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        assert!(app.corridor_split(40.0) && app.corridor_split(70.0));
        assert!(app.corridor_set_assembly(1, "Narrow"));
        assert!(app.corridor_merge_next(1));
        assert!(app.corridor_move_end(1, 90.0));
        app.corridor_pick_region(1);
        let texts = painted(&mut app, egui::vec2(1280.0, 1100.0));
        let at = |want: &str| {
            texts.iter().find(|(t, _)| t == want).map(|(_, p)| *p).unwrap_or_else(|| panic!("'{want}' is not painted; painted: {:?}", texts.iter().map(|(t, _)| t).collect::<Vec<_>>()))
        };
        // The name heads the view (the right column lists it too).
        assert!(texts.iter().any(|(t, p)| t == "Main Road" && p.y < at("Baseline").y && p.x < at("Save").x), "the corridor's name is on top");
        let order = [
            "Baseline",
            "Regions (2)",
            "Click a row to select it. Type stations to move boundaries; neighbours follow. A row's colour is the region's in the drawing.",
            "Add region",
            "Start",
            "Not covered: no corridor here",
            "Selected region 2",
            "Section at station",
            "Follows",
            "Parameter overrides",
            "Assembly value",
        ];
        let ys: Vec<f32> = order.iter().map(|t| at(t).y).collect();
        assert!(ys.windows(2).all(|w| w[0] <= w[1]), "top to bottom: {:?}", order.iter().zip(&ys).collect::<Vec<_>>());
        // Each part has a panel of its own, one under the other at one left edge.
        let heads: Vec<f32> = ["Regions (2)", "Selected region 2", "Parameter overrides"].iter().map(|t| at(t).x).collect();
        assert!(heads.windows(2).all(|w| (w[0] - w[1]).abs() < 0.5), "the panel headings line up: {heads:?}");
        for label in [
            "Profile", "Daylight surface", "Frequency", "Split at station", "Split", "Merge with next", "Delete region", "End", "Assembly", "Frequency (m)", "Add region here", "0+040.00", "0+090.00", "0+100.00",
            "0+040.00 to 0+090.00  \u{00b7}  assembly 'Narrow'", "Slot", "Side", "Kind", "From station", "To station", "Add range", "W", "as designed",
        ] {
            at(label);
        }
        // The right column: the corridor list, Save and Discard Edits, and the last note.
        let x = at("Baseline").x;
        for label in ["Corridor", "Side Road", "Save", "Discard Edits", "Refresh"] {
            assert!(at(label).x > x, "'{label}' is in the right column");
        }
        assert!(texts.iter().any(|(t, _)| t.contains("Unsaved edits")));
        // With no corridor open the view says what to do.
        let mut none = self::app(&root.path().join("none"));
        let texts = painted(&mut none, egui::vec2(1280.0, 800.0));
        assert!(texts.iter().any(|(t, _)| t.contains("Pick a corridor on the right")), "{texts:?}");
    }

    /// Ctrl+S while a box is typed in: the value is not in the edits yet, so
    /// nothing is saved and the box is named.
    #[test]
    fn a_value_still_being_typed_stops_save_and_names_its_box() {
        let root = TempDir::new("cor-tab-typing");
        let mut app = app(root.path());
        app.corridor_open("Main Road");
        assert!(app.corridor_split(40.0));
        app.corridor.typing.insert("Region 2 end".into(), "90".into());
        assert!(!app.corridor_request_save());
        let (error, text) = status(&app);
        assert!(error && text.contains("'Region 2 end' is still being typed"), "{text}");
        assert!(history::saves(&project(&app)).is_empty());
        // Taken (Enter) or dropped (Esc), Save goes through.
        app.corridor.typing.clear();
        assert!(app.corridor_request_save(), "{:?}", app.status);
    }

    #[test]
    fn typed_values_are_numbers_with_a_point_or_a_comma() {
        assert_eq!(typed_number(" 1250,5 "), Some(1250.5));
        assert_eq!(typed_number("40"), Some(40.0));
        assert_eq!(typed_number("0+040"), None);
        assert_eq!(typed_number("inf"), None);
        assert_eq!((num(40.0), num(220.0439956), num(-0.0001)), ("40".to_owned(), "220.044".to_owned(), "0".to_owned()));
    }

    /// B16: a station of this tab is written the one way, `1+020.00`, and a
    /// station box takes back what it shows as well as the plain number.
    #[test]
    fn a_station_is_shown_with_its_plus_and_read_back_either_way() {
        assert_eq!((sta(1020.0), sta(40.0), sta(1144.618)), ("1+020.00".to_owned(), "0+040.00".to_owned(), "1+144.62".to_owned()));
        // What the Start, End and Split boxes read (`station` in `corridor_ui`).
        for typed in [sta(50.0).as_str(), "0+050", "50", "50,0"] {
            assert_eq!(crate::station_check::parse_station(typed), Some(50.0), "{typed}");
        }
        assert_eq!(crate::station_check::parse_station("station"), None);
    }

    /// F3.4: the Plan hatch panel lists the corridor's shape codes, a tick
    /// makes the choice Custom, Save writes it to corridor-styles.json (and
    /// marks the corridor out of date so its rebuild redraws the hatches);
    /// Revert puts it back.
    /// F1.5: `--station` opens the corridor on the region there, and Edit
    /// this assembly opens that region's assembly from the library on the
    /// Assembly tab (or says it is only in the project).
    #[test]
    fn the_composer_opens_on_the_region_at_a_station_and_edits_its_assembly() {
        use crate::composer::Tab;
        let root = civil_engine::test_support::TempDir::new("corr-open-station");
        let mut app = app(root.path());
        let proj = project(&app);
        let c: CorridorData = serde_json::from_value(serde_json::json!({
            "name": "Main Road", "alignment": "Main", "profile": "FG", "assembly": "Road", "frequency": 10.0,
            "regions": [{ "start": 0.0, "end": 40.0, "assembly": "Road" }, { "start": 40.0, "end": 100.0, "assembly": "Narrow" }]
        }))
        .unwrap();
        std::fs::write(proj.corridor_path("Main Road"), serde_json::to_string_pretty(&c).unwrap()).unwrap();
        app.start_on(None, Some("Main Road"), Some(62.5));
        assert_eq!(app.corridor.picked(), 1);
        assert_eq!(app.corridor.preview.station, Some(62.5), "the section at that station");
        app.corridor_select_station(140.0);
        assert_eq!((app.corridor.picked(), app.corridor.preview.station), (1, Some(100.0)), "past the end: the nearest region's end");
        // Narrow is only in the project: it says so and stays on the tab.
        app.corridor_edit_region_assembly();
        assert_eq!(app.tab, Tab::Corridor);
        assert!(app.status.as_ref().is_some_and(|s| s.text.contains("only in the project")), "{:?}", app.status);
        // In the library too: it opens there.
        let piece = Piece { subassembly: "PLane".into(), side: None, attach: None, values: Vec::new(), mirror: false };
        let lib = app.library.join("assemblies").join("Narrow.json");
        AssemblyFile { version: ASSEMBLY_VERSION, name: "Narrow".into(), pieces: vec![piece] }.save(&lib).unwrap();
        app.assembly_refresh();
        app.corridor_edit_region_assembly();
        assert_eq!(app.tab, Tab::Assembly);
        assert_eq!(app.open_assembly().map(|(f, _)| f.to_path_buf()), Some(lib));
    }

    /// F4.7 (D4): Swap a piece for this region makes `<assembly> – <piece>`
    /// in the project, gives it to that region alone and saves the
    /// corridor, which marks it out of date: rebuilt by the drawing when
    /// auto rebuild is on, waiting when paused (F2). The same swap again
    /// reuses that assembly. The name is numbered
    /// when taken; with other unsaved edits it waits for Save.
    #[test]
    fn swap_a_piece_for_a_region_gives_it_its_own_assembly_and_marks_the_corridor() {
        use civil_engine::{corridor_state, update};
        let root = TempDir::new("cor-tab-swap");
        let mut app = app(root.path());
        let dir = project(&app).dir.clone();
        std::fs::write(dir.join("project.json"), r#"{"name": "job"}"#).unwrap();
        app.corridor_open("Main Road");
        assert!(app.corridor_split(50.0));
        assert!(app.corridor_request_save(), "{:?}", app.status);
        corridor_state::clear_out_of_date(&dir, "Main Road").unwrap();
        let road = std::fs::read(dir.join("composer/assemblies/Road.json")).unwrap();
        // The row opens on the selected region's assembly and its pieces.
        app.corridor_pick_region(1);
        app.corridor_swap_begin();
        let pick = app.corridor.swap.clone().expect("the swap row is open");
        assert_eq!((pick.region, pick.assembly.as_str(), pick.pieces.clone()), (1, "Road", vec!["Lane".to_owned()]));
        assert_eq!(pick.piece_label(0), "1  Lane");
        let choices = app.corridor_swap_choices();
        assert!(choices.contains(&"PLane".to_owned()) && choices.contains(&"Curb".to_owned()), "the project's and the library's: {choices:?}");
        // Swap: region 2 alone takes the new assembly, saved at once.
        assert!(app.corridor_swap_piece(1, 0, "PLane"), "{:?}", app.status);
        let new = "Road \u{2013} PLane";
        assert_eq!(spans(&app), [span(0.0, 50.0, "Road"), span(50.0, 100.0, new)]);
        assert!(!app.corridor_dirty(), "saved");
        assert!(app.corridor.swap.is_none(), "the row closes");
        let stored = project(&app).corridor_stored("Main Road").unwrap();
        assert_eq!(stored.regions.iter().map(|r| r.assembly.as_str()).collect::<Vec<_>>(), ["Road", new]);
        assert_eq!(std::fs::read(dir.join("composer/assemblies/Road.json")).unwrap(), road, "the original assembly is as it was");
        assert!(project(&app).assembly_copies().contains(&new.to_owned()));
        // F2, on: marked out of date, and the drawing rebuilds it.
        assert!(corridor_state::read(&dir, "Main Road").out_of_date.is_some());
        assert!(update::corridor_rebuilds(&dir, "Main Road"));
        let (error, text) = status(&app);
        assert!(!error && text.contains("uses the new assembly 'Road \u{2013} PLane'") && text.contains("OCS rebuilds it now"), "{text}");
        assert!(text.contains("in the project only"), "PLane is not a library piece: {text}");
        // Used by follows.
        let uses = |name: &str| civil_engine::project_assemblies::used_by_text(&project(&app).assembly_uses(name));
        assert_eq!(uses(new), "corridor Main Road, region 2");
        assert_eq!(uses("Road"), "corridor Main Road, region 1; corridor Side Road");
        // F2, paused: marked only. The same swap again reuses the assembly
        // the first one made (no `… 2`), and the status says so. A corridor
        // with no regions is one region over its length.
        update::set_auto_rebuild(&dir, false).unwrap();
        app.corridor_open("Side Road");
        assert!(corridor_state::read(&dir, "Side Road").out_of_date.is_none());
        assert!(app.corridor_swap_piece(0, 0, "PLane"), "{:?}", app.status);
        assert_eq!(spans(&app), [span(0.0, 100.0, new)]);
        assert!(!project(&app).assembly_copies().iter().any(|n| n.ends_with("PLane 2")), "{:?}", project(&app).assembly_copies());
        assert!(status(&app).1.contains("uses the assembly 'Road \u{2013} PLane', reused") && status(&app).1.contains("no new assembly was made"), "{}", status(&app).1);
        assert!(corridor_state::read(&dir, "Side Road").out_of_date.is_some(), "marked");
        assert!(!update::corridor_rebuilds(&dir, "Side Road"), "and it waits");
        assert!(status(&app).1.contains("Auto rebuild is paused"), "{}", status(&app).1);
        // With other unsaved edits the swap waits for Save with them.
        app.corridor_open("Main Road");
        assert!(app.corridor_set_frequency(0, Some(5.0)));
        assert!(app.corridor_swap_piece(0, 0, "PLane"), "{:?}", app.status);
        assert!(app.corridor_dirty());
        assert!(status(&app).1.contains("Not saved yet"), "{}", status(&app).1);
        assert_eq!(project(&app).corridor_stored("Main Road").unwrap().regions[0].assembly, "Road", "nothing written yet");
        assert_eq!(spans(&app)[0].2, new);
        // A swap that cannot be made changes nothing and says why.
        let before = spans(&app);
        assert!(!app.corridor_swap_piece(1, 0, "No Such Piece"));
        assert!(status(&app).0 && status(&app).1.starts_with("Not swapped:"), "{}", status(&app).1);
        assert_eq!(spans(&app), before);
    }

    /// A swap for a library piece also writes the new assembly to the
    /// library, so Edit this assembly opens it.
    #[test]
    fn a_region_swap_for_a_library_piece_can_be_edited_in_the_library() {
        let root = TempDir::new("cor-tab-swap-lib");
        let mut app = app(root.path());
        let proj = project(&app);
        proj.save_assembly_copy(&app.library, "Sample").unwrap();
        app.assembly_refresh();
        app.corridor_open("Main Road");
        assert!(app.corridor_set_assembly(0, "Sample"));
        assert!(app.corridor_request_save(), "{:?}", app.status);
        assert!(app.corridor_swap_piece(0, 1, "Shoulder"), "{:?}", app.status);
        let new = "Sample \u{2013} Shoulder";
        assert_eq!(spans(&app), [span(0.0, 100.0, new)]);
        assert!(!status(&app).1.contains("in the project only"), "{}", status(&app).1);
        assert!(app.library.join("assemblies").join(format!("{new}.json")).is_file());
        app.corridor_edit_region_assembly();
        assert_eq!(app.tab, crate::composer::Tab::Assembly);
        assert_eq!(app.open_assembly().map(|(_, f)| f.name.clone()).as_deref(), Some(new));
    }

    /// Review F4: the swap changes one piece, so the region's overrides of
    /// the other pieces stay (a 4.5 m lane stays 4.5 m when its curb is
    /// swapped); only overrides the swapped piece has no parameter for go,
    /// and are named.
    #[test]
    fn a_region_swap_keeps_the_overrides_of_the_other_pieces() {
        let root = TempDir::new("cor-tab-swap-overrides");
        let mut app = app(root.path());
        let proj = project(&app);
        proj.save_assembly_copy(&app.library, "Sample").unwrap();
        app.assembly_refresh();
        app.corridor_open("Main Road");
        assert!(app.corridor_set_assembly(0, "Sample"));
        app.corridor_set_override(0, 1, "Width", Some(4.5.into()));
        app.corridor_set_override(0, 2, "Height", Some(0.2.into()));
        assert_eq!(opened(&app).edit.regions[0].overrides.len(), 2, "{:?}", app.status);
        assert!(app.corridor_request_save(), "{:?}", app.status);
        // Piece 2, the curb, becomes a shoulder: no Height there.
        assert!(app.corridor_swap_piece(0, 1, "Shoulder"), "{:?}", app.status);
        let kept = &opened(&app).edit.regions[0].overrides;
        assert_eq!(kept, &[ParamOverride { piece: 1, name: "Width".into(), value: 4.5.into() }], "the lane's width stays");
        let text = status(&app).1;
        assert!(text.contains("Height") && text.contains("Dropped") && !text.contains("override Width"), "{text}");
        let stored = project(&app).corridor_stored("Main Road").unwrap();
        assert_eq!(stored.regions[0].overrides.len(), 1, "saved with it");
    }

    #[test]
    fn the_plan_hatch_panel_saves_the_choice_with_the_corridor() {
        let root = civil_engine::test_support::TempDir::new("corr-hatch-panel");
        let mut app = app(root.path());
        let proj = project(&app);
        let file = proj.dir.join("composer").join("subassemblies").join("Lane.json");
        let mut lane = Subassembly::load(&file).unwrap();
        lane.points.push(PointTemplate { name: "D".into(), codes: vec![], from: Some("E".into()), rule: RuleTemplate::DeltaXY { dx: ParamValue::Number(0.0), dy: ParamValue::Number(-0.3) }, target: None, ..lane.points[0].clone() });
        lane.shapes.push(civil_engine::subassembly::ShapeTemplate { rme: Vec::new(), name: "Pave".into(), code: Some("Pave1".into()), points: vec!["Origin".into(), "E".into(), "D".into()], look: None });
        lane.save(&file).unwrap();
        app.corridor_open("Main Road");
        let codes = app.corridor_shape_codes();
        assert_eq!(codes.iter().map(|c| (c.code.as_str(), c.top)).collect::<Vec<_>>(), [("Pave1", true)]);
        assert_eq!(opened(&app).hatch, HatchShow::Top);
        assert!(!app.corridor.dirty());
        app.corridor_set_hatch(HatchShow::None);
        assert!(app.corridor.dirty(), "a hatch choice alone is an edit");
        app.corridor_revert();
        assert_eq!(opened(&app).hatch, HatchShow::Top);
        app.corridor_set_hatch(HatchShow::Custom(vec!["PAVE1".into()]));
        assert!(app.corridor_request_save(), "{:?}", app.status);
        assert_eq!(CorridorStyles::load(&proj.dir).hatch_of("Main Road"), HatchShow::Custom(vec!["PAVE1".into()]));
        assert_eq!(CorridorStyles::load(&proj.dir).hatch_of("Side Road"), HatchShow::Top, "only this corridor");
        assert!(civil_engine::corridor_state::read(&proj.dir, "Main Road").out_of_date.is_some(), "its rebuild redraws the hatches");
        assert!(!app.corridor.dirty());
        assert_eq!(opened(&app).hatch, HatchShow::Custom(vec!["PAVE1".into()]), "reopened from the file");
        // The ticks follow a region edit: Narrow has no shapes.
        assert_eq!(app.corridor_shape_codes().len(), 1);
        app.corridor.open.as_mut().unwrap().edit.regions[0].assembly = "Narrow".into();
        assert!(app.corridor_shape_codes().is_empty(), "read again for the edited regions");
        app.corridor_revert();
        assert_eq!(app.corridor_shape_codes().len(), 1);
    }

    /// The Plan hatch panel's Custom button turns a preset into its ticks.
    #[test]
    fn custom_starts_from_the_shapes_a_preset_shows() {
        let code = |c: &str, top: bool| ShapeCode { code: c.into(), looks: vec![None], top };
        let codes = [code("Pave 1", true), code("Base", false), code("Curb", true)];
        assert_eq!(custom_from(&codes, &HatchShow::Top), Some(HatchShow::Custom(vec!["PAVE_1".into(), "CURB".into()])));
        assert_eq!(custom_from(&codes, &HatchShow::All), Some(HatchShow::Custom(vec!["PAVE_1".into(), "BASE".into(), "CURB".into()])));
        assert_eq!(custom_from(&codes, &HatchShow::None), None, "nothing shown: no empty Custom");
        assert_eq!(custom_from(&[], &HatchShow::Top), None);
        assert_eq!(hatch_of_ticks(&[("Base".into(), false)]), HatchShow::None);
    }

    /// Batch 12 (B23): the wheel over the section preview scrolls the page
    /// unless Ctrl is held or the preview was clicked.
    #[test]
    fn the_wheel_scrolls_the_page_until_ctrl_or_a_click_in_the_preview() {
        // A plain wheel over the preview is the page's.
        assert_eq!(preview_wheel_zoom(true, false, -40.0, 1.0), None);
        assert_eq!(preview_wheel_zoom(true, false, 40.0, 1.0), None);
        // Ctrl + wheel: egui hands it over as a zoom factor, with no scroll.
        assert_eq!(preview_wheel_zoom(true, false, 0.0, 1.25), Some(1.25));
        assert_eq!(preview_wheel_zoom(true, false, 0.0, 0.5), Some(0.5));
        // After a click in it the plain wheel zooms, as it did before.
        let z = preview_wheel_zoom(true, true, -40.0, 1.0).unwrap();
        assert!((z - (-0.16f64).exp()).abs() < 1e-6, "{z}");
        assert!(preview_wheel_zoom(true, true, 40.0, 1.0).unwrap() > 1.0);
        assert_eq!(preview_wheel_zoom(true, true, 0.0, 1.0), None, "no turn, no zoom");
        // Never when the pointer is somewhere else.
        assert_eq!(preview_wheel_zoom(false, true, -40.0, 1.25), None);

        // Armed by a press in it, kept while the pointer stays, dropped
        // when it leaves; it starts off.
        assert!(!Preview::default().wheel_armed);
        assert!(!preview_wheel_armed(false, true, false), "hovering alone does not arm");
        assert!(preview_wheel_armed(false, true, true), "a press in it arms");
        assert!(preview_wheel_armed(true, true, false), "it stays armed while the pointer is over it");
        assert!(!preview_wheel_armed(true, false, false), "leaving disarms");
        assert!(!preview_wheel_armed(false, false, true));
    }

    /// Hunt 5: every station of the Corridor tab read `0+050.00` but the
    /// section preview's own box (`50.00`) and the split and merge notes
    /// (`Split at 50`). They read as stations now.
    #[test]
    fn the_section_station_box_and_the_notes_read_as_stations() {
        use crate::hunt5_tests::{value_of, Headless};
        let root = TempDir::new("cor-tab-station-text");
        let mut app = app(root.path());
        app.start_on(Some(crate::composer::StartTab::Corridor), Some("Main Road"), Some(50.0));
        let mut h = Headless::new();
        h.settle(&mut app, 4);
        assert_eq!(value_of("Section station").as_deref(), Some("0+050.00"));
        assert!(h.texts.iter().any(|t| t == "0+050.00"), "the box paints the station: {:?}", h.texts);
        assert!(!h.texts.iter().any(|t| t == "50.00"), "{:?}", h.texts);
        assert!(app.corridor_split(50.0));
        assert!(status(&app).1.starts_with("Split at 0+050.00:"), "{}", status(&app).1);
    }
}
