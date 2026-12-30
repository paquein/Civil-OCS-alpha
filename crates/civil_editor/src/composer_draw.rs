// SPDX-License-Identifier: GPL-3.0-only
//! The composer's drawing tools (composer plan, phase 3 part 2): the
//! Drawing section of the right panel and the canvas clicks that feed the
//! headless kernel in [`crate::sketch`].
//!
//! This is a child of `composer` (so it reaches the window's private
//! state); `composer.rs` keeps only small hooks into it. Every drawing
//! change goes through [`ComposerApp::apply_draw`]: the sketch changes, the
//! subassembly's bones are rebuilt from its geometry with
//! [`Subassembly::from_geometry`], and a change the engine refuses is rolled
//! back. [`rebuild`] carries a point's name, code, mark and rule over when
//! the new bones put a point where the old ones had one.
//!
//! Limits: a piece with points that are not in its geometry (surface rules,
//! or a hand-written piece with no drawn geometry) is not editable here,
//! since a rebuild from geometry would drop them. A rule edited in the
//! Selection panel moves its point away from the geometry, so a later
//! drawing change no longer finds it by position and gives that point a
//! fresh name and no code.

use crate::control::{self, Kind, Named as _};
use std::path::PathBuf;

use civil_engine::corridor::{Side, ORIGIN};
use civil_engine::subassembly::{Bones, Entity, LinkTemplate, Mark, RuleTemplate, Subassembly, MAX_CURVE_SEGMENTS, MERGE_TOLERANCE, VERSION};
use eframe::egui::{self, Align, Layout, RichText};

use super::{section, ComposerApp, OpenDoc, Selection, Status};
use crate::sketch::{Snap, SnapKind, Sketch, P};
use crate::theme;

/// How close (screen points) the pointer snaps to a drawing feature, and
/// picks an entity.
const SNAP_PIXELS: f64 = 10.0;
/// Points a curve is sampled with when it is drawn exact.
const CURVE_SAMPLES: usize = 48;

/// The tool the canvas clicks go to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tool {
    /// Clicks pick a point or a link (the window's usual behaviour).
    #[default]
    Select,
    Line,
    Polyline,
    Circle,
    Arc,
    Fillet,
    Offset,
    Erase,
    /// Clicks add a point by a rule (composer_points.rs).
    AddPoint,
    /// Clicks pick two points to link (composer_points.rs).
    AddLink,
    /// Clicks pick a shape's outline, or the loop of links around a place
    /// (composer_shapes.rs).
    AddShape,
    /// Clicks pick the two ends of a measure (composer_shapes.rs).
    Measure,
}

impl Tool {
    const ALL: [Tool; 8] =
        [Tool::Select, Tool::Line, Tool::Polyline, Tool::Circle, Tool::Arc, Tool::Fillet, Tool::Offset, Tool::Erase];

    fn label(self) -> &'static str {
        match self {
            Tool::Select => "Select",
            Tool::Line => "Line",
            Tool::Polyline => "Polyline",
            Tool::Circle => "Circle",
            Tool::Arc => "Arc",
            Tool::Fillet => "Fillet",
            Tool::Offset => "Offset",
            Tool::Erase => "Erase",
            Tool::AddPoint => "Add point",
            Tool::AddLink => "Add link",
            Tool::AddShape => "Add shape",
            Tool::Measure => "Measure",
        }
    }

    /// What the next click does, for the line under the buttons.
    fn prompt(self, pending: usize, picked: usize) -> &'static str {
        match (self, pending, picked) {
            (Tool::Select, ..) => "Click a point or a link in the view.",
            (Tool::Line, 0, _) => "Line: click the start.",
            (Tool::Line, ..) => "Line: click the end. Esc cancels.",
            (Tool::Polyline, 0, _) => "Polyline: click the first vertex.",
            (Tool::Polyline, ..) => "Polyline: click the next vertex; Enter finishes, Esc cancels.",
            (Tool::Circle, 0, _) => "Circle: click the centre.",
            (Tool::Circle, ..) => "Circle: click a point on it. Esc cancels.",
            (Tool::Arc, 0, _) => "Arc: click its start.",
            (Tool::Arc, 1, _) => "Arc: click a point on it.",
            (Tool::Arc, ..) => "Arc: click its end. Esc cancels.",
            (Tool::Fillet, _, 0) => "Fillet: click the first line.",
            (Tool::Fillet, ..) => "Fillet: click the second line. Esc cancels.",
            (Tool::Offset, _, 0) => "Offset: click the entity.",
            (Tool::Offset, ..) => "Offset: click the side to copy it to. Esc cancels.",
            (Tool::Erase, ..) => "Erase: click an entity.",
            (Tool::AddPoint, ..) => "Add point: click where it goes; a click on a point starts the next one from it.",
            (Tool::AddLink, ..) => "Add link: click its two points. Esc starts over.",
            (Tool::AddShape, ..) => "Add shape: click inside a closed loop of links, or its points in order.",
            (Tool::Measure, ..) => "Measure: click two places. Esc clears.",
        }
    }
}

/// The drawing state of the open subassembly.
#[derive(Debug)]
pub struct DrawState {
    pub tool: Tool,
    /// The drawing, made from the open file's geometry the first time a
    /// tool needs it; dropped when another file opens.
    sketch: Option<Sketch>,
    /// Points clicked for the tool in progress.
    pending: Vec<P>,
    /// Entities picked for the tool in progress (fillet, offset).
    picked: Vec<usize>,
    /// The grid clicks round to when no feature is near (0 is off).
    pub grid_text: String,
    pub radius_text: String,
    pub offset_text: String,
    pub(super) new_name: String,
    pub(super) new_left: bool,
    /// The pointer in drawing coordinates, and the snap it found.
    hover: Option<P>,
    snap: Option<Snap>,
    /// The subassembly as it was before each step (and the ones undone),
    /// kept beside the sketch's own history so Undo brings back the names,
    /// codes, marks and rules a rebuild dropped, and so a rename, which is
    /// no drawing step, can be undone too.
    sub_undo: Vec<PieceStep>,
    sub_redo: Vec<PieceStep>,
}

/// One step of the piece's edit history: the piece as it was before the
/// step, and whether the step also moved the sketch. A drawing change
/// ([`ComposerApp::apply_draw`]) does; a rename does not.
#[derive(Debug)]
struct PieceStep {
    sub: Subassembly,
    sketch: bool,
    /// A point edit (composer_points.rs) on a drawn piece replaced the
    /// whole drawing: the one to put back with this step (`None` inside:
    /// no drawing was made yet).
    swap: Option<Option<Sketch>>,
}

impl Default for DrawState {
    fn default() -> Self {
        Self {
            tool: Tool::Select,
            sketch: None,
            pending: Vec::new(),
            picked: Vec::new(),
            grid_text: "0.05".to_owned(),
            radius_text: "0.5".to_owned(),
            offset_text: "0.2".to_owned(),
            new_name: String::new(),
            new_left: false,
            hover: None,
            snap: None,
            sub_undo: Vec::new(),
            sub_redo: Vec::new(),
        }
    }
}

impl DrawState {
    /// Forget the drawing: another file opened.
    pub fn reset(&mut self) {
        self.sketch = None;
        self.sub_undo.clear();
        self.sub_redo.clear();
        self.cancel();
        self.tool = Tool::Select;
    }

    fn cancel(&mut self) {
        self.pending.clear();
        self.picked.clear();
        self.snap = None;
    }

    pub(super) fn grid(&self) -> f64 {
        self.grid_text.trim().parse::<f64>().ok().filter(|g| g.is_finite() && *g > 0.0).unwrap_or(0.0)
    }

    /// Remember the piece as it was before an edit that is not a drawing
    /// step (a point rename), so Undo brings it back and Redo applies it
    /// again.
    pub(super) fn record_edit(&mut self, before: Subassembly) {
        self.sub_undo.push(PieceStep { sub: before, sketch: false, swap: None });
        self.sub_redo.clear();
    }

    /// As [`Self::record_edit`], for a point edit: `swap` is the drawing as
    /// it was when the edit replaced it.
    pub(super) fn record_point_edit(&mut self, before: Subassembly, swap: Option<Option<Sketch>>) {
        self.sub_undo.push(PieceStep { sub: before, sketch: false, swap });
        self.sub_redo.clear();
        self.cancel();
    }

    /// Put another drawing in the sketch's place and hand the old one back.
    pub(super) fn replace_sketch(&mut self, sketch: Sketch) -> Option<Sketch> {
        self.sketch.replace(sketch)
    }

    /// How many steps Undo and Redo hold, for the window's one history
    /// (`composer_delete.rs`).
    pub(super) fn history_depth(&self) -> (usize, usize) {
        (self.sub_undo.len(), self.sub_redo.len())
    }

    /// The open subassembly's library name changed: the copies kept for Undo
    /// and Redo take the new name too, so a step back cannot bring the old
    /// one (and Save then write the new file under it).
    pub(super) fn rename_history(&mut self, name: &str) {
        for step in self.sub_undo.iter_mut().chain(self.sub_redo.iter_mut()) {
            step.sub.name = name.to_owned();
        }
    }
}

// ---------------------------------------------------------------------------
// Rebuilding the bones from the geometry
// ---------------------------------------------------------------------------

/// The subassembly for `entities`, keeping what `old` knew about each point
/// that is still where it was (same position within [`MERGE_TOLERANCE`]):
/// its name, code, mark, flags, and its rule when it starts from the same
/// point. A link between two kept points keeps its code and mark. New
/// points get the first free `P<n>`. The parameters, targets, shapes and
/// logic of `old` are carried over untouched.
pub fn rebuild(old: &Subassembly, old_bones: Option<&Bones>, entities: &[Entity]) -> Result<Subassembly, String> {
    let mut new = if entities.is_empty() {
        Subassembly { geometry: Vec::new(), points: Vec::new(), links: Vec::new(), shapes: Vec::new(), ..old.clone() }
    } else {
        let mut sub = Subassembly::from_geometry(&old.name, old.side, [0.0, 0.0], entities).map_err(|e| e.to_string())?;
        // A v3 file (with a logic block) stays v3, so it can be saved.
        sub.version = old.version;
        sub.parameters = old.parameters.clone();
        sub.targets = old.targets.clone();
        // The logic block is carried over once the points have their names
        // (`follow_conditions`).
        sub
    };
    if new.points.is_empty() {
        follow_conditions(old, &mut new, &[])?;
        return Ok(new);
    }
    let new_bones = new.bones().map_err(|e| e.to_string())?;

    // Which old point sits where each new one does.
    let matched: Vec<Option<&str>> = new
        .points
        .iter()
        .map(|point| {
            let (x, y) = new_bones.get(&point.name)?;
            let bones = old_bones?;
            bones
                .points
                .iter()
                .find(|(name, ox, oy)| {
                    name != ORIGIN
                        && (ox - x).abs() <= MERGE_TOLERANCE
                        && (oy - y).abs() <= MERGE_TOLERANCE
                        && old.points.iter().any(|p| &p.name == name)
                })
                .map(|(name, ..)| name.as_str())
        })
        .collect();

    // A point put on the origin (to carry a P-code there) is no vertex of
    // its own in the geometry, where that place is `Origin`: it is kept,
    // first in the file, and the links at the origin end on it.
    let origin_point = old_bones.and_then(|bones| {
        old.points.iter().find(|p| {
            p.from.is_none()
                && bones.get(&p.name).is_some_and(|(x, y)| x.abs() <= MERGE_TOLERANCE && y.abs() <= MERGE_TOLERANCE)
        })
    });

    // Names: a kept point keeps its own, a new one takes the first free P<n>.
    let mut used: Vec<String> = vec![ORIGIN.to_owned()];
    used.extend(origin_point.map(|p| p.name.clone()));
    used.extend(matched.iter().flatten().map(|name| (*name).to_owned()));
    let mut renamed: Vec<(String, String)> = Vec::new();
    for (point, kept) in new.points.iter().zip(&matched) {
        let name = match kept {
            Some(kept) => (*kept).to_owned(),
            None => {
                let mut n = 1;
                loop {
                    let candidate = format!("P{n}");
                    if !used.contains(&candidate) {
                        used.push(candidate.clone());
                        break candidate;
                    }
                    n += 1;
                }
            }
        };
        renamed.push((point.name.clone(), name));
    }
    let rename = |name: &str| -> String {
        renamed.iter().find(|(from, _)| from == name).map_or_else(|| name.to_owned(), |(_, to)| to.clone())
    };

    for (point, kept) in new.points.iter_mut().zip(&matched) {
        point.name = rename(&point.name);
        point.from = point.from.as_deref().map(rename);
        let Some(old_point) = kept.and_then(|name| old.points.iter().find(|p| p.name == name)) else { continue };
        point.codes = old_point.codes.clone();
        point.line_by_name = old_point.line_by_name;
        point.reverse = old_point.reverse;
        point.superelevation = old_point.superelevation;
        point.shoulder = old_point.shoulder;
        point.target = old_point.target.clone();
        point.elevation_target = old_point.elevation_target.clone();
        point.mark = old_point.mark;
        point.auxiliary = old_point.auxiliary;
        point.rme = old_point.rme.clone();
        // The old rule may name a parameter; it places the point the same
        // only when it starts from the same point.
        if old_point.from == point.from {
            point.rule = old_point.rule.clone();
        }
    }
    let kept_links: Vec<LinkTemplate> = new
        .links
        .iter()
        .map(|link| {
            let end = |name: &str| match origin_point {
                Some(point) if name == ORIGIN => point.name.clone(),
                _ => rename(name),
            };
            let (from, to) = (end(&link.from), end(&link.to));
            let before = old.links.iter().find(|l| (l.from == from && l.to == to) || (l.from == to && l.to == from));
            LinkTemplate { rme: before.map(|l| l.rme.clone()).unwrap_or_default(),
                from,
                to,
                codes: before.map(|l| l.codes.clone()).unwrap_or_default(),
                mark: before.map_or(link.mark, |l| l.mark),
                auxiliary: before.is_some_and(|l| l.auxiliary),
            }
        })
        .collect();
    new.links = kept_links;
    if let Some(point) = origin_point {
        new.points.insert(0, point.clone());
    }
    // Shapes name points by their final names, so they come back last.
    new.shapes = old.shapes.clone();
    drop_gone_shapes(&mut new);
    let mut kept_names: Vec<&str> = matched.iter().flatten().copied().collect();
    kept_names.extend(origin_point.map(|p| p.name.as_str()));
    follow_conditions(old, &mut new, &kept_names)?;
    // A condition may read only earlier points: a rebuild that reorders them
    // is refused with the engine's words.
    new.bones().map_err(|e| e.to_string())?;
    Ok(new)
}

/// Carry the logic block over a rebuild: a point that kept its place (is in
/// `kept`, by its old name, which it keeps) keeps its condition, a point that
/// is gone loses its own entry. A condition of a surviving point that reads
/// a gone point cannot stand, so the change is refused and says which.
fn follow_conditions(old: &Subassembly, new: &mut Subassembly, kept: &[&str]) -> Result<(), String> {
    use civil_engine::subassembly::ConditionName;
    let Ok(Some(_)) = old.logic() else { return Ok(()) };
    let gone: Vec<String> = old.points.iter().filter(|p| !kept.contains(&p.name.as_str())).map(|p| p.name.clone()).collect();
    for name in &gone {
        let readers: Vec<String> =
            old.condition_readers(ConditionName::Point, name).into_iter().filter(|r| !gone.contains(r)).collect();
        if !readers.is_empty() {
            return Err(format!(
                "Cannot remove point '{name}': the condition of {} reads it. Change or remove that condition first.",
                readers.iter().map(|r| format!("'{r}'")).collect::<Vec<_>>().join(" and ")
            ));
        }
    }
    new.logic = old.logic.clone();
    new.version = old.version;
    new.drop_conditions_of(&gone);
    Ok(())
}

/// Remove the shapes that name a point the subassembly no longer has.
fn drop_gone_shapes(sub: &mut Subassembly) {
    let names: Vec<String> = sub.points.iter().map(|p| p.name.clone()).collect();
    sub.shapes.retain(|shape| shape.points.iter().all(|p| p == ORIGIN || names.contains(p)));
}

/// Points of `old` that are not in `new` and carried something the user
/// set: a code, a name of their own, a mark, a flag or a rule that is not
/// the plain offset a drawing gives.
fn lost_points(old: &Subassembly, new: &Subassembly) -> Vec<String> {
    old.points
        .iter()
        .filter(|p| !new.points.iter().any(|n| n.name == p.name))
        .filter(|p| {
            let auto = p.name.strip_prefix('P').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            p.code().is_some()
                || !auto
                || p.mark != Mark::default()
                || p.line_by_name
                || p.reverse
                || p.superelevation
                || p.shoulder
                || p.target.is_some()
                || p.elevation_target.is_some()
                || !matches!(p.rule, RuleTemplate::DeltaXY { .. })
        })
        .map(|p| p.name.clone())
        .collect()
}

// ---------------------------------------------------------------------------
// Picking
// ---------------------------------------------------------------------------

/// How far `p` is from an entity (curves exactly).
fn distance_to_entity(entity: &Entity, p: P) -> f64 {
    let dist = |a: P, b: P| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
    let segment = |a: P, b: P| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
        dist(p, [a[0] + dx * t, a[1] + dy * t])
    };
    match entity {
        Entity::Line { start, end } => segment(*start, *end),
        Entity::Polyline { vertices, closed } => {
            let mut best = f64::INFINITY;
            for pair in vertices.windows(2) {
                best = best.min(segment(pair[0], pair[1]));
            }
            if *closed && vertices.len() > 2 {
                best = best.min(segment(vertices[vertices.len() - 1], vertices[0]));
            }
            best
        }
        Entity::Circle { center, radius, .. } => (dist(p, *center) - radius).abs(),
        Entity::Arc { center, radius, start_angle, end_angle, .. } => {
            let sweep = (end_angle - start_angle).rem_euclid(360.0);
            let angle = (p[1] - center[1]).atan2(p[0] - center[0]).to_degrees();
            if (angle - start_angle).rem_euclid(360.0) <= sweep {
                (dist(p, *center) - radius).abs()
            } else {
                let at = |a: f64| [center[0] + radius * a.to_radians().cos(), center[1] + radius * a.to_radians().sin()];
                dist(p, at(*start_angle)).min(dist(p, at(*end_angle)))
            }
        }
    }
}

/// The entity nearest `p` within `tolerance`.
fn pick_entity(sketch: &Sketch, p: P, tolerance: f64) -> Option<usize> {
    sketch
        .entities()
        .iter()
        .enumerate()
        .map(|(i, e)| (i, distance_to_entity(e, p)))
        .filter(|(_, d)| *d <= tolerance)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

fn parse_positive(text: &str, what: &str) -> Result<f64, String> {
    match text.trim().parse::<f64>() {
        Ok(v) if v.is_finite() && v > 0.0 => Ok(v),
        _ => Err(format!("The {what} must be a number above zero.")),
    }
}

// ---------------------------------------------------------------------------
// The window's side
// ---------------------------------------------------------------------------

impl ComposerApp {
    /// Why the drawing tools cannot edit the open file, if they cannot.
    pub(super) fn draw_blocked(&self) -> Option<String> {
        let doc = self.open.as_ref()?;
        if doc.sub.geometry.is_empty() && !doc.sub.points.is_empty() {
            return Some("This piece has no drawn geometry (it was written by hand); drawing would replace its points.".into());
        }
        let Ok(bones) = &doc.bones else {
            return Some("The bones cannot be placed, so the drawing cannot be edited.".into());
        };
        if !bones.unplaced.is_empty() {
            return Some("This piece has surface rules; a rebuild from geometry would drop them.".into());
        }
        None
    }

    pub(super) fn ensure_sketch(&mut self) {
        if self.draw.sketch.is_none() {
            if let Some(doc) = &self.open {
                self.draw.sketch = Some(Sketch::from_entities(doc.sub.geometry.clone()));
            }
        }
    }

    /// Change the drawing and rebuild the bones. A change the sketch or the
    /// engine refuses is rolled back and shown in the status line.
    pub(super) fn apply_draw(&mut self, op: impl FnOnce(&mut Sketch) -> Result<(), String>) -> bool {
        if let Some(reason) = self.draw_blocked() {
            self.status = Some(Status::error(reason));
            return false;
        }
        self.ensure_sketch();
        let (Some(sketch), Some(doc)) = (self.draw.sketch.as_mut(), self.open.as_mut()) else { return false };
        let backup = sketch.clone();
        let result = op(sketch).and_then(|()| rebuild(&doc.sub, doc.bones.as_ref().ok(), sketch.entities()));
        match result {
            Ok(sub) => {
                let mut notes: Vec<String> = Vec::new();
                let dropped: Vec<&str> =
                    doc.sub.shapes.iter().filter(|s| !sub.shapes.contains(s)).map(|s| s.name.as_str()).collect();
                if !dropped.is_empty() {
                    notes.push(format!("Dropped shape {} (it named a point that is gone).", dropped.join(", ")));
                }
                let lost = lost_points(&doc.sub, &sub);
                if !lost.is_empty() {
                    notes.push(format!("Point {} left its place or was erased, so its name, code and rule are gone.", lost.join(", ")));
                }
                self.draw.sub_undo.push(PieceStep { sub: std::mem::replace(&mut doc.sub, sub), sketch: true, swap: None });
                self.draw.sub_redo.clear();
                doc.bones = doc.sub.bones().map_err(|error| error.to_string());
                // Names can change: keep a point selected only if it is
                // still there, and rebuild the Selection panel's fields.
                self.edit = None;
                self.selected = self.selected.kept(&doc.sub);
                if let Selection::Point(name) = &self.selected {
                    if !doc.sub.points.iter().any(|p| &p.name == name) {
                        self.selected = Selection::None;
                    }
                }
                if let Selection::Link(number) = self.selected {
                    if number > doc.sub.links.len() {
                        self.selected = Selection::None;
                    }
                }
                self.status = if notes.is_empty() { None } else { Some(Status::info(notes.join(" "))) };
                true
            }
            Err(error) => {
                *sketch = backup;
                self.status = Some(Status::error(error));
                false
            }
        }
    }

    /// A new, empty subassembly named `name`, to be drawn and saved into
    /// the library folder.
    pub(super) fn new_subassembly(&mut self) {
        let name = self.draw.new_name.trim().to_owned();
        // ':' and NUL are refused too: the project's copy of a piece is a
        // file of this name, and those cannot be file names there.
        if name.is_empty() || civil_engine::names::windows_name_problem(&name).is_some() || name.starts_with('.') || name.eq_ignore_ascii_case("codes") {
            self.status = Some(Status::error(
                "Give the new subassembly a plain name (no folder, none of : * ? \" < > |, no dot at either end, not a device name such as CON; 'codes' is the code library's file).",
            ));
            return;
        }
        let file: PathBuf = self.library.join(format!("{name}.json"));
        if file.exists() {
            self.status = Some(Status::error(format!("{} already exists; open it from the library instead.", file.display())));
            return;
        }
        self.request_new();
    }

    /// Start the empty piece the name box asks for, once the open file's
    /// edits are saved or dropped.
    pub(super) fn start_new_subassembly(&mut self) {
        let name = self.draw.new_name.trim().to_owned();
        let file: PathBuf = self.library.join(format!("{name}.json"));
        let side = if self.draw.new_left { Side::Left } else { Side::Right };
        let sub = Subassembly {
            version: VERSION,
            name,
            side,
            parameters: Vec::new(),
            targets: Vec::new(),
            geometry: Vec::new(),
            points: Vec::new(),
            links: Vec::new(),
            shapes: Vec::new(),
            logic: None,
        };
        let bones = sub.bones().map_err(|error| error.to_string());
        self.draw.reset();
        // Another file's value boxes and rename boxes name rows this piece
        // may not have: start them fresh, as `open_file` does.
        self.assign.reset();
        self.draw.tool = Tool::Line;
        self.selected = Selection::None;
        self.edit = None;
        self.sub_rename = None;
        self.open_error = None;
        self.status = Some(Status::info(format!("New subassembly. Draw it, then Save writes {}", file.display())));
        self.open = Some(OpenDoc { file, saved: sub.clone(), sub, bones });
        // A few metres across, origin low and left: a sensible empty view.
        self.camera = crate::camera::Camera { center: civil_engine::Point::new(1.5, 2.5), scale: 90.0 };
        self.fitted = true;
        self.camera_touched = true;
    }

    /// Undo or redo the last drawing change. The subassembly comes back as
    /// it was at that step, with the names, codes, marks and rules the
    /// rebuild after it had dropped.
    pub(super) fn draw_history(&mut self, undo: bool) {
        let have = if undo { !self.draw.sub_undo.is_empty() } else { !self.draw.sub_redo.is_empty() };
        if !have || self.open.is_none() {
            return;
        }
        self.draw.cancel();
        let Some(mut step) = (if undo { self.draw.sub_undo.pop() } else { self.draw.sub_redo.pop() }) else { return };
        // A point edit replaced the drawing: swap the two back.
        let swap = step.swap.take().map(|other| std::mem::replace(&mut self.draw.sketch, other));
        // A drawing step also moved the sketch; a rename did not, so the
        // sketch stays where it is and only the piece comes back.
        if step.sketch {
            self.ensure_sketch();
            let Some(sketch) = self.draw.sketch.as_mut() else {
                if undo {
                    self.draw.sub_undo.push(step);
                } else {
                    self.draw.sub_redo.push(step);
                }
                return;
            };
            let moved = if undo { sketch.can_undo() && sketch.undo() } else { sketch.can_redo() && sketch.redo() };
            if !moved {
                if undo {
                    self.draw.sub_undo.push(step);
                } else {
                    self.draw.sub_redo.push(step);
                }
                return;
            }
        }
        let Some(doc) = self.open.as_mut() else { return };
        // The snapshot carries its own named numbers and targets, so anything
        // assigned since the step goes back with it: say which lists did,
        // rather than change them silently.
        let mut restored: Vec<&str> = Vec::new();
        if step.sub.parameters != doc.sub.parameters {
            restored.push("Subassembly Parameters");
        }
        if step.sub.targets != doc.sub.targets {
            restored.push("targets");
        }
        let selected = match &self.selected {
            Selection::Point(name) => doc.sub.points.iter().position(|point| &point.name == name),
            _ => None,
        };
        let current = std::mem::replace(&mut doc.sub, step.sub);
        let back = PieceStep { sub: current, sketch: step.sketch, swap };
        if undo {
            self.draw.sub_redo.push(back);
        } else {
            self.draw.sub_undo.push(back);
        }
        doc.bones = doc.sub.bones().map_err(|error| error.to_string());
        self.edit = None;
        self.selected = self.selected.kept(&doc.sub);
        if let Selection::Point(name) = &self.selected {
            if !doc.sub.points.iter().any(|p| &p.name == name) {
                // A rename is no drawing step: the points keep their places,
                // so the selection follows its point's name back.
                self.selected = match (step.sketch, selected.and_then(|index| doc.sub.points.get(index))) {
                    (false, Some(point)) => Selection::Point(point.name.clone()),
                    _ => Selection::None,
                };
            }
        }
        if let Selection::Link(number) = self.selected {
            if number > doc.sub.links.len() {
                self.selected = Selection::None;
            }
        }
        if restored.is_empty() {
            self.status = None;
        } else {
            // A rename box may name a row the snapshot does not have.
            self.assign.clear_renames();
            let (verb, other) = if undo { ("Undo", "Redo") } else { ("Redo", "Undo") };
            self.status = Some(Status::info(format!(
                "{verb} also restores the {} as they were at this drawing step; {other} brings the newer ones back.",
                restored.join(" and ")
            )));
        }
    }

    /// Snap or round a clicked drawing point.
    pub(super) fn snapped(&self, cursor: P, tolerance: f64) -> (P, Option<Snap>) {
        // The origin is where the piece is anchored: it snaps like an end.
        if (cursor[0] * cursor[0] + cursor[1] * cursor[1]).sqrt() <= tolerance {
            return ([0.0, 0.0], Some(Snap { kind: SnapKind::End, point: [0.0, 0.0] }));
        }
        if let Some(snap) = self.draw.sketch.as_ref().and_then(|s| s.snap(cursor, tolerance)) {
            return (snap.point, Some(snap));
        }
        let grid = self.draw.grid();
        if grid > 0.0 {
            return ([(cursor[0] / grid).round() * grid, (cursor[1] / grid).round() * grid], None);
        }
        (cursor, None)
    }

    /// One click with a drawing tool, in drawing coordinates (x outwards, y
    /// up); `tolerance` is the snap and pick distance in the same units.
    pub(super) fn draw_click(&mut self, cursor: P, tolerance: f64) {
        if let Some(reason) = self.draw_blocked() {
            self.status = Some(Status::error(reason));
            return;
        }
        self.ensure_sketch();
        let (point, _) = self.snapped(cursor, tolerance);
        match self.draw.tool {
            Tool::Select | Tool::AddPoint | Tool::AddLink | Tool::AddShape | Tool::Measure => {}
            Tool::Line => {
                self.draw.pending.push(point);
                if let [a, b] = self.draw.pending[..] {
                    self.draw.cancel();
                    self.apply_draw(|s| s.add_line(a, b).map(|_| ()));
                }
            }
            Tool::Polyline => {
                if self.draw.pending.last() != Some(&point) {
                    self.draw.pending.push(point);
                }
            }
            Tool::Circle => {
                self.draw.pending.push(point);
                if let [center, on] = self.draw.pending[..] {
                    self.draw.cancel();
                    let radius = ((on[0] - center[0]).powi(2) + (on[1] - center[1]).powi(2)).sqrt();
                    self.apply_draw(|s| s.add_circle(center, radius).map(|_| ()));
                }
            }
            Tool::Arc => {
                self.draw.pending.push(point);
                if let [a, b, c] = self.draw.pending[..] {
                    self.draw.cancel();
                    self.apply_draw(|s| s.add_arc_3pt(a, b, c).map(|_| ()));
                }
            }
            Tool::Fillet | Tool::Offset | Tool::Erase => {
                let Some(index) = self.draw.sketch.as_ref().and_then(|s| pick_entity(s, cursor, tolerance)) else {
                    if self.draw.tool != Tool::Offset || self.draw.picked.is_empty() {
                        self.status = Some(Status::error("No entity there."));
                        return;
                    }
                    self.finish_offset(cursor);
                    return;
                };
                match self.draw.tool {
                    Tool::Erase => {
                        self.apply_draw(|s| s.delete(index));
                    }
                    Tool::Fillet => {
                        if self.draw.picked.first() == Some(&index) {
                            return;
                        }
                        self.draw.picked.push(index);
                        if let [first, second] = self.draw.picked[..] {
                            self.draw.cancel();
                            match parse_positive(&self.draw.radius_text, "fillet radius") {
                                Ok(radius) => {
                                    self.apply_draw(|s| s.fillet(first, second, radius).map(|_| ()));
                                }
                                Err(error) => self.status = Some(Status::error(error)),
                            }
                        }
                    }
                    _ => {
                        if self.draw.picked.is_empty() {
                            self.draw.picked.push(index);
                        } else {
                            // A click on any entity, the picked one included,
                            // is the side point.
                            self.finish_offset(cursor);
                        }
                    }
                }
            }
        }
    }

    fn finish_offset(&mut self, towards: P) {
        let Some(&index) = self.draw.picked.first() else { return };
        self.draw.cancel();
        match parse_positive(&self.draw.offset_text, "offset distance") {
            Ok(distance) => {
                self.apply_draw(|s| s.offset(index, distance, towards).map(|_| ()));
            }
            Err(error) => self.status = Some(Status::error(error)),
        }
    }

    /// Finish the polyline in progress (Enter).
    pub(super) fn finish_polyline(&mut self) {
        if self.draw.tool != Tool::Polyline {
            return;
        }
        let vertices = std::mem::take(&mut self.draw.pending);
        if vertices.len() < 2 {
            self.draw.cancel();
            return;
        }
        self.apply_draw(|s| s.add_polyline(&vertices, false).map(|_| ()));
    }

    /// Keys while a drawing tool is active: Esc cancels, Enter finishes a
    /// polyline; Ctrl+Z / Ctrl+Y undo and redo the drawing.
    pub(super) fn draw_keys(&mut self, ui: &egui::Ui) {
        // An open ask owns the keys.
        if self.unsaved.is_some() || self.after_save.is_some() || self.warnings.is_some() {
            return;
        }
        if ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        let (escape, enter, undo, redo, delete) = ui.input(|input| {
            let ctrl = input.modifiers.command;
            (
                input.key_pressed(egui::Key::Escape),
                input.key_pressed(egui::Key::Enter),
                ctrl && !input.modifiers.shift && input.key_pressed(egui::Key::Z),
                ctrl && (input.key_pressed(egui::Key::Y) || (input.modifiers.shift && input.key_pressed(egui::Key::Z))),
                input.key_pressed(egui::Key::Delete),
            )
        });
        if escape {
            self.draw.cancel();
            self.points_escape();
        }
        if delete {
            self.delete_selected();
        }
        self.clip_keys(ui);
        if enter && self.draw.tool == Tool::AddShape {
            self.finish_shape();
        } else if enter {
            self.finish_polyline();
        }
        // The tab's one history: drawing steps and definition deletes.
        if undo {
            self.subassembly_undo();
        }
        if redo {
            self.subassembly_redo();
        }
    }

    /// The canvas, with a drawing tool: clicks draw, and the pointer finds
    /// its snap.
    pub(super) fn draw_canvas(&mut self, response: &egui::Response, rect: egui::Rect) {
        let to_drawing = |pos: egui::Pos2, app: &Self| {
            let world = app.camera.screen_to_world(pos, rect);
            [world.e, world.n]
        };
        let tolerance = SNAP_PIXELS / self.camera.scale;
        self.ensure_sketch();
        self.draw.hover = response.hover_pos().map(|pos| to_drawing(pos, self));
        self.draw.snap = match self.draw.hover {
            Some(cursor) => self.snapped(cursor, tolerance).1,
            None => None,
        };
        if response.clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                let cursor = to_drawing(pos, self);
                self.draw_click(cursor, tolerance);
            }
        }
    }

    /// The exact drawing under the bones, the tool in progress and the snap
    /// marker.
    pub(super) fn paint_draw(&self, painter: &egui::Painter, rect: egui::Rect) {
        if self.open.is_none() {
            return;
        }
        let to_screen = |p: P| self.camera.world_to_screen(civil_engine::Point::new(p[1], p[0]), rect);
        let faint = egui::Stroke::new(1.0, theme::TEXT_DIM);
        if let Some(sketch) = &self.draw.sketch {
            for (i, entity) in sketch.entities().iter().enumerate() {
                let line: Vec<egui::Pos2> = exact_outline(entity).into_iter().map(to_screen).collect();
                let picked = self.draw.picked.contains(&i);
                let stroke = if picked { egui::Stroke::new(3.0, theme::SELECTED) } else { faint };
                painter.add(egui::Shape::line(line, stroke));
            }
        }
        // The tool in progress: the clicked points and a rubber band to the
        // pointer.
        let preview = egui::Stroke::new(1.5, theme::SELECTED);
        let mut path: Vec<P> = self.draw.pending.clone();
        if let Some(hover) = self.draw.hover {
            let end = self.draw.snap.map_or(hover, |snap| snap.point);
            match self.draw.tool {
                Tool::Circle if path.len() == 1 => {
                    let r = ((end[0] - path[0][0]).powi(2) + (end[1] - path[0][1]).powi(2)).sqrt();
                    let ring: Vec<egui::Pos2> = (0..=CURVE_SAMPLES)
                        .map(|i| {
                            let a = std::f64::consts::TAU * i as f64 / CURVE_SAMPLES as f64;
                            to_screen([path[0][0] + r * a.cos(), path[0][1] + r * a.sin()])
                        })
                        .collect();
                    painter.add(egui::Shape::line(ring, preview));
                }
                Tool::Line | Tool::Polyline | Tool::Arc if !path.is_empty() => path.push(end),
                _ => {}
            }
        }
        if path.len() >= 2 {
            painter.add(egui::Shape::line(path.iter().map(|p| to_screen(*p)).collect(), preview));
        }
        for p in &self.draw.pending {
            painter.circle_stroke(to_screen(*p), 4.0, preview);
        }
        if let Some(snap) = &self.draw.snap {
            let at = to_screen(snap.point);
            painter.rect_stroke(
                egui::Rect::from_center_size(at, egui::vec2(10.0, 10.0)),
                0.0,
                egui::Stroke::new(1.5, theme::SELECTED),
                egui::StrokeKind::Middle,
            );
            let name = match snap.kind {
                SnapKind::End => "End",
                SnapKind::Intersection => "Intersection",
                SnapKind::Mid => "Mid",
                SnapKind::Center => "Center",
                SnapKind::Nearest => "Nearest",
            };
            painter.text(
                at + egui::vec2(10.0, -10.0),
                egui::Align2::LEFT_BOTTOM,
                name,
                egui::FontId::proportional(theme::font::TINY),
                theme::SELECTED,
            );
        }
    }

    /// The New subassembly section: a name, its side, and Create.
    pub(super) fn new_piece_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.selectable_value(&mut self.draw.new_left, true, "Left").named("Drawing: Left").on_hover_text("Drawn for the left side");
                ui.selectable_value(&mut self.draw.new_left, false, "Right").named("Drawing: Right").on_hover_text("Drawn for the right side");
                let r = ui.add(egui::TextEdit::singleline(&mut self.draw.new_name).hint_text("New name").desired_width(ui.available_width()));
                control::seen_value(r, "Drawing: new name", Kind::Field, || self.draw.new_name.clone());
            });
        });
        if ui
            .add(egui::Button::new("Create").min_size(egui::vec2(ui.available_width(), 0.0)))
            .named("New subassembly")
            .on_hover_text("Starts an empty piece to draw; Save writes it to the library")
            .clicked()
        {
            self.new_subassembly();
        }
    }

    /// The Tools section's Draw geometry group: the sketch tools as an even
    /// grid, what the active one wants next, and Finish for a polyline.
    /// Undo and Redo are on the action row; the values the tools use are in
    /// [`Self::tool_settings`].
    pub(super) fn draw_panel(&mut self, ui: &mut egui::Ui) {
        if self.open.is_none() {
            return;
        }
        section::sub_heading(ui, "Draw geometry");
        if let Some(reason) = self.draw_blocked() {
            ui.label(RichText::new(reason).size(theme::font::SMALL).color(theme::WARNING));
            return;
        }
        let tools: Vec<Tool> = Tool::ALL.into_iter().filter(|tool| *tool != Tool::Select).collect();
                let cells: Vec<section::Cell> = tools
            .iter()
            .map(|tool| section::Cell {
                label: tool.label(),
                name: format!("Tool: {}", tool.label()),
                hover: tool.prompt(0, 0),
                enabled: true,
                selected: Some(self.draw.tool == *tool),
            })
            .collect();
        if let Some(k) = section::even_buttons(ui, 64.0, &cells) {
            if self.draw.tool != tools[k] {
                self.draw.tool = tools[k];
                self.draw.cancel();
            }
        }
        if tools.contains(&self.draw.tool) {
            section::hint(ui, self.draw.tool.prompt(self.draw.pending.len(), self.draw.picked.len()));
        }
        if self.draw.tool == Tool::Polyline
            && ui
                .add_enabled(self.draw.pending.len() >= 2, egui::Button::new("Finish").min_size(egui::vec2(ui.available_width(), 0.0)))
                .named("Finish")
                .on_hover_text("Enter")
                .clicked()
        {
            self.finish_polyline();
        }
    }

    /// The Tools section's Settings: the grid every click rounds to, the
    /// fillet radius and offset distance, and the segment counts of the
    /// curves (only while the piece can be drawn).
    pub(super) fn tool_settings(&mut self, ui: &mut egui::Ui) {
        section::sub_heading(ui, "Settings");
        let drawable = self.draw_blocked().is_none();
        let unit = |ui: &mut egui::Ui, text: &str| {
            ui.label(RichText::new(text).size(theme::font::CAPTION).color(theme::TEXT_DIM));
        };
        let mut default_change: Option<u32> = None;
        let mut changes: Vec<(usize, u32)> = Vec::new();
        if drawable {
            self.ensure_sketch();
        }
        egui::Grid::new("composer-draw-values").num_columns(3).spacing([theme::space::MD, theme::space::XS]).show(ui, |ui| {
            ui.label(RichText::new("Grid").size(theme::font::SMALL));
            let r = ui
                .add(egui::TextEdit::singleline(&mut self.draw.grid_text).desired_width(64.0))
                .on_hover_text("Clicks round to this many metres when no point or line is near. 0 is off.");
            control::seen_value(r, "Grid", Kind::Field, || self.draw.grid_text.clone());
            unit(ui, "m");
            ui.end_row();
            if !drawable {
                return;
            }
            ui.label(RichText::new("Fillet radius").size(theme::font::SMALL));
            let r = ui.add(egui::TextEdit::singleline(&mut self.draw.radius_text).desired_width(64.0));
            control::seen_value(r, "Fillet radius", Kind::Field, || self.draw.radius_text.clone());
            unit(ui, "m");
            ui.end_row();
            ui.label(RichText::new("Offset").size(theme::font::SMALL));
            let r = ui.add(egui::TextEdit::singleline(&mut self.draw.offset_text).desired_width(64.0));
            control::seen_value(r, "Offset", Kind::Field, || self.draw.offset_text.clone());
            unit(ui, "m");
            ui.end_row();

            // Segments: the default for a new curve, then each curve's own.
            let Some(sketch) = &self.draw.sketch else { return };
            let mut default = sketch.default_segments();
            let previous_default = default;
            ui.label(RichText::new("New curve").size(theme::font::SMALL))
                .on_hover_text("Straight segments a new arc or circle is split into");
            let r = ui.add(egui::DragValue::new(&mut default).range(3..=MAX_CURVE_SEGMENTS));
            control::seen_value(r, "Segments per new curve", Kind::Field, || default.to_string());
            unit(ui, "segments");
            ui.end_row();
            if default != previous_default {
                default_change = Some(default);
            }
            for (index, entity) in sketch.entities().iter().enumerate() {
                let (kind, segments) = match entity {
                    Entity::Arc { segments, .. } => ("Arc", *segments),
                    Entity::Circle { segments, .. } => ("Circle", *segments),
                    _ => continue,
                };
                let mut value = segments;
                ui.label(RichText::new(format!("{kind} {}", index + 1)).size(theme::font::SMALL));
                ui.add(egui::DragValue::new(&mut value).range(1..=MAX_CURVE_SEGMENTS))
                    .on_hover_text("Straight segments the corridor sees this curve as; each is a link in the bones");
                unit(ui, "segments");
                ui.end_row();
                if value != segments {
                    changes.push((index, value));
                }
            }
        });
        if let Some(default) = default_change {
            if let Some(sketch) = self.draw.sketch.as_mut() {
                if let Err(error) = sketch.set_default_segments(default) {
                    self.status = Some(Status::error(error));
                }
            }
        }
        for (index, value) in changes {
            self.apply_draw(|s| s.set_segments(index, value));
        }
    }
}

/// An entity as a smooth outline for drawing (curves sampled finely).
fn exact_outline(entity: &Entity) -> Vec<P> {
    match entity {
        Entity::Arc { center, radius, start_angle, end_angle, .. } => {
            let sweep = (end_angle - start_angle).rem_euclid(360.0);
            (0..=CURVE_SAMPLES)
                .map(|i| {
                    let a = (start_angle + sweep * i as f64 / CURVE_SAMPLES as f64).to_radians();
                    [center[0] + radius * a.cos(), center[1] + radius * a.sin()]
                })
                .collect()
        }
        Entity::Circle { center, radius, .. } => (0..=CURVE_SAMPLES)
            .map(|i| {
                let a = std::f64::consts::TAU * i as f64 / CURVE_SAMPLES as f64;
                [center[0] + radius * a.cos(), center[1] + radius * a.sin()]
            })
            .collect(),
        other => crate::sketch::flatten(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::{AskNext, Tab, UnsavedClick};

    use civil_engine::subassembly::{Mark, Parameter, ParameterValue, TargetDef, TargetKind};
    use civil_engine::test_support::TempDir;

    fn app(dir: &TempDir) -> ComposerApp {
        ComposerApp::assemble(dir.path().to_path_buf(), None)
    }

    fn new_piece(app: &mut ComposerApp, name: &str) {
        app.draw.new_name = name.to_owned();
        app.new_subassembly();
        // Grid off, so clicks land exactly where the tests say.
        app.draw.grid_text = "0".to_owned();
    }

    fn click(app: &mut ComposerApp, x: f64, y: f64) {
        app.draw_click([x, y], 0.01);
    }

    fn doc(app: &ComposerApp) -> &OpenDoc {
        app.open.as_ref().unwrap()
    }

    fn names(app: &ComposerApp) -> Vec<String> {
        doc(app).sub.points.iter().map(|p| p.name.clone()).collect()
    }

    #[test]
    fn a_new_piece_starts_empty_and_a_line_makes_a_point_and_a_link() {
        let dir = TempDir::new("composer-draw-line");
        let mut app = app(&dir);
        new_piece(&mut app, "Drawn");
        assert!(doc(&app).sub.points.is_empty());
        app.draw.tool = Tool::Line;
        click(&mut app, 0.0, 0.0);
        click(&mut app, 3.0, 0.5);
        let sub = &doc(&app).sub;
        assert_eq!(sub.points.len(), 1);
        assert_eq!(sub.links.len(), 1);
        assert_eq!(sub.geometry.len(), 1);
        let bones = doc(&app).bones.as_ref().unwrap();
        let (x, y) = bones.get("P1").unwrap();
        assert!((x - 3.0).abs() < 1e-9 && (y - 0.5).abs() < 1e-9);
    }

    #[test]
    fn a_drawn_piece_saves_with_its_geometry_and_reopens() {
        let dir = TempDir::new("composer-draw-save");
        let mut app = app(&dir);
        new_piece(&mut app, "Drawn");
        app.draw.tool = Tool::Polyline;
        for (x, y) in [(0.0, 0.0), (3.5, 0.0), (3.5, -1.0)] {
            click(&mut app, x, y);
        }
        app.finish_polyline();
        assert_eq!(doc(&app).sub.points.len(), 2);
        // No P-codes yet: Save lists the warnings, Save anyway writes.
        app.request_save();
        assert!(app.warnings.is_some());
        app.save_anyway();
        let file = dir.path().join("Drawn.json");
        let saved = Subassembly::load(&file).unwrap();
        assert_eq!(saved.geometry.len(), 1);
        assert_eq!(saved.points.len(), 2);
        // The second segment is vertical: a depth rule.
        assert!(matches!(saved.points[1].rule, civil_engine::subassembly::RuleTemplate::Depth { .. }));
    }

    #[test]
    fn a_point_that_stays_put_keeps_its_name_code_and_mark_when_drawing_goes_on() {
        let dir = TempDir::new("composer-draw-keep");
        let mut app = app(&dir);
        new_piece(&mut app, "Keep");
        app.draw.tool = Tool::Line;
        click(&mut app, 0.0, 0.0);
        click(&mut app, 3.0, 0.0);
        {
            let doc = app.open.as_mut().unwrap();
            doc.sub.points[0].codes = vec!["ETW".into()];
            doc.sub.points[0].mark = Mark::CutOnly;
        }
        click(&mut app, 3.0, 0.0);
        click(&mut app, 3.0, -1.0);
        assert_eq!(names(&app), vec!["P1", "P2"]);
        let first = &doc(&app).sub.points[0];
        assert_eq!(first.code(), Some("ETW"));
        assert_eq!(first.mark, Mark::CutOnly);
        assert_eq!(doc(&app).sub.points[1].code().map(str::to_owned), None);
    }

    #[test]
    fn undo_and_redo_rebuild_the_bones_and_a_refused_change_rolls_back() {
        let dir = TempDir::new("composer-draw-undo");
        let mut app = app(&dir);
        new_piece(&mut app, "Undo");
        app.draw.tool = Tool::Line;
        click(&mut app, 0.0, 0.0);
        click(&mut app, 2.0, 0.0);
        click(&mut app, 2.0, 0.0);
        click(&mut app, 4.0, 0.0);
        assert_eq!(doc(&app).sub.points.len(), 2);
        app.draw_history(true);
        assert_eq!(doc(&app).sub.points.len(), 1);
        app.draw_history(true);
        assert!(doc(&app).sub.points.is_empty());
        app.draw_history(false);
        assert_eq!(doc(&app).sub.points.len(), 1);
        // A zero-length line is refused by the kernel and changes nothing.
        click(&mut app, 5.0, 5.0);
        click(&mut app, 5.0, 5.0);
        assert_eq!(doc(&app).sub.geometry.len(), 1);
        assert!(app.status.as_ref().is_some_and(|s| s.error));
    }

    #[test]
    fn an_arc_becomes_segments_and_its_count_is_adjustable() {
        let dir = TempDir::new("composer-draw-arc");
        let mut app = app(&dir);
        new_piece(&mut app, "Arc");
        app.draw.tool = Tool::Arc;
        click(&mut app, 2.0, 0.0);
        click(&mut app, 1.0 + 2f64.sqrt() / 2.0, 2f64.sqrt() / 2.0);
        click(&mut app, 0.0, 1.0);
        // Default 8 segments, so 8 new points (the arc does not touch the origin).
        assert_eq!(doc(&app).sub.links.len(), 8);
        app.apply_draw(|s| s.set_segments(0, 4));
        assert_eq!(doc(&app).sub.links.len(), 4);
        assert_eq!(doc(&app).sub.points.len(), 5);
    }

    #[test]
    fn fillet_offset_and_erase_pick_entities_by_click() {
        let dir = TempDir::new("composer-draw-edit");
        let mut app = app(&dir);
        new_piece(&mut app, "Edit");
        app.draw.tool = Tool::Line;
        click(&mut app, 0.0, 0.0);
        click(&mut app, 3.0, 0.0);
        click(&mut app, 3.0, 0.0);
        click(&mut app, 3.0, -2.0);
        app.draw.tool = Tool::Fillet;
        app.draw.radius_text = "0.5".into();
        click(&mut app, 1.0, 0.0);
        click(&mut app, 3.0, -1.0);
        // Two lines and the arc.
        assert_eq!(doc(&app).sub.geometry.len(), 3);
        app.draw.tool = Tool::Offset;
        app.draw.offset_text = "0.25".into();
        click(&mut app, 1.0, 0.0);
        click(&mut app, 1.0, 1.0);
        assert_eq!(doc(&app).sub.geometry.len(), 4);
        app.draw.tool = Tool::Erase;
        click(&mut app, 1.0, 0.25);
        assert_eq!(doc(&app).sub.geometry.len(), 3);
        // A bad radius is told, not drawn.
        app.draw.tool = Tool::Fillet;
        app.draw.radius_text = "x".into();
        let before = doc(&app).sub.geometry.len();
        click(&mut app, 1.0, 0.0);
        click(&mut app, 3.0, -0.2);
        assert_eq!(doc(&app).sub.geometry.len(), before);
        assert!(app.status.as_ref().is_some_and(|s| s.error));
    }

    #[test]
    fn a_click_near_the_origin_snaps_to_it() {
        let dir = TempDir::new("composer-draw-origin");
        let mut app = app(&dir);
        new_piece(&mut app, "Origin");
        app.draw.grid_text = "0.5".into();
        app.draw.tool = Tool::Line;
        app.draw_click([0.004, -0.003], 0.01);
        app.draw_click([2.0, 0.0], 0.01);
        // From the origin to (2, 0): one point, a width rule from Origin.
        let sub = &doc(&app).sub;
        assert_eq!(sub.points.len(), 1);
        assert_eq!(sub.points[0].from, None);
        assert_eq!(doc(&app).bones.as_ref().unwrap().get("P1"), Some((2.0, 0.0)));
    }

    #[test]
    fn a_click_snaps_to_an_end_before_it_rounds_to_the_grid() {
        let dir = TempDir::new("composer-draw-snap");
        let mut app = app(&dir);
        new_piece(&mut app, "Snap");
        app.draw.tool = Tool::Line;
        click(&mut app, 0.0, 0.0);
        click(&mut app, 3.123, 0.0);
        app.draw.grid_text = "0.5".into();
        click(&mut app, 3.13, 0.004);
        click(&mut app, 3.13, -1.04);
        let bones = doc(&app).bones.as_ref().unwrap();
        // The start snapped to the end of the first line; the end rounded.
        assert!(bones.get("P1").is_some());
        let (x, y) = bones.get("P2").unwrap();
        assert!((x - 3.0).abs() < 1e-9 && (y + 1.0).abs() < 1e-9, "({x}, {y})");
    }

    #[test]
    fn opening_another_file_drops_the_drawing_and_a_hand_written_piece_is_not_editable() {
        let dir = TempDir::new("composer-draw-block");
        let mut app = app(&dir);
        new_piece(&mut app, "Hand");
        app.draw.tool = Tool::Line;
        click(&mut app, 0.0, 0.0);
        click(&mut app, 3.0, 0.0);
        // A piece with points but no geometry.
        app.open.as_mut().unwrap().sub.geometry.clear();
        app.draw.reset();
        app.draw.tool = Tool::Line;
        click(&mut app, 0.0, 0.0);
        click(&mut app, 1.0, 0.0);
        assert!(app.draw_blocked().is_some());
        assert!(doc(&app).sub.geometry.is_empty());
        assert!(app.status.as_ref().is_some_and(|s| s.error));
    }

    #[test]
    fn new_refuses_a_bad_or_taken_name() {
        let dir = TempDir::new("composer-draw-name");
        let mut app = app(&dir);
        for bad in ["../x", "a:b"] {
            app.draw.new_name = bad.into();
            app.new_subassembly();
            assert!(app.open.is_none(), "{bad:?} is refused");
            assert!(app.status.as_ref().is_some_and(|s| s.error));
        }
        new_piece(&mut app, "Taken");
        app.draw.tool = Tool::Line;
        click(&mut app, 0.0, 0.0);
        click(&mut app, 1.0, 0.0);
        app.save_anyway();
        assert!(dir.path().join("Taken.json").is_file());
        app.open = None;
        app.draw.new_name = "Taken".into();
        app.new_subassembly();
        assert!(app.open.is_none());
        assert!(app.status.as_ref().is_some_and(|s| s.error));
    }

    fn two_lines(app: &mut ComposerApp) {
        app.draw.tool = Tool::Line;
        click(app, 0.0, 0.0);
        click(app, 3.0, 0.0);
        click(app, 3.0, 0.0);
        click(app, 3.0, -1.0);
    }

    #[test]
    fn new_with_unsaved_edits_asks_first_and_discard_starts_it() {
        let dir = TempDir::new("composer-draw-newask");
        let mut app = app(&dir);
        new_piece(&mut app, "First");
        two_lines(&mut app);
        assert!(app.has_unsaved());
        app.draw.new_name = "Second".into();
        app.new_subassembly();
        assert_eq!(doc(&app).sub.name, "First", "the edits are still there");
        assert_eq!(app.unsaved, Some(AskNext::New));
        app.click_unsaved(UnsavedClick::Discard);
        assert_eq!(doc(&app).sub.name, "Second");
    }

    #[test]
    fn erasing_everything_drops_shapes_naming_gone_points_and_says_so() {
        let dir = TempDir::new("composer-draw-shapes");
        let mut app = app(&dir);
        new_piece(&mut app, "Shapes");
        two_lines(&mut app);
        click(&mut app, 3.0, -1.0);
        click(&mut app, 2.0, -1.0);
        app.open.as_mut().unwrap().sub.shapes.push(civil_engine::subassembly::ShapeTemplate { rme: Vec::new(),
            name: "Pave".into(),
            code: None,
            points: vec!["P1".into(), "P2".into(), "P3".into()],
            look: None,
        });
        app.draw.tool = Tool::Erase;
        click(&mut app, 2.5, -1.0);
        assert!(!app.status.as_ref().is_some_and(|s| s.error), "{:?}", app.status.as_ref().map(|s| &s.text));
        assert!(doc(&app).sub.shapes.is_empty());
        assert!(app.status.as_ref().unwrap().text.contains("Pave"));
        assert!(doc(&app).bones.is_ok());
        click(&mut app, 3.0, -0.5);
        click(&mut app, 1.5, 0.0);
        assert!(doc(&app).sub.points.is_empty());
        assert!(doc(&app).bones.is_ok());
        assert!(app.draw_blocked().is_none());
        app.draw_history(true);
        assert_eq!(doc(&app).sub.points.len(), 1);
    }

    #[test]
    fn undo_after_erase_brings_back_name_code_mark_and_rule() {
        let dir = TempDir::new("composer-draw-undoinfo");
        let mut app = app(&dir);
        new_piece(&mut app, "Back");
        two_lines(&mut app);
        {
            let p = &mut app.open.as_mut().unwrap().sub.points[1];
            p.name = "Edge".into();
            p.codes = vec!["ETW".into()];
            p.mark = Mark::CutOnly;
        }
        let before = doc(&app).sub.clone();
        app.draw.tool = Tool::Erase;
        click(&mut app, 3.0, -0.5);
        app.draw.tool = Tool::Erase;
        app.draw_history(true);
        assert_eq!(doc(&app).sub, before);
        app.draw_history(false);
        assert_ne!(doc(&app).sub, before);
        app.draw_history(true);
        assert_eq!(doc(&app).sub, before);
    }

    #[test]
    fn undo_and_redo_that_change_named_numbers_or_targets_say_so() {
        let dir = TempDir::new("composer-draw-lists");
        let mut app = app(&dir);
        new_piece(&mut app, "Lists");
        two_lines(&mut app);
        // Work done in the Assign panel after the last drawing step goes back
        // with the step's whole snapshot: the status line says which lists
        // did, and an open rename box closes.
        {
            let doc = app.open.as_mut().unwrap();
            doc.sub.parameters.push(Parameter::new("Width".to_owned(), ParameterValue::Number(3.0)));
            doc.sub.targets.push(TargetDef { name: "Edge".to_owned(), kind: TargetKind::Offset });
        }
        app.assign.open_renames();
        app.draw_history(true);
        assert!(doc(&app).sub.parameters.is_empty(), "the named numbers went back with the step");
        assert!(doc(&app).sub.targets.is_empty());
        assert!(!app.assign.renaming(), "the rename box closed");
        let status = app.status.as_ref().expect("the change is told");
        assert!(!status.error);
        assert!(status.text.contains("Subassembly Parameters and targets"), "{}", status.text);
        assert!(status.text.contains("Redo brings the newer ones back"), "{}", status.text);
        // Redo puts them back and says so the other way.
        app.draw_history(false);
        assert_eq!(doc(&app).sub.parameters.len(), 1);
        let status = app.status.as_ref().expect("the change is told");
        assert!(status.text.contains("Undo brings the newer ones back"), "{}", status.text);
    }

    #[test]
    fn undo_with_nothing_assigned_since_leaves_no_notice() {
        let dir = TempDir::new("composer-draw-lists-plain");
        let mut app = app(&dir);
        new_piece(&mut app, "Plain");
        two_lines(&mut app);
        assert!(app.status.is_none());
        app.draw_history(true);
        assert!(app.status.is_none(), "{:?}", app.status.as_ref().map(|status| &status.text));
    }

    #[test]
    fn a_rebuild_that_loses_a_named_point_says_which() {
        let dir = TempDir::new("composer-draw-lost");
        let mut app = app(&dir);
        new_piece(&mut app, "Lost");
        two_lines(&mut app);
        app.open.as_mut().unwrap().sub.points[1].codes = vec!["ETW".into()];
        app.draw.tool = Tool::Erase;
        click(&mut app, 3.0, -0.5);
        let text = app.status.as_ref().unwrap().text.clone();
        assert!(text.contains("P2") && text.contains("code"), "{text}");
    }

    #[test]
    fn keys_do_nothing_under_an_open_ask() {
        let dir = TempDir::new("composer-draw-askkeys");
        let mut app = app(&dir);
        new_piece(&mut app, "Keys");
        two_lines(&mut app);
        app.unsaved = Some(AskNext::Close);
        let ctx = egui::Context::default();
        let mods = egui::Modifiers::COMMAND;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0))),
            events: vec![
                egui::Event::ModifiersChanged(mods),
                egui::Event::Key { key: egui::Key::Z, physical_key: None, pressed: true, repeat: false, modifiers: mods },
            ],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| app.draw_keys(ui));
        output.textures_delta.clear();
        assert_eq!(doc(&app).sub.points.len(), 2, "Ctrl+Z was ignored");
    }

    #[test]
    fn undo_on_the_assembly_tab_leaves_the_subassembly_and_its_file_alone() {
        let dir = TempDir::new("composer-tab-undo");
        let mut app = app(&dir);
        new_piece(&mut app, "Worked");
        app.draw.tool = Tool::Line;
        for (x, y) in [(0.0, 0.0), (2.0, 0.0), (2.0, 0.0), (4.0, 0.0)] {
            click(&mut app, x, y);
        }
        assert_eq!(doc(&app).sub.points.len(), 2);
        // Save closes the edit: the file holds the worked lines.
        app.request_save();
        assert!(app.warnings.is_some(), "the drawn points have no codes");
        app.save_anyway();
        let file = dir.path().join("Worked.json");
        let saved = std::fs::read(&file).unwrap();
        // Ctrl+Z on the Assembly tab must not undo the hidden drawing.
        app.tab = Tab::Assembly;
        let ctx = egui::Context::default();
        let mods = egui::Modifiers::COMMAND;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0))),
            events: vec![
                egui::Event::ModifiersChanged(mods),
                egui::Event::Key { key: egui::Key::Z, physical_key: None, pressed: true, repeat: false, modifiers: mods },
            ],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| app.keyboard(ui));
        output.textures_delta.clear();
        assert_eq!(
            doc(&app).sub.points.len(),
            2,
            "Ctrl+Z on the Assembly tab undid the Subassembly tab's drawing"
        );
        assert_eq!(std::fs::read(&file).unwrap(), saved, "the file is unchanged");
    }

    #[test]
    fn new_refuses_the_name_codes() {
        let dir = TempDir::new("composer-draw-codes");
        let mut app = app(&dir);
        app.draw.new_name = "Codes".into();
        app.new_subassembly();
        assert!(app.open.is_none());
        assert!(app.status.as_ref().is_some_and(|s| s.error));
    }

    // ----- the logic block (RP5 part 3) ------------------------------------

    fn line(a: [f64; 2], b: [f64; 2]) -> Entity {
        Entity::Line { start: a, end: b }
    }

    /// Two lines out of the origin: P1 at (3, 0) and P2 at (0, -2), with the
    /// conditions given as the logic block.
    fn fan(entries: &[(&str, &str)]) -> (Subassembly, Vec<Entity>) {
        let entities = vec![line([0.0, 0.0], [3.0, 0.0]), line([0.0, 0.0], [0.0, -2.0])];
        let mut sub = Subassembly::from_geometry("Fan", civil_engine::corridor::Side::Right, [0.0, 0.0], &entities).unwrap();
        sub.set_logic(civil_engine::subassembly::Logic::new(
            entries
                .iter()
                .map(|(point, condition)| civil_engine::subassembly::WhenEntry { point: (*point).to_owned(), condition: (*condition).to_owned() })
                .collect(),
        ));
        (sub, entities)
    }

    #[test]
    fn a_rebuild_keeps_a_v3_file_v3_and_its_conditions() {
        let (old, entities) = fan(&[("P2", "P1.Y < 5")]);
        assert_eq!(old.version, civil_engine::subassembly::LOGIC_VERSION);
        let bones = old.bones().unwrap();
        let rebuilt = rebuild(&old, Some(&bones), &entities).expect("an unchanged drawing rebuilds");
        assert_eq!(rebuilt.version, civil_engine::subassembly::LOGIC_VERSION, "a v3 file stays v3");
        assert_eq!(rebuilt.logic().unwrap().unwrap().when.len(), 1);
        rebuilt.resolve().expect("it still resolves");
    }

    #[test]
    fn erasing_a_point_drops_its_own_condition() {
        let (old, entities) = fan(&[("P2", "P1.Y < 5")]);
        let bones = old.bones().unwrap();
        let rebuilt = rebuild(&old, Some(&bones), &entities[..1]).expect("P2 is not read by anyone");
        assert_eq!(rebuilt.points.len(), 1);
        assert!(rebuilt.logic().unwrap().is_none(), "the entry of the erased point is gone");
        assert_eq!(rebuilt.version, civil_engine::subassembly::VERSION, "no logic left, so a plain v2 file");
    }

    #[test]
    fn erasing_a_point_another_condition_reads_is_refused_with_the_reason() {
        let (old, entities) = fan(&[("P2", "P1.Y < 5")]);
        let bones = old.bones().unwrap();
        let error = rebuild(&old, Some(&bones), &entities[1..]).expect_err("P2 reads P1");
        assert!(error.contains("'P1'") && error.contains("'P2'") && error.contains("reads"), "{error}");
    }

    #[test]
    fn an_erase_in_the_window_is_rolled_back_when_a_condition_reads_the_point() {
        let dir = TempDir::new("composer-draw-logic-erase");
        let (sub, _) = fan(&[("P2", "P1.Y < 5")]);
        sub.save(&dir.join("Fan.json")).unwrap();
        let mut app = app(&dir);
        app.open_file(&dir.join("Fan.json"));
        assert!(!app.apply_draw(|s| s.delete(0)), "the erase of P1's line is refused");
        assert_eq!(doc(&app).sub.points.len(), 2, "nothing changed");
        assert!(app.status.is_some());
        assert!(app.apply_draw(|s| s.delete(1)), "P2 may go");
        assert_eq!(doc(&app).sub.points.len(), 1);
        // A v3 file opens, takes a drawing edit and saves as v3.
        let (sub, _) = fan(&[("P2", "P1.Y < 5")]);
        sub.save(&dir.join("Fan2.json")).unwrap();
        app.open_file(&dir.join("Fan2.json"));
        assert!(app.apply_draw(|s| s.add_line([3.0, 0.0], [5.0, 0.0]).map(|_| ())), "an edit is taken");
        app.request_save();
        if app.warnings.is_some() {
            app.save_anyway();
        }
        let saved = Subassembly::load(&dir.join("Fan2.json")).expect("the edited v3 file saves and loads");
        assert_eq!(saved.version, civil_engine::subassembly::LOGIC_VERSION);
        assert_eq!(saved.logic().unwrap().unwrap().when[0].condition, "P1.Y < 5");
    }
}
