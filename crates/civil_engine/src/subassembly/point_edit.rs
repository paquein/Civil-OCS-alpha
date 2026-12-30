// SPDX-License-Identifier: LGPL-2.1-or-later
//! Editing a piece point by point (the composer's Subassembly tab): delete
//! points and links, add a point by a rule, a point on the origin, a link
//! between two points, and a point in the middle of a link. Every edit
//! returns a changed copy and what else it did, so the window can show it
//! and keep the piece as it was for Undo; a refused edit changes nothing.
//! The rules themselves are Road's (Hakan Seven's FreeCAD Road workbench);
//! see `corridor.rs` for their formulas.

use super::{ConditionName, LinkTemplate, Mark, ParamValue, Parameter, PointTemplate, RuleKind, RuleTemplate, Subassembly, MERGE_TOLERANCE};
use crate::corridor::ORIGIN;
use crate::{err, Result};

/// A piece after a point edit.
#[derive(Debug, Clone, PartialEq)]
pub struct PointEdit {
    pub sub: Subassembly,
    /// What the edit did besides the thing asked for, in the user's words.
    pub notes: Vec<String>,
    /// The point the edit made, if it made one.
    pub added: Option<String>,
}

fn quoted(names: &[String]) -> String {
    names.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(" and ")
}

fn plain(name: &str, from: Option<String>, rule: RuleTemplate) -> PointTemplate {
    PointTemplate { rme: Vec::new(),
        name: name.to_owned(),
        codes: Vec::new(),
        line_by_name: false,
        from,
        rule,
        reverse: false,
        superelevation: false,
        shoulder: false,
        target: None,
        elevation_target: None,
        mark: Mark::Always,
        auxiliary: false,
    }
}

impl Subassembly {
    /// The first `P<n>` no point has (ignoring case).
    pub fn free_point_name(&self) -> String {
        (1..)
            .map(|n| format!("P{n}"))
            .find(|candidate| !self.points.iter().any(|p| p.name.eq_ignore_ascii_case(candidate)))
            .expect("a free number")
    }

    /// The first `AP<n>` no point has (ignoring case): the name Civil 3D
    /// gives an auxiliary point.
    pub fn free_aux_point_name(&self) -> String {
        (1..)
            .map(|n| format!("AP{n}"))
            .find(|candidate| !self.points.iter().any(|p| p.name.eq_ignore_ascii_case(candidate)))
            .expect("a free number")
    }

    /// A free name for a new point like `p`: `AP<n>` for an auxiliary
    /// point, `P<n>` for any other.
    pub fn free_name_like(&self, p: &PointTemplate) -> String {
        if p.auxiliary {
            self.free_aux_point_name()
        } else {
            self.free_point_name()
        }
    }

    /// The points placed on `at` (within [`MERGE_TOLERANCE`]), in file
    /// order; the origin itself is not one.
    pub fn points_at(&self, at: (f64, f64)) -> Vec<String> {
        let Ok(bones) = self.bones() else { return Vec::new() };
        self.points
            .iter()
            .filter(|p| {
                bones.get(&p.name).is_some_and(|(x, y)| (x - at.0).abs() <= MERGE_TOLERANCE && (y - at.1).abs() <= MERGE_TOLERANCE)
            })
            .map(|p| p.name.clone())
            .collect()
    }

    /// Remove `points` (by name) and `links` (by number, from 1) in one
    /// go. For each removed point: a point that started from it starts from
    /// the removed point's own start instead and stays where it is; the
    /// links that end at it go; shapes drop it, and a shape left with fewer
    /// than three points goes too; its own condition goes. The whole batch
    /// is refused when a condition of a point that stays reads a removed
    /// point.
    pub fn delete_items(&self, points: &[String], links: &[usize]) -> Result<PointEdit> {
        let mut gone: Vec<String> = Vec::new();
        for name in points {
            if !self.points.iter().any(|p| &p.name == name) {
                return err(format!("Subassembly '{}' has no point '{name}'", self.name));
            }
            if !gone.contains(name) {
                gone.push(name.clone());
            }
        }
        if let Some(bad) = links.iter().find(|n| **n == 0 || **n > self.links.len()) {
            return err(format!("Subassembly '{}' has no link {bad}", self.name));
        }
        for name in &gone {
            let readers: Vec<String> =
                self.condition_readers(ConditionName::Point, name).into_iter().filter(|r| !gone.contains(r)).collect();
            if !readers.is_empty() {
                return err(format!(
                    "Cannot remove point '{name}': the condition of {} reads it. Change or remove that condition first.",
                    quoted(&readers)
                ));
            }
        }
        // A rule value of a point that stays may read a removed point too.
        for name in &gone {
            for reader in self.points.iter().filter(|p| !gone.contains(&p.name)) {
                if let Some(ParamValue::Name(text)) = reader.rule.values().into_iter().find(|v| v.reads_point(name)) {
                    return err(format!(
                        "Cannot remove point '{name}': a value of point '{}' reads it ({text}). Change that value first.",
                        reader.name
                    ));
                }
                if reader.rule.points_read().contains(&name.as_str()) {
                    return err(format!(
                        "Cannot remove point '{name}': point '{}' is where two lines meet, and one goes through it. Change that point's lines first.",
                        reader.name
                    ));
                }
            }
        }
        let mut notes: Vec<String> = Vec::new();
        let mut sub = self.clone();
        let bones = self.bones().ok();

        // Points that started from a removed one: the nearest start that
        // stays, with the rule's numbers worked out again in place.
        for point in sub.points.iter_mut().filter(|p| !gone.contains(&p.name)) {
            let Some(was) = point.from.clone().filter(|from| gone.contains(from)) else { continue };
            let mut start = Some(was.clone());
            while let Some(name) = start.clone().filter(|name| gone.contains(name)) {
                start = self.points.iter().find(|p| p.name == name).and_then(|p| p.from.clone());
            }
            let to = start.clone().unwrap_or_else(|| ORIGIN.to_owned());
            // The same rule type where it can hold the place (a depth
            // cannot from a start off to the side): else plain ΔX, ΔY.
            let offset = bones.as_ref().and_then(|bones| {
                let ((x, y), (x0, y0)) = (bones.get(&point.name)?, bones.get(&to)?);
                let rev = if point.reverse { -1.0 } else { 1.0 };
                Some(((x - x0) * rev, (y - y0) * rev))
            });
            let mut note = format!("Point '{}' now starts from '{to}' (it started from '{was}')", point.name);
            match (self.rule_from(&point.name, start.as_deref()), offset) {
                (Ok(switch), _) if switch.moved.is_some_and(|moved| moved <= MERGE_TOLERANCE) => {
                    point.rule = switch.rule;
                    note.push_str(" and stays where it was");
                    if !switch.unbound.is_empty() {
                        note.push_str(&format!("; it no longer follows {}", switch.unbound.join(", ")));
                    }
                }
                (_, Some((dx, dy))) => {
                    let n = ParamValue::Number;
                    point.rule = RuleTemplate::DeltaXY { dx: n(dx), dy: n(dy) };
                    note.push_str(" and stays where it was; its rule became \u{394}X, \u{394}Y, since its own type cannot reach it from there");
                }
                _ => note.push_str("; it has no fixed place, so its rule kept its numbers"),
            }
            notes.push(format!("{note}."));
            point.from = start;
        }
        sub.points.retain(|p| !gone.contains(&p.name));

        let mut number = 0;
        let mut with_point = 0;
        sub.links.retain(|link| {
            number += 1;
            if gone.contains(&link.from) || gone.contains(&link.to) {
                with_point += usize::from(!links.contains(&number));
                return false;
            }
            !links.contains(&number)
        });
        if with_point > 0 {
            notes.push(format!(
                "Removed {with_point} link{} that ended at a removed point.",
                if with_point == 1 { "" } else { "s" }
            ));
        }

        let mut shapes = Vec::with_capacity(sub.shapes.len());
        for mut shape in std::mem::take(&mut sub.shapes) {
            let had = shape.points.len();
            shape.points.retain(|p| !gone.contains(p));
            if shape.points.len() == had {
                shapes.push(shape);
            } else if shape.points.len() < 3 {
                notes.push(format!("Removed shape '{}' (fewer than 3 points were left).", shape.name));
            } else {
                notes.push(format!("Shape '{}' no longer goes through the removed point.", shape.name));
                shapes.push(shape);
            }
        }
        sub.shapes = shapes;
        sub.drop_conditions_of(&gone);
        // A piece that placed before must still place.
        if self.bones().is_ok() {
            sub.bones()?;
        }
        Ok(PointEdit { sub, notes, added: None })
    }

    /// A new point at (`x`, `y`) (outwards, up; the bones' coordinates),
    /// placed from `from` (`None`: the origin) by a rule of `kind`, named
    /// the first free `P<n>` and put last in the file. With `link`, a link
    /// from its start to it is added too. A rule the ground places takes
    /// its starting values, since the click cannot say them.
    pub fn add_point(&self, from: Option<&str>, kind: RuleKind, x: f64, y: f64, link: bool) -> Result<PointEdit> {
        self.add_point_as(from, kind, x, y, link, false)
    }

    /// [`Self::add_point`], as an auxiliary point (named `AP<n>`, with an
    /// auxiliary link) when `auxiliary` is set.
    pub fn add_point_as(&self, from: Option<&str>, kind: RuleKind, x: f64, y: f64, link: bool, auxiliary: bool) -> Result<PointEdit> {
        if !x.is_finite() || !y.is_finite() {
            return err("The new point's place is not a finite point");
        }
        let start = from.unwrap_or(ORIGIN);
        let bones = self.bones()?;
        let Some((x0, y0)) = bones.get(start) else {
            return err(format!("Point '{start}' has no fixed place without a ground, so a point cannot be placed from it by a click"));
        };
        let (dx, dy) = (x - x0, y - y0);
        let rule = if kind.needs_ground() {
            RuleTemplate::default_for(kind)
        } else {
            if dx.abs() <= MERGE_TOLERANCE && dy.abs() <= MERGE_TOLERANCE {
                return err(format!("The new point would sit on '{start}', its own start; click somewhere else"));
            }
            match RuleTemplate::for_offset(kind, dx, dy) {
                Some(rule) => rule,
                None => {
                    return err(format!(
                        "A '{}' rule cannot place a point {dx:.3} m out and {dy:.3} m up from '{start}'; pick another rule type",
                        kind.label()
                    ))
                }
            }
        };
        let name = if auxiliary { self.free_aux_point_name() } else { self.free_point_name() };
        let mut sub = self.clone();
        sub.points.push(PointTemplate { auxiliary, ..plain(&name, from.map(str::to_owned), rule) });
        if link {
            sub.links.push(LinkTemplate { rme: Vec::new(), from: start.to_owned(), to: name.clone(), codes: Vec::new(), mark: Mark::Always, auxiliary });
        }
        sub.bones()?;
        Ok(PointEdit { sub, notes: Vec::new(), added: Some(name) })
    }

    /// A point on the origin (ΔX 0, ΔY 0 from it), first in the file, so
    /// the origin's place can carry a P-code. The links and shapes that
    /// named the origin name the new point instead. Refused when a point
    /// already sits there.
    pub fn add_origin_point(&self) -> Result<PointEdit> {
        if let Some(there) = self.points_at((0.0, 0.0)).first() {
            return err(format!("Point '{there}' already sits on the origin"));
        }
        let name = self.free_point_name();
        let mut sub = self.clone();
        let zero = || ParamValue::Number(0.0);
        sub.points.insert(0, plain(&name, None, RuleTemplate::DeltaXY { dx: zero(), dy: zero() }));
        let mut moved = 0;
        for link in &mut sub.links {
            for end in [&mut link.from, &mut link.to] {
                if end == ORIGIN {
                    *end = name.clone();
                    moved += 1;
                }
            }
        }
        for shape in &mut sub.shapes {
            for point in &mut shape.points {
                if point == ORIGIN {
                    *point = name.clone();
                }
            }
        }
        sub.bones()?;
        let notes = if moved > 0 {
            vec![format!("The link ends that were on the origin are on '{name}' now.")]
        } else {
            Vec::new()
        };
        Ok(PointEdit { sub, notes, added: Some(name) })
    }

    /// A link with no code between two points (or the origin). Refused
    /// between a point and itself, and when the two are linked already.
    pub fn add_link(&self, from: &str, to: &str) -> Result<PointEdit> {
        self.add_link_as(from, to, false)
    }

    /// [`Self::add_link`], as an auxiliary link when `auxiliary` is set.
    pub fn add_link_as(&self, from: &str, to: &str, auxiliary: bool) -> Result<PointEdit> {
        for end in [from, to] {
            if end != ORIGIN && !self.points.iter().any(|p| p.name == end) {
                return err(format!("Subassembly '{}' has no point '{end}'", self.name));
            }
        }
        if from == to {
            return err("A link needs two different points");
        }
        if self.links.iter().any(|l| (l.from == from && l.to == to) || (l.from == to && l.to == from)) {
            return err(format!("'{from}' and '{to}' are linked already"));
        }
        let mut sub = self.clone();
        sub.links.push(LinkTemplate { rme: Vec::new(), from: from.to_owned(), to: to.to_owned(), codes: Vec::new(), mark: Mark::Always, auxiliary });
        Ok(PointEdit { sub, notes: Vec::new(), added: None })
    }

    /// A new point in the middle of link `number` (from 1), placed from the
    /// link's first end by ΔX and ΔY. The link becomes two with its code
    /// and mark, and a shape that went along the link goes through the new
    /// point.
    pub fn insert_point(&self, number: usize) -> Result<PointEdit> {
        let Some(link) = number.checked_sub(1).and_then(|i| self.links.get(i)).cloned() else {
            return err(format!("Subassembly '{}' has no link {number}", self.name));
        };
        let bones = self.bones()?;
        let (Some(a), Some(b)) = (bones.get(&link.from), bones.get(&link.to)) else {
            return err(format!("Link {number} has an end with no fixed place without a ground"));
        };
        let (dx, dy) = ((b.0 - a.0) / 2.0, (b.1 - a.1) / 2.0);
        if dx.abs() <= MERGE_TOLERANCE && dy.abs() <= MERGE_TOLERANCE {
            return err(format!("Link {number} is too short to take a point in its middle"));
        }
        // A point in an auxiliary link is auxiliary too.
        let name = if link.auxiliary { self.free_aux_point_name() } else { self.free_point_name() };
        let mut sub = self.clone();
        let from = (link.from != ORIGIN).then(|| link.from.clone());
        // Straight after its start, so the file reads along the outline.
        let at = sub.points.iter().position(|p| p.name == link.from).map_or(0, |i| i + 1);
        let n = ParamValue::Number;
        sub.points.insert(at, PointTemplate { auxiliary: link.auxiliary, ..plain(&name, from, RuleTemplate::DeltaXY { dx: n(dx), dy: n(dy) }) });
        sub.links[number - 1].to = name.clone();
        sub.links.insert(number, LinkTemplate { rme: link.rme.clone(), from: name.clone(), to: link.to.clone(), codes: link.codes.clone(), mark: link.mark, auxiliary: link.auxiliary });
        for shape in &mut sub.shapes {
            let count = shape.points.len();
            let spot = (0..count).find(|&i| {
                let (p, q) = (&shape.points[i], &shape.points[(i + 1) % count]);
                (p == &link.from && q == &link.to) || (p == &link.to && q == &link.from)
            });
            if let Some(i) = spot {
                shape.points.insert(i + 1, name.clone());
            }
        }
        sub.bones()?;
        Ok(PointEdit { sub, notes: Vec::new(), added: Some(name) })
    }

    /// Tick or clear Auxiliary on `points` (by name) and `links` (by
    /// number, from 1) in one go. An auxiliary point or link is drawn and
    /// read like any other but never output to the corridor; the notes say
    /// which other links that leaves out too. Refused when a shape uses a
    /// point being made auxiliary (a shape is always output).
    pub fn set_auxiliary(&self, points: &[String], links: &[usize], on: bool) -> Result<PointEdit> {
        let mut sub = self.clone();
        for name in points {
            let Some(p) = sub.points.iter_mut().find(|p| &p.name == name) else {
                return err(format!("Subassembly '{}' has no point '{name}'", self.name));
            };
            p.auxiliary = on;
        }
        for &number in links {
            let Some(l) = number.checked_sub(1).and_then(|i| sub.links.get_mut(i)) else {
                return err(format!("Subassembly '{}' has no link {number}", self.name));
            };
            l.auxiliary = on;
        }
        sub.bones()?;
        let mut notes = Vec::new();
        if on {
            let aux = |n: &str| sub.points.iter().any(|p| p.auxiliary && p.name == n);
            let touched: Vec<String> = sub
                .links
                .iter()
                .enumerate()
                .filter(|(i, l)| !l.auxiliary && !links.contains(&(i + 1)) && (aux(&l.from) || aux(&l.to)))
                .map(|(i, _)| format!("{}", i + 1))
                .collect();
            if !touched.is_empty() {
                notes.push(format!(
                    "{} {} {} at an auxiliary point, so the corridor leaves {} out too.",
                    crate::format::one_or(touched.len(), "Link", "Links"),
                    touched.join(", "),
                    crate::format::one_or(touched.len(), "ends", "end"),
                    crate::format::one_or(touched.len(), "it", "them")
                ));
            }
        }
        Ok(PointEdit { sub, notes, added: None })
    }

    /// What is gone from `saved` (the file as last written) in this piece,
    /// for the Save review: removed points by name, and how many links.
    pub fn removed_since(&self, saved: &Subassembly) -> Vec<String> {
        let mut lines: Vec<String> = saved
            .points
            .iter()
            .filter(|p| !self.points.iter().any(|q| q.name == p.name))
            .map(|p| match p.codes.is_empty() {
                false => format!("Point '{}' ({}) is removed", p.name, super::codes_text(&p.codes)),
                true => format!("Point '{}' is removed", p.name),
            })
            .collect();
        let same = |a: &LinkTemplate, b: &LinkTemplate| (a.from == b.from && a.to == b.to) || (a.from == b.to && a.to == b.from);
        let links = saved.links.iter().filter(|l| !self.links.iter().any(|m| same(l, m))).count();
        if links > 0 {
            lines.push(format!("{links} link{} removed or re-ended", if links == 1 { " is" } else { "s are" }));
        }
        for shape in saved.shapes.iter().filter(|s| !self.shapes.iter().any(|t| t.name == s.name)) {
            lines.push(format!("Shape '{}' is removed", shape.name));
        }
        lines
    }
}

/// The Subassembly Parameter a typed `name` means: the one spelled
/// exactly so, else the one that differs only in case. The stored
/// spelling comes back.
pub fn parameter_named<'a>(parameters: &'a [Parameter], name: &str) -> Option<&'a str> {
    parameters
        .iter()
        .find(|p| p.name == name)
        .or_else(|| parameters.iter().find(|p| p.name.eq_ignore_ascii_case(name)))
        .map(|p| p.name.as_str())
}

/// The Subassembly Parameter nearest to a mistyped `name` (a prefix of
/// one, or a few letters off, ignoring case), for "did you mean".
pub fn parameter_like<'a>(parameters: &'a [Parameter], name: &str) -> Option<&'a str> {
    let typed = name.to_lowercase();
    if typed.is_empty() {
        return None;
    }
    parameters
        .iter()
        .filter_map(|p| {
            let have = p.name.to_lowercase();
            let distance = edit_distance(&typed, &have);
            let near = distance <= (have.chars().count().max(typed.chars().count()) / 2).clamp(1, 2);
            let prefix = have.starts_with(&typed) || typed.starts_with(&have);
            (near || prefix).then_some((distance, p.name.as_str()))
        })
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, name)| name)
}

/// Levenshtein distance over characters.
fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = if ca == *cb { previous } else { previous + 1 };
            previous = row[j + 1];
            row[j + 1] = cost.min(previous + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}
