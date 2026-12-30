// SPDX-License-Identifier: LGPL-2.1-or-later
//! Editing an alignment through its PI table, for the alignment editor
//! window (ORCHESTRATOR.md, 'Alignment and profile editor window').
//!
//! [`round_trip`] says what converting an alignment to PIs and rebuilding it
//! gives back: the same geometry, a list of what moved, or the reason it
//! can't be rebuilt. [`EditSession`] then edits the PIs (move a PI, set a
//! radius or spiral lengths, add or delete a PI, add or remove a curve) with
//! undo and redo, and lists the saved alignment's elements the edit changes
//! and adds, for the Save review list.
//!
//! The session also serves the window's grips ([`Grip`]): the PI, the
//! curve's mid-point radius (the PI stays), the spiral lengths and the
//! alignment ends. A grip drag is previewed live without touching the undo
//! stack, then committed as one undo step.
//!
//! Every rebuild goes through [`rebuild`], in one of two modes
//! ([`RebuildMode`]): the whole chain from the PIs, or only the elements
//! around the PIs an edit changed, keeping the imported geometry
//! ([`RebuildMode::AroundEdited`]). The session opens in the full mode; a
//! local session chooses how a moved PI's curve follows its new legs with
//! [`MoveRule`].

use std::fmt;

use crate::alignment::build::{self, MoveRule, Pi};
use crate::alignment::{Alignment, AlignmentData, Element, ElementData};
use crate::project::rebuilt_from_pis;
use crate::Point;

/// How far an element may move and still count as unchanged: 1 mm.
pub const TOLERANCE: f64 = 1e-3;

/// A grip on the alignment in the editor window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grip {
    /// The alignment's start. It moves freely: the first leg turns and
    /// changes length.
    Start,
    /// PI `index` (0-based, interior). Dragging moves the PI; its curve
    /// follows.
    Pi { index: usize },
    /// The midpoint of the curve at PI `index`. Dragging changes the
    /// radius; the PI stays put.
    Radius { index: usize },
    /// Where the entry spiral at PI `index` leaves the incoming tangent.
    /// Dragging along that leg changes the spiral's length.
    SpiralIn { index: usize },
    /// Where the exit spiral at PI `index` meets the outgoing tangent.
    /// Dragging along that leg changes the spiral's length.
    SpiralOut { index: usize },
    /// The alignment's end. It moves freely: the last leg turns and
    /// changes length.
    End,
}

/// A grip and where it sits on the current alignment, for drawing it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GripInfo {
    pub grip: Grip,
    pub point: Point,
}

/// The values a grip drag is changing, for the live readout in the editor.
/// Each is filled for the grips that change it and `None` otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GripValues {
    /// The curve's radius after the drag (radius grip).
    pub radius: Option<f64>,
    /// The spiral's length (spiral grips) or the end tangent's length
    /// (alignment-end grips), in metres, after the drag.
    pub length: Option<f64>,
}

/// How the session turns its PI table back into geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RebuildMode {
    /// Rebuild the whole chain from the PI table (what `RD_ALIGNEDIT` does).
    #[default]
    Full,
    /// Keep the alignment as opened and rebuild only the elements around
    /// the PIs that changed (see [`build::rebuild_around_edited`]). For an
    /// alignment that does not round-trip: every other element stays exactly
    /// where it was. The alignment's ends and its PI count stay fixed.
    AroundEdited,
}

/// What converting an alignment to PIs and rebuilding it gives back.
#[derive(Debug, Clone, PartialEq)]
pub enum RoundTrip {
    /// The rebuilt alignment has the same geometry, element for element.
    Exact,
    /// The rebuild differs: every element over [`TOLERANCE`], and every
    /// element it left out or added.
    Changes(Vec<ElementChange>),
    /// The alignment can't be converted to PIs and rebuilt. The message is
    /// for the user; the editor opens such an alignment view-only.
    Refuses(String),
}

/// One way a rebuilt chain differs from the original.
#[derive(Debug, Clone, PartialEq)]
pub enum ElementChange {
    /// An original element and the rebuilt element matched to it differ.
    Changed(ElementDifference),
    /// An original element the rebuild has no counterpart for.
    Lost { original: usize, kind: &'static str },
    /// A rebuilt element the original has no counterpart for.
    Added { rebuilt: usize, kind: &'static str, length: f64 },
}

impl ElementChange {
    /// The original alignment's element this change is about, when it has
    /// one (`None` for an element the rebuild added).
    pub fn original_index(&self) -> Option<usize> {
        match self {
            Self::Changed(d) => Some(d.original),
            Self::Lost { original, .. } => Some(*original),
            Self::Added { .. } => None,
        }
    }
}

/// An original element and the rebuilt element matched to it, and how they
/// differ.
#[derive(Debug, Clone, PartialEq)]
pub struct ElementDifference {
    /// Index in the original chain.
    pub original: usize,
    /// Index in the rebuilt chain.
    pub rebuilt: usize,
    /// Largest distance between the two geometries, in metres.
    pub offset: f64,
    /// The rebuilt length minus the original, in metres.
    pub length_change: f64,
    pub original_kind: &'static str,
    pub rebuilt_kind: &'static str,
    /// A curve's radius; `None` for lines and spirals (see the kinds).
    pub original_radius: Option<f64>,
    pub rebuilt_radius: Option<f64>,
}

impl fmt::Display for ElementChange {
    /// One review-list line, in the terms of the step 1 findings
    /// (`docs/editor-window-step1.md`, appendix).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Changed(d) => {
                let mut parts = Vec::new();
                if d.original_kind != d.rebuilt_kind {
                    parts.push(format!("type {} -> {}", d.original_kind, d.rebuilt_kind));
                }
                if d.length_change.abs() > TOLERANCE {
                    parts.push(format!("length {:+.4} m", d.length_change));
                }
                if let (Some(a), Some(b)) = (d.original_radius, d.rebuilt_radius) {
                    if (a - b).abs() > TOLERANCE {
                        parts.push(format!("radius {a:.4} -> {b:.4}"));
                    }
                }
                if d.offset > TOLERANCE {
                    parts.push(format!("offset {:.4} m", d.offset));
                }
                write!(f, "element {} ({}): {}", d.original, d.original_kind, parts.join(", "))
            }
            Self::Lost { original, kind } => write!(f, "element {original} ({kind}): missing from the rebuild"),
            Self::Added { rebuilt, kind, length } => write!(f, "new element {rebuilt} ({kind} {length:.3} m)"),
        }
    }
}

/// Convert `data` to PIs and rebuild it, and say whether its geometry
/// survives the round trip (within [`TOLERANCE`]).
pub fn round_trip(data: &AlignmentData) -> RoundTrip {
    let a = match Alignment::new(data) {
        Ok(a) => a,
        Err(e) => return RoundTrip::Refuses(e.to_string()),
    };
    let pis = match build::to_pis(&a) {
        Ok(pis) => pis,
        Err(e) => return RoundTrip::Refuses(e.to_string()),
    };
    let b = match rebuild(data, &pis, RebuildMode::Full, MoveRule::Translate) {
        Ok(b) => b,
        Err(e) => return RoundTrip::Refuses(e),
    };
    let changes = compare_chains(&a.elements, &b.elements);
    if changes.is_empty() {
        RoundTrip::Exact
    } else {
        RoundTrip::Changes(changes)
    }
}

/// The alignment being edited as a PI table.
pub struct EditSession {
    /// The alignment as opened; the changed list is measured against it.
    saved: Alignment,
    /// The stored data the rebuild starts from: name, station equations,
    /// design speeds. Its geometry is replaced by the edited PIs.
    saved_data: AlignmentData,
    /// The PIs being edited, in order.
    pis: Vec<Pi>,
    /// The alignment rebuilt from [`Self::pis`].
    current: Alignment,
    undo: Vec<State>,
    redo: Vec<State>,
    /// The grip drag being previewed, if any. Its changes are not in the
    /// undo stack until [`Self::commit_drag`].
    drag: Option<Drag>,
    mode: RebuildMode,
    /// How a local rebuild turns a moved PI's curve onto its new legs. Only
    /// used in [`RebuildMode::AroundEdited`].
    move_rule: MoveRule,
}

#[derive(Clone)]
struct State {
    pis: Vec<Pi>,
    current: Alignment,
}

/// A drag in progress: the grip and the state it started from. Every
/// preview is computed from [`Self::before`], so a drag is a function of
/// the pointer, not of the previews along the way.
#[derive(Clone)]
struct Drag {
    grip: Grip,
    before: State,
}

impl EditSession {
    /// Open `data` for editing its PIs. Refused with the user-facing message
    /// when the alignment can't be converted to PIs or rebuilt from them;
    /// the editor opens such an alignment view-only.
    pub fn open(data: &AlignmentData) -> Result<Self, String> {
        let saved = Alignment::new(data).map_err(|e| e.to_string())?;
        let pis = build::to_pis(&saved).map_err(|e| e.to_string())?;
        let current = rebuild(data, &pis, RebuildMode::Full, MoveRule::Translate)?;
        Ok(Self { saved, saved_data: data.clone(), pis, current, undo: Vec::new(), redo: Vec::new(), drag: None, mode: RebuildMode::Full, move_rule: MoveRule::Translate })
    }

    /// Open `data` for editing with [`RebuildMode::AroundEdited`]: the
    /// alignment is kept as opened, and an edit rebuilds only the elements
    /// around the PIs it changes. Unlike [`Self::open`], this works for an
    /// alignment that does not round-trip; it refuses only when the
    /// alignment has no PI table.
    ///
    /// A moved PI keeps [`MoveRule::Translate`]; see
    /// [`Self::open_around_with`] for the rule choice.
    pub fn open_around(data: &AlignmentData) -> Result<Self, String> {
        Self::open_around_with(data, MoveRule::Translate)
    }

    /// [`Self::open_around`], with `rule` deciding how a moved PI's curve is
    /// rebuilt (see [`MoveRule`]). The editor opens an alignment that does
    /// not round-trip with [`MoveRule::FollowLegs`], so a dragged PI's curve
    /// turns onto the new legs instead of keeping its imported directions.
    pub fn open_around_with(data: &AlignmentData, rule: MoveRule) -> Result<Self, String> {
        let saved = Alignment::new(data).map_err(|e| e.to_string())?;
        let pis = build::to_pis(&saved).map_err(|e| e.to_string())?;
        let current = saved.clone();
        Ok(Self { saved, saved_data: data.clone(), pis, current, undo: Vec::new(), redo: Vec::new(), drag: None, mode: RebuildMode::AroundEdited, move_rule: rule })
    }

    /// How this session rebuilds geometry.
    pub fn mode(&self) -> RebuildMode {
        self.mode
    }

    /// How a local rebuild turns a moved PI's curve onto its new legs.
    pub fn move_rule(&self) -> MoveRule {
        self.move_rule
    }

    /// The saved alignment as opened. An edit's changed list is measured
    /// against this.
    pub fn saved(&self) -> &Alignment {
        &self.saved
    }

    /// The PIs being edited, in order.
    pub fn pis(&self) -> &[Pi] {
        &self.pis
    }

    /// The alignment as edited, rebuilt from [`Self::pis`].
    pub fn alignment(&self) -> &Alignment {
        &self.current
    }

    /// The alignment as edited, in stored form (what Save writes).
    pub fn data(&self) -> Result<AlignmentData, String> {
        let data = match self.mode {
            RebuildMode::Full => rebuilt_from_pis(&self.saved_data, &self.pis).map(|(data, _)| data),
            RebuildMode::AroundEdited => {
                let edit = build::rebuild_around_edited_with(&self.saved_data, &self.pis, self.move_rule)
                    .map_err(|e| e.to_string())?;
                Ok(local_data(&self.saved_data, edit.geometry))
            }
        }?;
        // The rebuild helpers set `kind` so an edited offset stays labelled
        // after its link is dropped; keep it as the file had it, so saving an
        // alignment that stored no `kind` doesn't add the field.
        Ok(AlignmentData { kind: self.saved_data.kind, ..data })
    }

    /// Move PI `index` (0-based) to `to`. An open grip preview is cancelled
    /// first.
    pub fn move_pi(&mut self, index: usize, to: Point) -> Result<(), String> {
        self.cancel_drag();
        pi_at(&self.pis, index)?;
        let mut pis = self.pis.clone();
        pis[index].point = to;
        self.apply(pis)
    }

    /// Set PI `index`'s radius. `Some(0)` and `None` make it an angle point.
    /// An open grip preview is cancelled first.
    pub fn set_radius(&mut self, index: usize, radius: Option<f64>) -> Result<(), String> {
        self.cancel_drag();
        let radius = match radius {
            Some(r) if !r.is_finite() => return Err(format!("Radius {r} is not a number")),
            Some(r) if r < 0.0 => return Err(format!("Radius cannot be negative ({r})")),
            Some(r) if r == 0.0 => None,
            other => other,
        };
        pi_at(&self.pis, index)?;
        let mut pis = self.pis.clone();
        pis[index].radius = radius;
        self.apply(pis)
    }

    /// Set PI `index`'s entry and exit spiral lengths, in metres (0 for no
    /// spiral). They apply only when the PI has a radius. An open grip
    /// preview is cancelled first.
    pub fn set_spiral(&mut self, index: usize, spiral_in: f64, spiral_out: f64) -> Result<(), String> {
        self.cancel_drag();
        for (what, v) in [("entry", spiral_in), ("exit", spiral_out)] {
            if !v.is_finite() || v < 0.0 {
                return Err(format!("Spiral {what} length '{v}' is not a length"));
            }
        }
        pi_at(&self.pis, index)?;
        let mut pis = self.pis.clone();
        pis[index].spiral_in = spiral_in;
        pis[index].spiral_out = spiral_out;
        self.apply(pis)
    }

    /// Add a PI (no curve) on `leg` (0-based: the leg from PI `leg` to PI
    /// `leg + 1`) at `at`, which must lie on the leg within [`TOLERANCE`];
    /// it is snapped to the leg. Returns the new PI's index. An edit that
    /// can't rebuild changes nothing. An open grip preview is cancelled
    /// first, so `at` and the leg are read from the restored PIs.
    pub fn add_pi(&mut self, leg: usize, at: Point) -> Result<usize, String> {
        self.cancel_drag();
        if !at.n.is_finite() || !at.e.is_finite() {
            return Err("The point is not a position".into());
        }
        if self.pis.len() < 2 || leg + 1 >= self.pis.len() {
            return Err(format!("Leg {} is not in the table (it has {})", leg + 1, self.pis.len().saturating_sub(1)));
        }
        let (a, b) = (self.pis[leg].point, self.pis[leg + 1].point);
        let (off, t) = foot_on_leg(at, a, b);
        if off > TOLERANCE {
            return Err(format!("The point is {off:.3} m off leg {}; a PI goes on the leg", leg + 1));
        }
        let on_leg = Point::new(a.n + t * (b.n - a.n), a.e + t * (b.e - a.e));
        if on_leg.distance(a) <= TOLERANCE || on_leg.distance(b) <= TOLERANCE || t <= 0.0 || t >= 1.0 {
            return Err("There is already a PI at that point".into());
        }
        let mut pis = self.pis.clone();
        pis.insert(leg + 1, Pi::new(on_leg, None));
        self.apply(pis)?;
        Ok(leg + 1)
    }

    /// Lengthen the alignment by a PI (no curve) at `at`, before the first
    /// PI (`at_start`) or after the last one: the old end becomes an
    /// interior PI with no curve. `at` must lie past that end, on the far
    /// side of the end PI from its leg ([`past_end`]). Returns the new
    /// PI's index. An edit that can't rebuild changes nothing. An open grip
    /// preview is cancelled first.
    pub fn extend(&mut self, at_start: bool, at: Point) -> Result<usize, String> {
        self.cancel_drag();
        if !at.n.is_finite() || !at.e.is_finite() {
            return Err("The point is not a position".into());
        }
        let n = self.pis.len();
        let past = n >= 2 && if at_start { beyond(at, self.pis[1].point, self.pis[0].point) } else { beyond(at, self.pis[n - 2].point, self.pis[n - 1].point) };
        if !past {
            return Err(format!("The point is not past the alignment's {}", if at_start { "start" } else { "end" }));
        }
        let mut pis = self.pis.clone();
        let index = if at_start { 0 } else { pis.len() };
        pis.insert(index, Pi::new(at, None));
        self.apply(pis)?;
        Ok(index)
    }

    /// Delete the interior PI `index` (0-based). The first and last PIs are
    /// the alignment's ends and can't be deleted. An edit that can't
    /// rebuild changes nothing. An open grip preview is cancelled first.
    pub fn delete_pi(&mut self, index: usize) -> Result<(), String> {
        self.cancel_drag();
        interior(&self.pis, index)?;
        let mut pis = self.pis.clone();
        pis.remove(index);
        self.apply(pis)
    }

    /// Put a curve of `radius` at the interior PI `index`. An edit that
    /// can't rebuild changes nothing. An open grip preview is cancelled
    /// first.
    pub fn add_curve(&mut self, index: usize, radius: f64) -> Result<(), String> {
        self.cancel_drag();
        if !radius.is_finite() || radius <= 0.0 {
            return Err(format!("Radius {radius} must be above 0"));
        }
        interior(&self.pis, index)?;
        let mut pis = self.pis.clone();
        pis[index].radius = Some(radius);
        self.apply(pis)
    }

    /// Remove the curve at the interior PI `index`, and its spirals with
    /// it, making it an angle point. An open grip preview is cancelled
    /// first.
    pub fn remove_curve(&mut self, index: usize) -> Result<(), String> {
        self.cancel_drag();
        let pi = interior(&self.pis, index)?;
        if pi.radius.is_none() {
            return Err(format!("PI {} has no curve to remove", index + 1));
        }
        let mut pis = self.pis.clone();
        pis[index].radius = None;
        pis[index].spiral_in = 0.0;
        pis[index].spiral_out = 0.0;
        self.apply(pis)
    }

    /// Undo the last accepted edit; true when there was one. An open grip
    /// preview counts as the last edit: it is cancelled and true is
    /// returned, leaving the undo stack untouched.
    pub fn undo(&mut self) -> bool {
        if self.cancel_drag() {
            return true;
        }
        let Some(previous) = self.undo.pop() else { return false };
        let current = State { pis: std::mem::replace(&mut self.pis, previous.pis), current: std::mem::replace(&mut self.current, previous.current) };
        self.redo.push(current);
        true
    }

    /// Redo the last undone edit; true when there was one. An open grip
    /// preview can't be redone, so it is cancelled and false is returned.
    pub fn redo(&mut self) -> bool {
        if self.cancel_drag() {
            return false;
        }
        let Some(next) = self.redo.pop() else { return false };
        let current = State { pis: std::mem::replace(&mut self.pis, next.pis), current: std::mem::replace(&mut self.current, next.current) };
        self.undo.push(current);
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The grips on the current alignment, in drawing order: the start,
    /// then each interior PI's PI, radius (when it has a curve) and spiral
    /// grips (when the spiral exists), then the end. A local session
    /// ([`RebuildMode::AroundEdited`]) keeps the alignment's ends where they
    /// are, so it has no end grips: they could never move.
    pub fn grips(&self) -> Vec<GripInfo> {
        let mut out = Vec::new();
        let Some(first) = self.pis.first() else { return out };
        let Some(last) = self.pis.last() else { return out };
        let ends = self.mode == RebuildMode::Full;
        if ends {
            out.push(GripInfo { grip: Grip::Start, point: first.point });
        }
        for index in 1..self.pis.len().saturating_sub(1) {
            out.push(GripInfo { grip: Grip::Pi { index }, point: self.pis[index].point });
            if build::curve_at(&self.pis, index).is_some() {
                if let Ok(point) = grip_point_in(&self.pis, &self.current, Grip::Radius { index }) {
                    out.push(GripInfo { grip: Grip::Radius { index }, point });
                }
                for (grip, length) in [(Grip::SpiralIn { index }, self.pis[index].spiral_in), (Grip::SpiralOut { index }, self.pis[index].spiral_out)] {
                    if length > 0.0 {
                        if let Ok(point) = grip_point_in(&self.pis, &self.current, grip) {
                            out.push(GripInfo { grip, point });
                        }
                    }
                }
            }
        }
        if ends {
            out.push(GripInfo { grip: Grip::End, point: last.point });
        }
        out
    }

    /// Where `grip` sits on the current alignment. Refused when the grip
    /// isn't there (an end PI under a `Pi` grip, a PI without a curve, a
    /// spiral that doesn't exist).
    pub fn grip_point(&self, grip: Grip) -> Result<Point, String> {
        grip_point_in(&self.pis, &self.current, grip)
    }

    /// The grip being dragged, if a preview is open.
    pub fn dragging(&self) -> Option<Grip> {
        self.drag.as_ref().map(|d| d.grip)
    }

    /// Drag `grip` to `to`, previewing the edit: the session's geometry
    /// follows, but the undo stack is not touched until
    /// [`Self::commit_drag`]. Returns the live values for the readout.
    /// A drag that can't rebuild changes nothing and is refused with the
    /// message; the preview stays where it was.
    ///
    /// Dragging another grip commits the open preview first. Every preview
    /// is computed from the state the drag started in, so a drag follows
    /// the pointer rather than accumulating its own steps.
    pub fn drag(&mut self, grip: Grip, to: Point) -> Result<GripValues, String> {
        if !to.n.is_finite() || !to.e.is_finite() {
            return Err("The drag point is not a position".into());
        }
        if self.drag.as_ref().is_some_and(|d| d.grip != grip) {
            self.commit_drag();
        }
        let continuing = self.drag.is_some();
        let before = match &self.drag {
            Some(d) => d.before.clone(),
            None => State { pis: self.pis.clone(), current: self.current.clone() },
        };
        let (mut values, pis) = grip_drag(&before.pis, &before.current, grip, to)?;
        let current = rebuild(&self.saved_data, &pis, self.mode, self.move_rule)?;
        if matches!(grip, Grip::Start | Grip::End) {
            values.length = Some(end_tangent_length(&current, matches!(grip, Grip::End)));
        }
        self.pis = pis;
        self.current = current;
        if !continuing {
            self.drag = Some(Drag { grip, before });
        }
        Ok(values)
    }

    /// Commit the open grip drag as one undo step; true when it changed
    /// something. Does nothing (and returns false) with no drag open or a
    /// drag that ended where it started.
    pub fn commit_drag(&mut self) -> bool {
        let Some(drag) = self.drag.take() else { return false };
        if drag.before.pis == self.pis {
            return false;
        }
        self.undo.push(drag.before);
        self.redo.clear();
        true
    }

    /// Abandon the open grip drag, restoring the state it started from;
    /// true when there was one. The undo stack is not touched.
    pub fn cancel_drag(&mut self) -> bool {
        let Some(drag) = self.drag.take() else { return false };
        self.pis = drag.before.pis;
        self.current = drag.before.current;
        true
    }

    /// The saved alignment's elements the edit changes or leaves out, and
    /// the rebuilt elements it adds. Empty when the edit changes nothing
    /// over [`TOLERANCE`]. This is the Save review list.
    pub fn changed_elements(&self) -> Vec<ElementChange> {
        compare_chains(&self.saved.elements, &self.current.elements)
    }

    /// Rebuild from `pis`, then keep the accepted state and push the old one
    /// for undo. A refused rebuild changes nothing (not even the undo/redo
    /// stacks) and returns the message.
    fn apply(&mut self, pis: Vec<Pi>) -> Result<(), String> {
        let current = rebuild(&self.saved_data, &pis, self.mode, self.move_rule)?;
        let previous = State { pis: std::mem::replace(&mut self.pis, pis), current: std::mem::replace(&mut self.current, current) };
        self.undo.push(previous);
        self.redo.clear();
        Ok(())
    }
}

/// PI `index`, checking the table has it.
fn pi_at<'a>(pis: &'a [Pi], index: usize) -> Result<&'a Pi, String> {
    let len = pis.len();
    pis.get(index).ok_or_else(|| format!("PI {} is not in the table (it has {len})", index + 1))
}

/// PI `index`, checking it is an interior PI: the first and last are the
/// alignment's ends.
fn interior<'a>(pis: &'a [Pi], index: usize) -> Result<&'a Pi, String> {
    let pi = pi_at(pis, index)?;
    if index == 0 || index + 1 >= pis.len() {
        return Err(format!("PI {} is an alignment end, not an interior PI", index + 1));
    }
    Ok(pi)
}

/// Where `grip` sits on the alignment `current`, rebuilt from `pis`.
fn grip_point_in(pis: &[Pi], current: &Alignment, grip: Grip) -> Result<Point, String> {
    match grip {
        Grip::Start => pis.first().map(|p| p.point).ok_or_else(|| "The alignment has no PIs".into()),
        Grip::End => pis.last().map(|p| p.point).ok_or_else(|| "The alignment has no PIs".into()),
        Grip::Pi { index } => Ok(interior(pis, index)?.point),
        Grip::Radius { index } => {
            interior(pis, index)?;
            let k = curve_element(pis, current, index)?;
            let Element::Curve(c) = &current.elements[k] else {
                return Err(format!("PI {} has no curve in the rebuilt alignment", index + 1));
            };
            c.point_at(c.length / 2.0).map_err(|e| e.to_string())
        }
        Grip::SpiralIn { index } | Grip::SpiralOut { index } => {
            interior(pis, index)?;
            let entry = matches!(grip, Grip::SpiralIn { .. });
            let length = if entry { pis[index].spiral_in } else { pis[index].spiral_out };
            let what = if entry { "entry" } else { "exit" };
            if length <= 0.0 {
                return Err(format!("PI {} has no {what} spiral", index + 1));
            }
            let (t1, t2) = build::curve_at(pis, index).ok_or_else(|| format!("PI {} has no curve", index + 1))?;
            let pi = pis[index].point;
            let neighbour = if entry { pis[index - 1].point } else { pis[index + 1].point };
            Ok(pi.polar(pi.angle_to(neighbour), if entry { t1 } else { t2 }))
        }
    }
}

/// The rebuilt `Curve` element at PI `index`. The rebuild emits one curve
/// per interior PI with a curve, in PI order, so the nth curve belongs to
/// the nth such PI.
fn curve_element(pis: &[Pi], current: &Alignment, index: usize) -> Result<usize, String> {
    if index == 0 || index + 1 >= pis.len() || build::curve_at(pis, index).is_none() {
        return Err(format!("PI {} has no curve", index + 1));
    }
    let nth = (1..index).filter(|&j| build::curve_at(pis, j).is_some()).count();
    current
        .elements
        .iter()
        .enumerate()
        .filter(|(_, e)| matches!(e, Element::Curve(_)))
        .nth(nth)
        .map(|(k, _)| k)
        .ok_or_else(|| format!("PI {} has no curve in the rebuilt alignment", index + 1))
}

/// The PI table and rebuilt alignment after dragging `grip` to `to`: what
/// the PI table becomes, and the live values for the readout. The end
/// grips' length is filled in after the rebuild.
///
/// The radius grip scales the radius with the grip's distance from the PI,
/// which is exact for a curve without spirals (the mid-point distance is
/// proportional to the radius). With spirals the curve mid-point follows a
/// slightly different curve, so the grip stays near the pointer rather than
/// exactly under it; the radius readout and the edit are exact. A target
/// across the PI is refused: the rebuilt mid-point is always on the grip's
/// side of the PI, so the curve would not pass through the point.
fn grip_drag(pis: &[Pi], current: &Alignment, grip: Grip, to: Point) -> Result<(GripValues, Vec<Pi>), String> {
    let mut out = pis.to_vec();
    let values = match grip {
        Grip::Pi { index } => {
            interior(pis, index)?;
            if pis.iter().enumerate().any(|(j, p)| j != index && p.point.distance(to) <= TOLERANCE) {
                return Err("There is already a PI there".into());
            }
            out[index].point = to;
            GripValues::default()
        }
        Grip::Radius { index } => {
            interior(pis, index)?;
            let point = grip_point_in(pis, current, grip)?;
            let centre = pis[index].point;
            let distance = point.distance(centre);
            let target = to.distance(centre);
            if distance <= TOLERANCE {
                return Err(format!("The curve at PI {} is too small to grip", index + 1));
            }
            if target <= TOLERANCE {
                return Err(format!("The radius at PI {} cannot go to zero", index + 1));
            }
            // A target across the PI is as far away as one on the curve's
            // side, but the rebuilt curve's mid-point stays on the grip's
            // side of the PI: the arc would not pass through the point.
            let side = (point.n - centre.n) * (to.n - centre.n) + (point.e - centre.e) * (to.e - centre.e);
            if side <= 0.0 {
                return Err(format!("The radius grip must stay on the curve's side of PI {}", index + 1));
            }
            let radius = pis[index].radius.ok_or_else(|| format!("PI {} has no curve", index + 1))?;
            let new = radius * target / distance;
            if !new.is_finite() || new <= 0.0 {
                return Err(format!("Radius {new} is not a length"));
            }
            // A pointer within the engine's "unchanged" tolerance keeps the
            // radius exactly, so a wobble on the grip writes nothing.
            if (target - distance).abs() <= TOLERANCE {
                return Ok((GripValues { radius: Some(radius), ..GripValues::default() }, out));
            }
            out[index].radius = Some(new);
            GripValues { radius: Some(new), ..GripValues::default() }
        }
        Grip::SpiralIn { index } | Grip::SpiralOut { index } => {
            interior(pis, index)?;
            let entry = matches!(grip, Grip::SpiralIn { .. });
            build::curve_at(pis, index).ok_or_else(|| format!("PI {} has no curve", index + 1))?;
            let (what, length) = if entry { ("entry", pis[index].spiral_in) } else { ("exit", pis[index].spiral_out) };
            if length <= 0.0 {
                return Err(format!("PI {} has no {what} spiral", index + 1));
            }
            let pi = pis[index].point;
            let neighbour = if entry { pis[index - 1].point } else { pis[index + 1].point };
            let direction = pi.angle_to(neighbour);
            let target = along(pi, to, direction);
            if target <= 0.0 || target > pi.distance(neighbour) {
                let (a, b) = if entry { (index, index + 1) } else { (index + 1, index + 2) };
                return Err(format!("The point is not on the leg between PI {a} and PI {b}"));
            }
            // A pointer within the engine's "unchanged" tolerance keeps the
            // spiral exactly, so a wobble across the leg writes nothing.
            let here = along(pi, grip_point_in(pis, current, grip)?, direction);
            if (target - here).abs() <= TOLERANCE {
                return Ok((GripValues { length: Some(length), ..GripValues::default() }, out));
            }
            let length = spiral_length_for_tangent(pis, index, entry, target)?;
            if entry { out[index].spiral_in = length } else { out[index].spiral_out = length };
            GripValues { length: Some(length), ..GripValues::default() }
        }
        // The ends move freely (Civil 3D's end grip, user 2026-11-13): the
        // end leg turns and changes length; the neighbouring curve is
        // checked by the rebuild like any PI move.
        Grip::Start | Grip::End => {
            if pis.len() < 2 {
                return Err("The alignment has no legs".into());
            }
            let n = pis.len();
            let (end, neighbour, other) = if matches!(grip, Grip::Start) { (0, 1, "PI 2".to_owned()) } else { (n - 1, n - 2, format!("PI {}", n - 1)) };
            if to.distance(pis[end].point) <= TOLERANCE {
                return Ok((GripValues::default(), out));
            }
            if to.distance(pis[neighbour].point) <= TOLERANCE {
                return Err(format!("The {} cannot sit on {other}", if end == 0 { "start" } else { "end" }));
            }
            out[end].point = to;
            GripValues::default()
        }
    };
    Ok((values, out))
}

/// The spiral length (entry or exit) whose tangent point is `target` metres
/// from PI `index` toward its neighbour, with the PI's other values
/// unchanged. Tangents grow with the spiral length, so bisect; refused when
/// the shortest or longest spiral's tangent doesn't reach `target`.
fn spiral_length_for_tangent(pis: &[Pi], index: usize, entry: bool, target: f64) -> Result<f64, String> {
    let pi = &pis[index];
    let radius = pi.radius.filter(|r| r.is_finite() && *r > 0.0).ok_or_else(|| format!("PI {} has no curve", index + 1))?;
    let other = if entry { pi.spiral_out } else { pi.spiral_in }.max(0.0);
    let deflection = wrap_angle(pi.point.angle_to(pis[index + 1].point) - pis[index - 1].point.angle_to(pi.point)).abs();
    // The two spirals together turn no more than the PI deflects. The
    // turning angle is L / (2R), so this side can be at most 2R·Δ − other.
    // Stay just inside the limit, where the tangent is defined.
    let limit = (2.0 * radius * deflection - other).max(0.0) * (1.0 - 1e-12);
    let tangent = |length: f64| -> Option<f64> {
        let mut q = pis.to_vec();
        if entry { q[index].spiral_in = length } else { q[index].spiral_out = length };
        build::curve_at(&q, index).map(|(t1, t2)| if entry { t1 } else { t2 })
    };
    let what = if entry { "entry" } else { "exit" };
    let shortest = tangent(0.0).ok_or_else(|| format!("The spirals at PI {} don't fit its turn", index + 1))?;
    if target < shortest {
        return Err(format!("The {what} spiral at PI {} cannot be shorter: its shortest tangent is {shortest:.3} m", index + 1));
    }
    let longest = tangent(limit).ok_or_else(|| format!("The spirals at PI {} don't fit its turn", index + 1))?;
    if target > longest {
        return Err(format!("The {what} spiral at PI {} cannot reach that point: its longest tangent is {longest:.3} m", index + 1));
    }
    let (mut low, mut high) = (0.0, limit);
    for _ in 0..80 {
        let mid = 0.5 * (low + high);
        if tangent(mid).is_some_and(|t| t < target) {
            low = mid;
        } else {
            high = mid;
        }
    }
    Ok(0.5 * (low + high))
}

/// The length of the alignment's first (`end` false) or last (`end` true)
/// straight element: the start or end tangent. Zero when the alignment
/// leaves its end point on a curve or spiral.
fn end_tangent_length(a: &Alignment, end: bool) -> f64 {
    let element = if end { a.elements.last() } else { a.elements.first() };
    match element {
        Some(Element::Line(l)) => l.length,
        _ => 0.0,
    }
}

/// Perpendicular distance from `p` to the line through `a` and `b`, and how
/// far along the line its foot lies: 0 at `a`, 1 at `b` (not clamped).
/// Whether `p` lies past the end PI `end` of the leg that comes to it from
/// `from`: beyond the end and more than [`TOLERANCE`] from it.
fn beyond(p: Point, from: Point, end: Point) -> bool {
    let ahead = (p.n - end.n) * (end.n - from.n) + (p.e - end.e) * (end.e - from.e);
    ahead > 0.0 && p.distance(end) > TOLERANCE
}

/// Which end of the PI polygon `p` lies past, for the Add PI tool's click
/// away from every leg: `Some(true)` before the first PI, `Some(false)`
/// after the last one, `None` beside the alignment. A point past both ends
/// (the alignment turns back on itself) goes to the nearer one.
pub fn past_end(pis: &[Pi], p: Point) -> Option<bool> {
    if pis.len() < 2 || !p.n.is_finite() || !p.e.is_finite() {
        return None;
    }
    let (first, last) = (pis[0].point, pis[pis.len() - 1].point);
    match (beyond(p, pis[1].point, first), beyond(p, pis[pis.len() - 2].point, last)) {
        (true, true) => Some(p.distance(first) <= p.distance(last)),
        (true, false) => Some(true),
        (false, true) => Some(false),
        (false, false) => None,
    }
}

fn foot_on_leg(p: Point, a: Point, b: Point) -> (f64, f64) {
    let (dn, de) = (b.n - a.n, b.e - a.e);
    let len2 = dn * dn + de * de;
    if len2 <= 0.0 {
        return (p.distance(a), 0.0);
    }
    let t = ((p.n - a.n) * dn + (p.e - a.e) * de) / len2;
    let foot = Point::new(a.n + t * dn, a.e + t * de);
    (p.distance(foot), t)
}

/// How far `to` lies from `from` along `direction` (a frame angle).
fn along(from: Point, to: Point, direction: f64) -> f64 {
    (to.n - from.n) * direction.cos() + (to.e - from.e) * direction.sin()
}

/// Normalise an angle to [-π, π], as the build does.
fn wrap_angle(mut a: f64) -> f64 {
    use std::f64::consts::{PI, TAU};
    while a > PI {
        a -= TAU;
    }
    while a < -PI {
        a += TAU;
    }
    a
}

/// The editor's one rebuild: the stored `data` with its geometry built from
/// `pis`, whole (the default) or only around the PIs that changed, with
/// `rule` deciding how a moved PI's curve follows its new legs.
fn rebuild(data: &AlignmentData, pis: &[Pi], mode: RebuildMode, rule: MoveRule) -> Result<Alignment, String> {
    match mode {
        RebuildMode::Full => rebuilt_from_pis(data, pis).map(|(_, a)| a),
        RebuildMode::AroundEdited => {
            let edit = build::rebuild_around_edited_with(data, pis, rule).map_err(|e| e.to_string())?;
            Alignment::new(&local_data(data, edit.geometry)).map_err(|e| e.to_string())
        }
    }
}

/// `saved` with its geometry replaced by `geometry`, as a save writes it
/// (the same header rules as `rebuilt_from_pis`).
fn local_data(saved: &AlignmentData, geometry: Vec<ElementData>) -> AlignmentData {
    // A file that carries `Start` keeps it on the edited chain's first point.
    let start = saved.start.and_then(|_| geometry.first().map(ElementData::start));
    AlignmentData { length: None, start, coord_geom: geometry, offset_of: None, kind: Some(saved.kind()), ..saved.clone() }
}

/// Match `original` and `rebuilt` element chains by geometry and list what
/// differs by more than [`TOLERANCE`]: every matched pair whose kind, length,
/// radius or geometry changed, every original element with no rebuild
/// counterpart, and every rebuilt element with no original counterpart.
pub fn compare_chains(original: &[Element], rebuilt: &[Element]) -> Vec<ElementChange> {
    let m = match_chains(original, rebuilt);
    let mut changes = Vec::new();
    for (i, j, offset) in m.pairs {
        let x = &original[i];
        let y = &rebuilt[j];
        let length_change = y.length() - x.length();
        let (original_radius, rebuilt_radius) = (radius(x), radius(y));
        let radius_changed = matches!((original_radius, rebuilt_radius), (Some(a), Some(b)) if (a - b).abs() > TOLERANCE);
        if x.type_name() != y.type_name() || length_change.abs() > TOLERANCE || radius_changed || offset > TOLERANCE {
            changes.push(ElementChange::Changed(ElementDifference {
                original: i,
                rebuilt: j,
                offset,
                length_change,
                original_kind: x.type_name(),
                rebuilt_kind: y.type_name(),
                original_radius,
                rebuilt_radius,
            }));
        }
    }
    for i in m.lost {
        changes.push(ElementChange::Lost { original: i, kind: original[i].type_name() });
    }
    for j in m.new {
        let e = &rebuilt[j];
        changes.push(ElementChange::Added { rebuilt: j, kind: e.type_name(), length: e.length() });
    }
    changes
}

/// A curve's radius; lines and spirals have none.
fn radius(e: &Element) -> Option<f64> {
    match e {
        Element::Curve(c) => Some(c.radius),
        Element::Line(_) | Element::Spiral(_) => None,
    }
}

/// Order-preserving element matching between an original and a rebuilt
/// chain (an edit distance: pair, skip an original, or skip a rebuilt
/// element). A rebuilt chain may insert or drop elements, so the index alone
/// says nothing; matching costs the largest offset between the two
/// geometries, and skipping either side costs `SKIP`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChainMatch {
    /// Matched elements: (original, rebuilt, largest offset in metres).
    pub pairs: Vec<(usize, usize, f64)>,
    /// Original indexes left unmatched.
    pub lost: Vec<usize>,
    /// Rebuilt indexes left unmatched.
    pub new: Vec<usize>,
}

pub fn match_chains(orig: &[Element], rebuilt: &[Element]) -> ChainMatch {
    const SKIP: f64 = 50.0;
    let (n, m) = (orig.len(), rebuilt.len());
    let mut cost = vec![vec![0.0; m + 1]; n + 1];
    for i in (0..n).rev() {
        cost[i][m] = cost[i + 1][m] + SKIP;
    }
    for j in (0..m).rev() {
        cost[n][j] = cost[n][j + 1] + SKIP;
    }
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let pair = cost[i + 1][j + 1] + max_offset(&orig[i], &rebuilt[j]).min(SKIP);
            cost[i][j] = pair.min(cost[i + 1][j] + SKIP).min(cost[i][j + 1] + SKIP);
        }
    }
    let (mut i, mut j) = (0, 0);
    let (mut pairs, mut lost, mut new) = (Vec::new(), Vec::new(), Vec::new());
    while i < n || j < m {
        if i < n && j < m {
            let off = max_offset(&orig[i], &rebuilt[j]);
            if (cost[i][j] - (cost[i + 1][j + 1] + off.min(SKIP))).abs() < 1e-9 {
                pairs.push((i, j, off));
                i += 1;
                j += 1;
                continue;
            }
        }
        if i < n && (j == m || (cost[i][j] - (cost[i + 1][j] + SKIP)).abs() < 1e-9) {
            lost.push(i);
            i += 1;
        } else {
            new.push(j);
            j += 1;
        }
    }
    ChainMatch { pairs, lost, new }
}

/// `n` points along an element, from its start to its end at even fractions
/// of its length.
fn element_samples(e: &Element, n: usize) -> Vec<Point> {
    (0..=n).filter_map(|k| e.point_at(e.length() * k as f64 / n as f64).ok()).collect()
}

/// Largest distance between two elements' sampled geometry, both ways: how
/// far one has to move to lie on the other, in metres.
///
/// Both elements are sampled at the same fractions of their lengths. The
/// sample count must not depend on an element's own length to the last bit:
/// two elements that are the same geometry, but whose rounded lengths fall
/// either side of a sample boundary (a line 200.0 m ± 1e-13), would
/// otherwise be sampled at different points along the same line and read as
/// half a sample apart (0.25 m), far over the 1 mm tolerance.
pub fn max_offset(x: &Element, y: &Element) -> f64 {
    let n = ((x.length().max(y.length()) / 0.5).ceil() as usize).clamp(64, 2000);
    let (xs, ys) = (element_samples(x, n), element_samples(y, n));
    let one_way = |from: &[Point], to: &[Point]| {
        from.iter().map(|p| to.iter().map(|q| p.distance(*q)).fold(f64::INFINITY, f64::min)).fold(0.0, f64::max)
    };
    one_way(&xs, &ys).max(one_way(&ys, &xs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alignment::ElementData;

    fn pi(n: f64, e: f64, radius: Option<f64>) -> Pi {
        Pi::new(Point::new(n, e), radius)
    }

    /// Stored alignment built from `pis`, as `from_pis` lays it out.
    fn data(pis: &[Pi]) -> AlignmentData {
        AlignmentData { name: Some("Test".into()), coord_geom: build::from_pis(pis).expect("test PIs build"), ..Default::default() }
    }

    /// Three PIs, a 90° curve with 10 m entry and exit spirals.
    fn exact_pis() -> [Pi; 3] {
        [
            pi(0.0, 0.0, None),
            Pi { point: Point::new(0.0, 100.0), radius: Some(50.0), spiral_in: 10.0, spiral_out: 10.0, ..Default::default() },
            pi(100.0, 100.0, None),
        ]
    }

    /// Three PIs and two straight legs (north, then east).
    fn line_pis() -> [Pi; 3] {
        [pi(0.0, 0.0, None), pi(0.0, 100.0, None), pi(100.0, 100.0, None)]
    }

    /// [`line_pis`] with a 90° curve of radius 50 at the middle PI and no spirals.
    fn curve_pis() -> [Pi; 3] {
        [pi(0.0, 0.0, None), pi(0.0, 100.0, Some(50.0)), pi(100.0, 100.0, None)]
    }

    /// [`data`]'s first line pulled 0.5 m sideways from the curve it meets:
    /// the geometry converts to PIs but does not rebuild to the same shape.
    fn kinked_data() -> AlignmentData {
        let mut d = data(&exact_pis());
        let ElementData::Line(l) = &mut d.coord_geom[0] else { panic!("test data starts with a line") };
        l.end = Point::new(l.end.n + 0.5, l.end.e);
        d
    }

    #[test]
    fn a_tangent_alignment_round_trips_exactly() {
        assert_eq!(round_trip(&data(&exact_pis())), RoundTrip::Exact);
        // No curves at all: three PIs, two lines.
        let lines = [pi(0.0, 0.0, None), pi(100.0, 0.0, None), pi(100.0, 100.0, None)];
        assert_eq!(round_trip(&data(&lines)), RoundTrip::Exact);
    }

    #[test]
    fn a_kinked_chain_reports_what_moved() {
        let d = kinked_data();
        let RoundTrip::Changes(changes) = round_trip(&d) else { panic!("a kinked chain must not round-trip: {:?}", round_trip(&d)) };
        assert!(!changes.is_empty());
        // The moved line is an original element, and every reported line
        // names an element of the saved alignment.
        assert!(changes.iter().any(|c| c.original_index() == Some(0)), "{changes:?}");
        assert!(changes.iter().any(|c| c.to_string().starts_with("element 0 (Line)")));
        // A change line says how far it moved.
        let line = changes.iter().find(|c| c.original_index() == Some(0)).unwrap().to_string();
        assert!(line.contains("offset"), "{line}");
    }

    /// Two lines that are the same geometry up to one rounding step in their
    /// stored length: 200 m long, collinear, ends 2e-13 m apart. Their lengths
    /// sit either side of a 0.5 m sample boundary, so they used to be sampled
    /// at 401 and 402 points and read as 0.2494 m apart (half a sample, not
    /// the geometry). Both are sampled at the same fractions now.
    #[test]
    fn max_offset_ignores_the_sample_boundary() {
        let straight = |start: Point, end: Point| {
            Element::Line(crate::alignment::Line {
                name: None,
                desc: None,
                sta_start: 0.0,
                start,
                end,
                length: start.distance(end),
                direction: start.angle_to(end),
            })
        };
        let x = straight(Point::new(0.0, 0.0), Point::new(199.9999999999999, 0.0));
        let y = straight(Point::new(0.0, 0.0), Point::new(200.0000000000001, 0.0));
        assert!(max_offset(&x, &y) < 1e-9, "{}", max_offset(&x, &y));
        // A real 1 mm sideways offset is still measured.
        let shifted = straight(Point::new(0.0, 0.001), Point::new(200.0, 0.001));
        assert!((max_offset(&x, &shifted) - 0.001).abs() < 1e-9, "{}", max_offset(&x, &shifted));
    }

    #[test]
    fn a_curve_with_no_single_pi_refuses() {
        // A half circle (bulge 1) has no PI.
        let d = AlignmentData {
            coord_geom: build::from_segments(&[build::Segment { start: Point::new(0.0, 0.0), end: Point::new(0.0, 100.0), bulge: 1.0 }])
                .expect("the half circle builds"),
            ..Default::default()
        };
        let RoundTrip::Refuses(message) = round_trip(&d) else { panic!("a half circle must refuse: {:?}", round_trip(&d)) };
        assert!(message.contains("180°"), "{message}");
    }

    /// A 90° corner at R 100 with 300 m legs and an entry and/or exit
    /// spiral.
    fn spiral_pis(spiral_in: f64, spiral_out: f64) -> [Pi; 3] {
        [
            pi(0.0, 0.0, None),
            Pi { point: Point::new(0.0, 300.0), radius: Some(100.0), spiral_in, spiral_out, ..Default::default() },
            pi(300.0, 300.0, None),
        ]
    }

    #[test]
    fn spiral_round_trips_keep_radius_and_lengths() {
        // The file has no spirals, so these are built from PIs: entry only,
        // exit only, and both (equal and unequal). The editor's round trip
        // must rebuild the same geometry and hand back the radius and spiral
        // lengths it was built with.
        let cases: [(&str, f64, f64, &[&str]); 4] = [
            ("entry only", 60.0, 0.0, &["Line", "Spiral", "Curve", "Line"]),
            ("exit only", 0.0, 60.0, &["Line", "Curve", "Spiral", "Line"]),
            ("both, equal", 60.0, 60.0, &["Line", "Spiral", "Curve", "Spiral", "Line"]),
            ("both, unequal", 60.0, 40.0, &["Line", "Spiral", "Curve", "Spiral", "Line"]),
        ];
        for (what, spiral_in, spiral_out, kinds) in cases {
            let pis = spiral_pis(spiral_in, spiral_out);
            let d = data(&pis);
            assert_eq!(round_trip(&d), RoundTrip::Exact, "{what}");
            let s = EditSession::open(&d).unwrap_or_else(|e| panic!("{what}: {e}"));
            let rebuilt: Vec<&str> = s.alignment().elements.iter().map(Element::type_name).collect();
            assert_eq!(rebuilt, kinds.to_vec(), "{what}");
            assert_eq!(s.pis().len(), pis.len(), "{what}");
            for (i, (back, want)) in s.pis().iter().zip(&pis).enumerate() {
                assert!(back.point.distance(want.point) < 1e-9, "{what}: PI {} point {:?}", i + 1, back.point);
                match (back.radius, want.radius) {
                    (Some(a), Some(b)) => assert!((a - b).abs() < 1e-9, "{what}: PI {} radius {a} vs {b}", i + 1),
                    (a, b) => assert_eq!(a.is_some(), b.is_some(), "{what}: PI {} has a curve?", i + 1),
                }
                assert!((back.spiral_in - want.spiral_in).abs() < 1e-9, "{what}: PI {} entry spiral {} vs {}", i + 1, back.spiral_in, want.spiral_in);
                assert!((back.spiral_out - want.spiral_out).abs() < 1e-9, "{what}: PI {} exit spiral {} vs {}", i + 1, back.spiral_out, want.spiral_out);
            }
        }
    }

    #[test]
    fn a_spiral_only_curve_round_trips() {
        // The spirals turn the whole 90° deflection (each L/(2R) = 45°, so
        // L = R·π/2) and meet with no circular arc. The build makes a
        // zero-length Curve between them, as Road does; the round trip keeps
        // the radius and lengths.
        let l = 100.0 * std::f64::consts::FRAC_PI_2;
        let pis = spiral_pis(l, l);
        let d = data(&pis);
        let s = EditSession::open(&d).unwrap_or_else(|e| panic!("the spiral-only curve opens: {e}"));
        assert_eq!(round_trip(&d), RoundTrip::Exact);
        let curve = s
            .alignment()
            .elements
            .iter()
            .find_map(|e| match e {
                Element::Curve(c) => Some(c),
                _ => None,
            })
            .expect("the alignment has its zero-arc curve");
        assert!(curve.length.abs() < 1e-9, "the circular arc is gone: {} m", curve.length);
        // L = 157.07963267948966 m on both sides, R 100.
        let pi = &s.pis()[1];
        assert!((pi.radius.expect("the curve") - 100.0).abs() < 1e-9);
        assert!((pi.spiral_in - 157.07963267948966).abs() < 1e-9, "{}", pi.spiral_in);
        assert!((pi.spiral_out - 157.07963267948966).abs() < 1e-9, "{}", pi.spiral_out);
        // A metre more on each side is a real overrun and is still refused.
        let mut over = pis;
        over[1].spiral_in += 1.0;
        over[1].spiral_out += 1.0;
        let err = build::from_pis(&over).expect_err("1 m too long does not fit the turn");
        assert!(err.to_string().contains("too long"), "{err}");
        // Unequal spirals can turn the whole deflection too: R 200, a 60°
        // turn split 20° + 40° (θ = L/(2R), so L = 139.62634 and 279.25268).
        let unequal = [
            Pi::new(Point::new(0.0, 0.0), None),
            Pi { point: Point::new(0.0, 400.0), radius: Some(200.0), spiral_in: 139.62634015954636, spiral_out: 279.2526803190927, ..Default::default() },
            Pi::new(Point::new(-346.41016151377545, 600.0), None),
        ];
        let d = data(&unequal);
        assert_eq!(round_trip(&d), RoundTrip::Exact, "unequal spiral-only");
        let s = EditSession::open(&d).expect("the unequal spiral-only curve opens");
        assert!((s.pis()[1].radius.expect("the curve") - 200.0).abs() < 1e-9);
        assert!((s.pis()[1].spiral_in - 139.62634015954636).abs() < 1e-9);
        assert!((s.pis()[1].spiral_out - 279.2526803190927).abs() < 1e-9);
    }

    #[test]
    fn neighbouring_spiral_curves_round_trip() {
        // Two curves meeting directly through their spirals, with no line
        // between them: compound with unequal spirals, and reverse. The PIs
        // are the ones `tests/build.rs`'s join cases use, hard-coded.
        let compound = [
            Pi::new(Point::new(684.5121591425927, 500.0), None),
            Pi { point: Point::new(1000.0, 500.0), radius: Some(250.0), spiral_in: 50.0, spiral_out: 0.0, ..Default::default() },
            Pi { point: Point::new(1153.086916413296, 628.4551751004637), radius: Some(400.0), spiral_in: 0.0, spiral_out: 70.0, ..Default::default() },
            Pi::new(Point::new(1269.8139179389284, 949.1599760327842), None),
        ];
        let reverse = [
            Pi::new(Point::new(704.5389512022483, 500.0), None),
            Pi { point: Point::new(1000.0, 500.0), radius: Some(300.0), spiral_in: 0.0, spiral_out: 60.0, ..Default::default() },
            Pi { point: Point::new(1181.072204336971, 626.788122436996), radius: Some(350.0), spiral_in: 40.0, spiral_out: 0.0, ..Default::default() },
            Pi::new(Point::new(1454.8918789222328, 675.0699189151896), None),
        ];
        let cases: [(&str, [Pi; 4], &[&str]); 2] = [
            ("compound, unequal spirals", compound, &["Line", "Spiral", "Curve", "Curve", "Spiral", "Line"]),
            ("reverse at the joint", reverse, &["Line", "Curve", "Spiral", "Spiral", "Curve", "Line"]),
        ];
        for (what, pis, kinds) in cases {
            let d = data(&pis);
            assert_eq!(round_trip(&d), RoundTrip::Exact, "{what}");
            let s = EditSession::open(&d).unwrap_or_else(|e| panic!("{what}: {e}"));
            let rebuilt: Vec<&str> = s.alignment().elements.iter().map(Element::type_name).collect();
            assert_eq!(rebuilt, kinds.to_vec(), "{what}: no line between the curves");
            for (i, (back, want)) in s.pis().iter().zip(&pis).enumerate() {
                assert!(back.point.distance(want.point) < 1e-9, "{what}: PI {} point {:?}", i + 1, back.point);
                if let (Some(a), Some(b)) = (back.radius, want.radius) {
                    assert!((a - b).abs() < 1e-9, "{what}: PI {} radius {a} vs {b}", i + 1);
                }
                assert!((back.spiral_in - want.spiral_in).abs() < 1e-9, "{what}: PI {} entry spiral {} vs {}", i + 1, back.spiral_in, want.spiral_in);
                assert!((back.spiral_out - want.spiral_out).abs() < 1e-9, "{what}: PI {} exit spiral {} vs {}", i + 1, back.spiral_out, want.spiral_out);
            }
        }
    }

    #[test]
    fn a_session_edits_pis_with_undo_and_redo() {
        let pis = exact_pis();
        let d = data(&pis);
        let mut s = EditSession::open(&d).expect("the exact chain opens");
        // `to_pis` recovers the PIs to within rounding; compare against the
        // table as opened from here on.
        let opened = s.pis().to_vec();
        assert!(s.changed_elements().is_empty(), "nothing changed yet");
        assert!(!s.can_undo() && !s.can_redo());

        // Move the curve's PI 5 m sideways: the shape changes, then undo
        // restores the saved alignment and redo puts the edit back.
        let moved = Point::new(5.0, 100.0);
        s.move_pi(1, moved).expect("the moved PI rebuilds");
        assert_eq!(s.pis()[1].point, moved);
        assert!(!s.changed_elements().is_empty());
        assert!(s.can_undo() && !s.can_redo());
        assert!(s.undo());
        assert_eq!(s.pis(), opened.as_slice());
        assert!(s.changed_elements().is_empty(), "undo restores the saved alignment");
        assert!(!s.undo());
        assert!(s.can_redo());
        assert!(s.redo());
        assert_eq!(s.pis()[1].point, moved);
        assert!(!s.redo());
        assert!(s.undo());

        // Radius: the curve becomes 60 m, and undo puts 50 back.
        s.set_radius(1, Some(60.0)).expect("the radius rebuilds");
        assert!(matches!(s.alignment().elements[2], Element::Curve(ref c) if (c.radius - 60.0).abs() < 1e-9));
        assert!(s.undo());
        assert!(matches!(s.alignment().elements[2], Element::Curve(ref c) if (c.radius - 50.0).abs() < 1e-9));

        // A radius of 0 removes the curve (an angle point).
        s.set_radius(1, Some(0.0)).expect("a zero radius rebuilds");
        assert_eq!(s.pis()[1].radius, None);
        assert!(s.undo());

        // Spirals: lengthen the entry spiral to 20 m, then undo.
        s.set_spiral(1, 20.0, 0.0).expect("the changed spirals rebuild");
        assert_eq!(s.pis()[1].spiral_in, 20.0);
        assert_eq!(s.pis()[1].spiral_out, 0.0);
        assert!(s.alignment().elements.iter().any(|e| matches!(e, Element::Spiral(sp) if (sp.length - 20.0).abs() < 1e-9)));
        assert!(s.undo());
        assert_eq!(s.pis()[1].spiral_in, 10.0);
        assert_eq!(s.pis()[1].spiral_out, 10.0);
        assert!(s.alignment().elements.iter().filter(|e| matches!(e, Element::Spiral(_))).count() == 2);
    }

    #[test]
    fn adding_a_spiral_adds_an_element() {
        let pis = [pi(0.0, 0.0, None), pi(0.0, 100.0, Some(50.0)), pi(100.0, 100.0, None)];
        let d = data(&pis);
        let mut s = EditSession::open(&d).unwrap();
        let before = s.alignment().elements.len();
        s.set_spiral(1, 10.0, 0.0).expect("the added spiral rebuilds");
        assert_eq!(s.alignment().elements.len(), before + 1);
        assert_eq!(s.alignment().elements.iter().filter(|e| matches!(e, Element::Spiral(_))).count(), 1);
    }

    #[test]
    fn a_refused_edit_changes_nothing() {
        let d = data(&exact_pis());
        let mut s = EditSession::open(&d).expect("the exact chain opens");
        let opened = s.pis().to_vec();
        // A 10 km radius has no room between the PIs: the rebuild refuses,
        // and the session, its undo history and its changed list stay put.
        let message = s.set_radius(1, Some(10_000.0)).expect_err("a huge radius must not fit");
        assert!(message.contains("too large"), "{message}");
        assert_eq!(s.pis(), opened.as_slice());
        assert!(s.changed_elements().is_empty());
        assert!(!s.can_undo() && !s.can_redo(), "a refused edit leaves no undo step");
        assert!(s.alignment().elements.iter().all(|e| matches!(e, Element::Curve(_) | Element::Line(_) | Element::Spiral(_))));
    }

    #[test]
    fn edits_are_checked() {
        let d = data(&exact_pis());
        let mut s = EditSession::open(&d).unwrap();
        let opened = s.pis().to_vec();
        assert!(s.move_pi(9, Point::new(0.0, 0.0)).unwrap_err().contains("PI 10"));
        assert!(s.set_radius(9, Some(10.0)).is_err());
        assert!(s.set_spiral(9, 0.0, 0.0).is_err());
        assert!(s.set_radius(1, Some(-1.0)).unwrap_err().contains("negative"));
        assert!(s.set_spiral(1, -1.0, 0.0).unwrap_err().contains("not a length"));
        assert!(s.set_spiral(1, 0.0, -1.0).unwrap_err().contains("not a length"));
        assert!(s.set_radius(1, Some(f64::NAN)).unwrap_err().contains("not a number"));
        assert_eq!(s.pis(), opened.as_slice());
    }

    #[test]
    fn the_changed_list_is_against_the_saved_alignment() {
        // The saved alignment does not round-trip, so opening it already
        // shows the rebuild's changes: that is the Save review list.
        let d = kinked_data();
        let s = EditSession::open(&d).expect("the kinked chain still opens for editing");
        assert!(!s.changed_elements().is_empty());
        assert_eq!(s.changed_elements(), match round_trip(&d) {
            RoundTrip::Changes(changes) => changes,
            other => panic!("expected changes: {other:?}"),
        });
    }

    #[test]
    fn side_tools_add_and_delete_pis() {
        let mut s = EditSession::open(&data(&line_pis())).expect("the line chain opens");
        let opened = s.pis().to_vec();
        assert_eq!(s.add_pi(0, Point::new(0.0, 50.0)).expect("a point on the leg adds a PI"), 1);
        assert_eq!(s.pis().len(), 4);
        assert_eq!(s.pis()[1].point, Point::new(0.0, 50.0));
        assert_eq!(s.pis()[1].radius, None);
        assert!(s.can_undo(), "a tool is an undo step");
        // A point within 1 mm of the leg is snapped onto it.
        assert_eq!(s.add_pi(0, Point::new(0.4e-3, 25.0)).expect("just off the leg"), 1);
        assert_eq!(s.pis()[1].point, Point::new(0.0, 25.0));
        // Off the leg, on an existing PI, or with no such leg: refused,
        // and nothing changes.
        let before = s.pis().to_vec();
        let err = s.add_pi(0, Point::new(0.002, 10.0)).expect_err("off the leg");
        assert!(err.contains("off leg 1"), "{err}");
        let err = s.add_pi(0, Point::new(0.0, 0.0)).expect_err("on PI 1");
        assert!(err.contains("already a PI"), "{err}");
        let err = s.add_pi(9, Point::new(0.0, 10.0)).expect_err("no such leg");
        assert!(err.contains("Leg 10"), "{err}");
        assert_eq!(s.pis(), before.as_slice(), "a refused tool changes nothing");
        // Deleting an interior PI joins its legs.
        s.delete_pi(2).expect("the interior PI deletes");
        assert_eq!(s.pis().len(), 4);
        assert_eq!(s.pis()[2].point, Point::new(0.0, 100.0));
        let err = s.delete_pi(0).expect_err("the start is not an interior PI");
        assert!(err.contains("alignment end"), "{err}");
        let err = s.delete_pi(9).expect_err("no such PI");
        assert!(err.contains("not in the table"), "{err}");
        // Undo walks the tools back one step at a time.
        assert!(s.undo());
        assert_eq!(s.pis().len(), 5);
        assert!(s.undo());
        assert_eq!(s.pis().len(), 4);
        assert!(s.undo());
        assert_eq!(s.pis(), opened.as_slice());
    }

    #[test]
    fn a_refused_pi_delete_changes_nothing() {
        // PI 2's 50 m curve fits while PI 3 is between it and the end, but
        // deleting PI 3 leaves PI 2 only 25 m from PI 4 for a 50 m tangent.
        let pis = [pi(0.0, 0.0, None), pi(0.0, 100.0, Some(50.0)), pi(100.0, 100.0, None), pi(25.0, 100.0, None)];
        let mut s = EditSession::open(&data(&pis)).expect("the four-PI chain opens");
        let opened = s.pis().to_vec();
        let err = s.delete_pi(2).expect_err("the curve no longer fits");
        assert!(err.contains("too large"), "{err}");
        assert_eq!(s.pis(), opened.as_slice());
        assert!(!s.can_undo() && !s.can_redo());
    }

    #[test]
    fn curve_tools_add_and_remove() {
        let mut s = EditSession::open(&data(&line_pis())).expect("the line chain opens");
        s.add_curve(1, 50.0).expect("the curve fits");
        assert!(s.alignment().elements.iter().any(|e| matches!(e, Element::Curve(_))));
        assert!(!s.changed_elements().is_empty());
        s.remove_curve(1).expect("the curve removes");
        assert!(s.alignment().elements.iter().all(|e| !matches!(e, Element::Curve(_))));
        assert!(s.undo(), "removing a curve is an undo step");
        assert!(s.alignment().elements.iter().any(|e| matches!(e, Element::Curve(_))));
        s.remove_curve(1).expect("remove the curve again");
        let err = s.remove_curve(1).expect_err("there is no curve to remove");
        assert!(err.contains("no curve"), "{err}");
        let err = s.add_curve(1, 0.0).expect_err("a zero radius is no curve");
        assert!(err.contains("above 0"), "{err}");
        let err = s.add_curve(0, 50.0).expect_err("an end PI has no curve");
        assert!(err.contains("alignment end"), "{err}");
        let err = s.add_curve(9, 50.0).expect_err("no such PI");
        assert!(err.contains("not in the table"), "{err}");
        // Removing a curve takes its spirals with it.
        let mut s = EditSession::open(&data(&exact_pis())).expect("the spiralled curve opens");
        assert_eq!((s.pis()[1].spiral_in, s.pis()[1].spiral_out), (10.0, 10.0));
        s.remove_curve(1).expect("the curve removes");
        assert_eq!(s.pis()[1].radius, None);
        assert_eq!((s.pis()[1].spiral_in, s.pis()[1].spiral_out), (0.0, 0.0));
    }

    #[test]
    fn grips_are_listed_where_they_sit() {
        let s = EditSession::open(&data(&exact_pis())).expect("the spiralled curve opens");
        let grips = s.grips();
        let kinds: Vec<Grip> = grips.iter().map(|g| g.grip).collect();
        assert_eq!(
            kinds,
            vec![Grip::Start, Grip::Pi { index: 1 }, Grip::Radius { index: 1 }, Grip::SpiralIn { index: 1 }, Grip::SpiralOut { index: 1 }, Grip::End]
        );
        assert_eq!(grips[0].point, s.pis()[0].point);
        assert_eq!(grips[1].point, s.pis()[1].point);
        assert_eq!(grips[5].point, s.pis()[2].point);
        // The radius grip is the rebuilt curve's midpoint.
        let curve = s.alignment().elements.iter().find_map(|e| match e {
            Element::Curve(c) => Some(c),
            _ => None,
        }).expect("the rebuild has the curve");
        let mid = curve.point_at(curve.length / 2.0).expect("the midpoint is on the curve");
        assert!(grips[2].point.distance(mid) < 1e-9);
        // The spiral grips are the spiral ends on the legs.
        let (t1, t2) = build::curve_at(s.pis(), 1).expect("PI 2 has a curve");
        let (pi, prev, next) = (s.pis()[1].point, s.pis()[0].point, s.pis()[2].point);
        assert!(t1 > 50.0 && t2 > 50.0, "the spirals push the tangent points back: {t1} {t2}");
        assert!(grips[3].point.distance(pi.polar(pi.angle_to(prev), t1)) < 1e-9);
        assert!(grips[4].point.distance(pi.polar(pi.angle_to(next), t2)) < 1e-9);
        // A PI without a curve has only its PI grip.
        let s = EditSession::open(&data(&line_pis())).expect("the line chain opens");
        let kinds: Vec<Grip> = s.grips().iter().map(|g| g.grip).collect();
        assert_eq!(kinds, vec![Grip::Start, Grip::Pi { index: 1 }, Grip::End]);
    }

    #[test]
    fn a_pi_grip_drag_is_one_undo_step() {
        let mut s = EditSession::open(&data(&curve_pis())).expect("the curve chain opens");
        let opened = s.pis().to_vec();
        let moved = Point::new(5.0, 100.0);
        let values = s.drag(Grip::Pi { index: 1 }, moved).expect("the PI moves");
        assert_eq!(values, GripValues::default());
        assert_eq!(s.pis()[1].point, moved);
        assert_eq!(s.dragging(), Some(Grip::Pi { index: 1 }));
        assert!(!s.can_undo(), "a preview does not touch the undo stack");
        // A second call follows the pointer from the same start.
        let moved_again = Point::new(10.0, 100.0);
        s.drag(Grip::Pi { index: 1 }, moved_again).expect("the PI moves again");
        assert_eq!(s.pis()[1].point, moved_again);
        assert!(!s.can_undo());
        assert!(s.commit_drag(), "the whole drag is one step");
        assert!(!s.commit_drag(), "there is no drag left to commit");
        assert!(s.can_undo() && !s.can_redo());
        assert!(s.undo());
        assert_eq!(s.pis(), opened.as_slice(), "undo goes back to before the drag");
        assert!(!s.can_undo(), "the drag was one step, not one per pointer move");
        assert!(s.redo());
        assert_eq!(s.pis()[1].point, moved_again);
        // Cancel leaves the state and the stacks alone.
        let before = s.pis().to_vec();
        s.drag(Grip::Pi { index: 1 }, Point::new(15.0, 100.0)).expect("the PI moves");
        assert!(s.cancel_drag());
        assert_eq!(s.pis(), before.as_slice());
        assert!(s.dragging().is_none());
        // A refused drag changes nothing and opens no preview.
        let err = s.drag(Grip::Pi { index: 1 }, Point::new(0.0, 10.0)).expect_err("the curve no longer fits");
        assert!(err.contains("too large"), "{err}");
        assert_eq!(s.pis(), before.as_slice());
        assert!(s.dragging().is_none());
    }

    #[test]
    fn a_radius_grip_keeps_the_pi() {
        let mut s = EditSession::open(&data(&curve_pis())).expect("the curve chain opens");
        let pi = s.pis()[1].point;
        let grip = s.grip_point(Grip::Radius { index: 1 }).expect("the curve has a mid-point grip");
        let distance = grip.distance(pi);
        let direction = pi.angle_to(grip);
        // Twice as far from the PI is twice the radius (no spirals).
        let values = s.drag(Grip::Radius { index: 1 }, pi.polar(direction, 2.0 * distance)).expect("the radius doubles");
        let radius = values.radius.expect("the radius is the live value");
        assert!((radius - 100.0).abs() < 1e-6, "{radius}");
        assert_eq!(s.pis()[1].point, pi, "the PI stays put");
        assert_eq!(s.pis()[1].radius, Some(radius));
        assert!(s.alignment().elements.iter().any(|e| matches!(e, Element::Curve(c) if (c.radius - 100.0).abs() < 1e-6)));
        assert!(!s.can_undo());
        assert!(s.commit_drag());
        assert!(s.undo());
        assert_eq!(s.pis()[1].radius, Some(50.0));
        // Into the PI is no radius; out of reach does not rebuild.
        let before = s.pis().to_vec();
        let err = s.drag(Grip::Radius { index: 1 }, pi).expect_err("a zero radius is not a drag");
        assert!(err.contains("cannot go to zero"), "{err}");
        let grip = s.grip_point(Grip::Radius { index: 1 }).expect("the grip is back");
        let err = s.drag(Grip::Radius { index: 1 }, pi.polar(pi.angle_to(grip), 1000.0 * grip.distance(pi))).expect_err("a huge radius does not fit");
        assert!(err.contains("too large"), "{err}");
        // Past the PI the distance is positive again, but the rebuilt
        // mid-point stays on the curve's side, so the arc would miss the
        // point: a drag across the PI is refused (here half the grip's
        // 20.710678 m from the PI, which would otherwise read as R 25).
        let grip = s.grip_point(Grip::Radius { index: 1 }).expect("the grip is back");
        let across = pi.polar(pi.angle_to(grip) + std::f64::consts::PI, 0.5 * grip.distance(pi));
        let err = s.drag(Grip::Radius { index: 1 }, across).expect_err("a drag across the PI is refused");
        assert!(err.contains("curve's side of PI 2"), "{err}");
        assert_eq!(s.pis(), before.as_slice());
        assert!(!s.can_undo(), "a failed drag leaves no undo step");
        assert!(s.can_redo(), "a failed drag leaves the redo stack alone");
    }

    #[test]
    fn a_radius_grip_with_spirals_lands_near_the_pointer() {
        // Without spirals the curve's mid-point distance from the PI is
        // proportional to the radius, so a drag scales the radius exactly
        // (the test above). With spirals it is not: the mapping
        // `R_new = R · d_pointer / d_grip` is exact in the readout and the
        // edit, but the grip lands near the pointer, not under it.
        // Measured for R 50 with 10 m spirals at 90°: the mid-point starts
        // 20.828487168 m from the PI; dragging it 1.5× as far (to
        // 31.242730752 m) sets R = 75 exactly, and the rebuilt mid-point
        // lands at 31.144572128 m, 0.0982 m short of the pointer. The radius
        // whose mid-point would be under the pointer is 75.237574537 m, so
        // the mapping is 0.2376 m (0.316%) low there.
        let mut s = EditSession::open(&data(&exact_pis())).expect("the spiralled curve opens");
        let pi = s.pis()[1].point;
        let grip = s.grip_point(Grip::Radius { index: 1 }).expect("the curve has a mid-point grip");
        let distance = grip.distance(pi);
        assert!((distance - 20.828487168090067).abs() < 1e-9, "{distance}");
        let target = 1.5 * distance;
        let values = s.drag(Grip::Radius { index: 1 }, pi.polar(pi.angle_to(grip), target)).expect("the radius grows");
        let radius = values.radius.expect("the radius is the live value");
        assert!((radius - 75.0).abs() < 1e-9, "the readout maps the drag linearly: {radius}");
        assert_eq!(s.pis()[1].radius, Some(radius));
        let landed = s.grip_point(Grip::Radius { index: 1 }).expect("the grip is back").distance(pi);
        assert!((target - landed - 0.098158623864609).abs() < 1e-9, "grip at {landed} m, pointer at {target} m");
        // The curve is the radius the readout says, not the one under the
        // pointer (75.237574537 m).
        assert!(s.alignment().elements.iter().any(|e| matches!(e, Element::Curve(c) if (c.radius - 75.0).abs() < 1e-9)));
    }

    #[test]
    fn spiral_grips_set_the_length() {
        let mut s = EditSession::open(&data(&exact_pis())).expect("the spiralled curve opens");
        let (pi, prev, next) = (s.pis()[1].point, s.pis()[0].point, s.pis()[2].point);
        let (t1, t2) = build::curve_at(s.pis(), 1).expect("PI 2 has a curve");
        let entry = s.grip_point(Grip::SpiralIn { index: 1 }).expect("the entry spiral has a grip");
        assert!(entry.distance(pi.polar(pi.angle_to(prev), t1)) < 1e-9);
        let exit = s.grip_point(Grip::SpiralOut { index: 1 }).expect("the exit spiral has a grip");
        assert!(exit.distance(pi.polar(pi.angle_to(next), t2)) < 1e-9);
        // Drag the entry tangent point to 60 m from the PI: the spiral grows.
        let direction = pi.angle_to(prev);
        let values = s.drag(Grip::SpiralIn { index: 1 }, pi.polar(direction, 60.0)).expect("the entry spiral grows");
        let length = values.length.expect("the spiral length is the live value");
        assert!(length > 10.0, "{length}");
        assert_eq!(s.pis()[1].spiral_in, length);
        assert_eq!(s.pis()[1].spiral_out, 10.0, "the other spiral stays");
        assert!((build::curve_at(s.pis(), 1).expect("still a curve").0 - 60.0).abs() < 1e-6, "the grip lands where it was dragged");
        assert_eq!(s.pis()[1].point, pi);
        assert!(!s.can_undo());
        assert!(s.commit_drag());
        assert!(s.undo());
        assert_eq!((s.pis()[1].spiral_in, s.pis()[1].spiral_out), (10.0, 10.0));
        // The exit spiral's grip works the same way.
        let direction = pi.angle_to(next);
        let values = s.drag(Grip::SpiralOut { index: 1 }, pi.polar(direction, 65.0)).expect("the exit spiral grows");
        let length = values.length.expect("the spiral length is the live value");
        assert_eq!(s.pis()[1].spiral_out, length);
        assert_eq!(s.pis()[1].spiral_in, 10.0);
        assert!((build::curve_at(s.pis(), 1).expect("still a curve").1 - 65.0).abs() < 1e-6);
        assert!(s.commit_drag());
        // Below the no-spiral tangent point there is no shorter spiral.
        let before = s.pis().to_vec();
        let err = s.drag(Grip::SpiralIn { index: 1 }, pi.polar(pi.angle_to(prev), 40.0)).expect_err("40 m is inside the tangent");
        assert!(err.contains("cannot be shorter"), "{err}");
        assert_eq!(s.pis(), before.as_slice());
        assert!(s.dragging().is_none());
    }

    #[test]
    fn end_grips_change_the_tangent_length() {
        let mut s = EditSession::open(&data(&curve_pis())).expect("the curve chain opens");
        let opened = s.pis().to_vec();
        let (start, pi) = (opened[0].point, opened[1].point);
        // The start slides along the first leg: 20 m back lengthens the
        // start tangent from 50 to 70.
        let values = s.drag(Grip::Start, Point::new(0.0, -20.0)).expect("the start moves");
        assert!(s.pis()[0].point.distance(Point::new(0.0, -20.0)) < 1e-9, "{:?}", s.pis()[0].point);
        assert!((values.length.expect("the tangent length is live") - 70.0).abs() < 1e-6);
        assert_eq!(s.pis()[1].point, pi, "the PIs stay");
        assert!(!s.can_undo());
        assert!(s.commit_drag());
        assert!(s.undo());
        assert_eq!(s.pis(), opened.as_slice());
        // It cannot pass the next PI, nor come so close that the curve won't fit.
        let before = s.pis().to_vec();
        // It moves freely sideways too, turning the first leg.
        s.drag(Grip::Start, Point::new(-30.0, -20.0)).expect("the start moves sideways");
        assert!(s.pis()[0].point.distance(Point::new(-30.0, -20.0)) < 1e-9, "{:?}", s.pis()[0].point);
        s.cancel_drag();
        let err = s.drag(Grip::Start, pi).expect_err("the start cannot sit on PI 2");
        assert!(err.contains("sit on PI 2"), "{err}");
        let err = s.drag(Grip::Start, Point::new(0.0, 60.0)).expect_err("the curve's tangent no longer fits");
        assert!(err.contains("too large"), "{err}");
        assert_eq!(s.pis(), before.as_slice());
        // The end slides along the last leg: 20 m on lengthens the end
        // tangent from 50 to 70.
        let values = s.drag(Grip::End, Point::new(120.0, 100.0)).expect("the end moves");
        assert!(s.pis()[2].point.distance(Point::new(120.0, 100.0)) < 1e-9, "{:?}", s.pis()[2].point);
        assert!((values.length.expect("the tangent length is live") - 70.0).abs() < 1e-6);
        assert_eq!(s.pis()[1].point, pi, "the PIs stay");
        assert_eq!(s.pis()[0].point, start);
        assert!(!s.can_undo());
        assert!(s.commit_drag());
        assert!(s.undo());
        assert_eq!(s.pis(), opened.as_slice());
        let before = s.pis().to_vec();
        s.drag(Grip::End, Point::new(130.0, 140.0)).expect("the end moves sideways");
        assert!(s.pis()[2].point.distance(Point::new(130.0, 140.0)) < 1e-9, "{:?}", s.pis()[2].point);
        s.cancel_drag();
        let err = s.drag(Grip::End, pi).expect_err("the end cannot sit on PI 2");
        assert!(err.contains("sit on PI 2"), "{err}");
        let err = s.drag(Grip::End, Point::new(40.0, 100.0)).expect_err("the curve's tangent no longer fits");
        assert!(err.contains("too large"), "{err}");
        assert_eq!(s.pis(), before.as_slice());
    }

    #[test]
    fn grip_points_refuse_what_is_not_there() {
        let mut s = EditSession::open(&data(&line_pis())).expect("the line chain opens");
        assert!(s.grip_point(Grip::Pi { index: 0 }).expect_err("the start is not a PI grip").contains("alignment end"));
        assert!(s.grip_point(Grip::Pi { index: 9 }).expect_err("no such PI").contains("not in the table"));
        assert!(s.grip_point(Grip::Radius { index: 1 }).expect_err("no curve").contains("no curve"));
        assert!(s.grip_point(Grip::SpiralIn { index: 1 }).expect_err("no spiral").contains("no entry spiral"));
        let before = s.pis().to_vec();
        let err = s.drag(Grip::Radius { index: 1 }, Point::new(0.0, 0.0)).expect_err("there is no curve to drag");
        assert!(err.contains("no curve"), "{err}");
        assert_eq!(s.pis(), before.as_slice());
        assert!(s.dragging().is_none());
        assert!(!s.can_undo());
        // A curve with no spiral has no spiral grip.
        let s = EditSession::open(&data(&curve_pis())).expect("the curve chain opens");
        let err = s.grip_point(Grip::SpiralOut { index: 1 }).expect_err("there is no exit spiral");
        assert!(err.contains("no exit spiral"), "{err}");
    }

    /// B24: a PI past either end lengthens the alignment; the old end
    /// stays as an interior PI with no curve, and a point beside the
    /// alignment is no end.
    #[test]
    fn extend_appends_a_pi_past_either_end() {
        let mut s = EditSession::open(&data(&line_pis())).expect("the line chain opens");
        let opened = s.pis().to_vec();
        let n = opened.len();
        let (first, second, last, prev) = (opened[0].point, opened[1].point, opened[n - 1].point, opened[n - 2].point);
        let step = |from: Point, to: Point, d: f64| {
            let l = from.distance(to);
            Point::new(to.n + d * (to.n - from.n) / l, to.e + d * (to.e - from.e) / l)
        };
        let (after, before) = (step(prev, last, 30.0), step(second, first, 30.0));
        assert_eq!(past_end(&opened, after), Some(false));
        assert_eq!(past_end(&opened, before), Some(true));
        let middle = Point::new(0.5 * (first.n + second.n), 0.5 * (first.e + second.e));
        assert_eq!(past_end(&opened, middle), None, "on the alignment");
        assert_eq!(past_end(&opened, last), None, "the end itself");

        assert_eq!(s.extend(false, after).expect("past the end"), n);
        assert_eq!(s.pis().len(), n + 1);
        assert_eq!(s.pis()[n].point, after);
        assert_eq!((s.pis()[n - 1].point, s.pis()[n - 1].radius), (last, None), "the old end, no curve");
        assert_eq!(s.extend(true, before).expect("past the start"), 0);
        assert_eq!(s.pis()[0].point, before);
        assert_eq!(s.pis()[1].point, first);
        // Refused with nothing changed: a point that is not past that end.
        let now = s.pis().to_vec();
        let err = s.extend(false, middle).expect_err("beside the alignment");
        assert!(err.contains("not past the alignment's end"), "{err}");
        assert!(s.extend(true, Point::new(f64::NAN, 0.0)).is_err());
        assert_eq!(s.pis(), now.as_slice());
        // One undo step each.
        assert!(s.undo() && s.undo());
        assert_eq!(s.pis(), opened.as_slice());
    }

    #[test]
    fn add_pi_reads_the_restored_pis_not_the_preview() {
        // A PI drag moves leg 1 to (0,0)-(50,100), 22 m from (0, 50). A point
        // on the leg as it was must be accepted against the restored PIs,
        // which the tool reads after cancelling the preview.
        let mut s = EditSession::open(&data(&line_pis())).expect("the line chain opens");
        let opened = s.pis().to_vec();
        s.drag(Grip::Pi { index: 1 }, Point::new(50.0, 100.0)).expect("the PI moves");
        assert!(s.dragging().is_some());
        assert_eq!(s.add_pi(0, Point::new(0.0, 50.0)).expect("the point is on the restored leg 1"), 1);
        assert!(s.dragging().is_none(), "the tool cancels the preview");
        assert_eq!(s.pis()[1].point, Point::new(0.0, 50.0), "snapped to the restored leg");
        assert_eq!(s.pis().len(), 4);
        // The edit was applied to the restored PIs, so undo goes back to
        // them, not to the dragged position.
        assert!(s.undo());
        assert_eq!(s.pis(), opened.as_slice());
        // A refused call cancels the preview too: it validates against the
        // restored PIs, so the point is 2 mm off leg 1, not 22 m.
        s.drag(Grip::Pi { index: 1 }, Point::new(50.0, 100.0)).expect("the PI moves");
        let err = s.add_pi(0, Point::new(0.002, 50.0)).expect_err("just off the restored leg");
        assert!(err.contains("off leg 1"), "{err}");
        assert!(s.dragging().is_none(), "a refused tool cancels the preview");
        assert_eq!(s.pis(), opened.as_slice());
    }

    #[test]
    fn every_tool_cancels_an_open_preview_first() {
        // The same rule for the other tools: after the call the preview is
        // gone, and undo returns to the state before the drag because the
        // edit started from the restored PIs.
        macro_rules! cancels {
            ($tool:expr) => {{
                let mut s = EditSession::open(&data(&curve_pis())).expect("the curve chain opens");
                let opened = s.pis().to_vec();
                s.drag(Grip::Pi { index: 1 }, Point::new(5.0, 100.0)).expect("the PI moves");
                assert!(s.dragging().is_some());
                ($tool)(&mut s).expect("the tool applies to the restored PIs");
                assert!(s.dragging().is_none(), "the tool cancels the preview");
                assert!(s.undo());
                assert_eq!(s.pis(), opened.as_slice(), "the edit starts from the restored PIs");
            }};
        }
        cancels!(|s: &mut EditSession| s.move_pi(1, Point::new(6.0, 100.0)));
        cancels!(|s: &mut EditSession| s.set_radius(1, Some(40.0)));
        cancels!(|s: &mut EditSession| s.set_spiral(1, 5.0, 0.0));
        cancels!(|s: &mut EditSession| s.add_curve(1, 45.0));
        cancels!(|s: &mut EditSession| s.remove_curve(1));
        cancels!(|s: &mut EditSession| s.delete_pi(1));
    }
}

