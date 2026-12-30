// SPDX-License-Identifier: LGPL-2.1-or-later
//! Editing a point's "placed only when" condition (the composer's
//! Properties window). The condition stays the text of the file's `logic`
//! block, read by the one condition reader (`pkt::expr::evaluate_condition`)
//! and checked by the one resolver (`Subassembly::check_condition`); this
//! file only shows that text as rows (`left op right`, joined by `and` /
//! `or`) where it is that simple, lists what a condition can read for a
//! point, and puts a checked condition on the file.

use std::collections::HashMap;

use super::{Logic, Subassembly, TargetKind, WhenEntry};
use crate::corridor::{ORIGIN, POINT_ATTRIBUTES, SUPER_BASE};
use crate::{err, Result};

/// A comparison in a condition row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl CmpOp {
    /// Every comparison, in the order a picker lists them.
    pub const ALL: [Self; 6] = [Self::Eq, Self::Ne, Self::Lt, Self::Le, Self::Gt, Self::Ge];

    /// As the condition text writes it.
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Eq => "=",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
        }
    }

    /// As a picker shows it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Eq => "=",
            Self::Ne => "\u{2260}",
            Self::Lt => "<",
            Self::Le => "\u{2264}",
            Self::Gt => ">",
            Self::Ge => "\u{2265}",
        }
    }
}

/// How a row joins the rows before it. `and` binds before `or`, as the
/// reader reads them: `a and b or c` is `(a and b) or c`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Join {
    And,
    Or,
}

impl Join {
    pub fn word(self) -> &'static str {
        match self {
            Self::And => "and",
            Self::Or => "or",
        }
    }
}

/// One comparison of a condition: `left op right`. `join` is how it joins
/// the row before it (the first row's is not written).
#[derive(Debug, Clone, PartialEq)]
pub struct ConditionRow {
    pub join: Join,
    pub left: String,
    pub op: CmpOp,
    pub right: String,
}

/// The condition `text` as rows, or `None` when it is more than rows show
/// (`not`, a comparison inside brackets joined by `and`/`or`, a piece with
/// no comparison or two, unbalanced brackets): the raw text edits those.
/// The scan is lexical, so a half-typed row (`P1.Y >`) still reads, with an
/// empty side; the resolver says what is wrong with it. Empty text is no
/// rows.
pub fn condition_rows(text: &str) -> Option<Vec<ConditionRow>> {
    if text.trim().is_empty() {
        return Some(Vec::new());
    }
    let bytes = text.as_bytes();
    // Pieces between `and`/`or` at depth 0, with the join before each.
    let mut pieces: Vec<(Join, usize, usize)> = Vec::new();
    let (mut depth, mut start, mut join, mut at) = (0usize, 0usize, Join::And, 0usize);
    while at < bytes.len() {
        let c = bytes[at];
        match c {
            b'(' => depth += 1,
            b')' => depth = depth.checked_sub(1)?,
            _ if c.is_ascii_alphabetic() || c == b'_' => {
                let word_start = at;
                while at < bytes.len() && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'_' || bytes[at] == b'.') {
                    at += 1;
                }
                let word = &text[word_start..at];
                if depth == 0 {
                    match word {
                        "and" | "or" => {
                            pieces.push((join, start, word_start));
                            join = if word == "and" { Join::And } else { Join::Or };
                            start = at;
                        }
                        "not" => return None,
                        _ => {}
                    }
                } else if matches!(word, "and" | "or" | "not") {
                    return None;
                }
                continue;
            }
            c if c.is_ascii_digit() => {
                // A number with an exponent (`1e3`) is not a word.
                while at < bytes.len() && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'.') {
                    at += 1;
                }
                continue;
            }
            _ => {}
        }
        at += 1;
    }
    if depth != 0 {
        return None;
    }
    pieces.push((join, start, bytes.len()));
    pieces.into_iter().map(|(join, a, b)| row(&text[a..b], join)).collect()
}

/// One piece `left op right`, with exactly one comparison outside brackets.
fn row(piece: &str, join: Join) -> Option<ConditionRow> {
    let bytes = piece.as_bytes();
    let mut found: Option<(usize, usize, CmpOp)> = None;
    let (mut depth, mut at) = (0usize, 0usize);
    while at < bytes.len() {
        match bytes[at] {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b'<' | b'>' | b'=' | b'!' if depth == 0 => {
                let next = bytes.get(at + 1).copied();
                let (len, op) = match (bytes[at], next) {
                    (b'<', Some(b'>')) => return None,
                    (b'<', Some(b'=')) => (2, CmpOp::Le),
                    (b'>', Some(b'=')) => (2, CmpOp::Ge),
                    (b'=', Some(b'=')) => (2, CmpOp::Eq),
                    (b'!', Some(b'=')) => (2, CmpOp::Ne),
                    (b'<', _) => (1, CmpOp::Lt),
                    (b'>', _) => (1, CmpOp::Gt),
                    (b'=', _) => (1, CmpOp::Eq),
                    _ => return None,
                };
                if found.is_some() {
                    return None;
                }
                found = Some((at, at + len, op));
                at += len;
                continue;
            }
            _ => {}
        }
        at += 1;
    }
    let (a, b, op) = found?;
    let (left, right) = (piece[..a].trim(), piece[b..].trim());
    if left.is_empty() && right.is_empty() {
        return None;
    }
    Some(ConditionRow { join, left: left.to_owned(), op, right: right.to_owned() })
}

/// The rows as condition text: `left op right`, joined by their `and` /
/// `or`.
pub fn condition_text(rows: &[ConditionRow]) -> String {
    let mut text = String::new();
    for (i, row) in rows.iter().enumerate() {
        if i > 0 {
            text.push(' ');
            text.push_str(row.join.word());
            text.push(' ');
        }
        text.push_str(&format!("{} {} {}", row.left.trim(), row.op.symbol(), row.right.trim()));
    }
    text
}

/// What a condition word reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadingKind {
    Parameter,
    Point,
    Target,
    /// `SE.LANE`, `SE.SHOULDER`.
    Superelevation,
    Side,
}

/// One thing a point's condition can read, as the text writes it.
#[derive(Debug, Clone, PartialEq)]
pub struct ConditionReading {
    pub text: String,
    pub kind: ReadingKind,
    /// What it means, for a tooltip.
    pub what: String,
}

impl Subassembly {
    /// The point's condition text, if it has one (and the logic block reads).
    pub fn condition_of(&self, point: &str) -> Option<String> {
        self.logic().ok().flatten()?.when.into_iter().find(|e| e.point == point).map(|e| e.condition)
    }

    /// Everything the condition of `point` may read, in picker order: the
    /// Subassembly Parameters, the origin's and each earlier point's `.Y`,
    /// `.OFFSET`, `.CUT` and `.FILL` (only earlier points: a point is
    /// placed in table order), each offset target some point follows
    /// (`Slot.OFFSET`), each target some point follows (`Slot.FOUND`), the
    /// superelevation (`SE.LANE`, `SE.SHOULDER`), and `side`. A parameter named `side`, `left` or
    /// `right` is left out: the condition reads those words as the side.
    pub fn condition_readings(&self, point: &str) -> Vec<ConditionReading> {
        let mut out = Vec::new();
        let values = self.parameter_values(&[]).unwrap_or_default();
        for p in &self.parameters {
            if matches!(p.name.as_str(), "side" | "left" | "right") {
                continue;
            }
            let now = if p.kind.numeric() {
                values.iter().find(|(n, _)| *n == p.name).map(|(_, v)| format!(", now {}", (*v * 1e4).round() / 1e4)).unwrap_or_default()
            } else {
                let words = p.condition_words();
                let compare = if words.is_empty() { String::new() } else { format!("; compare with {}", words.join(", ")) };
                format!(" ({}), now {}{compare}", p.kind.label(), p.shown(&p.value))
            };
            out.push(ConditionReading { text: p.name.clone(), kind: ReadingKind::Parameter, what: format!("Subassembly Parameter{now}") });
        }
        let index = self.points.iter().position(|p| p.name == point).unwrap_or(self.points.len());
        let earlier = std::iter::once(ORIGIN).chain(self.points[..index].iter().map(|p| p.name.as_str()));
        for base in earlier {
            for attr in POINT_ATTRIBUTES {
                let what = match attr {
                    "Y" => format!("elevation of {base}"),
                    "OFFSET" => format!("offset of {base} from the centreline (negative on the left)"),
                    "CUT" => format!("ground minus {base}: positive where {base} is below the ground; unknown with no ground"),
                    _ => format!("{base} minus the ground: positive where {base} is above the ground; unknown with no ground"),
                };
                out.push(ConditionReading { text: format!("{base}.{attr}"), kind: ReadingKind::Point, what });
            }
        }
        for t in &self.targets {
            if t.kind == TargetKind::Offset && self.points.iter().any(|p| p.target.as_deref() == Some(t.name.as_str())) {
                out.push(ConditionReading {
                    text: format!("{}.OFFSET", t.name),
                    kind: ReadingKind::Target,
                    what: format!("offset target '{}': its offset; unknown (the condition fails) where the target is not found", t.name),
                });
            }
        }
        for t in &self.targets {
            let follows = |p: &&super::PointTemplate| p.target.as_deref() == Some(t.name.as_str()) || p.elevation_target.as_deref() == Some(t.name.as_str());
            if self.points.iter().any(|p| follows(&p)) {
                out.push(ConditionReading {
                    text: format!("{}.FOUND", t.name),
                    kind: ReadingKind::Target,
                    what: format!("whether target '{}' is found at this station; compare with true or false", t.name),
                });
            }
        }
        out.push(ConditionReading {
            text: format!("{SUPER_BASE}.LANE"),
            kind: ReadingKind::Superelevation,
            what: "the superelevation lane slope on this piece's side, % (negative down away from the centreline); 0 where the corridor has no superelevation".to_owned(),
        });
        out.push(ConditionReading {
            text: format!("{SUPER_BASE}.SHOULDER"),
            kind: ReadingKind::Superelevation,
            what: "the shoulder slope on this piece's side with rollover, % (the piece's first Shoulder point, else the lane's); 0 where the corridor has no superelevation".to_owned(),
        });
        out.push(ConditionReading { text: "side".to_owned(), kind: ReadingKind::Side, what: "the side the piece is placed on; compare with left or right".to_owned() });
        out
    }

    /// Why `text` cannot be the condition of `point`, as the resolver says
    /// it (an unknown name, a later point, a syntax error), or `None`.
    pub fn condition_problem(&self, point: &str, text: &str) -> Option<String> {
        let Some(index) = self.points.iter().position(|p| p.name == point) else {
            return Some(format!("'{point}' is not a point of the file"));
        };
        let parameters = match self.parameters_by_name(&[]) {
            Ok(map) => map,
            Err(e) => return Some(e.0),
        };
        let mut target_kinds: HashMap<&str, TargetKind> = HashMap::new();
        for t in &self.targets {
            target_kinds.entry(t.name.as_str()).or_insert(t.kind);
        }
        self.check_condition(index, text, &parameters, &self.parameter_words(&[]), &target_kinds).err()
    }

    /// Give `point` the condition `text`, or none (`None` or blank text:
    /// placed always). A condition the resolver refuses is refused here
    /// with its reason and the file is left as it was. The block keeps its
    /// entries in point order; the file becomes version 3 with a condition
    /// and returns to its old version with none.
    pub fn set_condition(&mut self, point: &str, text: Option<&str>) -> Result<()> {
        let mut logic = self.logic()?.unwrap_or_else(|| Logic::new(Vec::new()));
        let text = text.map(str::trim).filter(|t| !t.is_empty());
        if let Some(text) = text {
            if let Some(problem) = self.condition_problem(point, text) {
                return err(problem);
            }
        } else if !self.points.iter().any(|p| p.name == point) {
            return err(format!("'{point}' is not a point of the file"));
        }
        logic.when.retain(|e| e.point != point);
        if let Some(text) = text {
            let order = |name: &str| self.points.iter().position(|p| p.name == name).unwrap_or(usize::MAX);
            let at = logic.when.iter().position(|e| order(&e.point) > order(point)).unwrap_or(logic.when.len());
            logic.when.insert(at, WhenEntry { point: point.to_owned(), condition: text.to_owned() });
        }
        self.set_logic(logic);
        Ok(())
    }
}

#[cfg(test)]
#[path = "condition_edit_tests.rs"]
mod tests;
