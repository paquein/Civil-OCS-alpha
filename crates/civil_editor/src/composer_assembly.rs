// SPDX-License-Identifier: GPL-3.0-only
//! The composer's Assembly tab (phase 5a): the assemblies folder, the pieces
//! stacked from the centreline, each piece's side, attach point, values and
//! Mirror, and the live section they place.
//!
//! The tab lists the `.json` assemblies in `<library>/assemblies/` and the
//! library's subassemblies. A piece is a subassembly appended to the stack;
//! it attaches to a feature-line point a piece before it placed (or the
//! centreline, `Origin`). The section is resolved through the engine's
//! [`AssemblyFile`] and placed with no ground, so a point with a surface
//! rule is left out until a corridor has ground. Save writes the assembly to
//! its file in `assemblies/`; closing the window, opening another assembly
//! or starting a new one with edits that are not saved asks Save, Discard or
//! Cancel first.
//!
//! Phase 5b, part 1: **Save to Project** (in the action row beside Save, when
//! a project is open) copies the saved library assembly and
//! the subassemblies it uses into the project (`--project`), and an **Update**
//! is offered, naming the changed pieces, when the library differs from a
//! copy. Nothing updates on its own. Project copies are read-only: they are
//! listed, never opened for editing (plan question 3). Insert in the drawing
//! is `RD_ASSEMBLYINSERT`: each copy's **Insert in Drawing** asks the plugin
//! to start it in OCS (`civil_engine::composer_import::write_run`).

use crate::control::{self, Kind, Named as _};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use civil_engine::corridor::{Placed, Side, ORIGIN};
use civil_engine::subassembly::{AssemblyFile, HandleKind, ParamHandle, Parameter, ParameterValue, PCodeLibrary, Piece, PieceGeometry, Subassembly, Unmatched, ASSEMBLY_VERSION};
use civil_engine::project::Project;
use civil_engine::project_assemblies::{used_by_text, AssemblyUse, CopyState, CopyStatus, RecordKind, UpdateReport};
use civil_engine::Point;
use eframe::egui::{self, Align2, FontId, RichText, Sense};

use super::assign::{self, read_value, ValueEdit};
use super::delete::{quoted, DefKind, LibDelete};
use super::looks;
use super::{param_types, scan_library, section, Camera, ComposerApp, LibraryEntry, Status, UnsavedClick, FIT_MARGIN, POINT_RADIUS};
use crate::theme;
use crate::ui_kit;

#[path = "composer_browse.rs"]
mod browse;
#[path = "composer_assembly_rename.rs"]
mod asm_rename;

/// The folder under the library that holds the assembly files.
const ASSEMBLIES: &str = "assemblies";

/// How long **Insert in Drawing** waits for OCS to take the request before
/// it is withdrawn (the plugin looks every quarter second).
const INSERT_WAIT: std::time::Duration = std::time::Duration::from_secs(4);

/// An Insert in Drawing request that OCS has not taken yet: its run file,
/// when it was written and the project copy it names.
#[derive(Debug)]
pub(super) struct InsertAsked {
    file: PathBuf,
    at: std::time::Instant,
    name: String,
}

/// The Assembly tab's state.
pub(super) struct AssemblyState {
    /// The `.json` files in `<library>/assemblies/`.
    entries: Vec<LibraryEntry>,
    /// Why the assemblies folder could not be read.
    error: Option<String>,
    /// The open assembly and the file it came from.
    open: Option<OpenAssembly>,
    /// The library's subassemblies, loaded on refresh for the section.
    subs: Vec<Subassembly>,
    /// Why a subassembly file could not be read; the others still load.
    subs_error: Option<String>,
    /// The placed section, rebuilt after an edit.
    section: Option<Result<Placed, String>>,
    /// Each placed piece's points, links and shapes (with the section),
    /// for hovering and clicking in the view (F4.2).
    geometry: Vec<PieceGeometry>,
    /// The piece under the pointer in the view.
    hover: Option<usize>,
    /// What the last swap could only guess (F4.3's Check strip).
    check: Vec<Unmatched>,
    /// The library list's section thumbnails by subassembly name (F4.6),
    /// drawn once per refresh; `None` is one that cannot be placed alone.
    thumbs: HashMap<String, Option<looks::Thumb>>,
    /// The subassembly the last swap put in, for Save as new's name.
    last_swap: Option<String>,
    /// The Save as new name box, while it is open.
    save_as: Option<String>,
    /// The Rename box beside the open assembly's name, while it is open
    /// (`composer_assembly_rename.rs`).
    rename: Option<super::rename::Rename>,
    /// The piece the view's right-click menu is for.
    menu_piece: Option<usize>,
    /// The piece being dragged to a ring in the view (F4.4).
    moving: Option<usize>,
    /// The selected piece's drag handles, read once per edit (F4.5).
    handles: Option<(usize, Vec<ParamHandle>)>,
    /// A handle being dragged: the handle as it was when grabbed, where the
    /// drag started (section metres), and the drag's number (its Undo key).
    handle_drag: Option<(ParamHandle, (f64, f64), u64)>,
    drags: u64,
    /// The piece the Selection panel edits.
    selected: Option<usize>,
    camera: Camera,
    /// Fit the section on the next frame, and whether the first fit is done.
    fit_requested: bool,
    fitted: bool,
    fit_size: egui::Vec2,
    camera_touched: bool,
    /// A piece was just added: scroll the right panel to its fields, and
    /// refit the view only if the section has left it.
    scroll_to_piece: bool,
    check_view: bool,
    /// The row the pieces table last scrolled to.
    table_scrolled: Option<usize>,
    /// The selected piece's value boxes, kept between frames so a value
    /// that does not read yet stays typed with its reason beside it.
    value_edits: HashMap<String, ValueEdit>,
    /// The piece `value_edits` belongs to; picking another piece starts the
    /// boxes fresh.
    value_piece: Option<usize>,
    /// The unsaved-edits ask and what it goes on to do.
    ask: Option<Ask>,
    /// The New assembly name box.
    new_name: String,
    /// The Assemblies list's filter, and the Add piece list's.
    filter: String,
    add_filter: String,
    /// The project the copies go to; `None` when the window has no project.
    project: Option<Project>,
    /// The project's assembly copies against the library.
    offers: Vec<CopyOffer>,
    /// The corridors that build with the open assembly (F4.7's Used by
    /// line), with the assembly name they were read for; read once per
    /// refresh, not every frame.
    used_by: Option<(String, Vec<AssemblyUse>)>,
    /// The file a Copy assembly… writes at Save, and the assembly copied.
    copy_of: Option<(PathBuf, String)>,
    /// Undo and Redo: piece edits on the open assembly, and assembly
    /// definitions marked for delete (`composer_delete.rs`).
    undo: Vec<AsmStep>,
    redo: Vec<AsmStep>,
    /// Browse Subassemblies, while its window is open.
    browse: Option<browse::BrowseState>,
    /// A subassembly picked to place: the view waits for a click on a ring.
    placing: Option<String>,
}

/// One step of the Assembly tab's history.
#[derive(Debug)]
enum AsmStep {
    /// The open assembly before an edit. `key` merges the keystrokes typed
    /// into one value box into one step.
    Edit { file: PathBuf, before: AssemblyFile, selected: Option<usize>, key: Option<String> },
    /// An assembly marked for delete, with what was open, so Undo puts it
    /// back as it was.
    Delete(LibDelete, Option<Box<OpenAssembly>>),
}

/// One project copy and how it stands against the library.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CopyOffer {
    /// The assembly copy's name.
    name: String,
    /// Records (assembly, then subassemblies it uses) the library has changed.
    newer: Vec<String>,
    /// Names of the records whose library file is gone; the copy keeps
    /// them, so they are in the project only.
    gone: Vec<String>,
    /// Records whose library file cannot be read, so Update cannot use it.
    unreadable: Vec<String>,
    /// Whether Update would refuse: the library's assembly file, or a piece
    /// it still names, cannot be read. A damaged file no longer named is
    /// not in the way.
    blocked: bool,
    /// Why the copy cannot be read, if it cannot.
    error: Option<String>,
}

fn record_label(status: &CopyStatus) -> String {
    match status.kind {
        RecordKind::Assembly => format!("assembly {}", status.name),
        RecordKind::Subassembly => format!("piece {}", status.name),
    }
}

/// The subassemblies the library's assembly `name` uses, when its file can
/// be read: what an Update would write into a copy that cannot say itself.
fn library_assembly_pieces(library: &Path, name: &str) -> Vec<String> {
    let Ok(entries) = scan_library(&library.join(ASSEMBLIES)) else { return Vec::new() };
    let entry = entries.iter().find(|e| e.label == name).or_else(|| entries.iter().find(|e| e.label.eq_ignore_ascii_case(name)));
    entry
        .and_then(|e| AssemblyFile::load(&e.file).ok())
        .map(|file| file.pieces.into_iter().map(|p| p.subassembly).collect())
        .unwrap_or_default()
}

/// How each of the project's assembly copies stands against `library`.
fn copy_offers(project: &Project, library: &Path) -> Vec<CopyOffer> {
    let status = project.assembly_copy_status(library);
    project
        .assembly_copies()
        .into_iter()
        .map(|name| {
            let mut offer = CopyOffer { name: name.clone(), newer: Vec::new(), gone: Vec::new(), unreadable: Vec::new(), blocked: false, error: None };
            // What Update would write: the pieces the library's assembly names.
            let library_pieces = library_assembly_pieces(library, &name);
            // A damaged copy cannot name its pieces; the library's assembly
            // says what Update would write, and Update repairs it.
            let subs: Vec<String> = match project.load_assembly_copy(&name) {
                Ok((_, subs)) => subs.into_iter().map(|s| s.name).collect(),
                Err(error) => {
                    offer.error = Some(error.to_string());
                    library_pieces.clone()
                }
            };
            for s in &status {
                let mine = match s.kind {
                    RecordKind::Assembly => s.name.eq_ignore_ascii_case(&name),
                    RecordKind::Subassembly => subs.iter().any(|b| b.eq_ignore_ascii_case(&s.name)),
                };
                if !mine {
                    continue;
                }
                match s.state {
                    CopyState::Newer => offer.newer.push(record_label(s)),
                    CopyState::Gone => offer.gone.push(s.name.clone()),
                    CopyState::Unreadable => offer.unreadable.push(record_label(s)),
                    CopyState::Current => {}
                }
            }
            offer.blocked = status.iter().any(|s| {
                s.state == CopyState::Unreadable
                    && match s.kind {
                        RecordKind::Assembly => s.name.eq_ignore_ascii_case(&name),
                        RecordKind::Subassembly => library_pieces.iter().any(|b| b.eq_ignore_ascii_case(&s.name)),
                    }
            });
            offer
        })
        .collect()
}

/// The note under a project copy whose library files are gone. It is a
/// fact, not a fault: the copy keeps working. It reads as one (B22; it was
/// "Not in the library any more: assembly Basic Road, piece Daylight").
fn project_only_note(gone: &[String]) -> Option<String> {
    (!gone.is_empty()).then(|| format!("Project only (not in your library): {}", gone.join(", ")))
}

/// What a save or update did, in a sentence for the status line.
fn report_text(verb: &str, name: &str, report: &UpdateReport) -> String {
    let mut text = if report.updated.is_empty() {
        format!("{verb} {name}: nothing changed")
    } else {
        let list: Vec<String> = report.updated.iter().map(record_label).collect();
        format!("{verb} {name}: {}", list.join(", "))
    };
    if !report.gone.is_empty() {
        let list: Vec<String> = report.gone.iter().map(record_label).collect();
        text.push_str(&format!(". Library file gone, copy kept: {}", list.join(", ")));
    }
    if !report.corridors.is_empty() {
        text.push_str(&format!(
            ". Corridors using it, now out of date: {} (an open drawing rebuilds those set to rebuild after a save; the rest wait for {} in OCS)",
            report.corridors.join(", "),
            crate::ocs_path::REBUILD.label()
        ));
    }
    text
}

impl Default for AssemblyState {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            error: None,
            open: None,
            subs: Vec::new(),
            subs_error: None,
            section: None,
            geometry: Vec::new(),
            hover: None,
            check: Vec::new(),
            thumbs: HashMap::new(),
            used_by: None,
            last_swap: None,
            save_as: None,
            rename: None,
            menu_piece: None,
            moving: None,
            handles: None,
            handle_drag: None,
            drags: 0,
            selected: None,
            camera: Camera { center: Point::new(0.0, 0.0), scale: 1.0 },
            fit_requested: false,
            fitted: false,
            fit_size: egui::Vec2::ZERO,
            camera_touched: false,
            scroll_to_piece: false,
            check_view: false,
            table_scrolled: None,
            value_edits: HashMap::new(),
            value_piece: None,
            ask: None,
            new_name: String::new(),
            filter: String::new(),
            add_filter: String::new(),
            project: None,
            offers: Vec::new(),
            copy_of: None,
            undo: Vec::new(),
            redo: Vec::new(),
            browse: None,
            placing: None,
        }
    }
}

/// An assembly open in the window, and its file as it was loaded or saved.
#[derive(Debug)]
struct OpenAssembly {
    file: PathBuf,
    assembly: AssemblyFile,
    saved: AssemblyFile,
}

impl OpenAssembly {
    fn dirty(&self) -> bool {
        self.assembly != self.saved
    }
}

/// What the Assembly tab's unsaved-edits ask goes on to do.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Ask {
    Close,
    Open(PathBuf),
    /// Start a new assembly with this name.
    New(String),
    /// Open a copy of the open assembly under this name.
    Copy(String),
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

/// The subassembly called `name`: exact spelling first, then ignoring case
/// when exactly one matches, as `AssemblyFile::resolve_with` finds it.
pub(super) fn find_subassembly<'a>(subs: &'a [Subassembly], name: &str) -> Option<&'a Subassembly> {
    if let Some(found) = subs.iter().find(|sub| sub.name == name) {
        return Some(found);
    }
    let mut folded = subs.iter().filter(|sub| sub.name.eq_ignore_ascii_case(name));
    match (folded.next(), folded.next()) {
        (Some(found), None) => Some(found),
        _ => None,
    }
}

/// The points a piece at `index` may attach to: `Origin` and every feature
/// line the pieces before it place, in placement order. Read from the engine
/// by resolving the prefix of the same file, so the list is exactly what
/// `resolve_with` will accept.
fn attach_choices(file: &AssemblyFile, index: usize, subs: &[Subassembly], codes: &PCodeLibrary) -> Vec<String> {
    let mut out = vec![ORIGIN.to_owned()];
    if index == 0 || index > file.pieces.len() {
        return out;
    }
    let prefix = AssemblyFile { version: file.version, name: file.name.clone(), pieces: file.pieces[..index].to_vec() };
    let Ok(assembly) = prefix.resolve_with(subs, codes) else { return out };
    for component in &assembly.components {
        for point in &component.points {
            if !out.iter().any(|name| name == &point.name) {
                out.push(point.name.clone());
            }
        }
    }
    out
}

/// The attach list as the user reads it: `EOP_R2 (piece 2)` names the piece
/// that places the point. The stored value stays the bare name (`choices`).
fn attach_label(name: &str, index: usize, file: &AssemblyFile, subs: &[Subassembly], codes: &PCodeLibrary) -> String {
    if name == ORIGIN {
        return name.to_owned();
    }
    // The first prefix that lists the name is the piece that places it.
    for count in 1..=index {
        if attach_choices(file, count, subs, codes).iter().any(|point| point == name) {
            return format!("{name} (piece {count})");
        }
    }
    name.to_owned()
}

/// The number a piece gives `parameter`: its own value when it names it,
/// else the subassembly's default. Value names match exactly, as the engine
/// reads them. `None` when that value is an expression. The tests use it;
/// the panel shows the text as written.
#[cfg(test)]
fn effective_value(piece: &Piece, parameter: &Parameter) -> Option<f64> {
    piece.values.iter().find(|value| value.name == parameter.name).map_or(parameter.value.as_number(), |value| value.value.as_number())
}

/// The value the piece uses for `parameter`, as the file writes it (a
/// number or an expression).
fn effective_text<'a>(piece: &'a Piece, parameter: &'a Parameter) -> &'a ParameterValue {
    piece.values.iter().find(|value| value.name == parameter.name).map_or(&parameter.value, |value| &value.value)
}

/// Set the piece's value for the parameter called `name` (its spelling as
/// the subassembly declares it), adding it when the piece does not have it.
fn set_value(piece: &mut Piece, name: &str, value: ParameterValue) {
    match piece.values.iter_mut().find(|v| v.name == name) {
        Some(slot) => slot.value = value,
        None => piece.values.push(Parameter::new(name, value)),
    }
}

/// Read a piece value box and, when it reads, put it on the piece. The
/// piece's other values are applied, as the section resolves them. Returns
/// the value read, or why the text does not read (the piece is unchanged).
fn apply_piece_value(
    piece: &mut Piece,
    parameter: &Parameter,
    sub: &Subassembly,
    text: &str,
) -> Result<ParameterValue, String> {
    let value = read_value(text, sub, &parameter.name, &piece.values)?;
    if value != *effective_text(piece, parameter) {
        set_value(piece, &parameter.name, value.clone());
    }
    Ok(value)
}

/// A piece value box's id, so a test can type into it as the panel draws it.
fn piece_value_box(index: usize, name: &str) -> egui::Id {
    egui::Id::new(("composer-piece-value", index, name))
}

/// The side a piece is assigned to, in the panel's words.
fn side_label(side: Option<Side>) -> &'static str {
    match side {
        None => "As the subassembly",
        Some(Side::Right) => "Right",
        Some(Side::Left) => "Left",
    }
}

/// Draw a placed section: materials, links, then points with their names.
pub(super) fn paint_section(painter: &egui::Painter, camera: Camera, rect: egui::Rect, placed: &Placed) {
    let screen = |x: f64, y: f64| camera.world_to_screen(Point::new(y, x), rect);
    // Materials first, so the links and names read over them. The fill
    // carries no stroke: a stroked path's miter join at the very acute
    // angle of a thin pavement shape would shoot a spike far past it.
    // Each shape in its own F3 colour (F4.6), as the plan hatch and the
    // section views show it.
    for (i, (_, _, outline)) in placed.shapes.iter().enumerate() {
        let points: Vec<egui::Pos2> = outline.iter().map(|(x, y)| screen(*x, *y)).collect();
        if points.len() >= 3 {
            let (fill, edge) = looks::shape_paint(looks::placed_shape_colour(placed, i));
            painter.add(theme::filled_polygon(&points, fill));
            for i in 0..points.len() {
                painter.line_segment([points[i], points[(i + 1) % points.len()]], edge);
            }
        }
    }
    for (from, to) in &placed.links {
        let (Some((_, ax, ay)), Some((_, bx, by))) = (placed.points.get(*from), placed.points.get(*to)) else {
            continue;
        };
        painter.line_segment([screen(*ax, *ay), screen(*bx, *by)], egui::Stroke::new(2.0, theme::PRIMARY));
    }
    // Every point keeps its marker. A name goes where it is clear of the
    // other names and of the other markers: above right first, then below
    // right, above left, below left. A name with no clear place, or one that
    // would not fit in the view, is left out; zooming in brings it back.
    let marks: Vec<egui::Pos2> = placed.points.iter().map(|(_, x, y)| screen(*x, *y)).collect();
    for at in &marks {
        painter.circle_filled(*at, POINT_RADIUS, theme::POINT);
    }
    let mut labels: Vec<egui::Rect> = Vec::new();
    for (n, (name, ..)) in placed.points.iter().enumerate() {
        let at = marks[n];
        let galley = painter.layout_no_wrap(name.clone(), FontId::monospace(10.0), theme::TEXT_DIM);
        let size = galley.size();
        let spots = [egui::vec2(6.0, -4.0 - size.y), egui::vec2(6.0, 4.0), egui::vec2(-6.0 - size.x, -4.0 - size.y), egui::vec2(-6.0 - size.x, 4.0)];
        let clear = |label: &egui::Rect| {
            rect.contains_rect(*label)
                && !labels.iter().any(|other| other.expand(3.0).intersects(*label))
                && !marks.iter().enumerate().any(|(m, mark)| m != n && label.expand(POINT_RADIUS).contains(*mark))
        };
        let Some(label) = spots.iter().map(|d| egui::Rect::from_min_size(at + *d, size)).find(clear) else { continue };
        labels.push(label);
        painter.galley(label.min, galley, theme::TEXT_DIM);
    }
}

/// A camera framing the section, with room at the sides for the point labels.
fn fit_section(placed: &Placed, rect: egui::Rect) -> Camera {
    let side = (FIT_MARGIN + LABEL_ROOM).min(rect.width() * 0.2);
    let top = FIT_MARGIN.min(rect.height() * 0.2);
    Camera::fit_margins(section_bounds(placed), rect, egui::vec2(side, top))
}

/// True when the section's box, with the label room, is inside `rect`.
fn section_in_view(placed: &Placed, camera: Camera, rect: egui::Rect) -> bool {
    let Some((min, max)) = section_bounds(placed) else { return true };
    let a = camera.world_to_screen(min, rect);
    let b = camera.world_to_screen(max, rect);
    let view = rect.shrink2(egui::vec2(LABEL_ROOM, 0.0));
    view.contains(a) && view.contains(b)
}

/// The room a point label needs beyond the section's outermost point.
const LABEL_ROOM: f32 = 60.0;

/// The bounds of the placed section, the origin always included.
pub(super) fn section_bounds(placed: &Placed) -> Option<(Point, Point)> {
    let mut points = placed.points.iter().map(|(_, x, y)| (*x, *y));
    let (mut min_x, mut min_y) = points.next()?;
    let (mut max_x, mut max_y) = (min_x, min_y);
    for (x, y) in points {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let (min_x, max_x) = (min_x.min(0.0), max_x.max(0.0));
    let (min_y, max_y) = (min_y.min(0.0), max_y.max(0.0));
    Some((Point::new(min_y, min_x), Point::new(max_y, max_x)))
}

// ---------------------------------------------------------------------------
// The state's work
// ---------------------------------------------------------------------------

impl AssemblyState {
    /// Rescan the assemblies folder and reload the subassemblies the section
    /// places. The composed library's own refresh calls it.
    fn refresh(&mut self, library: &Path) {
        match scan_library(&library.join(ASSEMBLIES)) {
            Ok(entries) => {
                self.entries = entries;
                self.error = None;
            }
            Err(error) => {
                self.entries.clear();
                self.error = Some(error);
            }
        }
        self.subs.clear();
        self.thumbs.clear();
        self.subs_error = None;
        match scan_library(library) {
            Ok(entries) => {
                for entry in entries {
                    match Subassembly::load(&entry.file) {
                        Ok(sub) => self.subs.push(sub),
                        Err(error) => {
                            self.subs_error.get_or_insert_with(|| error.to_string());
                        }
                    }
                }
            }
            Err(error) => self.subs_error = Some(error),
        }
        self.section = None;
    }

    fn dirty(&self) -> bool {
        self.open.as_ref().is_some_and(OpenAssembly::dirty)
    }

    /// The section, resolved and placed once per edit: `None` when no
    /// assembly is open.
    fn ensure_section(&mut self, codes: &PCodeLibrary) {
        if self.section.is_some() || self.open.is_none() {
            return;
        }
        let Some(open) = &self.open else { return };
        let placed = open
            .assembly
            .resolve_with(&self.subs, codes)
            .and_then(|assembly| assembly.place(None))
            .map_err(|error| error.to_string());
        self.geometry = if placed.is_ok() { open.assembly.piece_geometry(&self.subs, codes).unwrap_or_default() } else { Vec::new() };
        self.section = Some(placed);
    }

    /// The placed points of the piece being moved and of what hangs off it:
    /// not rings it may be dropped on.
    fn moving_points(&self) -> Vec<String> {
        let Some(m) = self.moving else { return Vec::new() };
        let Some(open) = &self.open else { return Vec::new() };
        let mut block = vec![m];
        for (j, p) in open.assembly.pieces.iter().enumerate().skip(m + 1) {
            let a = p.attach.as_deref().unwrap_or(ORIGIN);
            if self.geometry.iter().any(|g| block.contains(&g.piece) && g.points.iter().any(|(n, ..)| n == a)) {
                block.push(j);
            }
        }
        self.geometry.iter().filter(|g| block.contains(&g.piece)).flat_map(|g| g.points.iter().map(|(n, ..)| n.clone())).collect()
    }

    /// A piece as the view's hover tag names it: `2  Curb (mirrored)`.
    fn piece_label(&self, i: usize) -> String {
        let Some(p) = self.open.as_ref().and_then(|o| o.assembly.pieces.get(i)) else { return String::new() };
        format!("{}  {}{}", i + 1, p.subassembly, if p.mirror { " (both sides)" } else { "" })
    }

    /// Drop the placed section so the next frame resolves it again.
    fn invalidate(&mut self) {
        self.section = None;
        self.handles = None;
    }

    /// Forget edits that are being discarded, so the ask's next step does
    /// not ask about them again.
    fn discard_edits(&mut self) {
        if let Some(open) = &mut self.open {
            open.saved = open.assembly.clone();
        }
    }

    /// Remember the open assembly before an edit, for Undo. Keystrokes in
    /// one value box (the same `key`) make one step.
    fn record_edit(&mut self, key: Option<String>) {
        let Some(open) = &self.open else { return };
        let before = open.assembly.clone();
        self.push_edit(before, key);
    }

    /// As [`Self::record_edit`], with the assembly as it was before an edit
    /// already made.
    fn push_edit(&mut self, before: AssemblyFile, key: Option<String>) {
        let Some(open) = &self.open else { return };
        if key.is_some() {
            if let Some(AsmStep::Edit { file, key: last, .. }) = self.undo.last() {
                if *file == open.file && *last == key {
                    self.redo.clear();
                    return;
                }
            }
        }
        self.undo.push(AsmStep::Edit { file: open.file.clone(), before, selected: self.selected, key });
        self.redo.clear();
    }

    /// Another assembly opened: the old one's edit steps cannot apply to it.
    /// Deletes stay undoable. A Rename box open on the old one closes.
    fn forget_edits(&mut self) {
        self.rename = None;
        self.undo.retain(|step| matches!(step, AsmStep::Delete(..)));
        self.redo.retain(|step| matches!(step, AsmStep::Delete(..)));
    }
}

impl ComposerApp {
    /// Rescan `<library>/assemblies/` and reload the subassemblies. Called
    /// from the window's own refresh, so the Refresh button and a
    /// subassembly Save both reach the section.
    pub(super) fn assembly_refresh(&mut self) {
        self.assembly.refresh(&self.library);
        // Definitions marked for delete are gone from the lists until Undo.
        let delete = &self.delete;
        self.assembly.entries.retain(|entry| !delete.marked(&entry.file));
        self.assembly.subs.retain(|sub| !delete.marked_name(DefKind::Subassembly, &sub.name));
        self.project_refresh();
        // The Corridor tab's slots come from the project's assembly copies.
        self.corridor_refresh();
    }

    /// Give the window the project it saves assembly copies into.
    pub fn set_project(&mut self, dir: Option<PathBuf>) {
        let make = |dir: PathBuf| {
            let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            Project::new(name, dir)
        };
        self.corridor_set_project(dir.clone().map(make));
        self.assembly.project = dir.map(make);
        self.project_refresh();
    }

    /// Re-read how the project's copies stand against the library.
    fn project_refresh(&mut self) {
        self.assembly.used_by = None;
        self.assembly.offers = match &self.assembly.project {
            Some(project) => copy_offers(project, &self.library),
            None => Vec::new(),
        };
    }

    /// The corridors' regions changed (a corridor was saved): the Used by
    /// line is read again.
    pub(super) fn assembly_forget_uses(&mut self) {
        self.assembly.used_by = None;
    }

    /// The library's subassemblies by name, for the Corridor tab's Swap a
    /// piece list.
    pub(super) fn assembly_library_subassemblies(&self) -> Vec<String> {
        self.assembly.subs.iter().map(|s| s.name.clone()).collect()
    }

    /// F4.7: the corridors, and their regions, that build with the open
    /// assembly. Empty with no project or nothing open.
    pub(super) fn assembly_used_by(&mut self) -> Vec<AssemblyUse> {
        let (Some(project), Some(open)) = (&self.assembly.project, &self.assembly.open) else { return Vec::new() };
        let name = &open.assembly.name;
        if let Some((_, uses)) = self.assembly.used_by.as_ref().filter(|(n, _)| n == name) {
            return uses.clone();
        }
        let uses = project.assembly_uses(name);
        self.assembly.used_by = Some((name.clone(), uses.clone()));
        uses
    }

    /// Whether **Save and update the corridors** has something to bring
    /// in: unsaved edits, or a saved library assembly newer than the
    /// project's copy.
    pub(super) fn assembly_can_update_corridors(&self) -> bool {
        let Some(open) = &self.assembly.open else { return false };
        let stem = open.file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        open.dirty() || !open.file.exists() || self.assembly.offers.iter().any(|o| o.name.eq_ignore_ascii_case(&stem) && (!o.newer.is_empty() || o.error.is_some()))
    }

    /// F4.7 **Save and update the corridors**: Save, then the project's
    /// copy is updated from the library through the version history, which
    /// marks the corridors that use it out of date. An open drawing
    /// rebuilds them unless auto rebuild is paused (F2). Returns whether
    /// both were done.
    pub(super) fn assembly_save_and_update(&mut self) -> bool {
        let Some(open) = &self.assembly.open else {
            self.status = Some(Status::error("Open an assembly first."));
            return false;
        };
        let stem = open.file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if (open.dirty() || !open.file.exists()) && !self.assembly_request_save() {
            return false;
        }
        let Some(project) = &self.assembly.project else {
            self.status = Some(Status::error("Saved. There is no project to update: the composer was started without one."));
            return false;
        };
        let has_copy = project.assembly_copies().iter().any(|c| c.eq_ignore_ascii_case(&stem));
        let result = if has_copy {
            civil_engine::history::apply_assembly_update(project, &self.library, &stem).map(|recorded| recorded.applied)
        } else {
            project.save_assembly_copy(&self.library, &stem).map_err(|e| e.to_string())
        };
        let done = match result {
            Ok(report) => {
                let mut text = report_text("Saved and updated", &stem, &report);
                if !report.corridors.is_empty() && !civil_engine::update::auto_rebuild_on(&project.dir) {
                    text.push_str(". Auto rebuild is paused: they wait for Resume or Rebuild now");
                }
                self.status = Some(Status::info(text));
                true
            }
            Err(error) => {
                self.status = Some(Status::error(format!("Saved to the library, but the project's copy was not updated: {error}")));
                false
            }
        };
        self.project_refresh();
        // The Corridor tab reads its slots from the copy just written.
        self.corridor_refresh();
        done
    }

    /// Where the project keeps its read-only subassembly copies, when it has
    /// a project. A library rename refuses a file under it (`composer_rename`).
    pub(super) fn project_subassemblies_dir(&self) -> Option<PathBuf> {
        self.assembly.project.as_ref().map(|project| project.dir.join("composer").join("subassemblies"))
    }

    /// Follow a library subassembly's rename in the open assembly, in memory:
    /// the edited pieces and the saved copy both take the new name, so the
    /// assembly keeps placing and its unsaved state is unchanged. The section
    /// is placed again from the new name.
    pub(super) fn follow_subassembly_rename(&mut self, follows: impl Fn(&str) -> bool, new: &str) {
        let Some(open) = &mut self.assembly.open else { return };
        let OpenAssembly { assembly, saved, .. } = open;
        for piece in assembly.pieces.iter_mut().chain(saved.pieces.iter_mut()) {
            if follows(&piece.subassembly) {
                piece.subassembly = new.to_owned();
            }
        }
        self.assembly.section = None;
    }

    /// The open assembly and the file it came from, as the window has it
    /// (unsaved edits included), for the point-rename warning in
    /// `composer_rename`. `None` when no assembly is open.
    pub(super) fn open_assembly(&self) -> Option<(&std::path::Path, &AssemblyFile)> {
        self.assembly.open.as_ref().map(|open| (open.file.as_path(), &open.assembly))
    }

    /// The project's assembly copies that still name a subassembly called
    /// `name` (ignoring case). Copies are read-only, so a library rename can
    /// only list them for the Update button.
    pub(super) fn project_copies_using(&self, name: &str) -> Vec<String> {
        let Some(project) = &self.assembly.project else { return Vec::new() };
        project
            .assembly_copies()
            .into_iter()
            .filter(|copy| {
                project
                    .load_assembly_copy(copy)
                    .map(|(file, _)| file.pieces.iter().any(|piece| piece.subassembly.eq_ignore_ascii_case(name)))
                    .unwrap_or(false)
            })
            .collect()
    }

    /// Whether the action row's **Save to Project** can run, and why not
    /// when it can't; `None` with no project open (the button is then not
    /// drawn). The copy is made from the file: a new assembly has none
    /// until Save writes it, and a dirty one's edits are not in it.
    pub(super) fn assembly_project_save_state(&self) -> Option<(bool, &'static str)> {
        self.assembly.project.as_ref()?;
        Some(match &self.assembly.open {
            None => (false, "Open or start an assembly first"),
            Some(open) if open.dirty() || !open.file.exists() => {
                (false, "Save the assembly first: the copy is made from its file")
            }
            Some(_) => (true, ""),
        })
    }

    /// Save to Project: copy the open assembly's saved library file and its
    /// subassemblies into the project.
    pub(super) fn assembly_save_to_project(&mut self) {
        let (Some(project), Some(open)) = (&self.assembly.project, &self.assembly.open) else { return };
        if open.dirty() || !open.file.exists() {
            // A new assembly's file is written by Save; a dirty one has
            // edits the copy would not have.
            self.status = Some(Status::error("Save the assembly first: the project copy is made from its file."));
            return;
        }
        let stem = open.file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.status = Some(match project.save_assembly_copy(&self.library, &stem) {
            // The next step is an OCS command, not a window of this
            // program, so the line names its ribbon button.
            // Said while no corridor uses the copy; once one does, the
            // report names those corridors and there is nothing to create.
            Ok(report) if report.corridors.is_empty() => Status::info(format!("{}. {}", report_text("Saved to the project", &stem, &report), crate::ocs_path::CREATE_CORRIDOR.next_line())),
            Ok(report) => Status::info(report_text("Saved to the project", &stem, &report)),
            Err(error) => Status::error(format!("Cannot save to the project: {error}")),
        });
        self.project_refresh();
    }

    /// Update: rewrite the project copy from the library. Only ever run by
    /// the Update button.
    fn assembly_update_copy(&mut self, name: &str) {
        let Some(project) = &self.assembly.project else { return };
        // Through the version history: the corridors that use the copy are
        // marked out of date, and an open drawing rebuilds the ones set to
        // rebuild after a save (the one update model).
        self.status = Some(match civil_engine::history::apply_assembly_update(project, &self.library, name) {
            Ok(recorded) => Status::info(report_text("Updated", name, &recorded.applied)),
            Err(error) => Status::error(format!("Cannot update {name}: {error}")),
        });
        self.project_refresh();
    }

    // -----------------------------------------------------------------------
    // Deletes and history (composer_delete.rs asks; this side keeps the state)
    // -----------------------------------------------------------------------

    /// The library assemblies that use subassembly `stem` or `name` (its
    /// file stem and its own name, ignoring case): every assembly file not
    /// marked for delete, read as the window has it (the open one with its
    /// unsaved edits), and an open new assembly not saved yet.
    pub(super) fn assemblies_using_subassembly(&self, stem: &str, name: &str) -> Vec<String> {
        let uses = |file: &AssemblyFile| {
            file.pieces.iter().any(|p| p.subassembly.eq_ignore_ascii_case(stem) || p.subassembly.eq_ignore_ascii_case(name))
        };
        let open = self.assembly.open.as_ref();
        let mut out = Vec::new();
        let library = scan_library(&self.library.join(ASSEMBLIES)).unwrap_or_default();
        for entry in library.iter().filter(|entry| !self.delete.marked(&entry.file)) {
            let used = match open.filter(|open| open.file == entry.file) {
                Some(open) => uses(&open.assembly),
                None => AssemblyFile::load(&entry.file).map(|file| uses(&file)).unwrap_or(false),
            };
            if used {
                out.push(entry.label.clone());
            }
        }
        if let Some(open) = open.filter(|open| !library.iter().any(|entry| entry.file == open.file)) {
            if uses(&open.assembly) {
                out.push(format!("{} (open, not saved)", open.assembly.name));
            }
        }
        out
    }

    /// Whether the project holds its own copy of subassembly `name`.
    pub(super) fn project_has_subassembly_copy(&self, name: &str) -> bool {
        self.assembly
            .project
            .as_ref()
            .is_some_and(|project| project.subassembly_copies().iter().any(|copy| copy.eq_ignore_ascii_case(name)))
    }

    /// Whether the project holds a copy of assembly `name`.
    pub(super) fn project_copies_named(&self, name: &str) -> bool {
        self.assembly
            .project
            .as_ref()
            .is_some_and(|project| project.assembly_copies().iter().any(|copy| copy.eq_ignore_ascii_case(name)))
    }

    /// The project's corridors that build with an assembly called `name`,
    /// as the corridor's own assembly or a region's (ignoring case).
    pub(super) fn corridors_using_assembly_name(&self, name: &str) -> Vec<String> {
        let Some(project) = &self.assembly.project else { return Vec::new() };
        project
            .corridors()
            .into_iter()
            .filter(|c| {
                c.assembly.eq_ignore_ascii_case(name) || c.regions.iter().any(|r| r.assembly.eq_ignore_ascii_case(name))
            })
            .map(|c| c.name)
            .collect()
    }

    /// The open assembly's file, name and whether it has unsaved edits.
    pub(super) fn open_assembly_summary(&self) -> Option<(PathBuf, String, bool)> {
        self.assembly.open.as_ref().map(|open| (open.file.clone(), open.assembly.name.clone(), open.dirty()))
    }

    /// Mark an assembly deleted: it leaves the list, and the open assembly
    /// closes into the history step so Undo can bring it back.
    pub(super) fn assembly_mark_deleted(&mut self, delete: LibDelete) {
        let open = if self.assembly.open.as_ref().is_some_and(|open| open.file == delete.file) {
            self.assembly.forget_edits();
            self.assembly.selected = None;
            self.assembly.value_edits.clear();
            self.assembly.value_piece = None;
            self.assembly.invalidate();
            self.assembly.open.take().map(Box::new)
        } else {
            None
        };
        self.status = Some(Status::info(format!(
            "Assembly '{}' is marked for delete: Save removes it from assemblies/. Undo brings it back.",
            delete.name
        )));
        self.delete.pending.push(delete.clone());
        self.assembly.undo.push(AsmStep::Delete(delete, open));
        self.assembly.redo.clear();
        self.refresh();
    }

    /// Drop the delete steps `gone` says were carried out (or discarded).
    pub(super) fn assembly_forget_deletes(&mut self, gone: &dyn Fn(&LibDelete) -> bool) {
        self.assembly.undo.retain(|step| !matches!(step, AsmStep::Delete(d, _) if gone(d)));
        self.assembly.redo.retain(|step| !matches!(step, AsmStep::Delete(d, _) if gone(d)));
    }

    pub(super) fn assembly_can_undo(&self) -> bool {
        !self.assembly.undo.is_empty()
    }

    pub(super) fn assembly_can_redo(&self) -> bool {
        !self.assembly.redo.is_empty()
    }

    /// The Assembly tab's Undo (`undo`) or Redo: the last piece edit, or an
    /// assembly delete.
    pub(super) fn assembly_history(&mut self, undo: bool) {
        let step = if undo { self.assembly.undo.pop() } else { self.assembly.redo.pop() };
        let Some(step) = step else { return };
        let back = match step {
            AsmStep::Edit { file, before, selected, key } => {
                let Some(open) = self.assembly.open.as_mut().filter(|open| open.file == file) else { return };
                let current = std::mem::replace(&mut open.assembly, before);
                let count = open.assembly.pieces.len();
                let back = AsmStep::Edit { file, before: current, selected: self.assembly.selected, key };
                self.assembly.selected = selected.filter(|&i| i < count);
                self.assembly.value_edits.clear();
                self.assembly.value_piece = None;
                self.assembly.invalidate();
                self.status = None;
                back
            }
            AsmStep::Delete(delete, open) if undo => {
                // A subassembly it uses that is marked too must come back
                // first, or Save would leave the assembly a missing piece.
                let missing: Vec<String> = open
                    .as_ref()
                    .map(|open| open.assembly.pieces.clone())
                    .or_else(|| AssemblyFile::load(&delete.file).ok().map(|file| file.pieces))
                    .unwrap_or_default()
                    .into_iter()
                    .map(|piece| piece.subassembly)
                    .filter(|name| self.delete.marked_name(DefKind::Subassembly, name))
                    .collect();
                if !missing.is_empty() {
                    self.status = Some(Status::error(format!(
                        "Undo cannot bring '{}' back while {} {} marked for delete: undo that on the Subassembly tab first.",
                        delete.name,
                        quoted(&missing),
                        if missing.len() == 1 { "is" } else { "are" }
                    )));
                    self.assembly.undo.push(AsmStep::Delete(delete, open));
                    return;
                }
                self.delete.pending.retain(|d| d != &delete);
                let mut text = format!("'{}' is back in the assemblies list.", delete.name);
                if let Some(open) = open {
                    if self.assembly.open.is_none() {
                        self.assembly.open = Some(*open);
                        self.assembly.fit_requested = true;
                        self.assembly.fitted = false;
                        self.assembly.invalidate();
                        text = format!("'{}' is back, open as it was.", delete.name);
                    }
                }
                self.status = Some(Status::info(text));
                self.refresh();
                AsmStep::Delete(delete, None)
            }
            AsmStep::Delete(delete, _) => {
                let corridors = self.corridors_using_assembly_name(&delete.name);
                if !corridors.is_empty() {
                    self.status = Some(Status::error(format!(
                        "Redo cannot delete '{}': {} {} {} it.",
                        delete.name,
                        civil_engine::format::one_or(corridors.len(), "corridor", "corridors"),
                        quoted(&corridors),
                        civil_engine::format::one_or(corridors.len(), "uses", "use")
                    )));
                    self.assembly.redo.push(AsmStep::Delete(delete, None));
                    return;
                }
                let redo = std::mem::take(&mut self.assembly.redo);
                self.assembly_mark_deleted(delete);
                self.assembly.redo = redo;
                return;
            }
        };
        if undo {
            self.assembly.redo.push(back);
        } else {
            self.assembly.undo.push(back);
        }
    }

    /// Select piece `index`, as a pieces-table click (or a click in the
    /// view) does.
    pub(super) fn assembly_select(&mut self, index: Option<usize>) {
        self.assembly.selected = index;
    }

    /// The Delete key on the Assembly tab: remove the selected piece.
    pub(super) fn assembly_delete_key(&mut self) {
        match self.assembly.selected {
            Some(index) => self.assembly_remove_piece(index),
            None if self.assembly.open.is_some() => {
                self.status = Some(Status::info("Select a piece (a row in the pieces table) to remove it."));
            }
            None => {}
        }
    }

    /// Whether the Assembly tab has a file to save, for the Save button.
    pub(super) fn assembly_can_save(&self) -> bool {
        self.assembly.dirty()
    }

    /// Whether an assembly is open (clean or not).
    pub(super) fn assembly_is_open(&self) -> bool {
        self.assembly.open.is_some()
    }

    /// Whether editing the assembly would drop edits, for the title bar.
    /// The open assembly's name, for the window's title.
    pub(super) fn assembly_open_name(&self) -> Option<String> {
        self.assembly.open.as_ref().map(|open| open.assembly.name.clone())
    }

    pub(super) fn assembly_dirty(&self) -> bool {
        self.assembly.dirty()
    }

    /// Whether the Assembly tab's unsaved-edits ask is open.
    pub(super) fn assembly_ask_open(&self) -> bool {
        self.assembly.ask.is_some()
    }

    /// Fit the Assembly tab's section on the next frame (the Fit button).
    pub(super) fn assembly_request_fit(&mut self) {
        self.assembly.fit_requested = true;
    }

    /// On the way to closing the window: with unsaved assembly edits, open
    /// the ask and report that the close is waiting on it.
    pub(super) fn assembly_close_asked(&mut self) -> bool {
        if !self.assembly.dirty() {
            return false;
        }
        self.assembly.ask = Some(Ask::Close);
        true
    }

    /// The Assembly tab's tab key: while its ask is open, Enter saves and
    /// Esc cancels; reports whether it took the keys.
    pub(super) fn assembly_ask_key(&mut self, ui: &egui::Ui) -> bool {
        if self.assembly.ask.is_none() {
            return false;
        }
        let (enter, escape) = ui.input(|input| (input.key_pressed(egui::Key::Enter), input.key_pressed(egui::Key::Escape)));
        if enter {
            self.assembly_click_ask(UnsavedClick::Save);
        } else if escape {
            self.assembly_click_ask(UnsavedClick::Cancel);
        }
        true
    }

    /// F1.5 "Edit this assembly": the library's assembly named `name` on
    /// the Assembly tab (asking first when the open one has edits). A
    /// corridor's assemblies are project copies of library ones: edits are
    /// made in the library and brought in with Update.
    pub(super) fn assembly_open_named(&mut self, name: &str) -> Result<(), String> {
        let file = self
            .assembly
            .entries
            .iter()
            .find(|e| e.label.eq_ignore_ascii_case(name))
            .map(|e| e.file.clone())
            .ok_or_else(|| format!("Assembly '{name}' is only in the project, not in the library: save it to the library from the Assembly tab's project list to edit it"))?;
        self.tab = super::Tab::Assembly;
        self.assembly_request_open(file);
        Ok(())
    }

    /// Open the assembly file whose entry was clicked, asking first when the
    /// open one has edits.
    fn assembly_request_open(&mut self, file: PathBuf) {
        if self.assembly.dirty() {
            self.assembly.ask = Some(Ask::Open(file));
        } else {
            self.assembly_open(&file);
        }
    }

    /// Open `file` as the Assembly tab's assembly. A file the engine refuses
    /// (a future version, a missing name) leaves the open one alone and says
    /// why.
    pub(super) fn assembly_open(&mut self, file: &Path) {
        match AssemblyFile::load(file) {
            Ok(assembly) => {
                self.assembly.forget_edits();
                self.assembly.selected = None;
                self.assembly.value_edits.clear();
                self.assembly.value_piece = None;
                self.assembly.fit_requested = true;
                self.assembly.fitted = false;
                self.assembly.invalidate();
                self.assembly.open = Some(OpenAssembly { file: file.to_path_buf(), saved: assembly.clone(), assembly });
                self.status = Some(Status::info(format!("Opened {}", file.display())));
            }
            Err(error) => {
                self.status = Some(Status::error(format!("Cannot open {}: {error}", file.display())));
            }
        }
    }

    /// The New assembly button: check the typed name, then ask about unsaved
    /// edits before starting it.
    fn assembly_request_new(&mut self) {
        let name = self.assembly.new_name.trim().to_owned();
        // ':' and NUL are refused too: the project's copy is a file of this
        // name, and those cannot be file names there.
        if name.is_empty() || civil_engine::names::windows_name_problem(&name).is_some() || name.starts_with('.') {
            self.status =
                Some(Status::error("Give the new assembly a plain name (no folder, none of : * ? \" < > |, no dot at either end, not a device name such as CON)."));
            return;
        }
        let file = self.library.join(ASSEMBLIES).join(format!("{name}.json"));
        if file.exists() {
            self.status = Some(Status::error(format!("{} already exists; open it from the list instead.", file.display())));
            return;
        }
        if self.assembly.dirty() {
            self.assembly.ask = Some(Ask::New(name));
        } else {
            self.assembly_start_new(name);
        }
    }

    /// Start an empty assembly named `name`; Save writes it once it has a
    /// piece, and the engine's check says so before then.
    fn assembly_start_new(&mut self, name: String) {
        let file = self.library.join(ASSEMBLIES).join(format!("{name}.json"));
        let assembly = AssemblyFile { version: ASSEMBLY_VERSION, name, pieces: Vec::new() };
        self.assembly.forget_edits();
        self.assembly.new_name.clear();
        self.assembly.selected = None;
        self.assembly.value_edits.clear();
        self.assembly.value_piece = None;
        self.assembly.fit_requested = true;
        self.assembly.fitted = false;
        self.assembly.invalidate();
        self.status = Some(Status::info(format!("New assembly. Add pieces, then Save writes {}.", file.display())));
        self.assembly.open = Some(OpenAssembly { file, saved: assembly.clone(), assembly });
    }

    /// Copy assembly…: refuse a name the library has (ignoring case), then
    /// open the copy, asking about the open one's edits first.
    pub(super) fn assembly_request_copy(&mut self, name: &str) -> Result<(), String> {
        if self.assembly.open.is_none() {
            return Err("Open an assembly first.".to_owned());
        }
        let file = self.library.join(ASSEMBLIES).join(format!("{name}.json"));
        let taken = self.assembly.entries.iter().find(|e| e.label.eq_ignore_ascii_case(name)).map(|e| e.label.clone());
        if let Some(taken) = taken {
            return Err(format!("The library already has an assembly called '{taken}'; pick another name."));
        }
        if file.exists() {
            return Err(format!("{} already exists; pick another name.", file.display()));
        }
        if self.assembly.dirty() {
            self.assembly.ask = Some(Ask::Copy(name.to_owned()));
        } else {
            self.assembly_start_copy(name.to_owned());
        }
        Ok(())
    }

    /// Open the open assembly's copy under `name` as an unsaved new file:
    /// Save writes it, and the original is left as it is.
    fn assembly_start_copy(&mut self, name: String) {
        let Some(open) = &self.assembly.open else { return };
        let from = open.assembly.name.clone();
        let copy = open.assembly.copied(&name);
        let file = self.library.join(ASSEMBLIES).join(format!("{name}.json"));
        let saved = AssemblyFile { pieces: Vec::new(), ..copy.clone() };
        self.assembly.forget_edits();
        self.assembly.selected = None;
        self.assembly.value_edits.clear();
        self.assembly.value_piece = None;
        self.assembly.invalidate();
        self.assembly.copy_of = Some((file.clone(), from.clone()));
        self.status = Some(Status::info(format!("Copy of '{from}' as '{name}'. Nothing is written yet: Save writes {}.", file.display())));
        self.assembly.open = Some(OpenAssembly { file, saved, assembly: copy });
    }

    /// The Save review's line for the open assembly when it is a copy not
    /// yet written: `None` otherwise.
    pub(super) fn assembly_copy_line(&self) -> Option<String> {
        let open = self.assembly.open.as_ref()?;
        let (_, from) = self.assembly.copy_of.as_ref().filter(|(file, _)| *file == open.file && !file.exists())?;
        Some(format!("New assembly '{}' ({}), a copy of '{from}'", open.assembly.name, open.file.display()))
    }

    /// Add `name` as the next piece, on the centreline, and select it.
    pub(super) fn assembly_add_piece(&mut self, name: String) {
        self.assembly.record_edit(None);
        let Some(open) = self.assembly.open.as_mut() else { return };
        open.assembly.pieces.push(Piece {
            subassembly: name,
            side: None,
            attach: None,
            values: Vec::new(),
            mirror: false,
        });
        self.assembly.selected = Some(open.assembly.pieces.len() - 1);
        self.assembly.scroll_to_piece = true;
        self.assembly.check_view = true;
        self.assembly.invalidate();
    }

    /// Remove piece `index` (the Remove piece button and the Delete key),
    /// as one Undo step. A mirrored piece is one piece placed on both
    /// sides, so both sides go. A later piece that attached to a point this
    /// one placed takes this piece's own attach point instead, so the stack
    /// closes up where the removed piece was; the status names them.
    pub(super) fn assembly_remove_piece(&mut self, index: usize) {
        let Some(open) = self.assembly.open.as_ref() else { return };
        if index >= open.assembly.pieces.len() {
            return;
        }
        // Pieces on the removed one's points close up onto its attach point;
        // the rest follow their points' new names (the engine's remove).
        let (file, closed) = match open.assembly.remove(index, &self.assembly.subs, &self.codes) {
            Ok(r) => r,
            Err(error) => {
                self.status = Some(Status::error(format!("Cannot remove piece {}: {error}", index + 1)));
                return;
            }
        };
        let removed = open.assembly.pieces[index].clone();
        self.assembly.record_edit(None);
        let Some(open) = self.assembly.open.as_mut() else { return };
        open.assembly = file;
        let moved: Vec<String> = closed.iter().map(|&i| format!("{} ({})", i + 1, open.assembly.pieces[i].subassembly)).collect();
        let mut text = format!("Removed piece {} '{}'", index + 1, removed.subassembly);
        if removed.mirror {
            text.push_str(" from both sides (it was mirrored)");
        }
        text.push('.');
        if !moved.is_empty() {
            text.push_str(&format!(
                " Piece{} {} now attach{} to {}.",
                if moved.len() == 1 { "" } else { "s" },
                moved.join(", "),
                if moved.len() == 1 { "es" } else { "" },
                removed.attach.as_deref().unwrap_or(ORIGIN)
            ));
        }
        text.push_str(" Undo brings it back.");
        self.status = Some(Status::info(text));
        self.assembly.value_edits.clear();
        self.assembly.value_piece = None;
        self.assembly.selected = if open.assembly.pieces.is_empty() {
            None
        } else {
            Some(index.min(open.assembly.pieces.len() - 1))
        };
        self.assembly.invalidate();
    }

    /// Save the open assembly to its file in `assemblies/`. Returns whether
    /// it was written; a missing name or no pieces is the engine's refusal,
    /// shown in the status line.
    pub(super) fn assembly_request_save(&mut self) -> bool {
        let Some(open) = self.assembly.open.as_mut() else {
            self.status = Some(Status::error("Open or start an assembly before saving."));
            return false;
        };
        if let Err(error) = open.assembly.validate() {
            self.status = Some(Status::error(format!("Cannot save the assembly: {error}")));
            return false;
        }
        let file = open.file.clone();
        match open.assembly.save(&file) {
            Ok(()) => {
                open.saved = open.assembly.clone();
                // A new assembly joins the list.
                self.assembly_refresh();
                // F4.7: a corridor builds with the project's copy, which
                // this Save did not touch: offer the step that does.
                let uses = self.assembly_used_by();
                let offer = if uses.is_empty() { String::new() } else { format!(". Used by {}: Save and update the corridors (This assembly) brings it into the project", used_by_text(&uses)) };
                self.status = Some(Status::info(format!("Saved {}{offer}", file.display())));
                true
            }
            Err(error) => {
                self.status = Some(Status::error(format!("Cannot write {}: {error}", file.display())));
                false
            }
        }
    }

    /// Carry out the Assembly tab's unsaved-edits ask. Save writes first and
    /// stays when it cannot (the status says why); Discard pretends the
    /// edits were saved so the ask's next step does not ask again; Cancel
    /// stays where it was.
    pub(super) fn assembly_click_ask(&mut self, click: UnsavedClick) {
        let Some(next) = self.assembly.ask.clone() else { return };
        match click {
            UnsavedClick::Cancel => self.assembly.ask = None,
            UnsavedClick::Discard => {
                self.assembly.ask = None;
                self.assembly.discard_edits();
                self.assembly_leave(next);
            }
            UnsavedClick::Save => {
                if self.assembly_request_save() {
                    self.assembly.ask = None;
                    self.assembly_leave(next);
                }
            }
        }
    }

    /// Go where the ask pointed once it is answered.
    fn assembly_leave(&mut self, next: Ask) {
        match next {
            Ask::Close => self.request_close(),
            Ask::Open(file) => self.assembly_open(&file),
            Ask::New(name) => self.assembly_start_new(name),
            Ask::Copy(name) => self.assembly_start_copy(name),
        }
    }

    /// The Assembly tab's unsaved-edits ask: Save, Discard edits or Cancel.
    pub(super) fn assembly_unsaved_modal(&mut self, ctx: &egui::Context) {
        let Some(next) = self.assembly.ask.clone() else { return };
        let name = self.assembly.open.as_ref().map(|open| open.assembly.name.clone()).unwrap_or_default();
        let (heading, hint) = match &next {
            Ask::Close => (
                "Close the composer?".to_owned(),
                "Save writes the assembly, then the window closes. Discard edits closes without writing.",
            ),
            Ask::New(name) => (
                format!("Start a new assembly ({name})?"),
                "Save writes this assembly, then starts the new one. Discard edits starts it without writing.",
            ),
            Ask::Copy(name) => (
                format!("Open the copy ({name})?"),
                "Save writes this assembly, then opens the copy. Discard edits opens it without writing; the copy keeps the edits as shown.",
            ),
            Ask::Open(file) => {
                let label = file
                    .file_stem()
                    .map_or_else(|| file.display().to_string(), |stem| stem.to_string_lossy().into_owned());
                (
                    format!("Open {label}?"),
                    "Save writes this assembly, then opens the picked one. Discard edits opens it without writing.",
                )
            }
        };
        let mut click = None;
        egui::Modal::new(egui::Id::new("composer-assembly-unsaved")).show(ctx, |ui| {
            ui.set_min_width(470.0);
            ui.set_max_width(600.0);
            ui.label(ui_kit::dialog_title(heading));
            ui.label(
                RichText::new(format!(
                    "The assembly '{name}' has edits that are not saved. Save them, discard them, or stay."
                ))
                .size(theme::font::SMALL)
                .color(theme::TEXT_DIM),
            );
            ui.add_space(theme::space::LG);
            ui.horizontal(|ui| {
                if ui
                    .add(ui_kit::primary_button("Save")).named("Unsaved ask: Save")
                    .clicked()
                {
                    click = Some(UnsavedClick::Save);
                }
                if ui.button("Discard edits").named("Unsaved ask: Discard edits").clicked() {
                    click = Some(UnsavedClick::Discard);
                }
                if ui.button("Cancel").named("Unsaved ask: Cancel").clicked() {
                    click = Some(UnsavedClick::Cancel);
                }
            });
            ui.add_space(theme::space::XS);
            ui.label(RichText::new(hint).size(theme::font::TINY).color(theme::TEXT_DIM));
        });
        if let Some(click) = click {
            self.assembly_click_ask(click);
        }
    }

    // -----------------------------------------------------------------------
    // The tab's panels
    // -----------------------------------------------------------------------

    /// The right panel, one framed section per job (composer_section.rs,
    /// as on the Subassembly tab): Assemblies, New assembly, This assembly,
    /// Project, Pieces, Add piece and the selected piece. Each folds by its
    /// heading; the open state is kept for the session.
    pub(super) fn assembly_tools(&mut self, ui: &mut egui::Ui) {
        let files = civil_engine::format::plural(self.assembly.entries.len(), "file");
        section::section(ui, "asm-library", "Assemblies", &files, |ui| self.assembly_library_section(ui));
        section::section(ui, "asm-new", "New assembly", "", |ui| self.assembly_new_section(ui));
        let badge = match &self.assembly.open {
            Some(open) if open.dirty() => "unsaved",
            Some(_) => "",
            None => "none open",
        };
        section::section(ui, "asm-this", "This assembly", badge, |ui| self.assembly_this_section(ui));
        let project = if self.assembly.project.is_some() { "" } else { "none" };
        section::section(ui, "asm-project", "Project", project, |ui| self.assembly_project_panel(ui));
        if !self.assembly.check.is_empty() {
            self.assembly_check_strip(ui);
        }
        if let Some(open) = &self.assembly.open {
            let count = open.assembly.pieces.len().to_string();
            section::section(ui, "asm-pieces", "Pieces", &count, |ui| self.assembly_pieces_section(ui));
            let subs = format!("{} {}", self.entries.len(), civil_engine::format::one_or(self.entries.len(), "subassembly", "subassemblies"));
            section::section(ui, "asm-add", "Add piece", &subs, |ui| self.assembly_add_section(ui));
        }
        let pieces = self.assembly.open.as_ref().map_or(0, |open| open.assembly.pieces.len());
        if self.assembly.selected.is_some_and(|index| index >= pieces) {
            self.assembly.selected = None;
        }
        if let Some(index) = self.assembly.selected {
            let badge = format!("Piece {}", index + 1);
            let shown = section::section(ui, "asm-piece", "Selected piece", &badge, |ui| {
                self.assembly_swap_row(ui, index);
                self.assembly_piece_panel(ui, index)
            });
            if shown.is_none() {
                // Folded: a piece just added has no fields to scroll to.
                self.assembly.scroll_to_piece = false;
            }
        }

        self.pending_deletes_section(ui, DefKind::Assembly);

        if let Some(status) = &self.status {
            ui.add_space(theme::space::SM);
            let color = if status.error { theme::DANGER } else { theme::TEXT_DIM };
            ui.label(RichText::new(&status.text).size(theme::font::SMALL).color(color));
        }
    }

    /// The Assemblies section: a filter over `assemblies/`, the list (a
    /// click opens one), Refresh, and the library folder.
    fn assembly_library_section(&mut self, ui: &mut egui::Ui) {
        if self.assembly.entries.len() > 1 {
            let r = ui.add(egui::TextEdit::singleline(&mut self.assembly.filter).hint_text("Filter by name").desired_width(f32::INFINITY));
            control::seen_value(r, "Assembly filter", Kind::Field, || self.assembly.filter.clone());
        }
        if let Some(error) = &self.library_error {
            ui.label(RichText::new(error).size(theme::font::SMALL).color(theme::DANGER));
        }
        if self.assembly.entries.is_empty() && self.assembly.error.is_none() {
            section::hint(ui, "No assemblies in assemblies/.");
        }
        let filter = self.assembly.filter.trim().to_lowercase();
        let open_file = self.assembly.open.as_ref().map(|open| open.file.clone());
        let mut to_open: Option<PathBuf> = None;
        let mut shown = 0;
        // Every row at once (user, 2026-11-25): the tools panel scrolls
        // as a whole, so the list is not boxed to a few rows.
        egui::ScrollArea::vertical()
            .id_salt("composer-assembly-list")
            .max_height(f32::INFINITY)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for entry in &self.assembly.entries {
                    if !filter.is_empty() && !entry.label.to_lowercase().contains(&filter) {
                        continue;
                    }
                    shown += 1;
                    let selected = open_file.as_deref() == Some(entry.file.as_path());
                    let response = ui
                        .add(egui::Button::selectable(selected, RichText::new(&entry.label).monospace().size(theme::font::LABEL)).truncate())
                        .named(&format!("Open assembly: {}", entry.label))
                        .on_hover_text(format!("{}\n{}", entry.label, entry.file.display()));
                    if response.clicked() {
                        to_open = Some(entry.file.clone());
                    }
                }
            });
        if !filter.is_empty() {
            section::hint(ui, format!("{shown} of {} shown", self.assembly.entries.len()));
        }
        if let Some(error) = &self.assembly.error {
            ui.label(RichText::new(error).size(theme::font::SMALL).color(theme::DANGER));
        }
        if let Some(file) = to_open {
            self.assembly_request_open(file);
        }
        ui.add_space(theme::space::XS);
        ui.horizontal(|ui| {
            if ui.button("Refresh").named("Refresh").on_hover_text("Rescan the folder, the assemblies and the subassemblies").clicked() {
                self.apply_folder();
            }
            ui.label(RichText::new("Folder").size(theme::font::CAPTION).color(theme::TEXT_DIM));
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.library_text)
                    .font(egui::TextStyle::Small)
                    .text_color(theme::TEXT_DIM)
                    .desired_width(ui.available_width()),
            );
            let edit = edit.on_hover_text(format!("{}\nType another folder, then Enter or Refresh.", self.library.display()));
            let edit = control::seen_value(edit, "Library folder", Kind::Field, || self.library_text.clone());
            if edit.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                self.apply_folder();
            }
        });
    }

    /// The New assembly section: the name, then Create.
    fn assembly_new_section(&mut self, ui: &mut egui::Ui) {
        let r = ui.add(egui::TextEdit::singleline(&mut self.assembly.new_name).hint_text("New name").desired_width(f32::INFINITY));
        control::seen_value(r, "New assembly name", Kind::Field, || self.assembly.new_name.clone());
        if ui
            .add(egui::Button::new("Create").min_size(egui::vec2(ui.available_width(), 0.0)))
            .named("New assembly")
            .on_hover_text("Starts an empty assembly; Save writes it to assemblies/")
            .clicked()
        {
            self.assembly_request_new();
        }
    }

    /// The This assembly section: the open assembly's name, file and piece
    /// count, and why its section cannot be placed.
    fn assembly_this_section(&mut self, ui: &mut egui::Ui) {
        let uses = self.assembly_used_by();
        let has_project = self.assembly.project.is_some();
        // Its name, with Rename beside it (U9).
        self.assembly_name_row(ui);
        match &self.assembly.open {
            Some(open) => {
                // F4.7: who builds with it, right under its name.
                if has_project {
                    let (text, color) = if uses.is_empty() { ("Not used by a corridor".to_owned(), theme::TEXT_DIM) } else { (format!("Used by {}", used_by_text(&uses)), theme::TEXT) };
                    let line = ui.add(egui::Label::new(RichText::new(&text).size(theme::font::SMALL).color(color)).wrap());
                    control::seen_value(line, "Used by", Kind::Field, || text.clone());
                }
                egui::Grid::new("composer-assembly-facts").num_columns(2).spacing([theme::space::LG, theme::space::XXS]).show(ui, |ui| {
                    let file = open.file.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    for (key, value) in [("File", file), ("Pieces", open.assembly.pieces.len().to_string())] {
                        ui.label(RichText::new(key).size(theme::font::SMALL).color(theme::TEXT_DIM));
                        ui.add(egui::Label::new(RichText::new(&value).size(theme::font::SMALL)).truncate()).on_hover_text(&value);
                        ui.end_row();
                    }
                });
            }
            None => section::hint(ui, "None open. Pick an assembly above, or start a new one."),
        }
        if let Some(error) = &self.assembly.subs_error {
            ui.label(RichText::new(format!("A subassembly could not be read: {error}")).size(theme::font::SMALL).color(theme::WARNING));
        }
        self.assembly.ensure_section(&self.codes);
        if let Some(Err(error)) = &self.assembly.section {
            ui.label(RichText::new(format!("The section cannot be placed: {error}")).size(theme::font::SMALL).color(theme::WARNING));
        }
        if self.assembly.open.is_some() {
            if !uses.is_empty() {
                let can = self.assembly_can_update_corridors();
                let r = ui
                    .add_enabled(can, ui_kit::primary_button("Save and update the corridors").min_size(egui::vec2(ui.available_width(), 0.0)))
                    .on_hover_text("Saves this assembly, brings it into the project's copy and marks the corridors that use it out of date: OCS rebuilds them, unless auto rebuild is paused.")
                    .on_disabled_hover_text("Nothing to bring in: the project's copy is this assembly as saved.")
                    .named("Save and update the corridors");
                if r.clicked() {
                    self.assembly_save_and_update();
                }
            }
            self.assembly_save_as_row(ui);
        }
    }

    /// **Save as new…**: the open assembly, edits and all, written under a
    /// new name and opened; the original file stays as it was.
    fn assembly_save_as_row(&mut self, ui: &mut egui::Ui) {
        match self.assembly.save_as.clone() {
            None => {
                let r = ui.button("Save as new…").named("Save as new assembly").on_hover_text("Write this assembly, with its edits, as a new assembly; the original stays as it was.");
                if r.clicked() {
                    self.assembly.save_as = Some(self.assembly_save_as_default());
                }
            }
            Some(mut name) => {
                let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY));
                control::seen_value(r, "Save as new name", Kind::Field, || name.clone());
                let mut close = false;
                ui.horizontal(|ui| {
                    if ui.button("Save").named("Save as new: Save").clicked() {
                        match self.assembly_save_as_new(&name) {
                            Ok(()) => close = true,
                            Err(e) => self.status = Some(Status::error(e)),
                        }
                    }
                    if ui.button("Cancel").named("Save as new: Cancel").clicked() {
                        close = true;
                    }
                });
                self.assembly.save_as = if close { None } else { Some(name) };
            }
        }
    }

    /// Save as new's name: `<assembly> – <swapped piece>` after a swap, else
    /// `<assembly> copy`, numbered when the library has it.
    pub(super) fn assembly_save_as_default(&self) -> String {
        let Some(open) = &self.assembly.open else { return String::new() };
        let base = match &self.assembly.last_swap {
            Some(piece) => format!("{} \u{2013} {piece}", open.assembly.name),
            None => format!("{} copy", open.assembly.name),
        };
        let taken = |n: &str| self.assembly.entries.iter().any(|e| e.label.eq_ignore_ascii_case(n)) || self.library.join(ASSEMBLIES).join(format!("{n}.json")).exists();
        if !taken(&base) {
            return base;
        }
        (2..).map(|k| format!("{base} {k}")).find(|n| !taken(n)).expect("a free name")
    }

    /// Write the open assembly as a new library assembly `name` and open
    /// it; the original file is not written.
    pub(super) fn assembly_save_as_new(&mut self, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Name the new assembly.".into());
        }
        if name.chars().any(|c| "/\\:*?\"<>|".contains(c)) {
            return Err(format!("'{name}' can't be a file name (no / \\ : * ? \" < > |)."));
        }
        let Some(open) = &self.assembly.open else { return Err("Open an assembly first.".into()) };
        let file = self.library.join(ASSEMBLIES).join(format!("{name}.json"));
        if let Some(taken) = self.assembly.entries.iter().find(|e| e.label.eq_ignore_ascii_case(name)) {
            return Err(format!("The library already has an assembly called '{}'; pick another name.", taken.label));
        }
        if file.exists() {
            return Err(format!("{} already exists; pick another name.", file.display()));
        }
        let from = open.assembly.name.clone();
        let copy = open.assembly.copied(name);
        copy.save(&file).map_err(|e| format!("Cannot save the new assembly: {e}"))?;
        self.assembly.forget_edits();
        self.assembly.check.clear();
        self.assembly.last_swap = None;
        self.assembly.copy_of = None;
        self.assembly.open = Some(OpenAssembly { file: file.clone(), saved: copy.clone(), assembly: copy });
        self.assembly.invalidate();
        self.assembly_refresh();
        self.status = Some(Status::info(format!("Saved as new assembly '{name}' ({}); '{from}' is unchanged.", file.display())));
        Ok(())
    }

    /// **Swap with…** for the selected piece: the library's subassemblies.
    fn assembly_swap_row(&mut self, ui: &mut egui::Ui, index: usize) {
        let Some(current) = self.assembly.open.as_ref().and_then(|o| o.assembly.pieces.get(index)).map(|p| p.subassembly.clone()) else { return };
        let mut pick: Option<String> = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Swap").size(theme::font::SMALL).color(theme::TEXT_DIM));
            let combo = egui::ComboBox::from_id_salt("composer-piece-swap")
                .selected_text("with…")
                .width((ui.available_width() - ui.spacing().button_padding.x * 2.0).max(40.0))
                .truncate()
                .show_ui(ui, |ui| {
                    for s in self.assembly.subs.iter().filter(|s| !s.name.eq_ignore_ascii_case(&current)) {
                        if ui.selectable_label(false, &s.name).named(&format!("Swap with: {}", s.name)).clicked() {
                            pick = Some(s.name.clone());
                        }
                    }
                });
            control::seen(combo.response.on_hover_text("Put another subassembly in this piece's place: its side, attach point and same-named values stay, and the pieces on it follow."), "Swap piece with", Kind::Button);
        });
        if let Some(name) = pick {
            self.assembly_swap(index, &name);
        }
    }

    /// Swap piece `index`'s subassembly for library subassembly `name`
    /// (F4.3), as one Undo step; what it could only guess goes to the Check
    /// strip.
    pub(super) fn assembly_swap(&mut self, index: usize, name: &str) {
        let Some(open) = self.assembly.open.as_ref() else { return };
        let Some(new) = find_subassembly(&self.assembly.subs, name).cloned() else {
            self.status = Some(Status::error(format!("'{name}' is not in the library.")));
            return;
        };
        let old = open.assembly.pieces.get(index).map(|p| p.subassembly.clone()).unwrap_or_default();
        let kept: Vec<String> = open.assembly.pieces.get(index).map_or(Vec::new(), |p| {
            p.values.iter().filter(|v| new.parameters.iter().any(|q| q.name.eq_ignore_ascii_case(&v.name))).map(|v| v.name.clone()).collect()
        });
        let edit = match open.assembly.swap(index, &new, &self.assembly.subs, &self.codes) {
            Ok(e) => e,
            Err(e) => {
                self.status = Some(Status::error(format!("Can't swap piece {}: {e}", index + 1)));
                return;
            }
        };
        self.assembly.record_edit(None);
        let Some(open) = self.assembly.open.as_mut() else { return };
        open.assembly = edit.file;
        let mut text = format!("Swapped piece {} '{old}' for '{}'.", index + 1, new.name);
        if !kept.is_empty() {
            text.push_str(&format!(" Kept {}.", kept.join(", ")));
        }
        if !edit.unmatched.is_empty() {
            text.push_str(" Check the pieces listed above: they were re-attached by guess.");
        }
        if let Some(problem) = &edit.problem {
            text.push_str(&format!(" It doesn't place yet: {problem}"));
        }
        text.push_str(" Undo puts it back; Save as new keeps the original.");
        self.status = Some(Status::info(text));
        self.assembly.check = edit.unmatched;
        self.assembly.last_swap = Some(new.name.clone());
        self.assembly.selected = Some(index);
        self.assembly.value_edits.clear();
        self.assembly.value_piece = None;
        self.assembly.invalidate();
    }

    /// The Check strip: each piece a swap re-attached by guess, with its
    /// attach point to confirm or change, and Done.
    fn assembly_check_strip(&mut self, ui: &mut egui::Ui) {
        let Some(open) = self.assembly.open.as_ref() else { return };
        let rows: Vec<(usize, String, String, Vec<String>)> = self
            .assembly
            .check
            .iter()
            .filter_map(|u| {
                let i = u.piece.checked_sub(1)?;
                let p = open.assembly.pieces.get(i)?;
                Some((i, p.subassembly.clone(), u.was.clone(), attach_choices(&open.assembly, i, &self.assembly.subs, &self.codes)))
            })
            .collect();
        let mut set: Option<(usize, String)> = None;
        let mut done = false;
        egui::Frame::new().stroke(egui::Stroke::new(1.0, theme::WARNING)).inner_margin(6.0).corner_radius(4.0).show(ui, |ui| {
            ui.label(RichText::new("Check").strong().color(theme::WARNING));
            for (i, sub, was, choices) in &rows {
                let now = open.assembly.pieces[*i].attach.clone().unwrap_or_else(|| ORIGIN.to_owned());
                ui.label(RichText::new(format!("Piece {} '{sub}' was on {was}; now on:", i + 1)).size(theme::font::SMALL));
                egui::ComboBox::from_id_salt(("composer-check-attach", *i)).selected_text(&now).truncate().show_ui(ui, |ui| {
                    for c in choices {
                        if ui.selectable_label(*c == now, c).named(&format!("Check piece {}: {c}", i + 1)).clicked() {
                            set = Some((*i, c.clone()));
                        }
                    }
                });
            }
            if ui.button("Done").named("Check: Done").clicked() {
                done = true;
            }
        });
        if let Some((i, at)) = set {
            self.assembly_set_attach(i, &at);
        }
        if done {
            self.assembly.check.clear();
        }
    }

    /// Insert library subassembly `name` at placed point `at` (a library
    /// piece dropped on a ring, F4.4 / D5), as one Undo step.
    pub(super) fn assembly_insert_at(&mut self, at: &str, name: &str) {
        let Some(open) = self.assembly.open.as_ref() else { return };
        let Some(new) = find_subassembly(&self.assembly.subs, name).cloned() else {
            self.status = Some(Status::error(format!("'{name}' is not in the library.")));
            return;
        };
        let edit = match open.assembly.insert(at, &new, None, &self.assembly.subs, &self.codes) {
            Ok(e) => e,
            Err(e) => {
                self.status = Some(Status::error(format!("Can't put '{name}' on {at}: {e}")));
                return;
            }
        };
        let index = edit.file.pieces.iter().enumerate().find(|(i, p)| p.subassembly == new.name && open.assembly.pieces.get(*i).is_none_or(|q| q != *p)).map(|(i, _)| i);
        self.assembly.record_edit(None);
        let Some(open) = self.assembly.open.as_mut() else { return };
        open.assembly = edit.file;
        let mut text = format!("Put '{}' on {at}.", new.name);
        if !edit.unmatched.is_empty() {
            let moved: Vec<String> = edit.unmatched.iter().map(|u| u.piece.to_string()).collect();
            text.push_str(&format!(" Piece{} {} now attach to it (check them above).", if moved.len() == 1 { "" } else { "s" }, moved.join(", ")));
        }
        if let Some(problem) = &edit.problem {
            text.push_str(&format!(" It doesn't place yet: {problem}"));
        }
        text.push_str(" Undo takes it out.");
        self.status = Some(Status::info(text));
        self.assembly.check = edit.unmatched;
        self.assembly.selected = index;
        self.assembly.scroll_to_piece = index.is_some();
        self.assembly.value_edits.clear();
        self.assembly.value_piece = None;
        self.assembly.check_view = true;
        self.assembly.invalidate();
    }

    /// Move piece `i` (with what hangs off it) onto placed point `at` (a
    /// piece dragged to a ring, F4.4), as one Undo step.
    pub(super) fn assembly_reattach(&mut self, i: usize, at: &str) {
        let Some(open) = self.assembly.open.as_ref() else { return };
        let name = open.assembly.pieces.get(i).map(|p| p.subassembly.clone()).unwrap_or_default();
        if open.assembly.pieces.get(i).is_some_and(|p| p.attach.as_deref().unwrap_or(ORIGIN) == at) {
            return;
        }
        let file = match open.assembly.reattach(i, at, &self.assembly.subs, &self.codes) {
            Ok(f) => f,
            Err(e) => {
                self.status = Some(Status::error(format!("Can't move piece {}: {e}", i + 1)));
                return;
            }
        };
        let index = file.pieces.iter().position(|p| p.subassembly == name && p.attach.as_deref().unwrap_or(ORIGIN) == at);
        self.assembly.record_edit(None);
        let Some(open) = self.assembly.open.as_mut() else { return };
        open.assembly = file;
        self.status = Some(Status::info(format!("Piece '{name}' now attaches to {at}. Undo puts it back.")));
        self.assembly.selected = index;
        self.assembly.value_edits.clear();
        self.assembly.value_piece = None;
        self.assembly.invalidate();
    }

    /// Move piece `from` to row `to` of the Pieces list (F4.4), as one Undo
    /// step; refused when a piece would come before the one it attaches to.
    pub(super) fn assembly_reorder(&mut self, from: usize, to: usize) {
        let Some(open) = self.assembly.open.as_ref() else { return };
        let file = match open.assembly.reorder(from, to, &self.assembly.subs, &self.codes) {
            Ok(f) => f,
            Err(e) => {
                self.status = Some(Status::error(format!("Can't move it there: {e}.")));
                return;
            }
        };
        self.assembly.record_edit(None);
        let Some(open) = self.assembly.open.as_mut() else { return };
        open.assembly = file;
        self.status = Some(Status::info(format!("Moved piece {} to {}. Undo puts it back.", from + 1, to + 1)));
        self.assembly.selected = Some(to);
        self.assembly.value_edits.clear();
        self.assembly.value_piece = None;
        self.assembly.invalidate();
    }

    /// The selected piece's drag handles (F4.5), read once per edit.
    pub(super) fn assembly_handles(&mut self) -> Vec<ParamHandle> {
        let Some(i) = self.assembly.selected else { return Vec::new() };
        if let Some((k, h)) = &self.assembly.handles {
            if *k == i {
                return h.clone();
            }
        }
        let Some(open) = &self.assembly.open else { return Vec::new() };
        let h = open.assembly.handles(i, &self.assembly.subs, &self.codes).unwrap_or_default();
        self.assembly.handles = Some((i, h.clone()));
        h
    }

    /// A handle dragged to value `v` (F4.5): piece value written, the
    /// section placed again; drag `n` is one Undo step however many frames
    /// it takes.
    pub(super) fn assembly_set_handle(&mut self, h: &ParamHandle, v: f64, n: u64) {
        let Some(open) = self.assembly.open.as_ref() else { return };
        let now = self.assembly.handles.as_ref().and_then(|(_, hs)| hs.iter().find(|x| x.param == h.param)).map_or(h.value, |x| x.value);
        if (now - v).abs() < 1e-9 {
            return;
        }
        let file = open.assembly.with_piece_value(h.piece, &h.param, v);
        self.assembly.record_edit(Some(format!("handle {n}")));
        let Some(open) = self.assembly.open.as_mut() else { return };
        let name = open.assembly.pieces.get(h.piece).map(|p| p.subassembly.clone()).unwrap_or_default();
        open.assembly = file;
        let unit = if h.kind == HandleKind::Slope { "%" } else { "m" };
        self.status = Some(Status::info(format!("Piece {} '{name}': {} {} to {v} {unit}. Undo puts it back.", h.piece + 1, h.param, h.value)));
        self.assembly.value_edits.clear();
        self.assembly.value_piece = None;
        self.assembly.invalidate();
    }

    /// Attach piece `i` to `at` (the Check strip), as one Undo step.
    pub(super) fn assembly_set_attach(&mut self, i: usize, at: &str) {
        self.assembly.record_edit(None);
        let Some(open) = self.assembly.open.as_mut() else { return };
        let Some(p) = open.assembly.pieces.get_mut(i) else { return };
        p.attach = (at != ORIGIN).then(|| at.to_owned());
        self.assembly.invalidate();
    }

    /// The Project section: each copy with its Update offer. Copies are
    /// read-only; the library assembly is the one edited. **Save to
    /// Project** is in the action row, beside Save
    /// ([`Self::assembly_project_save_state`]).
    fn assembly_project_panel(&mut self, ui: &mut egui::Ui) {
        let Some(project) = &self.assembly.project else {
            section::hint(ui, &format!("No project. Open the composer from OCS while a project is open: {}.", crate::ocs_path::COMPOSER.path()));
            return;
        };
        let name = format!("Project: {}", project.name);
        ui.add(egui::Label::new(RichText::new(&name).size(theme::font::SMALL).color(theme::TEXT_DIM)).truncate()).on_hover_text(&name);
        let mut update: Option<String> = None;
        let mut insert: Option<String> = None;
        if self.assembly.offers.is_empty() {
            section::hint(ui, "No assemblies saved in the project.");
        } else {
            section::sub_heading(ui, "Project copies (read-only)");
        }
        for offer in &self.assembly.offers {
            let name = &offer.name;
            ui.add(egui::Label::new(RichText::new(name).monospace().size(theme::font::LABEL)).truncate()).on_hover_text(format!("{name} (read-only copy)"));
            if let Some(error) = &offer.error {
                ui.label(RichText::new(error).size(theme::font::SMALL).color(theme::DANGER));
            } else if ui
                .add(egui::Button::new("Insert in Drawing").min_size(egui::vec2(ui.available_width(), 0.0)))
                .named(&format!("Insert in Drawing: {name}"))
                .on_hover_text("Starts Insert Assembly in OCS for this copy: switch to OCS and pick where its origin goes")
                .clicked()
            {
                insert = Some(name.clone());
            }
            if !offer.unreadable.is_empty() {
                // The library's file is there but cannot be used; Update
                // would refuse, so it is not offered.
                ui.label(
                    RichText::new(format!("The library cannot be read: {}", offer.unreadable.join(", ")))
                        .size(theme::font::SMALL)
                        .color(theme::DANGER),
                );
            }
            if offer.newer.is_empty() {
                if offer.error.is_none() && offer.unreadable.is_empty() {
                    section::hint(ui, "Up to date");
                }
            } else {
                ui.label(
                    RichText::new(format!("The library has changed: {}", offer.newer.join(", ")))
                        .size(theme::font::SMALL)
                        .color(theme::WARNING),
                );
                if !offer.blocked
                    && ui
                        .add(egui::Button::new("Update from library").min_size(egui::vec2(ui.available_width(), 0.0)))
                        .named("Update")
                        .on_hover_text("Replaces the project copy with the library's")
                        .clicked()
                {
                    update = Some(offer.name.clone());
                }
            }
            if let Some(note) = project_only_note(&offer.gone) {
                section::hint(ui, note);
            }
        }
        if let Some(name) = update {
            self.assembly_update_copy(&name);
        }
        if let Some(name) = insert {
            self.assembly_insert_in_drawing(&civil_engine::composer_import::import_dir(), &name);
        }
    }

    /// Hunt (pattern 3): **Insert in Drawing** starts Insert Assembly in
    /// OCS for the project copy `name` (its dialog opens there on that
    /// copy). The window only said where the button was in OCS before.
    ///
    /// Review B: the request is one at a time (a second press replaces the
    /// first, so OCS never gets two), and the window says "started" only
    /// once OCS has taken it ([`Self::poll_insert_in_drawing`]).
    pub(super) fn assembly_insert_in_drawing(&mut self, dir: &std::path::Path, name: &str) {
        if let Some(asked) = self.insert_asked.take() {
            let _ = std::fs::remove_file(&asked.file);
        }
        let line = format!("{} {name}", crate::ocs_path::INSERT_ASSEMBLY.command());
        self.status = Some(match civil_engine::composer_import::write_run(dir, std::process::id(), &line) {
            Ok(file) => {
                self.insert_asked = Some(InsertAsked { file, at: std::time::Instant::now(), name: name.to_owned() });
                Status::info(format!("Asking OCS to start Insert Assembly for '{name}'..."))
            }
            Err(error) => Status::error(format!("{error} In OCS: {}.", crate::ocs_path::INSERT_ASSEMBLY.path())),
        });
    }

    /// Each frame while an Insert in Drawing request is out: say it has
    /// started once OCS took it; withdraw it and say where the button is
    /// when OCS has not (not running, or no drawing open there).
    pub(super) fn poll_insert_in_drawing(&mut self, ctx: &egui::Context) {
        let Some(asked) = &self.insert_asked else { return };
        let status = if !asked.file.exists() {
            Status::info(format!("Insert Assembly has started in OCS for '{}': switch to OCS and pick its origin.", asked.name))
        } else if asked.at.elapsed() >= INSERT_WAIT {
            let _ = std::fs::remove_file(&asked.file);
            Status::error(format!("OCS did not start Insert Assembly for '{}': it must be running with a drawing open. In OCS: {}.", asked.name, crate::ocs_path::INSERT_ASSEMBLY.path()))
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
            return;
        };
        self.insert_asked = None;
        self.status = Some(status);
    }

    /// The Pieces section: the open assembly's pieces in placement order (a
    /// click selects one, its bin removes it), then Remove piece for the
    /// selected one.
    fn assembly_pieces_section(&mut self, ui: &mut egui::Ui) {
        let Some(open) = &self.assembly.open else { return };
        let selected = self.assembly.selected;
        let mut select: Option<usize> = None;
        let mut remove: Option<usize> = None;
        let mut reorder: Option<(usize, usize)> = None;
        if open.assembly.pieces.is_empty() {
            section::hint(ui, "None yet. Add one from Add piece below.");
        }
        // Every row at once (user, 2026-11-25): the tools panel scrolls
        // as a whole, so the list is not boxed to a few rows.
        egui::ScrollArea::vertical()
            .id_salt("composer-assembly-piece-list")
            .max_height(f32::INFINITY)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (i, piece) in open.assembly.pieces.iter().enumerate() {
                    let n = i + 1;
                    let text = format!("{n}  {}", piece.subassembly);
                    let side = side_label(piece.side);
                    ui.horizontal(|ui| {
                        // Its picture, as in Add piece (user, 2026-11-25).
                        ui.spacing_mut().item_spacing.x = theme::space::XS;
                        let (frame, _) = ui.allocate_exact_size(THUMB_SIZE, Sense::hover());
                        ui.painter().rect_filled(frame, 3.0, theme::CANVAS);
                        if let Some(Some(thumb)) = self.assembly.thumbs.get(&piece.subassembly) {
                            looks::paint_thumb(&ui.painter().with_clip_rect(frame), frame, thumb);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if section::icon_button(ui, section::DELETE_ICON, "Remove this piece. Undo brings it back.", &format!("Remove piece {n}")) {
                                remove = Some(i);
                            }
                            let height = ui.spacing().interact_size.y;
                            let row = egui::Button::selectable(selected == Some(i), RichText::new(&text).monospace().size(theme::font::LABEL)).truncate();
                            let response = ui
                                .add_sized([ui.available_width(), height], row)
                                .interact(Sense::drag())
                                .named(&format!("Select piece {n}"))
                                .on_hover_text(format!("Piece {n}: {}\nSide: {side}\nDrag up or down to reorder", piece.subassembly));
                            // F4.4: drag a row onto another to move it there.
                            response.dnd_set_drag_payload(PieceDrag(i));
                            if let Some(from) = response.dnd_hover_payload::<PieceDrag>().filter(|d| d.0 != i) {
                                let y = if from.0 < i { response.rect.bottom() } else { response.rect.top() };
                                ui.painter().hline(response.rect.x_range(), y, egui::Stroke::new(2.0, theme::PRIMARY));
                            }
                            if let Some(from) = response.dnd_release_payload::<PieceDrag>() {
                                if from.0 != i {
                                    reorder = Some((from.0, i));
                                }
                            }
                            if response.clicked() {
                                select = Some(i);
                            }
                        });
                    });
                }
            });
        let remove_selected = ui
            .add_enabled(selected.is_some(), egui::Button::new("Remove piece").min_size(egui::vec2(ui.available_width(), 0.0)))
            .on_hover_text("Removes the selected piece (Delete); a mirrored one goes from both sides. Undo brings it back.")
            .on_disabled_hover_text("Select a piece: a row above, or in the pieces table")
            .named("Remove piece")
            .clicked();
        if let Some(index) = select {
            self.assembly.selected = Some(index);
        }
        if let Some((from, to)) = reorder {
            self.assembly_reorder(from, to);
        }
        if let Some(index) = remove.or(if remove_selected { selected } else { None }) {
            self.assembly_remove_piece(index);
        }
    }

    /// The Add piece section: a filter over the library's subassemblies,
    /// and the list; a click adds it as the next piece.
    fn assembly_add_section(&mut self, ui: &mut egui::Ui) {
        if self.entries.is_empty() {
            section::hint(ui, "No subassemblies in the library.");
            return;
        }
        // Every subassembly as a picture, in groups; pick one, then click
        // where it attaches (user, 2026-11-25).
        if ui
            .add_sized([ui.available_width(), 0.0], ui_kit::primary_button("Browse Subassemblies…"))
            .named("Browse Subassemblies…")
            .on_hover_text("A large window with every subassembly as a picture. Pick one, then click a ring in the view to attach it there.")
            .clicked()
        {
            self.assembly_browse_open();
        }
        ui.add_space(theme::space::XS);
        if self.entries.len() > 1 {
            let r = ui.add(egui::TextEdit::singleline(&mut self.assembly.add_filter).hint_text("Filter by name").desired_width(f32::INFINITY));
            control::seen_value(r, "Add piece filter", Kind::Field, || self.assembly.add_filter.clone());
        }
        let filter = self.assembly.add_filter.trim().to_lowercase();
        let mut add: Option<String> = None;
        let mut shown = 0;
        // Every row at once (user, 2026-11-25): the tools panel scrolls
        // as a whole, so the list is not boxed to a few rows.
        egui::ScrollArea::vertical()
            .id_salt("composer-assembly-add-list")
            .max_height(f32::INFINITY)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for entry in &self.entries {
                    if !filter.is_empty() && !entry.label.to_lowercase().contains(&filter) {
                        continue;
                    }
                    shown += 1;
                    let tip = format!("{}\nClick: add it as the next piece. Drag onto a ring in the view: attach it there. Drag onto a piece: swap it in.", entry.label);
                    // F4.6: its section, small, beside the name.
                    let thumb = self.assembly.thumbs.entry(entry.label.clone()).or_insert_with(|| looks::thumb(&entry.label, &self.assembly.subs, &self.codes)).clone();
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = theme::space::XS;
                        let (frame, picture) = ui.allocate_exact_size(THUMB_SIZE, Sense::click_and_drag());
                        ui.painter().rect_filled(frame, 3.0, if picture.hovered() { theme::HOVER } else { theme::CANVAS });
                        if let Some(thumb) = &thumb {
                            looks::paint_thumb(&ui.painter().with_clip_rect(frame), frame, thumb);
                        }
                        let picture = picture.on_hover_text(&tip);
                        let response = ui
                            .add_sized([ui.available_width(), THUMB_SIZE.y], egui::Button::selectable(false, RichText::new(&entry.label).monospace().size(theme::font::LABEL)).truncate())
                            .interact(Sense::drag())
                            .named(&format!("Add piece: {}", entry.label))
                            .on_hover_text(&tip);
                        // F4.3: dragged onto a piece in the view, it swaps in.
                        // The picture drags and clicks as its name does.
                        response.dnd_set_drag_payload(LibraryDrag(entry.label.clone()));
                        picture.dnd_set_drag_payload(LibraryDrag(entry.label.clone()));
                        if response.clicked() || picture.clicked() {
                            add = Some(entry.label.clone());
                        }
                    });
                }
            });
        if !filter.is_empty() {
            section::hint(ui, format!("{shown} of {} shown", self.entries.len()));
        }
        if let Some(name) = add {
            self.assembly_add_piece(name);
        }
    }

    /// The selected piece's fields: its side, its attach point, Mirror and
    /// its values as a table.
    fn assembly_piece_panel(&mut self, ui: &mut egui::Ui, index: usize) {
        let Some(open) = self.assembly.open.as_mut() else { return };
        if index >= open.assembly.pieces.len() {
            self.assembly.selected = None;
            return;
        }
        // Another piece's boxes are not this piece's: start fresh.
        if self.assembly.value_piece != Some(index) {
            self.assembly.value_edits.clear();
            self.assembly.value_piece = Some(index);
        }
        // The attach choices need the whole stack; read them before the
        // piece is borrowed for editing.
        let choices = attach_choices(&open.assembly, index, &self.assembly.subs, &self.codes);
        let labels: Vec<String> = choices
            .iter()
            .map(|name| attach_label(name, index, &open.assembly, &self.assembly.subs, &self.codes))
            .collect();
        let mut changed = false;
        // For Undo: the assembly before this frame's edit, and which value
        // box took it (keystrokes in one box are one step).
        let snapshot = open.assembly.clone();
        let mut value_key: Option<String> = None;
        let piece = &mut open.assembly.pieces[index];
        ui.add(egui::Label::new(RichText::new(&piece.subassembly).size(theme::font::BODY).strong()).truncate()).on_hover_text(&piece.subassembly);
        if find_subassembly(&self.assembly.subs, &piece.subassembly).is_none() {
            ui.label(
                RichText::new(format!("'{}' is not in the library: add it, or pick another subassembly.", piece.subassembly))
                    .size(theme::font::SMALL)
                    .color(theme::WARNING),
            );
        }

        // The combos fill the row after a fixed label column.
        let label_width = 48.0;
        let combo_width = |ui: &egui::Ui| (ui.available_width() - ui.spacing().button_padding.x * 2.0).max(40.0);
        ui.horizontal(|ui| {
            ui.add_sized([label_width, ui.spacing().interact_size.y], egui::Label::new(RichText::new("Side").size(theme::font::SMALL).color(theme::TEXT_DIM)));
            let combo = egui::ComboBox::from_id_salt("composer-piece-side")
                .selected_text(side_label(piece.side))
                .width(combo_width(ui))
                .truncate()
                .show_ui(ui, |ui| {
                    for (value, label) in
                        [(None, side_label(None)), (Some(Side::Right), "Right"), (Some(Side::Left), "Left")]
                    {
                        if ui.selectable_label(piece.side == value, label).named(&format!("Piece side: {label}")).clicked() {
                            piece.side = value;
                            changed = true;
                        }
                    }
                });
            control::seen_value(combo.response, "Piece side", Kind::Button, || side_label(piece.side).to_owned());
        });

        let attach = piece.attach.clone().unwrap_or_else(|| ORIGIN.to_owned());
        let attach_text = choices
            .iter()
            .position(|name| name == &attach)
            .map_or_else(|| attach.clone(), |at| labels[at].clone());
        ui.horizontal(|ui| {
            ui.add_sized([label_width, ui.spacing().interact_size.y], egui::Label::new(RichText::new("Attach").size(theme::font::SMALL).color(theme::TEXT_DIM)));
            let combo = egui::ComboBox::from_id_salt("composer-piece-attach")
                .selected_text(&attach_text)
                .width(combo_width(ui))
                .truncate()
                .show_ui(ui, |ui| {
                    for (name, label) in choices.iter().zip(&labels) {
                        if ui.selectable_label(piece.attach.as_deref().unwrap_or(ORIGIN) == name, label).named(&format!("Piece attach: {name}")).clicked() {
                            piece.attach = (name != ORIGIN).then(|| name.clone());
                            changed = true;
                        }
                    }
                });
            control::seen_value(combo.response.on_hover_text(&attach_text), "Piece attach", Kind::Button, || attach_text.clone());
        });
        if !choices.iter().any(|name| name == &attach) {
            ui.label(
                RichText::new(format!("'{attach}' is not a point placed before this piece; the section says why."))
                    .size(theme::font::TINY)
                    .color(theme::WARNING),
            );
        }
        let mirror_box = ui.checkbox(&mut piece.mirror, "Mirror on the other side");
        let mirror_box = control::seen_value(mirror_box, "Mirror on the other side", Kind::Button, || piece.mirror.to_string());
        changed |= mirror_box.changed();

        if let Some(sub) = find_subassembly(&self.assembly.subs, &piece.subassembly) {
            section::sub_heading(ui, "Values");
            let parameters = sub.parameters.clone();
            let name_width = section::name_width(ui);
            if parameters.is_empty() {
                section::hint(ui, "None: the subassembly has no Subassembly Parameters.");
            } else {
                section::table_header(ui, "Parameter", name_width, "Value");
            }
            for parameter in &parameters {
                let effective = effective_text(piece, parameter).clone();
                // The box keeps what is typed when it does not read yet; it
                // takes the file's text when the value changes under it.
                let draft = self
                    .assembly
                    .value_edits
                    .entry(parameter.name.clone())
                    .or_insert_with(|| ValueEdit::new(&effective));
                if draft.stored != effective {
                    *draft = ValueEdit::new(&effective);
                }
                section::table_row(ui, &parameter.name, name_width, |ui| {
                    if param_types::has_widget(parameter.kind) {
                        // A tick or a dropdown, by the parameter's type.
                        let label = format!("Piece value {}", parameter.name);
                        let picked = param_types::value_widget(ui, piece_value_box(index, &parameter.name), &label, parameter, &effective);
                        if let Some(value) = picked {
                            match apply_piece_value(piece, parameter, sub, &assign::value_text(&value)) {
                                Ok(value) => {
                                    draft.error = None;
                                    draft.stored = value;
                                    changed = true;
                                    value_key = Some(format!("{index}:{}", parameter.name));
                                }
                                Err(error) => draft.error = Some(error),
                            }
                        }
                        return;
                    }
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut draft.text)
                            .id(piece_value_box(index, &parameter.name))
                            .desired_width(ui.available_width()),
                    );
                    let response = control::seen_value(response, &format!("Piece value {}", parameter.name), Kind::Field, || draft.text.clone());
                    if response.changed() {
                        // A number or an expression: a bad one stays in the
                        // box with its reason and the piece keeps its value.
                        match apply_piece_value(piece, parameter, sub, &draft.text) {
                            Ok(value) => {
                                draft.error = None;
                                draft.stored = value.clone();
                                if value != effective {
                                    changed = true;
                                    value_key = Some(format!("{index}:{}", parameter.name));
                                }
                            }
                            Err(error) => draft.error = Some(error),
                        }
                    }
                });
                if let Some(error) = &draft.error {
                    ui.label(RichText::new(error).size(theme::font::TINY).color(theme::DANGER));
                }
            }
        }

        // The last field: a piece just added scrolls the column to it.
        let end = ui.label("");
        if std::mem::take(&mut self.assembly.scroll_to_piece) {
            end.scroll_to_me(Some(egui::Align::BOTTOM));
        }

        if changed {
            if snapshot != open.assembly {
                self.assembly.push_edit(snapshot, value_key);
            }
            self.assembly.invalidate();
        }
    }

    /// The bottom panel: one row per piece, in placement order.
    pub(super) fn assembly_table(&mut self, ui: &mut egui::Ui) {
        let count = self.assembly.open.as_ref().map_or(0, |open| open.assembly.pieces.len());
        ui.horizontal(|ui| {
            ui.label(ui_kit::heading(format!("Pieces ({count})")));
            if let Some(open) = &self.assembly.open {
                ui.label(RichText::new(&open.assembly.name).size(theme::font::SMALL).color(theme::TEXT_DIM));
            }
        });
        let Some(open) = &self.assembly.open else {
            ui.label(RichText::new("Open or start an assembly to see its pieces.").size(theme::font::SMALL).color(theme::TEXT_DIM));
            return;
        };
        let cols = [
            ("#", 44.0),
            ("Subassembly", 160.0),
            ("Side", 120.0),
            ("Attach", 140.0),
            ("Values", 260.0),
            ("Mirror", 70.0),
        ];
        Self::table_header(ui, &cols);
        let mut clicked: Option<usize> = None;
        let mut scrolled: Option<usize> = None;
        let mut seen_rows: Vec<Vec<String>> = Vec::new();
        egui::ScrollArea::both().id_salt("composer-assembly-pieces").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 1.0);
            for (i, piece) in open.assembly.pieces.iter().enumerate() {
                let values = piece
                    .values
                    .iter()
                    .map(|value| format!("{}={}", value.name, value.value))
                    .collect::<Vec<_>>()
                    .join(", ");
                let cells = [
                    (format!("{}", i + 1), cols[0].1, theme::TEXT),
                    (piece.subassembly.clone(), cols[1].1, theme::TEXT),
                    (side_label(piece.side).to_owned(), cols[2].1, theme::TEXT),
                    (piece.attach.clone().unwrap_or_else(|| ORIGIN.to_owned()), cols[3].1, theme::TEXT),
                    (values, cols[4].1, theme::TEXT),
                    (if piece.mirror { "On" } else { "Off" }.to_owned(), cols[5].1, theme::TEXT),
                ];
                let top = ui.cursor().min;
                if self.assembly.selected == Some(i) && self.assembly.table_scrolled != Some(i) {
                    ui.scroll_to_rect(egui::Rect::from_min_size(top, egui::vec2(10.0, 20.0)), None);
                    scrolled = Some(i);
                }
                if control::enabled() {
                    seen_rows.push(cells.iter().map(|c| c.0.clone()).collect());
                }
                if Self::table_row(ui, &cells, self.assembly.selected == Some(i), egui::Id::new(("composer-piece-row", i)), &format!("Piece row {}", i + 1)).is_some() {
                    clicked = Some(i);
                }
            }
        });
        control::table("Piece table", &["#", "Subassembly", "Side", "Attach", "Values", "Mirror"], || seen_rows);
        if let Some(index) = clicked {
            self.assembly.selected = Some(index);
            self.assembly.table_scrolled = Some(index);
        }
        if scrolled.is_some() {
            self.assembly.table_scrolled = scrolled;
        }
    }

    /// The canvas: the live section, shapes filled, links and points named.
    pub(super) fn assembly_canvas(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        self.assembly.ensure_section(&self.codes);
        let response = ui.interact(rect, egui::Id::new("composer-assembly-canvas"), Sense::click_and_drag());
        control::seen(response.clone(), "Assembly canvas", Kind::Canvas);
        let painter = ui.painter().with_clip_rect(rect);
        if self.assembly.open.is_none() {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "Open an assembly from the list, or start a new one.",
                FontId::proportional(theme::font::BODY),
                theme::TEXT_DIM,
            );
            return;
        }
        let Some(section) = &self.assembly.section else { return };
        let placed = match section {
            Err(error) => {
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    format!("The section cannot be placed:\n{error}"),
                    FontId::proportional(theme::font::LABEL),
                    theme::WARNING,
                );
                return;
            }
            Ok(placed) => placed.clone(),
        };
        let placed = &placed;
        if !self.assembly.fitted {
            self.assembly.camera = fit_section(placed, rect);
            self.assembly.fit_size = rect.size();
            self.assembly.fitted = true;
        } else if !self.assembly.camera_touched && rect.size() != self.assembly.fit_size {
            self.assembly.camera = fit_section(placed, rect);
            self.assembly.fit_size = rect.size();
        }
        if self.assembly.fit_requested
            || (!ui.ctx().egui_wants_keyboard_input() && ui.input(|input| input.key_pressed(egui::Key::F)))
        {
            self.assembly.fit_requested = false;
            self.assembly.camera = fit_section(placed, rect);
            self.assembly.fit_size = rect.size();
        }
        if std::mem::take(&mut self.assembly.check_view)
            && !self.assembly.fit_requested
            && !section_in_view(placed, self.assembly.camera, rect)
        {
            self.assembly.camera = fit_section(placed, rect);
            self.assembly.fit_size = rect.size();
        }
        // F4.5: the selected piece's handles.
        let handles = self.assembly_handles();
        // F4.4: a primary drag that starts on the selected piece carries it
        // to a ring (F4.5: on one of its handles, changes that value); any
        // other drag pans.
        if response.drag_started_by(egui::PointerButton::Primary) {
            let camera = self.assembly.camera;
            if let Some(pos) = response.interact_pointer_pos() {
                let grabbed = handles.iter().find(|h| camera.world_to_screen(Point::new(h.at.1, h.at.0), rect).distance(pos) <= HANDLE_PIXELS);
                if let Some(h) = grabbed {
                    let w = camera.screen_to_world(pos, rect);
                    self.assembly.drags += 1;
                    self.assembly.handle_drag = Some((h.clone(), (w.e, w.n), self.assembly.drags));
                }
            }
        }
        if let Some((h, start, n)) = self.assembly.handle_drag.clone() {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                let w = self.assembly.camera.screen_to_world(pos, rect);
                let v = h.dragged((w.e - start.0, w.n - start.1), ui.input(|i| i.modifiers.shift));
                self.assembly_set_handle(&h, v, n);
            }
            if response.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
                self.assembly.handle_drag = None;
            }
        }
        if response.drag_started_by(egui::PointerButton::Primary) && self.assembly.handle_drag.is_none() {
            let camera = self.assembly.camera;
            let start = response.interact_pointer_pos().map(|p| {
                let w = camera.screen_to_world(p, rect);
                (w.e, w.n)
            });
            let tol = PICK_PIXELS as f64 / camera.scale.max(1e-9);
            self.assembly.moving = start.and_then(|w| piece_at(&self.assembly.geometry, w, tol)).filter(|p| Some(*p) == self.assembly.selected);
        }
        if self.assembly.moving.is_none() && self.assembly.handle_drag.is_none() && (response.dragged_by(egui::PointerButton::Middle) || response.dragged_by(egui::PointerButton::Primary)) {
            self.assembly.camera.pan(response.drag_delta());
            self.assembly.camera_touched = true;
        }
        // Hover a piece to see it, click it to select it (F4.2); a click
        // on nothing clears the selection.
        let camera = self.assembly.camera;
        let world = |pos: egui::Pos2| {
            let w = camera.screen_to_world(pos, rect);
            (w.e, w.n)
        };
        let tol = PICK_PIXELS as f64 / camera.scale.max(1e-9);
        // The pointer, not `hover_pos`: while a library piece is dragged
        // the view isn't "hovered", but the piece under it is the target.
        let pointer = ui.input(|i| i.pointer.hover_pos()).filter(|p| rect.contains(*p) && (response.hovered() || response.dnd_hover_payload::<LibraryDrag>().is_some()));
        self.assembly.hover = pointer.and_then(|pos| piece_at(&self.assembly.geometry, world(pos), tol));
        // A subassembly picked in Browse Subassemblies waits for a click on
        // a ring: while it does, a click places it rather than selecting.
        let placing = self.assembly.placing.clone();
        if placing.is_some() && !ui.ctx().egui_wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.assembly_stop_placing();
        }
        let placing = self.assembly.placing.clone();
        let picked = if response.clicked() && placing.is_none() { response.interact_pointer_pos().map(|pos| piece_at(&self.assembly.geometry, world(pos), tol)) } else { None };
        // Rings: while a library piece or a piece is carried, every point a
        // piece can attach to; the one under the pointer is the target.
        let library_drag = response.dnd_hover_payload::<LibraryDrag>().is_some() || response.dnd_release_payload::<LibraryDrag>().is_some();
        let carrying = library_drag || self.assembly.moving.is_some() || placing.is_some();
        let rings: Vec<(String, f64, f64)> = if carrying { attach_rings(placed, self.assembly.moving.and_then(|m| self.assembly.geometry.iter().find(|g| g.piece == m)).map(|_| self.assembly.moving_points())) } else { Vec::new() };
        let ring = pointer.or_else(|| ui.input(|i| i.pointer.hover_pos()).filter(|p| rect.contains(*p))).and_then(|pos| {
            let s = |x: f64, y: f64| camera.world_to_screen(Point::new(y, x), rect);
            rings.iter().map(|(n, x, y)| (n, s(*x, *y).distance(pos))).filter(|(_, d)| *d <= RING_PIXELS).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(n, _)| n.clone())
        });
        // A library subassembly dropped on a ring is inserted there, on a
        // piece it swaps in (F4.3).
        let dropped = response.dnd_release_payload::<LibraryDrag>().map(|d| (ring.clone(), self.assembly.hover, d.0.clone()));
        let place_click = placing.as_ref().filter(|_| response.clicked()).map(|name| (name.clone(), ring.clone(), ui.input(|i| i.modifiers.shift)));
        let moved = if self.assembly.moving.is_some() && response.drag_stopped() { self.assembly.moving.take().map(|m| (m, ring.clone())) } else { None };
        if response.secondary_clicked() {
            self.assembly.menu_piece = self.assembly.hover;
        }
        let mut menu_swap: Option<(usize, String)> = None;
        if let Some(piece) = self.assembly.menu_piece {
            let current = self.assembly.open.as_ref().and_then(|o| o.assembly.pieces.get(piece)).map(|p| p.subassembly.clone()).unwrap_or_default();
            let names: Vec<String> = self.assembly.subs.iter().map(|s| s.name.clone()).filter(|n| !n.eq_ignore_ascii_case(&current)).collect();
            response.context_menu(|ui| {
                ui.label(RichText::new(format!("Piece {}  {current}", piece + 1)).strong());
                ui.menu_button("Swap with…", |ui| {
                    egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                        for n in &names {
                            if ui.button(n).named(&format!("View swap with: {n}")).clicked() {
                                menu_swap = Some((piece, n.clone()));
                                ui.close();
                            }
                        }
                    });
                });
            });
        }
        if response.hovered() {
            let scroll = ui.input(|input| input.smooth_scroll_delta().y);
            if scroll != 0.0 {
                if let Some(pointer) = response.hover_pos() {
                    self.assembly.camera.zoom_at(pointer, (scroll as f64 * 0.004).exp(), rect);
                    self.assembly.camera_touched = true;
                }
            }
        }

        paint_section(&painter, self.assembly.camera, rect, placed);
        let attach = self.assembly.selected.and_then(|i| {
            let open = self.assembly.open.as_ref()?;
            let name = open.assembly.pieces.get(i)?.attach.clone().unwrap_or_else(|| ORIGIN.to_owned());
            placed.get(&name)
        });
        let label = |i: usize| self.assembly.piece_label(i);
        paint_pieces(&painter, self.assembly.camera, rect, &self.assembly.geometry, self.assembly.hover, self.assembly.selected, attach, &label);
        paint_handles(&painter, self.assembly.camera, rect, &self.assembly_handles(), self.assembly.handle_drag.as_ref().map(|d| &d.0), ui.input(|i| i.pointer.hover_pos()));
        // F4.6: the selected piece's width and slope on a dimension line
        // under it (each side of a mirrored one); not while it is carried.
        let camera = self.assembly.camera;
        let screen = move |x: f64, y: f64| camera.world_to_screen(Point::new(y, x), rect);
        if !carrying {
            if let Some(s) = self.assembly.selected {
                for d in self.assembly.geometry.iter().filter(|g| g.piece == s).filter_map(looks::dimension) {
                    looks::paint_dimension(&painter, &screen, &d);
                }
            }
        }
        looks::paint_totals(&painter, rect, placed);
        // F4.6: drop targets glow while something is carried: every ring,
        // and the piece a library subassembly would swap into.
        let time = ui.input(|i| i.time);
        if carrying {
            ui.ctx().request_repaint();
        }
        if library_drag && ring.is_none() {
            if let Some(h) = self.assembly.hover {
                for g in self.assembly.geometry.iter().filter(|g| g.piece == h) {
                    looks::paint_glow_piece(&painter, &screen, g, time);
                }
            }
        }
        for (name, x, y) in &rings {
            let at = self.assembly.camera.world_to_screen(Point::new(*y, *x), rect);
            let on = ring.as_deref() == Some(name.as_str());
            looks::paint_glow_ring(&painter, at, if on { RING_PIXELS } else { POINT_RADIUS + 4.0 }, on, time);
            if on {
                painter.text(at + egui::vec2(0.0, -RING_PIXELS - 2.0), Align2::CENTER_BOTTOM, name, FontId::proportional(theme::font::LABEL), theme::TEXT_STRONG);
            }
        }
        if let Some(name) = &placing {
            painter.text(
                rect.left_top() + egui::vec2(12.0, 12.0),
                Align2::LEFT_TOP,
                format!("Placing '{name}': click a ring to attach it there. Shift-click: place it again. Esc: stop."),
                FontId::proportional(theme::font::LABEL),
                theme::PRIMARY,
            );
        }
        if let Some(hit) = picked {
            self.assembly_pick(hit);
        }
        match place_click {
            Some((name, Some(at), again)) => {
                self.assembly_insert_at(&at, &name);
                if again {
                    self.assembly.placing = Some(name);
                } else {
                    self.assembly.placing = None;
                }
            }
            Some((name, None, _)) => self.status = Some(Status::info(format!("Click one of the glowing rings to attach '{name}' there, or press Esc to stop."))),
            None => {}
        }
        match dropped {
            Some((Some(at), _, name)) => self.assembly_insert_at(&at, &name),
            Some((None, Some(piece), name)) => self.assembly_swap(piece, &name),
            Some((None, None, name)) => self.status = Some(Status::info(format!("Drop '{name}' onto a ring to attach it there, or onto a piece to swap it in."))),
            None => {}
        }
        match moved {
            Some((piece, Some(at))) => self.assembly_reattach(piece, &at),
            Some((_, None)) => self.status = Some(Status::info("Drop the piece onto a ring (a point it can attach to) to move it there.")),
            None => {}
        }
        if let Some((piece, name)) = menu_swap {
            self.assembly_swap(piece, &name);
        }
    }

    /// A piece picked in the view (or nothing): select it, and the pieces
    /// list and the Selected piece panel follow.
    pub(super) fn assembly_pick(&mut self, piece: Option<usize>) {
        if piece != self.assembly.selected {
            self.assembly.scroll_to_piece = piece.is_some();
        }
        self.assembly_select(piece);
    }
}

/// The size of a library row's section thumbnail (F4.6).
const THUMB_SIZE: egui::Vec2 = egui::vec2(46.0, 22.0);

/// A library subassembly being dragged from the Add piece list.
struct LibraryDrag(String);

/// How near (screen pixels) a press must be to grab a handle.
const HANDLE_PIXELS: f32 = 9.0;

/// The selected piece's handles: a square for a width, a triangle for a
/// slope, a diamond for a depth; the one dragged shows its value by the
/// pointer.
fn paint_handles(painter: &egui::Painter, camera: Camera, rect: egui::Rect, handles: &[ParamHandle], dragged: Option<&ParamHandle>, pointer: Option<egui::Pos2>) {
    for h in handles {
        let c = camera.world_to_screen(Point::new(h.at.1, h.at.0), rect);
        let r = 6.0;
        let pts: Vec<egui::Pos2> = match h.kind {
            HandleKind::Width => vec![c + egui::vec2(-r, -r), c + egui::vec2(r, -r), c + egui::vec2(r, r), c + egui::vec2(-r, r)],
            HandleKind::Slope => vec![c + egui::vec2(0.0, -r - 1.0), c + egui::vec2(r + 1.0, r), c + egui::vec2(-r - 1.0, r)],
            HandleKind::Depth => vec![c + egui::vec2(0.0, -r - 1.0), c + egui::vec2(r + 1.0, 0.0), c + egui::vec2(0.0, r + 1.0), c + egui::vec2(-r - 1.0, 0.0)],
        };
        let on = dragged.is_some_and(|d| d.param == h.param);
        painter.add(egui::Shape::convex_polygon(pts, if on { theme::PRIMARY } else { theme::CONTROL }, egui::Stroke::new(1.5, theme::PRIMARY)));
    }
    if let (Some(d), Some(p)) = (dragged, pointer) {
        let now = handles.iter().find(|h| h.param == d.param).map_or(d.value, |h| h.value);
        let unit = if d.kind == HandleKind::Slope { " %" } else { " m" };
        let text = format!("{} {now}{unit}", d.param);
        let galley = painter.layout_no_wrap(text, FontId::monospace(11.0), theme::TEXT_STRONG);
        let r = egui::Rect::from_min_size(p + egui::vec2(14.0, -22.0), galley.size() + egui::vec2(8.0, 4.0));
        painter.rect_filled(r, 3.0, theme::HOVER);
        painter.galley(r.min + egui::vec2(4.0, 2.0), galley, theme::TEXT_STRONG);
    }
}

/// A row of the Pieces list being dragged to another place.
struct PieceDrag(usize);

/// How near (screen pixels) a drop must be to a ring.
const RING_PIXELS: f32 = 11.0;

/// The points a carried piece may attach to: the origin and every placed
/// point, less `own` (the carried piece's own points and its dependents').
fn attach_rings(placed: &Placed, own: Option<Vec<String>>) -> Vec<(String, f64, f64)> {
    let own = own.unwrap_or_default();
    std::iter::once((ORIGIN.to_owned(), 0.0, 0.0))
        .chain(placed.points.iter().filter(|(n, ..)| n != ORIGIN).map(|(n, x, y)| (n.clone(), *x, *y)))
        .filter(|(n, ..)| !own.contains(n))
        .collect()
}

/// How near (in screen pixels) the pointer must be to a piece's line.
const PICK_PIXELS: f32 = 8.0;

/// The piece at section point `at`: inside one of its shapes, or within
/// `tol` of one of its links or points; the nearest wins.
fn piece_at(geometry: &[PieceGeometry], at: (f64, f64), tol: f64) -> Option<usize> {
    let seg = |p: (f64, f64), [a, b]: [(f64, f64); 2]| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
        let (x, y) = (a.0 + t * dx, a.1 + t * dy);
        ((p.0 - x).powi(2) + (p.1 - y).powi(2)).sqrt()
    };
    let inside = |ring: &[(f64, f64)]| {
        let mut c = false;
        let n = ring.len();
        for i in 0..n {
            let (a, b) = (ring[i], ring[(i + n - 1) % n]);
            if (a.1 > at.1) != (b.1 > at.1) && at.0 < (b.0 - a.0) * (at.1 - a.1) / (b.1 - a.1) + a.0 {
                c = !c;
            }
        }
        c
    };
    geometry
        .iter()
        .filter_map(|g| {
            let d = if g.shapes.iter().any(|s| inside(s)) {
                0.0
            } else {
                let links = g.links.iter().map(|l| seg(at, *l));
                let points = g.points.iter().map(|(_, x, y)| ((at.0 - x).powi(2) + (at.1 - y).powi(2)).sqrt());
                links.chain(points).fold(f64::INFINITY, f64::min)
            };
            (d <= tol).then_some((g.piece, d))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(p, _)| p)
}

/// Over the section: the hovered piece lit with its name, the selected
/// piece strong with its attach point as a dot, and every point a piece
/// could attach to as a small ring.
#[allow(clippy::too_many_arguments)]
fn paint_pieces(
    painter: &egui::Painter,
    camera: Camera,
    rect: egui::Rect,
    geometry: &[PieceGeometry],
    hover: Option<usize>,
    selected: Option<usize>,
    attach: Option<(f64, f64)>,
    label: &dyn Fn(usize) -> String,
) {
    let screen = |x: f64, y: f64| camera.world_to_screen(Point::new(y, x), rect);
    let light = |g: &PieceGeometry, color: egui::Color32, width: f32| {
        for s in &g.shapes {
            let pts: Vec<egui::Pos2> = s.iter().map(|(x, y)| screen(*x, *y)).collect();
            if pts.len() >= 3 {
                painter.add(theme::filled_polygon(&pts, color.gamma_multiply(0.25)));
            }
        }
        for [a, b] in &g.links {
            painter.line_segment([screen(a.0, a.1), screen(b.0, b.1)], egui::Stroke::new(width, color));
        }
    };
    if let Some(s) = selected {
        for g in geometry.iter().filter(|g| g.piece == s) {
            light(g, theme::SELECTED, 3.5);
        }
        for g in geometry.iter().filter(|g| g.piece != s) {
            for (_, x, y) in &g.points {
                painter.circle_stroke(screen(*x, *y), POINT_RADIUS + 3.0, egui::Stroke::new(1.0, theme::TEXT_DIM));
            }
        }
        if let Some((x, y)) = attach {
            painter.circle_filled(screen(x, y), POINT_RADIUS + 2.0, theme::SELECTED);
        }
    }
    if let Some(h) = hover.filter(|h| Some(*h) != selected) {
        for g in geometry.iter().filter(|g| g.piece == h) {
            light(g, theme::PRIMARY, 3.0);
        }
    }
    if let Some(h) = hover {
        if let Some(g) = geometry.iter().find(|g| g.piece == h && !g.points.is_empty()) {
            let (x, y) = g.points.iter().fold((0.0, f64::NEG_INFINITY), |acc, (_, x, y)| if *y > acc.1 { (*x, *y) } else { acc });
            let at = screen(x, y) + egui::vec2(0.0, -18.0);
            let galley = painter.layout_no_wrap(label(h), FontId::proportional(theme::font::LABEL), theme::TEXT_STRONG);
            let r = egui::Rect::from_center_size(at, galley.size() + egui::vec2(10.0, 4.0));
            painter.rect_filled(r, 3.0, theme::HOVER);
            painter.galley(r.min + egui::vec2(5.0, 2.0), galley, theme::TEXT_STRONG);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use civil_engine::test_support::TempDir;

    /// The open assembly's placed section, resolved through the tab's cache.
    fn placed(app: &mut ComposerApp) -> Placed {
        app.assembly.ensure_section(&app.codes);
        match &app.assembly.section {
            Some(Ok(placed)) => placed.clone(),
            other => panic!("the section did not place: {other:?}"),
        }
    }

    fn at(placed: &Placed, name: &str) -> (f64, f64) {
        let (x, y) = placed.get(name).unwrap_or_else(|| panic!("{name} was placed"));
        ((x * 1e6).round() / 1e6, (y * 1e6).round() / 1e6)
    }

    /// The starter library, opened on its Sample assembly.
    fn starter_app() -> (TempDir, ComposerApp) {
        let dir = TempDir::new("composer-assembly");
        let folder = dir.join("civil-library");
        let mut app = ComposerApp::assemble(folder, None);
        let file = app.library.join(ASSEMBLIES).join("Sample.json");
        app.assembly_open(&file);
        (dir, app)
    }

    /// F4.2: the view knows each piece. A point on the curb picks the
    /// curb, inside the lane's pavement picks the lane, the left copy picks
    /// its piece too, and empty space picks nothing; a pick selects it.
    #[test]
    fn a_click_in_the_view_selects_the_piece_under_it() {
        let (_dir, mut app) = starter_app();
        let p = placed(&mut app);
        let g = app.assembly.geometry.clone();
        assert_eq!(g.len(), 4, "lane and curb, each on both sides");
        let curb = at(&p, "CurbTopBack_R");
        assert_eq!(piece_at(&g, curb, 0.05), Some(1));
        let eop = at(&p, "EOP_R");
        assert_eq!(piece_at(&g, (eop.0 * 0.97, eop.1 - 0.03), 0.001), Some(0), "inside the pavement wedge, near its deep end");
        assert_eq!(piece_at(&g, (-curb.0, curb.1), 0.05), Some(1), "the mirrored copy");
        assert_eq!(piece_at(&g, (0.0, 50.0), 0.05), None);
        app.assembly_pick(Some(1));
        assert_eq!(app.assembly.selected, Some(1));
        assert!(app.assembly.scroll_to_piece, "the list scrolls to it");
        app.assembly_pick(None);
        assert_eq!(app.assembly.selected, None);
        assert_eq!(app.assembly.piece_label(1), "2  Curb (both sides)");
    }

    /// F4.6: every starter subassembly has a thumbnail with its shapes in
    /// colour; the Sample's lane measures edge to edge with its slope, the
    /// same on both sides; the totals are the outermost points.
    #[test]
    fn the_looks_measure_the_starter_sample() {
        let (_dir, mut app) = starter_app();
        let p = placed(&mut app);
        assert!(!app.assembly.subs.is_empty());
        for sub in &app.assembly.subs {
            let t = looks::thumb(&sub.name, &app.assembly.subs, &app.codes).unwrap_or_else(|| panic!("{} has a thumbnail", sub.name));
            assert!(!t.links.is_empty(), "{}", sub.name);
            assert!(t.bounds.2 > t.bounds.0, "{}", sub.name);
        }
        assert_eq!(looks::thumb("No such piece", &app.assembly.subs, &app.codes), None);
        let eop = at(&p, "EOP_R");
        let lane: Vec<looks::Dimension> = app.assembly.geometry.iter().filter(|g| g.piece == 0).filter_map(looks::dimension).collect();
        assert_eq!(lane.len(), 2, "one line under each side of the mirrored lane");
        assert!((lane[0].width - eop.0).abs() < 1e-6, "{lane:?}");
        assert_eq!(looks::dimension_text(&lane[0]), looks::dimension_text(&lane[1]));
        let slope = lane[0].slope.expect("a lane has a width");
        assert!((slope - eop.1 / eop.0 * 100.0).abs() < 1e-6, "the top falls to EOP: {slope}");
        let (left, right) = looks::side_widths(&p);
        let far = p.points.iter().map(|(_, x, _)| *x).fold(0.0, f64::max);
        assert!((right - far).abs() < 1e-9 && (left - right).abs() < 1e-6, "{left} {right}");
        // The shapes take their colour; the placed section says whose.
        assert_eq!(p.shapes.len(), p.shape_info.len());
        assert!(!p.shapes.is_empty());
    }

    /// F4.5: the selected lane has a width handle at its edge; a drag of
    /// 0.16 m outwards over several frames makes it 3.65 m in one Undo
    /// step, both sides follow, and a second drag is a step of its own.
    #[test]
    fn dragging_the_lane_width_handle_is_one_undo_step() {
        let (_dir, mut app) = starter_app();
        app.assembly_select(Some(0));
        let handles = app.assembly_handles();
        let h = handles.iter().find(|h| h.param == "Width").expect("a width handle").clone();
        assert_eq!((h.kind, h.point.as_str(), h.value), (HandleKind::Width, "EOP_R", 3.5));
        let steps = app.assembly.undo.len();
        for dx in [0.04, 0.09, 0.16] {
            let v = h.dragged((dx, 0.0), false);
            app.assembly_set_handle(&h, v, 1);
        }
        assert_eq!(app.assembly.undo.len(), steps + 1, "one drag, one step");
        let p = placed(&mut app);
        assert_eq!((at(&p, "EOP_R").0, at(&p, "EOP_L").0), (3.65, -3.65));
        assert_eq!(app.assembly_handles()[0].value, 3.65, "the handle follows");
        assert!(app.status.as_ref().unwrap().text.contains("Width 3.5 to 3.65 m"), "{:?}", app.status);
        let h2 = app.assembly_handles()[0].clone();
        app.assembly_set_handle(&h2, h2.dragged((-0.5, 0.0), false), 2);
        assert_eq!(app.assembly.undo.len(), steps + 2);
        app.assembly_history(true);
        app.assembly_history(true);
        assert_eq!(at(&placed(&mut app), "EOP_R").0, 3.5);
    }

    /// F4.4: a library piece dropped on a ring goes in there and pushes the
    /// pieces on that point out; a carried piece moves to a ring; a list
    /// drag reorders, and a piece can't go before its owner. Each one is
    /// one Undo step; a refusal is none.
    #[test]
    fn drag_and_drop_inserts_moves_and_reorders() {
        let (_dir, mut app) = starter_app();
        let pieces = |app: &ComposerApp| app.assembly.open.as_ref().unwrap().assembly.pieces.iter().map(|p| (p.subassembly.clone(), p.attach.clone())).collect::<Vec<_>>();
        let start = pieces(&app);
        app.assembly_insert_at("EOP_R", "Shoulder");
        assert_eq!(
            pieces(&app),
            [("Lane".to_string(), None), ("Shoulder".to_string(), Some("EOP_R".to_string())), ("Curb".to_string(), Some("ShoulderEdge_R".to_string()))]
        );
        assert_eq!(app.assembly.selected, Some(1), "the new piece is selected");
        assert_eq!(app.assembly.check.len(), 1, "the curb was pushed out: listed");
        assert!(app.status.as_ref().unwrap().text.contains("Piece 3 now attach"), "{:?}", app.status);
        let p = placed(&mut app);
        assert!(p.get("ShoulderEdge_L").is_some(), "mirrored like the lane it sits on");
        app.assembly_history(true);
        assert_eq!(pieces(&app), start);

        // The curb (piece 2) carried to the origin ring.
        app.assembly_reattach(1, "Origin");
        assert_eq!(pieces(&app)[1], ("Curb".to_string(), None));
        app.assembly_history(true);
        assert_eq!(pieces(&app), start);
        app.assembly_reattach(0, "CurbBackBottom_R");
        assert!(app.status.as_ref().unwrap().error, "the lane can't go on the curb that hangs off it");
        assert_eq!(pieces(&app), start);

        // The list: the curb can't come before the lane it sits on.
        let steps = app.assembly.undo.len();
        app.assembly_reorder(1, 0);
        assert!(app.status.as_ref().unwrap().text.contains("can't come before it"), "{:?}", app.status);
        assert_eq!((pieces(&app), app.assembly.undo.len()), (start.clone(), steps), "refused: nothing changed, no step");
        app.assembly_reattach(1, "Origin");
        app.assembly_reorder(1, 0);
        assert_eq!(pieces(&app)[0].0, "Curb", "two pieces on the origin reorder freely");
        assert_eq!(app.assembly.selected, Some(0));
    }

    /// The rings a carried piece may land on leave out its own points and
    /// those of the pieces hanging off it.
    #[test]
    fn a_carried_piece_has_no_rings_on_itself() {
        let (_dir, mut app) = starter_app();
        let p = placed(&mut app);
        let all = attach_rings(&p, None);
        assert_eq!(all[0].0, ORIGIN);
        assert!(all.iter().any(|(n, ..)| n == "CurbBackBottom_R"));
        app.assembly.moving = Some(0);
        let own = app.assembly.moving_points();
        assert!(own.iter().any(|n| n == "EOP_R") && own.iter().any(|n| n == "CurbBackBottom_R"), "the lane and the curb on it: {own:?}");
        let rings = attach_rings(&p, Some(own));
        assert_eq!(rings.iter().map(|(n, ..)| n.as_str()).collect::<Vec<_>>(), [ORIGIN]);
    }

    /// F4.3: swap the Sample's curb for a variant, then Save as new: the
    /// new file has the variant, the original file is untouched.
    #[test]
    fn swap_a_piece_then_save_as_new_keeps_the_original() {
        let (_dir, mut app) = starter_app();
        let mut b = civil_engine::starter::curb();
        b.name = "Curb B".into();
        b.save(&app.library.join("Curb B.json")).unwrap();
        app.assembly_refresh();
        let original = app.library.join(ASSEMBLIES).join("Sample.json");
        let before = std::fs::read(&original).unwrap();
        app.assembly_swap(1, "Curb B");
        let open = &app.assembly.open.as_ref().unwrap().assembly;
        assert_eq!(open.pieces[1].subassembly, "Curb B");
        assert_eq!(open.pieces[1].attach.as_deref(), Some("EOP_R"), "attach kept");
        assert!(app.assembly.check.is_empty());
        assert!(app.status.as_ref().unwrap().text.starts_with("Swapped piece 2 'Curb' for 'Curb B'."), "{:?}", app.status);
        assert!(app.assembly.dirty());
        // Undo puts it back, Redo again.
        app.assembly_history(true);
        assert_eq!(app.assembly.open.as_ref().unwrap().assembly.pieces[1].subassembly, "Curb");
        app.assembly_history(false);
        assert_eq!(app.assembly.open.as_ref().unwrap().assembly.pieces[1].subassembly, "Curb B");
        let name = app.assembly_save_as_default();
        assert_eq!(name, "Sample \u{2013} Curb B");
        app.assembly_save_as_new(&name).unwrap();
        let new_file = app.library.join(ASSEMBLIES).join(format!("{name}.json"));
        let saved = AssemblyFile::load(&new_file).unwrap();
        assert_eq!((saved.name.as_str(), saved.pieces[1].subassembly.as_str()), (name.as_str(), "Curb B"));
        assert_eq!(std::fs::read(&original).unwrap(), before, "the original is untouched");
        assert!(!app.assembly.dirty(), "the new file is open and saved");
        assert_eq!(app.assembly.open.as_ref().unwrap().file, new_file);
        assert!(app.assembly_save_as_new(&name).unwrap_err().contains("already has"));
        assert_eq!(app.assembly_save_as_default(), "Sample \u{2013} Curb B copy", "no swap since: a copy name");
    }

    /// A swap that can't match an attachment lists it in Check; choosing a
    /// point there re-attaches it, as one Undo step.
    #[test]
    fn a_guessed_attachment_is_listed_and_can_be_changed() {
        let (_dir, mut app) = starter_app();
        app.assembly_swap(0, "Shoulder");
        assert_eq!(app.assembly.check.len(), 1, "the curb was on the lane's EOP_R");
        assert_eq!(app.assembly.check[0].piece, 2);
        assert!(app.status.as_ref().unwrap().text.contains("re-attached by guess"));
        app.assembly_set_attach(1, "Origin");
        assert_eq!(app.assembly.open.as_ref().unwrap().assembly.pieces[1].attach, None);
        app.assembly_history(true);
        assert_ne!(app.assembly.open.as_ref().unwrap().assembly.pieces[1].attach, None);
    }

    /// The Assembly tab judges its own file: clean on open and after a
    /// refresh, on after an edit, off after the save.
    #[test]
    fn the_assembly_tab_offers_save_only_with_edits() {
        let (_dir, mut app) = starter_app();
        app.tab = crate::composer::Tab::Assembly;
        assert!(app.assembly_is_open() && !app.assembly_can_save() && !app.active_has_edits());
        app.assembly_refresh();
        assert!(!app.assembly_can_save(), "a refresh alone is not an edit");
        let piece = app.assembly.open.as_ref().unwrap().assembly.pieces[0].subassembly.clone();
        app.assembly_add_piece(piece);
        assert!(app.assembly_can_save() && app.active_has_edits());
        assert!(app.request_save_active());
        assert!(!app.assembly_can_save() && !app.active_has_edits(), "saved: clean again");
    }

    #[test]
    fn a_renamed_library_subassembly_follows_in_the_open_assembly() {
        let (_dir, mut app) = starter_app();
        // One edit that is not saved, so the rename must keep the state.
        app.assembly.open.as_mut().unwrap().assembly.pieces[0].attach = Some("Origin".to_owned());
        let dirty = app.assembly.open.as_ref().unwrap().dirty();
        assert!(dirty, "the edit is unsaved");

        app.follow_subassembly_rename(|piece| piece.eq_ignore_ascii_case("Lane"), "Road");

        let open = app.assembly.open.as_ref().expect("the sample stays open");
        assert!(open.assembly.pieces.iter().all(|piece| piece.subassembly != "Lane"));
        assert!(open.saved.pieces.iter().all(|piece| piece.subassembly != "Lane"));
        assert_eq!(open.assembly.pieces[0].subassembly, "Road");
        assert_eq!(open.saved.pieces[0].subassembly, "Road");
        assert_eq!(open.assembly.pieces[1].subassembly, "Curb", "another piece is left alone");
        assert_eq!(open.dirty(), dirty, "the unsaved state is unchanged");
        assert!(app.assembly.section.is_none(), "the section is placed again");
    }

    #[test]
    fn a_point_rename_warns_about_the_open_assembly_attaching_to_it() {
        let (_dir, mut app) = starter_app();
        // The curb attaches to the lane's line that is named by its point.
        app.assembly.open.as_mut().unwrap().assembly.pieces[1].attach = Some("PavementBottom_R".to_owned());
        app.open_named("Lane");

        let renamed = crate::composer::rename::rename_point(&mut app, "PavementBottom", "PavementBase")
            .expect("the point is renamed");
        let warning = renamed.warning.expect("the open assembly's attach is reported");
        assert!(warning.contains("Sample"), "{warning}");
        assert!(warning.contains("PavementBottom_R") && warning.contains("PavementBase_R"), "{warning}");
        // The warning only names it: the assembly keeps its attach.
        let open = app.assembly.open.as_ref().unwrap();
        assert_eq!(open.assembly.pieces[1].attach.as_deref(), Some("PavementBottom_R"));
    }

    #[test]
    fn the_sample_assembly_places_both_sides_with_mirror() {
        let (_dir, mut app) = starter_app();
        let placed = placed(&mut app);
        // The lane falls 2 % over 3.5 m; the curb stands on its edge.
        assert_eq!(at(&placed, "EOP_R"), (3.5, -0.07));
        assert_eq!(at(&placed, "PavementBottom_R"), (3.5, -0.14));
        assert_eq!(at(&placed, "CurbTopFront_R"), (3.5, 0.08));
        assert_eq!(at(&placed, "CurbTopBack_R"), (3.65, 0.08));
        assert_eq!(at(&placed, "CurbBackBottom_R"), (3.65, -0.07));
        // Mirror puts the same section on the left.
        assert_eq!(at(&placed, "EOP_L"), (-3.5, -0.07));
        assert_eq!(at(&placed, "PavementBottom_L"), (-3.5, -0.14));
        assert_eq!(at(&placed, "CurbTopFront_L"), (-3.5, 0.08));
        assert_eq!(at(&placed, "CurbTopBack_L"), (-3.65, 0.08));
        assert_eq!(at(&placed, "CurbBackBottom_L"), (-3.65, -0.07));
        // The sample's four pieces resolve to four components, two a side.
        let open = app.assembly.open.as_ref().expect("the sample opened");
        let assembly = open.assembly.resolve_with(&app.assembly.subs, &app.codes).unwrap();
        assert_eq!(assembly.components.len(), 4);
    }

    #[test]
    fn a_piece_attaches_to_a_point_of_the_piece_before() {
        let (_dir, mut app) = starter_app();
        let open = app.assembly.open.as_mut().expect("the sample opened");
        // A lane on the centreline, then a curb attached to its edge.
        open.assembly.pieces = vec![
            Piece { subassembly: "Lane".into(), side: None, attach: None, values: Vec::new(), mirror: false },
            Piece {
                subassembly: "Curb".into(),
                side: Some(Side::Right),
                attach: Some("EOP_R".into()),
                values: Vec::new(),
                mirror: false,
            },
        ];
        app.assembly.invalidate();
        let placed = placed(&mut app);
        assert_eq!(at(&placed, "EOP_R"), (3.5, -0.07));
        // The curb's origin is the lane edge: its face top rises from it.
        assert_eq!(at(&placed, "CurbTopFront_R"), (3.5, 0.08));
        assert_eq!(at(&placed, "CurbBackBottom_R"), (3.65, -0.07));

        // The attach choices before the curb are Origin and the lane's lines.
        let open = app.assembly.open.as_ref().unwrap();
        let choices = attach_choices(&open.assembly, 1, &app.assembly.subs, &app.codes);
        assert_eq!(choices[0], ORIGIN);
        assert!(choices.iter().any(|name| name == "EOP_R"), "{choices:?}");
        // With Mirror on the lane its mirrored edge is a choice too.
        let mut mirrored = open.assembly.clone();
        mirrored.pieces[0].mirror = true;
        let choices = attach_choices(&mirrored, 1, &app.assembly.subs, &app.codes);
        assert!(choices.iter().any(|name| name == "EOP_L"), "{choices:?}");
        // The first piece attaches to the centreline only.
        assert_eq!(attach_choices(&mirrored, 0, &app.assembly.subs, &app.codes), [ORIGIN]);
    }

    #[test]
    fn the_attach_list_names_the_piece_but_stores_the_bare_name() {
        let (_dir, mut app) = starter_app();
        let lane = |attach: Option<&str>| Piece {
            subassembly: "Lane".into(),
            side: None,
            attach: attach.map(str::to_owned),
            values: Vec::new(),
            mirror: true,
        };
        app.assembly.open.as_mut().unwrap().assembly.pieces = vec![lane(None), lane(Some("EOP_R")), lane(Some("EOP_R2"))];
        let open = app.assembly.open.as_ref().unwrap();
        let (subs, codes) = (&app.assembly.subs, &app.codes);
        let choices = attach_choices(&open.assembly, 2, subs, codes);
        assert!(choices.iter().any(|name| name == "EOP_R2"));
        assert_eq!(attach_label("EOP_R", 2, &open.assembly, subs, codes), "EOP_R (piece 1)");
        assert_eq!(attach_label("EOP_R2", 2, &open.assembly, subs, codes), "EOP_R2 (piece 2)");
        assert_eq!(attach_label(ORIGIN, 2, &open.assembly, subs, codes), ORIGIN);
        // The choices, which are what is stored, stay bare names.
        assert!(choices.iter().all(|name| !name.contains("piece")));
    }

    #[test]
    fn a_fit_leaves_room_for_the_labels_and_a_far_piece_leaves_the_view() {
        let (_dir, mut app) = starter_app();
        let placed = placed(&mut app);
        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(900.0, 500.0));
        let camera = fit_section(&placed, rect);
        assert!(section_in_view(&placed, camera, rect));
        let (min, max) = section_bounds(&placed).unwrap();
        let right = camera.world_to_screen(max, rect).x.max(camera.world_to_screen(min, rect).x);
        assert!(rect.right() - right >= LABEL_ROOM, "room {}", rect.right() - right);
        // Zoomed in off-centre, the section is out of view.
        let mut away = camera;
        away.pan(egui::vec2(2000.0, 0.0));
        assert!(!section_in_view(&placed, away, rect));
    }

    #[test]
    fn a_value_changes_the_placed_piece_and_writes_its_exact_name() {
        let (_dir, mut app) = starter_app();
        {
            let open = app.assembly.open.as_mut().unwrap();
            open.assembly.pieces = vec![Piece {
                subassembly: "Lane".into(),
                side: None,
                attach: None,
                values: Vec::new(),
                mirror: false,
            }];
        }
        app.assembly.invalidate();
        let placed_section = placed(&mut app);
        assert_eq!(at(&placed_section, "EOP_R"), (3.5, -0.07), "the default width");

        // The starter lane's named number is 'Width'; the piece gets 4.25.
        {
            let open = app.assembly.open.as_mut().unwrap();
            let piece = &mut open.assembly.pieces[0];
            let lane = find_subassembly(&app.assembly.subs, "Lane").unwrap();
            let width = lane.parameters.iter().find(|p| p.name == "Width").expect("the lane has a Width");
            assert_eq!(effective_value(piece, width), Some(3.5));
            set_value(piece, &width.name, ParameterValue::Number(4.25));
            assert_eq!(effective_value(piece, width), Some(4.25));
        }
        app.assembly.invalidate();
        let placed_section = placed(&mut app);
        assert_eq!(at(&placed_section, "EOP_R"), (4.25, -0.085));
    }

    /// A piece value cell takes a number or an expression over the piece's
    /// other values; a bad one is refused with the resolver's reason and the
    /// piece keeps its last value.
    #[test]
    fn a_piece_value_takes_an_expression_and_a_bad_one_is_not_saved() {
        let (_dir, mut app) = starter_app();
        {
            let open = app.assembly.open.as_mut().unwrap();
            open.assembly.pieces = vec![Piece {
                subassembly: "Lane".into(),
                side: None,
                attach: None,
                values: Vec::new(),
                mirror: false,
            }];
        }
        {
            let lane = app.assembly.subs.iter_mut().find(|sub| sub.name == "Lane").expect("the starter Lane");
            lane.parameters.push(Parameter::new("Factor".to_owned(), ParameterValue::Number(2.0)));
            lane.parameters.push(Parameter::new("Half".to_owned(), ParameterValue::Expression("Width/2".to_owned())));
        }
        app.assembly.invalidate();
        assert_eq!(at(&placed(&mut app), "EOP_R"), (3.5, -0.07), "the default width");

        let lane = find_subassembly(&app.assembly.subs, "Lane").unwrap();
        let [width, factor, half] = &lane.parameters[..] else { panic!("the lane's three parameters") };
        let open = app.assembly.open.as_mut().unwrap();
        let piece = &mut open.assembly.pieces[0];
        // The box shows the subassembly's default until the piece has a value.
        assert_eq!(effective_text(piece, width), &ParameterValue::Number(3.5));
        // An expression over another value: the piece gets it as written.
        let value = apply_piece_value(piece, width, lane, "Factor*3.5").unwrap();
        assert_eq!(value, ParameterValue::Expression("Factor*3.5".to_owned()));
        assert_eq!(
            piece.values,
            [Parameter::new("Width".to_owned(), ParameterValue::Expression("Factor*3.5".to_owned()))]
        );
        // A bad expression is refused with the resolver's reason and the
        // piece keeps its value, exactly as the cell keeps the text.
        let error = apply_piece_value(piece, width, lane, "Factor*").unwrap_err();
        assert!(error.contains("ends early"), "{error}");
        assert_eq!(effective_text(piece, width), &ParameterValue::Expression("Factor*3.5".to_owned()));
        // The resolver's names are case-sensitive, and a cycle is refused.
        let error = apply_piece_value(piece, factor, lane, "width*2").unwrap_err();
        assert!(error.contains("'width'"), "{error}");
        let error = apply_piece_value(piece, half, lane, "Half/2").unwrap_err();
        assert!(error.contains("cycle"), "{error}");
        // Another expression reads over the piece's own Width override.
        apply_piece_value(piece, half, lane, "Width/3").unwrap();
        assert_eq!(
            piece.values[1],
            Parameter::new("Half".to_owned(), ParameterValue::Expression("Width/3".to_owned()))
        );
        app.assembly.invalidate();
        let placed_section = placed(&mut app);
        assert_eq!(at(&placed_section, "EOP_R"), (7.0, -0.14), "Width is Factor*3.5 = 7, so the 2 % lane drops 0.14");
    }

    #[test]
    fn opening_and_saving_write_the_assemblies_folder() {
        let dir = TempDir::new("composer-assembly-save");
        let folder = dir.join("civil-library");
        let mut app = ComposerApp::assemble(folder.clone(), None);
        let file = folder.join(ASSEMBLIES).join("Road.json");
        let assembly = AssemblyFile {
            version: ASSEMBLY_VERSION,
            name: "Road".into(),
            pieces: vec![Piece {
                subassembly: "Lane".into(),
                side: None,
                attach: None,
                values: Vec::new(),
                mirror: true,
            }],
        };
        assembly.save(&file).unwrap();
        // The file joins the list on the next refresh.
        app.assembly_refresh();
        assert!(app.assembly.entries.iter().any(|entry| entry.label == "Road"));

        app.assembly_open(&file);
        assert!(!app.assembly_dirty(), "a freshly opened file is saved");
        {
            let open = app.assembly.open.as_mut().unwrap();
            open.assembly.pieces[0].mirror = false;
        }
        assert!(app.assembly_dirty());
        assert!(app.assembly_request_save());
        assert!(!app.assembly_dirty());
        let reloaded = AssemblyFile::load(&file).unwrap();
        assert!(!reloaded.pieces[0].mirror, "the save kept the edit");
    }

    #[test]
    fn saving_an_empty_assembly_is_refused_with_the_engine_reason() {
        let dir = TempDir::new("composer-assembly-empty");
        let mut app = ComposerApp::assemble(dir.join("civil-library"), None);
        app.assembly.new_name = "Empty".into();
        app.assembly_request_new();
        assert!(app.assembly.open.is_some(), "the new assembly opens");
        assert!(!app.assembly_request_save(), "no pieces: Save is refused");
        assert!(app.status.as_ref().is_some_and(|status| status.error && status.text.contains("no pieces")));
        assert!(!app.library.join(ASSEMBLIES).join("Empty.json").exists());
    }

    #[test]
    fn a_new_assembly_needs_a_plain_free_name() {
        let dir = TempDir::new("composer-assembly-name");
        let mut app = ComposerApp::assemble(dir.join("civil-library"), None);
        for bad in ["", "a/b", "a:b", ".hidden"] {
            app.assembly.new_name = bad.into();
            app.assembly_request_new();
            assert!(app.assembly.open.is_none(), "{bad:?} is refused");
            assert!(app.status.as_ref().is_some_and(|status| status.error));
        }
        app.assembly.new_name = "Sample".into();
        app.assembly_request_new();
        assert!(app.assembly.open.is_none(), "an existing assembly file is refused");
    }

    #[test]
    fn the_unsaved_ask_guards_closing_opening_and_a_new_assembly() {
        let (_dir, mut app) = starter_app();
        {
            let open = app.assembly.open.as_mut().unwrap();
            open.assembly.pieces[0].mirror = false;
        }
        assert!(app.assembly_dirty());
        // Close: the ask opens instead.
        app.request_close();
        assert!(!app.close_now);
        assert!(app.assembly_ask_open());
        // Cancel stays.
        app.assembly_click_ask(UnsavedClick::Cancel);
        assert!(!app.close_now && !app.assembly_ask_open() && app.assembly_dirty());
        // Discard closes and forgets the edits.
        app.request_close();
        app.assembly_click_ask(UnsavedClick::Discard);
        assert!(app.close_now, "discard goes on to close");
        assert!(!app.assembly_dirty());

        // Opening another assembly asks first; the open one stays on Cancel.
        let dir = TempDir::new("composer-assembly-ask");
        let second = dir.join("civil-library");
        ComposerApp::assemble(second.clone(), None);
        let target = second.join(ASSEMBLIES).join("Sample.json");
        {
            let open = app.assembly.open.as_mut().unwrap();
            assert!(!open.assembly.pieces.is_empty());
            open.assembly.pieces[0].mirror = true;
        }
        app.close_now = false;
        app.assembly_request_open(target.clone());
        assert!(app.assembly_ask_open());
        app.assembly_click_ask(UnsavedClick::Cancel);
        assert_eq!(app.assembly.open.as_ref().unwrap().file, app.library.join(ASSEMBLIES).join("Sample.json"));

        // A new assembly asks too, and Save writes the open one first.
        app.assembly.new_name = "Second".into();
        app.assembly_request_new();
        assert!(matches!(app.assembly.ask, Some(Ask::New(_))));
        app.assembly_click_ask(UnsavedClick::Discard);
        let open = app.assembly.open.as_ref().unwrap();
        assert_eq!(open.assembly.name, "Second");
        assert!(open.assembly.pieces.is_empty());
        assert!(app.assembly.new_name.is_empty(), "the name box is cleared once the assembly starts");
    }

    #[test]
    fn a_missing_subassembly_is_reported_and_does_not_stop_the_file_opening() {
        let dir = TempDir::new("composer-assembly-missing");
        let folder = dir.join("civil-library");
        std::fs::create_dir_all(&folder).unwrap();
        let mut app = ComposerApp::assemble(folder.clone(), None);
        let file = folder.join(ASSEMBLIES).join("Broken.json");
        let assembly = AssemblyFile {
            version: ASSEMBLY_VERSION,
            name: "Broken".into(),
            pieces: vec![Piece {
                subassembly: "Nope".into(),
                side: None,
                attach: None,
                values: Vec::new(),
                mirror: false,
            }],
        };
        assembly.save(&file).unwrap();
        app.assembly_open(&file);
        assert!(app.assembly.open.is_some(), "the file opens to be fixed");
        app.assembly.ensure_section(&app.codes);
        let error = match &app.assembly.section {
            Some(Err(error)) => error.clone(),
            other => panic!("expected a resolve error, got {other:?}"),
        };
        assert!(error.contains("No subassembly"), "{error}");
    }

    #[test]
    fn mirror_is_per_piece_and_values_read_back_from_the_file() {
        let dir = TempDir::new("composer-assembly-mirror");
        let folder = dir.join("civil-library");
        let mut app = ComposerApp::assemble(folder.clone(), None);
        let file = folder.join(ASSEMBLIES).join("Sides.json");
        let assembly = AssemblyFile {
            version: ASSEMBLY_VERSION,
            name: "Sides".into(),
            pieces: vec![
                Piece { subassembly: "Lane".into(), side: None, attach: None, values: Vec::new(), mirror: true },
                Piece {
                    subassembly: "Curb".into(),
                    side: Some(Side::Left),
                    attach: Some("EOP_R".into()),
                    values: vec![Parameter::new("Height", ParameterValue::Number(0.2))],
                    mirror: true,
                },
            ],
        };
        assembly.save(&file).unwrap();
        app.assembly_open(&file);
        let placed = placed(&mut app);
        // The curb keeps its 0.2 m height: side Left over the lane's edge,
        // and its Mirror copy on the lane's mirrored edge to the right.
        assert_eq!(at(&placed, "CurbTopFront_L"), (3.5, 0.13));
        assert_eq!(at(&placed, "CurbTopFront_R"), (-3.5, 0.13));
        // The value comes back with the file.
        app.assembly_refresh();
        app.assembly_open(&file);
        let open = app.assembly.open.as_ref().unwrap();
        assert_eq!(open.assembly.pieces[1].values[0].value, ParameterValue::Number(0.2));
    }

    #[test]
    fn save_to_project_is_offered_in_the_action_row_only_with_a_project() {
        let (dir, mut app) = starter_app();
        // No project: no button at all.
        assert_eq!(app.assembly_project_save_state(), None);
        app.set_project(Some(dir.join("job")));
        // A saved, clean assembly: ready.
        assert_eq!(app.assembly_project_save_state(), Some((true, "")));
        // Unsaved edits: greyed, with the reason.
        app.assembly_remove_piece(0);
        let (ready, reason) = app.assembly_project_save_state().unwrap();
        assert!(!ready && reason.contains("Save the assembly first"), "{reason}");
        // Nothing open: greyed, with the reason.
        app.assembly.open = None;
        let (ready, reason) = app.assembly_project_save_state().unwrap();
        assert!(!ready && reason.contains("Open or start an assembly"), "{reason}");
    }

    #[test]
    fn a_copy_whose_library_files_are_gone_reads_project_only() {
        assert_eq!(project_only_note(&[]), None);
        assert_eq!(
            project_only_note(&["Basic Road".to_owned(), "Daylight".to_owned(), "Shoulder".to_owned()]).as_deref(),
            Some("Project only (not in your library): Basic Road, Daylight, Shoulder")
        );
        // From a real project: delete the library's assembly file after
        // the copy is made; the offer names it plainly, with no "assembly".
        let (dir, mut app) = starter_app();
        app.set_project(Some(dir.join("job")));
        app.assembly_save_to_project();
        let file = app.assembly.open.as_ref().unwrap().file.clone();
        let name = app.assembly.offers[0].name.clone();
        std::fs::remove_file(&file).unwrap();
        app.project_refresh();
        assert_eq!(app.assembly.offers[0].gone, [name.clone()], "{:?}", app.assembly.offers[0]);
        assert_eq!(project_only_note(&app.assembly.offers[0].gone), Some(format!("Project only (not in your library): {name}")));
    }

    #[test]
    fn save_to_project_copies_and_update_is_offered_then_taken() {
        let (dir, mut app) = starter_app();
        app.set_project(Some(dir.join("job")));
        assert!(app.assembly.offers.is_empty());
        app.assembly_save_to_project();
        assert!(!app.status.as_ref().unwrap().error, "{:?}", app.status);
        assert_eq!(app.assembly.offers.len(), 1);
        assert!(app.assembly.offers[0].newer.is_empty(), "a fresh copy is current");
        // The library changes: the offer names the piece, nothing updates alone.
        let piece = app.assembly.open.as_ref().unwrap().assembly.pieces[0].subassembly.clone();
        let lib_file = app.library.join(format!("{piece}.json"));
        let mut changed = civil_engine::subassembly::Subassembly::load(&lib_file).unwrap();
        let ParameterValue::Number(value) = &mut changed.parameters[0].value else { panic!("the starter's Width is a number") };
        *value += 0.01;
        changed.save(&lib_file).unwrap();
        app.assembly_refresh();
        let offer = app.assembly.offers[0].clone();
        assert_eq!(offer.newer, [format!("piece {piece}")]);
        app.assembly_update_copy(&offer.name);
        assert!(!app.status.as_ref().unwrap().error, "{:?}", app.status);
        assert!(app.assembly.offers[0].newer.is_empty(), "the update brought the copy up");
        assert!(app.assembly.offers[0].error.is_none(), "the copy still loads");
    }

    /// F4.7: the Used by line names the corridor and its regions; Save
    /// offers the update; Save and update the corridors writes the library
    /// file, brings it into the project's copy and marks the corridor out
    /// of date (it waits when auto rebuild is paused, F2).
    #[test]
    fn save_and_update_the_corridors_marks_the_corridors_that_use_the_assembly() {
        use civil_engine::{corridor_state, update};
        let (dir, mut app) = starter_app();
        let job = dir.join("job");
        app.set_project(Some(job.clone()));
        assert!(app.assembly_used_by().is_empty());
        app.assembly_save_to_project();
        std::fs::write(job.join("project.json"), r#"{"name": "job"}"#).unwrap();
        std::fs::create_dir_all(job.join("corridor")).unwrap();
        let corridor = serde_json::json!({"name": "Main Road", "alignment": "A", "profile": "FG", "assembly": "Sample", "frequency": 10.0, "regions": [
            {"start": 0.0, "end": 50.0, "assembly": "Sample"},
            {"start": 50.0, "end": 80.0, "assembly": "Other"},
            {"start": 80.0, "end": 100.0, "assembly": "Sample"},
        ]});
        std::fs::write(job.join("corridor").join("Main Road.json"), serde_json::to_string_pretty(&corridor).unwrap()).unwrap();
        app.assembly_refresh();
        assert_eq!(used_by_text(&app.assembly_used_by()), "corridor Main Road, regions 1 and 3");
        assert!(!app.assembly_can_update_corridors(), "the copy is the assembly as saved");
        // An edit, then a plain Save: the library only, and the offer.
        app.assembly_select(Some(0));
        let h = app.assembly_handles().into_iter().find(|h| h.kind == HandleKind::Width).expect("the lane has a width handle");
        app.assembly_set_handle(&h, h.value + 0.25, 1);
        assert!(app.assembly_can_update_corridors());
        assert!(app.assembly_request_save());
        let text = app.status.as_ref().unwrap().text.clone();
        assert!(text.contains("Used by corridor Main Road, regions 1 and 3") && text.contains("Save and update the corridors"), "{text}");
        assert!(corridor_state::read(&job, "Main Road").out_of_date.is_none(), "a plain Save leaves the project alone");
        assert!(app.assembly_can_update_corridors(), "the library is newer than the copy now");
        // The one step: the copy follows and the corridor is marked.
        assert!(app.assembly_save_and_update(), "{:?}", app.status);
        let text = app.status.as_ref().unwrap().text.clone();
        assert!(text.starts_with("Saved and updated Sample") && text.contains("Main Road") && !text.contains("paused"), "{text}");
        assert!(corridor_state::read(&job, "Main Road").out_of_date.is_some());
        assert!(update::corridor_rebuilds(&job, "Main Road"), "auto rebuild is on: the drawing rebuilds it");
        assert!(!app.assembly_can_update_corridors());
        let (copy, _) = app.assembly.project.as_ref().unwrap().load_assembly_copy("Sample").unwrap();
        assert_eq!(copy, app.assembly.open.as_ref().unwrap().assembly, "the project's copy is the edited assembly");
        // Paused: with unsaved edits it saves, updates and only marks.
        corridor_state::clear_out_of_date(&job, "Main Road").unwrap();
        update::set_auto_rebuild(&job, false).unwrap();
        let h = app.assembly_handles().into_iter().find(|x| x.param == h.param).unwrap();
        app.assembly_set_handle(&h, h.value + 0.25, 2);
        assert!(app.assembly_dirty());
        assert!(app.assembly_save_and_update(), "{:?}", app.status);
        assert!(!app.assembly_dirty());
        assert!(app.status.as_ref().unwrap().text.contains("Auto rebuild is paused"), "{:?}", app.status);
        assert!(corridor_state::read(&job, "Main Road").out_of_date.is_some());
        assert!(!update::corridor_rebuilds(&job, "Main Road"));
    }

    #[test]
    fn a_damaged_project_copy_still_offers_update_and_update_repairs_it() {
        let (dir, mut app) = starter_app();
        app.set_project(Some(dir.join("job")));
        app.assembly_save_to_project();
        let path = dir.join("job").join("composer").join("assemblies").join("Sample.json");
        std::fs::write(&path, "{not json").unwrap();
        app.assembly_refresh();
        let offer = app.assembly.offers[0].clone();
        assert!(offer.error.is_some(), "the damage is reported");
        assert!(offer.newer.iter().any(|l| l.contains("assembly Sample")), "Update is offered: {:?}", offer.newer);
        app.assembly_update_copy(&offer.name);
        assert!(!app.status.as_ref().unwrap().error, "{:?}", app.status);
        let offer = app.assembly.offers[0].clone();
        assert!(offer.error.is_none() && offer.newer.is_empty(), "the copy is repaired: {offer:?}");
    }

    #[test]
    fn a_damaged_library_file_is_named_in_the_offer_and_no_update_is_offered() {
        let (dir, mut app) = starter_app();
        app.set_project(Some(dir.join("job")));
        app.assembly_save_to_project();
        let piece = app.assembly.open.as_ref().unwrap().assembly.pieces[0].subassembly.clone();
        std::fs::write(app.library.join(format!("{piece}.json")), "{not json").unwrap();
        app.assembly_refresh();
        let offer = app.assembly.offers[0].clone();
        assert!(offer.unreadable.iter().any(|l| l == &format!("piece {piece}")), "{offer:?}");
        assert!(offer.blocked, "Update is not offered for a file it cannot use: {offer:?}");
    }

    #[test]
    fn a_damaged_piece_blocks_update_even_when_another_piece_is_newer() {
        let (dir, mut app) = starter_app();
        app.set_project(Some(dir.join("job")));
        app.assembly_save_to_project();
        let pieces: Vec<String> = app.assembly.open.as_ref().unwrap().assembly.pieces.iter().map(|p| p.subassembly.clone()).collect();
        assert!(pieces.len() >= 2, "{pieces:?}");
        std::fs::write(app.library.join(format!("{}.json", pieces[0])), "{not json").unwrap();
        let other = app.library.join(format!("{}.json", pieces[1]));
        let mut changed = civil_engine::subassembly::Subassembly::load(&other).unwrap();
        let ParameterValue::Number(value) = &mut changed.parameters[0].value else { panic!("a number") };
        *value += 0.01;
        changed.save(&other).unwrap();
        app.assembly_refresh();
        let offer = app.assembly.offers[0].clone();
        assert!(!offer.newer.is_empty() && !offer.unreadable.is_empty(), "{offer:?}");
        assert!(offer.blocked, "Update would refuse: {offer:?}");
    }

    #[test]
    fn a_damaged_file_the_library_no_longer_names_does_not_block_update() {
        let (dir, mut app) = starter_app();
        app.set_project(Some(dir.join("job")));
        app.assembly_save_to_project();
        let piece = app.assembly.open.as_ref().unwrap().assembly.pieces[0].subassembly.clone();
        std::fs::write(app.library.join(format!("{piece}.json")), "{not json").unwrap();
        // The library's assembly stops naming it.
        let lib_asm = app.library.join("assemblies").join("Sample.json");
        let text = std::fs::read_to_string(&lib_asm).unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
        value["pieces"].as_array_mut().unwrap().retain(|p| p["subassembly"] != piece.as_str());
        std::fs::write(&lib_asm, serde_json::to_string_pretty(&value).unwrap()).unwrap();
        app.assembly_refresh();
        let offer = app.assembly.offers[0].clone();
        assert!(!offer.unreadable.is_empty(), "{offer:?}");
        assert!(!offer.blocked, "Update works now: {offer:?}");
    }

    #[test]
    fn unreadable_library_file_is_refused_and_the_copy_stays() {
        let (dir, mut app) = starter_app();
        app.set_project(Some(dir.join("job")));
        app.assembly_save_to_project();
        let piece = app.assembly.open.as_ref().unwrap().assembly.pieces[0].subassembly.clone();
        let copy = dir.join("job").join("composer").join("subassemblies").join(format!("{piece}.json"));
        let before = std::fs::read(&copy).unwrap();
        let lib_file = app.library.join(format!("{piece}.json"));
        let text = std::fs::read_to_string(&lib_file).unwrap();
        std::fs::write(&lib_file, text.replacen("\"name\"", "\"note\": \"x\",\n  \"name\"", 1)).unwrap();
        app.assembly_refresh();
        let name = app.assembly.offers[0].name.clone();
        app.assembly_update_copy(&name);
        let status = app.status.as_ref().unwrap();
        assert!(status.error && status.text.contains("nothing was copied"), "{status:?}");
        assert_eq!(std::fs::read(&copy).unwrap(), before);
    }

    #[test]
    fn unsaved_edits_and_no_project_do_not_make_a_copy() {
        let (dir, mut app) = starter_app();
        let before = app.status.as_ref().map(|s| s.text.clone());
        app.assembly_save_to_project();
        assert_eq!(app.status.as_ref().map(|s| s.text.clone()), before, "no project: nothing happens");
        app.set_project(Some(dir.join("job")));
        app.assembly_remove_piece(0);
        app.assembly_save_to_project();
        assert!(app.status.as_ref().unwrap().error);
        assert!(app.assembly.offers.is_empty());
        // A new assembly has no file until Save writes it, so there is
        // nothing to copy either.
        app.assembly_start_new("Fresh".into());
        app.assembly_save_to_project();
        let status = app.status.as_ref().unwrap();
        assert!(status.error && status.text.contains("Save the assembly first"), "{status:?}");
        assert!(app.assembly.offers.is_empty());
    }

    /// The right column at its narrowest, with long names everywhere a
    /// name is shown: every control stays inside it, and sections fold.
    #[test]
    fn every_control_of_the_assembly_column_stays_inside_it_at_its_narrowest_and_sections_fold() {
        use crate::composer::{Tab, TOOLS_MIN_WIDTH};
        control::enable_registry();
        let (dir, mut app) = starter_app();
        app.set_project(Some(dir.join("job")));
        app.assembly_save_to_project();
        // A long-named piece with a long-named parameter, from a starter one.
        let first = app.assembly.open.as_ref().unwrap().assembly.pieces[0].subassembly.clone();
        let first_file = app.library.join(format!("{first}.json"));
        let mut long = Subassembly::load(&first_file).unwrap();
        let name = "R4A_Curb_Gutter_Section_Without_Walk_Lip_Curb_Extension_Right";
        long.name = name.to_owned();
        long.parameters.push(Parameter::new("AVeryLongSubassemblyParameterNameIndeed".to_owned(), ParameterValue::Number(3.0)));
        long.save(&app.library.join(format!("{name}.json"))).unwrap();
        // The library changes under the project copy: Update is offered.
        let mut changed = Subassembly::load(&first_file).unwrap();
        let ParameterValue::Number(value) = &mut changed.parameters[0].value else { panic!("the starter's Width is a number") };
        *value += 0.01;
        changed.save(&first_file).unwrap();
        app.apply_folder();
        app.assembly_refresh();
        app.assembly_add_piece(name.to_owned());
        app.tab = Tab::Assembly;

        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 2400.0));
        let draw = |app: &mut ComposerApp| {
            let mut rect = egui::Rect::NOTHING;
            for _ in 0..3 {
                control::frame_start();
                let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
                let mut output = ctx.run_ui(input, |ui| rect = app.tools_column(ui, Some(TOOLS_MIN_WIDTH)));
                output.textures_delta.clear();
            }
            control::frame_start();
            (rect, control::test_shown_controls())
        };
        let (panel, controls) = draw(&mut app);
        assert!((panel.width() - TOOLS_MIN_WIDTH).abs() < 1.0, "{panel:?}");
        let pieces = app.assembly.open.as_ref().unwrap().assembly.pieces.len();
        for want in [
            "Assembly filter".to_owned(),
            "Open assembly: Sample".to_owned(),
            "Refresh".to_owned(),
            "Library folder".to_owned(),
            "New assembly name".to_owned(),
            "New assembly".to_owned(),
            "Update".to_owned(),
            format!("Select piece {pieces}"),
            format!("Remove piece {pieces}"),
            "Remove piece".to_owned(),
            "Add piece filter".to_owned(),
            format!("Add piece: {name}"),
            "Piece side".to_owned(),
            "Piece attach".to_owned(),
            "Mirror on the other side".to_owned(),
            "Piece value AVeryLongSubassemblyParameterNameIndeed".to_owned(),
        ] {
            assert!(controls.iter().any(|c| c.name == want), "'{want}' is drawn");
        }
        // The panel's inner margin is 12 on each side.
        let (left, right) = (panel.min.x + 11.5, panel.max.x - 11.5);
        for c in &controls {
            assert!(c.rect.min.x >= left && c.rect.max.x <= right, "'{}' at {:?} leaves the column {left}..{right}", c.name, c.rect);
        }

        // A folded section hides its controls, and stays folded.
        let key = egui::Id::new(("composer-section", "asm-add"));
        let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(&ctx, key, true);
        state.set_open(false);
        state.store(&ctx);
        let (_, controls) = draw(&mut app);
        assert!(!controls.iter().any(|c| c.name.starts_with("Add piece: ")), "the Add piece section is folded");
        assert!(controls.iter().any(|c| c.name == "Section: Add piece" && c.value.as_deref() == Some("false")));
        assert!(controls.iter().any(|c| c.name == "Remove piece"), "the others stay open");
    }
}
