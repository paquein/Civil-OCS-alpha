// SPDX-License-Identifier: LGPL-2.1-or-later
//! Copy and paste, mirror and reorder in a piece (the composer's
//! Subassembly tab). Like the other point edits, each returns a changed copy
//! and what else it did; a refused edit changes nothing.
//!
//! **Copy and paste.** A [`Clip`] holds the selected points (with the ends
//! of the selected links and the points of the selected shapes), the links
//! and shapes between them, and the point the first of them started from
//! (its *anchor*). Pasted on a base point, the copies get fresh names and
//! keep their structure: a point that started from a copied point starts
//! from its copy, a point that started from the anchor starts from the base
//! with its rule as it was, and any other starts from the base by a ΔX, ΔY
//! that keeps its place against the anchor. Expressions follow the new
//! names; a value that reads a name the target piece has not got becomes
//! the number it had when copied.
//!
//! **Mirror.** About the vertical line through a point (or the origin).
//! The rule values change as the PKT importer's left-side mirror does
//! (`pkt.rs`, `mirrored`): a ΔX or width changes sign, and so does a slope,
//! which the rules read as rise per metre of +X (Road's
//! `freecad/road/objects/component*.py` formulas, see `corridor.rs`); an
//! angle becomes 180° less it. An expression is wrapped (`-(…)`,
//! `180-(…)`), and a mirrored point's `.X` it reads is read mirrored.

use serde::{Deserialize, Serialize};

use super::{
    parameter_named, ConditionName, LinkTemplate, ParamValue, PointEdit, PointTemplate, RuleKind, RuleTemplate, ShapeTemplate, Subassembly,
    MERGE_TOLERANCE,
};
use crate::corridor::ORIGIN;
use crate::pkt::{expr, formula};
use crate::{err, Result};

/// One copied point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipPoint {
    pub point: PointTemplate,
    /// Where it was placed when copied; `None` when the ground places it.
    #[serde(default)]
    pub at: Option<(f64, f64)>,
    /// What each rule value came to when copied, where that is a number.
    #[serde(default)]
    pub now: Vec<Option<f64>>,
    /// Whether it had a "placed only when" condition (not copied).
    #[serde(default)]
    pub condition: bool,
}

/// A copied selection ([`Subassembly::copy_selection`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    /// The piece it was copied from.
    pub piece: String,
    /// The point the first copied point started from (`Origin` is one).
    pub anchor: String,
    #[serde(default)]
    pub anchor_at: Option<(f64, f64)>,
    /// In the file's order, so a point comes after the ones it reads.
    pub points: Vec<ClipPoint>,
    #[serde(default)]
    pub links: Vec<LinkTemplate>,
    #[serde(default)]
    pub shapes: Vec<ShapeTemplate>,
}

/// A piece after a paste or a mirror, and what to select in it.
#[derive(Debug, Clone, PartialEq)]
pub struct SelectionEdit {
    pub sub: Subassembly,
    pub notes: Vec<String>,
    pub points: Vec<String>,
    /// Link and shape numbers, from 1.
    pub links: Vec<usize>,
    pub shapes: Vec<usize>,
}

impl SelectionEdit {
    /// The same edit for the window's one-step Undo.
    pub fn point_edit(&self) -> PointEdit {
        PointEdit { sub: self.sub.clone(), notes: self.notes.clone(), added: None }
    }
}

fn num(v: f64) -> ParamValue {
    let v = (v * 1e9).round() / 1e9;
    ParamValue::Number(if v == 0.0 { 0.0 } else { v })
}

/// The text of a value that is not a number.
fn bound(value: &ParamValue) -> Option<&str> {
    match value {
        ParamValue::Name(text) if text.trim().parse::<f64>().is_err() => Some(text.trim()),
        _ => None,
    }
}

/// The number a value that is not [`bound`] holds.
fn plain(value: &ParamValue) -> f64 {
    match value {
        ParamValue::Number(v) => *v,
        ParamValue::Name(text) => text.trim().parse().unwrap_or(0.0),
    }
}

/// `value` with its point readings rewritten: `read(point, attribute)`
/// gives the new text of one reading, or `None` to keep it.
fn rewrite_reads(value: &ParamValue, read: impl Fn(&str, &str) -> Option<String>) -> ParamValue {
    let Some(text) = bound(value) else { return value.clone() };
    let mut out = String::with_capacity(text.len() + 8);
    let mut last = 0;
    let mut changed = false;
    for span in expr::condition_name_spans(text) {
        let Some((base, attr)) = text[span.clone()].rsplit_once('.') else { continue };
        if let Some(new) = read(base, attr) {
            out.push_str(&text[last..span.start]);
            out.push_str(&new);
            last = span.end;
            changed = true;
        }
    }
    if !changed {
        return value.clone();
    }
    out.push_str(&text[last..]);
    ParamValue::Name(out)
}

fn negated(value: &ParamValue) -> ParamValue {
    match bound(value) {
        Some(text) => ParamValue::Name(formula::negate(text)),
        None => num(-plain(value)),
    }
}

/// 180° less the angle: the same direction seen in a mirror.
fn supplement(value: &ParamValue) -> ParamValue {
    match bound(value) {
        Some(text) if text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => ParamValue::Name(format!("180-{text}")),
        Some(text) => ParamValue::Name(format!("180-({text})")),
        None => num((180.0 - plain(value)).rem_euclid(360.0)),
    }
}

#[derive(Clone, Copy)]
enum Flip {
    Keep,
    Negate,
    Supplement,
}

/// What a mirror about a vertical line does to each value of a rule of
/// `kind`; `None` for the daylight rules, which always run outwards.
fn flips(kind: RuleKind) -> Option<&'static [Flip]> {
    use Flip::{Keep, Negate, Supplement};
    Some(match kind {
        RuleKind::DeltaXY => &[Negate, Keep],
        RuleKind::WidthSlope | RuleKind::DeltaXSlope => &[Negate, Negate],
        RuleKind::DeltaYSlope => &[Keep, Negate],
        RuleKind::Depth => &[Keep],
        RuleKind::DeltaXAngle | RuleKind::DeltaYAngle | RuleKind::DistanceAngle => &[Keep, Supplement],
        RuleKind::DeltaXOnSurface => &[Negate],
        // An Intersection takes numbers that put it on its mirrored place.
        RuleKind::SlopeToSurface | RuleKind::SideSlope | RuleKind::Intersection => return None,
    })
}

impl Subassembly {
    /// The points a selection stands for, in the file's order: the points
    /// themselves, the ends of the links and the points of the shapes (the
    /// origin is not a point).
    fn selection_points(&self, points: &[String], links: &[usize], shapes: &[usize]) -> Result<Vec<String>> {
        let mut wanted: Vec<&str> = Vec::new();
        for name in points {
            if !self.points.iter().any(|p| &p.name == name) {
                return err(format!("Subassembly '{}' has no point '{name}'", self.name));
            }
            wanted.push(name);
        }
        for number in links {
            let Some(link) = number.checked_sub(1).and_then(|i| self.links.get(i)) else {
                return err(format!("Subassembly '{}' has no link {number}", self.name));
            };
            wanted.extend([link.from.as_str(), link.to.as_str()]);
        }
        for number in shapes {
            let Some(shape) = number.checked_sub(1).and_then(|i| self.shapes.get(i)) else {
                return err(format!("Subassembly '{}' has no shape {number}", self.name));
            };
            wanted.extend(shape.points.iter().map(String::as_str));
        }
        Ok(self.points.iter().filter(|p| wanted.contains(&p.name.as_str())).map(|p| p.name.clone()).collect())
    }

    fn has_condition(&self, point: &str) -> bool {
        self.logic().ok().flatten().is_some_and(|logic| logic.when.iter().any(|entry| entry.point == point))
    }

    /// The first name `value` reads that this piece has not got: a
    /// Subassembly Parameter, or a point.
    fn lacking(&self, value: &ParamValue) -> Option<String> {
        let text = bound(value)?;
        for name in expr::condition_names(text) {
            if parameter_named(&self.parameters, name).is_some() {
                continue;
            }
            let known = name
                .rsplit_once('.')
                .is_some_and(|(base, _)| base.eq_ignore_ascii_case(ORIGIN) || self.points.iter().any(|p| p.name.eq_ignore_ascii_case(base)));
            if !known {
                return Some(name.to_owned());
            }
        }
        None
    }

    /// Copy a selection: `points` by name, `links` and `shapes` by number
    /// (from 1). The links between copied points and the shapes all of
    /// whose points are copied come along, selected or not. The piece is
    /// not changed.
    pub fn copy_selection(&self, points: &[String], links: &[usize], shapes: &[usize]) -> Result<Clip> {
        let set = self.selection_points(points, links, shapes)?;
        let Some(first) = self.points.iter().find(|p| set.contains(&p.name)) else {
            return err("Select the points, links or shapes to copy first");
        };
        let anchor = first.from.clone().unwrap_or_else(|| ORIGIN.to_owned());
        let bones = self.bones().ok();
        let place = |name: &str| bones.as_ref().and_then(|b| b.get(name));
        let copied = |name: &str| set.iter().any(|s| s == name);
        let inside = |name: &str| copied(name) || name == anchor;
        let clip_points = self
            .points
            .iter()
            .filter(|p| copied(&p.name))
            .map(|p| ClipPoint {
                point: p.clone(),
                at: place(&p.name),
                now: (0..p.rule.values().len()).map(|i| self.rule_value_now(&p.name, i).ok()).collect(),
                condition: self.has_condition(&p.name),
            })
            .collect();
        let clip_links = self
            .links
            .iter()
            .enumerate()
            .filter(|(i, l)| {
                let both = copied(&l.from) && copied(&l.to);
                both || (links.contains(&(i + 1)) && inside(&l.from) && inside(&l.to))
            })
            .map(|(_, l)| l.clone())
            .collect();
        let clip_shapes = self
            .shapes
            .iter()
            .enumerate()
            .filter(|(i, s)| {
                let all = s.points.iter().all(|p| copied(p));
                all || (shapes.contains(&(i + 1)) && s.points.iter().all(|p| inside(p)))
            })
            .map(|(_, s)| s.clone())
            .collect();
        Ok(Clip { piece: self.name.clone(), anchor_at: place(&anchor), anchor, points: clip_points, links: clip_links, shapes: clip_shapes })
    }

    /// Paste `clip` on `base` (a point's name; `None` is the origin): see
    /// the module's notes. The new points go last in the file.
    pub fn paste(&self, clip: &Clip, base: Option<&str>) -> Result<SelectionEdit> {
        let base = base.unwrap_or(ORIGIN);
        if base != ORIGIN && !self.points.iter().any(|p| p.name == base) {
            return err(format!("Subassembly '{}' has no point '{base}' to paste on", self.name));
        }
        if clip.points.is_empty() {
            return err("Nothing was copied: select points, links or shapes and copy them first");
        }
        let start = (base != ORIGIN).then(|| base.to_owned());
        let mut sub = self.clone();
        let mut notes: Vec<String> = Vec::new();
        let mut map: Vec<(String, String)> = Vec::new();
        for cp in &clip.points {
            let name = sub.free_name_like(&cp.point);
            let mut p = cp.point.clone();
            let old = std::mem::replace(&mut p.name, name.clone());
            let from = p.from.clone().unwrap_or_else(|| ORIGIN.to_owned());
            if let Some((_, new)) = map.iter().find(|(o, _)| *o == from) {
                p.from = Some(new.clone());
            } else {
                p.from = start.clone();
                if from != clip.anchor {
                    match (cp.at, clip.anchor_at) {
                        (Some(at), Some(o)) => {
                            p.rule = RuleTemplate::DeltaXY { dx: num(at.0 - o.0), dy: num(at.1 - o.1) };
                            p.reverse = false;
                            notes.push(format!(
                                "'{name}' (copy of '{old}') started from '{from}', which was not copied: it starts from '{base}' by \u{394}X, \u{394}Y."
                            ));
                        }
                        _ => notes.push(format!(
                            "'{name}' (copy of '{old}') started from '{from}', which was not copied: it starts from '{base}' with its own rule."
                        )),
                    }
                }
            }
            let kind = p.rule.kind();
            let mut values: Vec<ParamValue> = Vec::new();
            for (i, value) in p.rule.values().into_iter().enumerate() {
                let renamed =
                    rewrite_reads(value, |b, attr| map.iter().find(|(o, _)| o.eq_ignore_ascii_case(b)).map(|(_, n)| format!("{n}.{attr}")));
                let Some(lacking) = sub.lacking(&renamed) else {
                    values.push(renamed);
                    continue;
                };
                let text = bound(value).unwrap_or_default();
                let Some(v) = cp.now.get(i).copied().flatten() else {
                    return err(format!(
                        "Point '{old}' has the value '{text}', which reads '{lacking}'; piece '{}' has no such name, and the value had no number to paste instead",
                        self.name
                    ));
                };
                let v = num(v);
                notes.push(format!("'{name}': '{text}' reads '{lacking}', which this piece has not got, so it became {}.", plain(&v)));
                values.push(v);
            }
            p.rule = p.rule.with_values(values).expect("the rule's own count");
            // An Intersection's lines go through the copies; a line through
            // a point not copied makes it a plain offset from the base.
            if kind == RuleKind::Intersection {
                let mut kept = true;
                if let RuleTemplate::Intersection { a, b } = &mut p.rule {
                    for name in a.points_mut().into_iter().chain(b.points_mut()) {
                        match map.iter().find(|(o, _)| o == name) {
                            Some((_, new)) => *name = new.clone(),
                            None if *name == clip.anchor => *name = base.to_owned(),
                            None => kept = false,
                        }
                    }
                }
                if !kept {
                    match (cp.at, clip.anchor_at) {
                        (Some(at), Some(o)) => {
                            p.rule = RuleTemplate::DeltaXY { dx: num(at.0 - o.0), dy: num(at.1 - o.1) };
                            p.from = start.clone();
                            p.reverse = false;
                            notes.push(format!(
                                "'{name}' (copy of '{old}') meets lines through points that were not copied: it starts from '{base}' by \u{394}X, \u{394}Y."
                            ));
                        }
                        _ => return err(format!("Point '{old}' meets lines through points that were not copied, and it has no place to paste instead")),
                    }
                }
            }
            for (slot, what) in [(&mut p.target, "target"), (&mut p.elevation_target, "elevation target")] {
                if let Some(gone) = slot.take() {
                    notes.push(format!("'{name}' does not follow {what} '{gone}' as '{old}' did; set it in Properties."));
                }
            }
            if cp.condition {
                notes.push(format!("The condition of '{old}' was not copied to '{name}'."));
            }
            sub.points.push(p);
            map.push((old, name));
        }
        let end =
            |name: &str| map.iter().find(|(o, _)| o == name).map(|(_, n)| n.clone()).or_else(|| (name == clip.anchor).then(|| base.to_owned()));
        let mut links = Vec::new();
        for l in &clip.links {
            let (Some(from), Some(to)) = (end(&l.from), end(&l.to)) else { continue };
            if from != to {
                sub.links.push(LinkTemplate { from, to, ..l.clone() });
                links.push(sub.links.len());
            }
        }
        let mut shapes = Vec::new();
        for s in &clip.shapes {
            let Some(ring) = s.points.iter().map(|p| end(p)).collect::<Option<Vec<String>>>() else { continue };
            if ring.iter().enumerate().any(|(i, p)| ring[..i].contains(p)) {
                continue;
            }
            let name = sub.free_shape_name();
            sub.shapes.push(ShapeTemplate { rme: s.rme.clone(), name, code: s.code.clone(), points: ring, look: s.look.clone() });
            shapes.push(sub.shapes.len());
        }
        if self.bones().is_ok() {
            sub.bones()?;
        }
        Ok(SelectionEdit { sub, notes, points: map.into_iter().map(|(_, n)| n).collect(), links, shapes })
    }

    /// Mirror a selection about the vertical line through point `axis`
    /// (`None`: the origin). With `copy` the mirrored points are new ones
    /// (fresh names, last in the file), with the links and shapes that lie
    /// between them and points on the line; otherwise the points move, and
    /// a point outside the selection that started from a moved one stays
    /// where it is where its rule can (its numbers change).
    ///
    /// A point whose start is mirrored with it, or lies on the line, keeps
    /// its rule's type and its names: see the module's notes. Any other
    /// point takes numbers that put it on its mirrored place. A daylight
    /// (Slope to surface, Side slope) always runs outwards and is left as
    /// it is.
    pub fn mirror_selection(&self, points: &[String], links: &[usize], shapes: &[usize], axis: Option<&str>, copy: bool) -> Result<SelectionEdit> {
        let axis = axis.unwrap_or(ORIGIN);
        let bones = self.bones()?;
        let Some((a, _)) = bones.get(axis) else {
            return err(format!("Point '{axis}' has no fixed place without a ground, so a mirror line cannot go through it"));
        };
        let mut set = self.selection_points(points, links, shapes)?;
        set.retain(|name| name != axis);
        if set.is_empty() {
            return err("Select the points to mirror first (the point the mirror line goes through stays where it is)");
        }
        let k = ((2.0 * a) * 1e9).round() / 1e9;
        let on_line = |name: &str| name == axis || bones.get(name).is_some_and(|(x, _)| (x - a).abs() <= MERGE_TOLERANCE);
        let selected = |name: &str| set.iter().any(|s| s == name);
        let mut sub = self.clone();
        let mut notes: Vec<String> = Vec::new();
        let mut map: Vec<(String, String)> = Vec::new();
        for (index, p) in self.points.iter().enumerate().filter(|(_, p)| selected(&p.name)) {
            let from = p.from.clone().unwrap_or_else(|| ORIGIN.to_owned());
            let kind = p.rule.kind();
            let mut q = p.clone();
            let name = if copy { sub.free_name_like(p) } else { p.name.clone() };
            if let Some(flips) = flips(kind).filter(|_| selected(&from) || on_line(&from)) {
                let values = p
                    .rule
                    .values()
                    .into_iter()
                    .zip(flips)
                    .map(|(value, flip)| {
                        let read = rewrite_reads(value, |base, attr| {
                            let new = match map.iter().find(|(o, _)| o.eq_ignore_ascii_case(base)) {
                                Some((_, n)) => n.as_str(),
                                None if set.iter().any(|s| s.eq_ignore_ascii_case(base)) => base,
                                None => return None,
                            };
                            let x = attr.eq_ignore_ascii_case("X") || attr.eq_ignore_ascii_case("Offset");
                            Some(match (x, k == 0.0) {
                                (true, true) => format!("(-{new}.{attr})"),
                                (true, false) => format!("({k}-{new}.{attr})"),
                                (false, _) => format!("{new}.{attr}"),
                            })
                        });
                        match flip {
                            Flip::Keep => read,
                            Flip::Negate => negated(&read),
                            Flip::Supplement => supplement(&read),
                        }
                    })
                    .collect();
                q.rule = p.rule.with_values(values).expect("the rule's own count");
            } else if kind.needs_ground() {
                notes.push(format!("'{}' is placed by the ground ({}), so its rule is as it was.", p.name, kind.label()));
            } else {
                let (Some((x, y)), Some((xf, yf))) = (bones.get(&p.name), bones.get(&from)) else {
                    return err(format!("Point '{}' or its start '{from}' has no fixed place without a ground, so it cannot be mirrored", p.name));
                };
                let (dx, dy) = (k - x - xf, y - yf);
                let rev = if p.reverse { -1.0 } else { 1.0 };
                let was_bound = p.rule.values().into_iter().any(|v| bound(v).is_some());
                match RuleTemplate::for_offset(kind, dx * rev, dy * rev) {
                    Some(rule) => {
                        q.rule = rule;
                        if was_bound {
                            notes.push(format!("'{name}': its start '{from}' is not on the mirror line, so its values became numbers."));
                        }
                    }
                    None => {
                        q.rule = RuleTemplate::DeltaXY { dx: num(dx), dy: num(dy) };
                        q.reverse = false;
                        notes.push(format!(
                            "'{name}': a {} rule cannot reach its mirrored place from '{from}', so it is placed by \u{394}X, \u{394}Y.",
                            kind.label()
                        ));
                    }
                }
            }
            if copy {
                q.name = name.clone();
                if let Some((_, new)) = map.iter().find(|(o, _)| *o == from) {
                    q.from = Some(new.clone());
                }
                for (slot, what) in [(&mut q.target, "target"), (&mut q.elevation_target, "elevation target")] {
                    if let Some(gone) = slot.take() {
                        notes.push(format!("'{name}' does not follow {what} '{gone}' as '{}' did; set it in Properties.", p.name));
                    }
                }
                if self.has_condition(&p.name) {
                    notes.push(format!("The condition of '{}' was not copied to '{name}'.", p.name));
                }
                sub.points.push(q);
                map.push((p.name.clone(), name));
            } else {
                sub.points[index] = q;
            }
        }
        if !copy {
            // Followers outside the selection stay where they were.
            for follower in self.points.iter().filter(|f| !selected(&f.name) && f.from.as_deref().is_some_and(selected)) {
                let Some((x, y)) = bones.get(&follower.name) else { continue };
                let now = sub.bones().ok().and_then(|b| b.get(&follower.name));
                if now.is_some_and(|(nx, ny)| (nx - x).abs() <= MERGE_TOLERANCE && (ny - y).abs() <= MERGE_TOLERANCE) {
                    continue;
                }
                match sub.move_point(&follower.name, x, y, true) {
                    Ok(moved) if moved.limited.is_none() => {
                        if !moved.unbound.is_empty() {
                            notes.push(format!("'{}' stays in place: its {} became a number.", follower.name, moved.unbound.join(" and ")));
                        }
                        sub = moved.sub;
                    }
                    _ => notes.push(format!("'{}' starts from a mirrored point and moved with it.", follower.name)),
                }
            }
            sub.bones()?;
            return Ok(SelectionEdit { sub, notes, points: set, links: links.to_vec(), shapes: shapes.to_vec() });
        }
        let end = |name: &str| map.iter().find(|(o, _)| o == name).map(|(_, n)| n.clone()).or_else(|| on_line(name).then(|| name.to_owned()));
        let mut new_links = Vec::new();
        for l in self.links.iter().filter(|l| selected(&l.from) || selected(&l.to)) {
            let (Some(from), Some(to)) = (end(&l.from), end(&l.to)) else { continue };
            sub.links.push(LinkTemplate { from, to, ..l.clone() });
            new_links.push(sub.links.len());
        }
        let mut new_shapes = Vec::new();
        for s in self.shapes.iter().filter(|s| s.points.iter().any(|p| selected(p))) {
            let Some(ring) = s.points.iter().map(|p| end(p)).collect::<Option<Vec<String>>>() else { continue };
            let name = sub.free_shape_name();
            sub.shapes.push(ShapeTemplate { rme: s.rme.clone(), name, code: s.code.clone(), points: ring, look: s.look.clone() });
            new_shapes.push(sub.shapes.len());
        }
        sub.bones()?;
        Ok(SelectionEdit { sub, notes, points: map.into_iter().map(|(_, n)| n).collect(), links: new_links, shapes: new_shapes })
    }

    /// Why point `later` must stay below point `earlier` in the file, if it
    /// must: it starts from it, or a value or its condition reads it.
    fn needs_before(&self, later: &PointTemplate, earlier: &str) -> Option<String> {
        if later.from.as_deref() == Some(earlier) {
            return Some(format!("'{}' starts from '{earlier}'", later.name));
        }
        if later.rule.points_read().contains(&earlier) {
            return Some(format!("a line of '{}' goes through '{earlier}'", later.name));
        }
        let fields = later.rule.kind().fields();
        if let Some(i) = later.rule.values().into_iter().position(|v| v.reads_point(earlier)) {
            return Some(format!("the {} of '{}' reads '{earlier}'", fields.get(i).copied().unwrap_or("value"), later.name));
        }
        self.condition_readers(ConditionName::Point, earlier)
            .contains(&later.name)
            .then(|| format!("the condition of '{}' reads '{earlier}'", later.name))
    }

    /// Move `point` to place `to` in the file (0 is first). Refused, with
    /// the reason, when that would put a point before one it starts from or
    /// reads: the file places its points top to bottom.
    pub fn reorder_point(&self, point: &str, to: usize) -> Result<PointEdit> {
        let Some(at) = self.points.iter().position(|p| p.name == point) else {
            return err(format!("Subassembly '{}' has no point '{point}'", self.name));
        };
        let to = to.min(self.points.len() - 1);
        let moved = &self.points[at];
        if to < at {
            for other in self.points[to..at].iter().rev() {
                if let Some(why) = self.needs_before(moved, &other.name) {
                    return err(format!("Point '{point}' cannot go above '{}': {why}, and a point is placed after the ones it reads.", other.name));
                }
            }
        } else {
            for other in &self.points[at + 1..=to] {
                if let Some(why) = self.needs_before(other, point) {
                    return err(format!("Point '{point}' cannot go below '{}': {why}, and a point is placed after the ones it reads.", other.name));
                }
            }
        }
        let mut sub = self.clone();
        let p = sub.points.remove(at);
        sub.points.insert(to, p);
        if self.bones().is_ok() {
            sub.bones()?;
        }
        Ok(PointEdit { sub, notes: Vec::new(), added: None })
    }

    /// [`Self::reorder_point`] by one row, up or down.
    pub fn shift_point(&self, point: &str, up: bool) -> Result<PointEdit> {
        let Some(at) = self.points.iter().position(|p| p.name == point) else {
            return err(format!("Subassembly '{}' has no point '{point}'", self.name));
        };
        match (up, at) {
            (true, 0) => err(format!("Point '{point}' is the first already")),
            (false, at) if at + 1 == self.points.len() => err(format!("Point '{point}' is the last already")),
            (true, at) => self.reorder_point(point, at - 1),
            (false, at) => self.reorder_point(point, at + 1),
        }
    }
}

#[cfg(test)]
#[path = "clip_edit_tests.rs"]
mod tests;
