// SPDX-License-Identifier: GPL-3.0-only
//! The Sections window's range editor (stage 2), without the drawing: each
//! corridor's regions as the window edits them (an assembly per station
//! range, its frequency, its slot choices and its parameter overrides), the
//! operations on them (split at the cut line, add a range in a gap, delete
//! one, change the assembly keeping the slot choices that still fit, set or
//! clear an override; all from `civil_engine::corridor_region_edit`, which
//! the composer's Corridor tab shares), and the undo history.
//!
//! The regions start as [`CorridorData::effective_regions`] gives them, so a
//! corridor with none stored is one range over its whole length. The window
//! saves through `civil_engine::history::apply_corridor_regions`.

use civil_engine::alignment::Alignment;
use civil_engine::corridor::{CorridorData, Region};
use civil_engine::corridor_region_edit::{self as region_edit, Refused};
use civil_engine::format::format_station;

/// Every corridor's regions on the window's alignment, in the window's
/// corridor order.
pub type RangeState = Vec<Vec<Region>>;

/// An edit history with live changes: `current` changes as a field is
/// typed or dragged, and becomes one undo step when it ends
/// ([`Self::commit`]), as the cut line's widths do.
#[derive(Debug, Clone, PartialEq)]
pub struct Edit<T: Clone + PartialEq> {
    pub current: T,
    committed: T,
    undo: Vec<T>,
    redo: Vec<T>,
}

impl<T: Clone + PartialEq> Edit<T> {
    pub fn new(start: T) -> Self {
        Self { current: start.clone(), committed: start, undo: Vec::new(), redo: Vec::new() }
    }

    /// End the live change: one undo step if it changed anything.
    pub fn commit(&mut self) {
        if self.current != self.committed {
            self.undo.push(std::mem::replace(&mut self.committed, self.current.clone()));
            self.redo.clear();
        }
    }

    pub fn undo(&mut self) {
        self.commit();
        if let Some(w) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.current, w.clone()));
            self.committed = w;
        }
    }

    pub fn redo(&mut self) {
        if let Some(w) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.current, w.clone()));
            self.committed = w;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() || self.current != self.committed
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn steps(&self) -> (usize, usize) {
        (self.undo.len(), self.redo.len())
    }

    /// Start over from `start` with no history (after a save).
    pub fn reset(&mut self, start: T) {
        *self = Self::new(start);
    }
}

/// The regions of `c` as the window starts them.
pub fn start_regions(c: &CorridorData, a: &Alignment) -> Vec<Region> {
    c.effective_regions(a)
}

pub use civil_engine::corridor_region_edit::{dropped_note, override_of, region_at, set_assembly, set_override};

/// A refused region edit in this window's words: the station comes from
/// the cut line.
fn words(r: Refused) -> String {
    match r {
        Refused::AtEdge(s) => format!("{} is at the edge of a region; move the cut line inside one to split it", format_station(s, 2)),
        Refused::NoRegionAt(s) => format!("No region holds {}; use Add region for a gap", format_station(s, 2)),
        Refused::NoGap => "The regions cover the whole alignment: split one at the cut line instead".to_owned(),
        Refused::LastRegion => "A corridor needs at least one region".to_owned(),
        Refused::NoSuchRegion => "No such region".to_owned(),
        other => other.to_string(),
    }
}

/// Split the region holding `station` into two at it
/// ([`region_edit::split_at`]). Returns the index of the second part.
pub fn split_at(regions: &mut Vec<Region>, a: &Alignment, station: f64) -> Result<usize, String> {
    region_edit::split_at(regions, a, station).map_err(words)
}

/// Add a range in the first gap the regions leave
/// ([`region_edit::add_range`]). Returns its index.
pub fn add_range(regions: &mut Vec<Region>, a: &Alignment, fallback_assembly: &str) -> Result<usize, String> {
    region_edit::add_range(regions, a, fallback_assembly).map_err(words)
}

/// Delete region `k`; a corridor keeps at least one.
pub fn delete_range(regions: &mut Vec<Region>, k: usize) -> Result<(), String> {
    region_edit::delete_range(regions, k).map_err(words)
}

/// A range as the window names it: `0+100.00 to 0+200.00`.
pub fn range_text(r: &Region) -> String {
    format!("{} to {}", format_station(r.start, 2), format_station(r.end, 2))
}

/// One line per change between the regions as read and as edited, for the
/// Save review.
pub fn change_lines(before: &[Region], after: &[Region]) -> Vec<String> {
    let describe = |r: &Region| {
        let mut s = format!("{}: {}", range_text(r), r.assembly);
        if let Some(f) = r.frequency {
            s.push_str(&format!(", every {f} m"));
        }
        for o in &r.overrides {
            s.push_str(&format!(", {} (piece {}) = {}", o.name, o.piece, o.value));
        }
        s
    };
    let was: Vec<String> = before.iter().map(describe).collect();
    let now: Vec<String> = after.iter().map(describe).collect();
    let mut out = Vec::new();
    for w in &was {
        if !now.contains(w) {
            out.push(format!("Was  {w}"));
        }
    }
    for n in &now {
        if !was.contains(n) {
            out.push(format!("Now  {n}"));
        }
    }
    for (b, a) in before.iter().zip(after) {
        if b.slots != a.slots && describe(b) == describe(a) {
            out.push(format!("Slot choices of {} change", range_text(a)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::corridor_slots::SlotMap;

    fn region(assembly: &str) -> Region {
        Region { start: 0.0, end: 100.0, assembly: assembly.into(), frequency: None, slots: SlotMap::default(), overrides: Vec::new() }
    }

    #[test]
    fn the_review_lists_what_was_and_what_is() {
        let before = vec![Region { end: 400.0, ..region("Road") }];
        let mut a = region("Road");
        a.end = 100.0;
        let mut b = Region { start: 100.0, end: 400.0, ..region("Param Road") };
        set_override(&mut b, 1, "LaneWidth", Some(4.0.into()));
        let lines = change_lines(&before, &[a, b]);
        assert_eq!(
            lines,
            [
                "Was  0+000.00 to 0+400.00: Road",
                "Now  0+000.00 to 0+100.00: Road",
                "Now  0+100.00 to 0+400.00: Param Road, LaneWidth (piece 1) = 4",
            ]
        );
        assert!(change_lines(&before, &before).is_empty());
    }

    #[test]
    fn an_edit_is_one_undo_step_when_it_ends() {
        let mut e = Edit::new(1);
        e.current = 2;
        e.current = 3;
        e.commit();
        e.commit();
        assert_eq!(e.steps(), (1, 0));
        e.undo();
        assert_eq!(e.current, 1);
        e.redo();
        assert_eq!(e.current, 3);
        e.current = 4;
        e.undo();
        assert_eq!(e.current, 3, "an unfinished change is finished, then undone");
        assert!(e.can_redo());
        e.reset(9);
        assert!(!e.can_undo() && !e.can_redo());
    }
}
