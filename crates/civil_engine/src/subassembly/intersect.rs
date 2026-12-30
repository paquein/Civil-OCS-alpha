// SPDX-License-Identifier: LGPL-2.1-or-later
//! The Intersection rule (Civil 3D's IntersectionPoint): a point where two
//! lines meet. Each line runs through an earlier point (or `Origin`) at a
//! slope or an angle, or through two earlier points (a link's line). The
//! slopes and angles take numbers, parameters and expressions like any
//! rule value. The corridor works the point out at every section
//! (`corridor::Rule::Intersection`); lines that do not meet leave it out,
//! with the reason.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::{Mark, ParamValue, PointEdit, PointTemplate, RuleTemplate, Subassembly};
use crate::corridor::{CrossLine, ORIGIN};
use crate::{err, Result};

/// One line of an Intersection rule. Slopes are percent outwards (rise
/// over run, as the other rules read them), angles degrees from the
/// outward horizontal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "by", deny_unknown_fields)]
pub enum IntersectLine {
    Slope { point: String, slope: ParamValue },
    Angle { point: String, angle: ParamValue },
    /// Through two points: a link's line when they are its ends.
    Points { from: String, to: String },
}

/// How a line of an Intersection is given, for a picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineBy {
    Slope,
    Angle,
    Points,
}

impl LineBy {
    pub const ALL: [Self; 3] = [Self::Slope, Self::Angle, Self::Points];

    pub fn label(self) -> &'static str {
        match self {
            Self::Slope => "Point and slope",
            Self::Angle => "Point and angle",
            Self::Points => "Through two points",
        }
    }
}

impl IntersectLine {
    pub fn by(&self) -> LineBy {
        match self {
            Self::Slope { .. } => LineBy::Slope,
            Self::Angle { .. } => LineBy::Angle,
            Self::Points { .. } => LineBy::Points,
        }
    }

    /// The points the line reads, in order.
    pub fn points(&self) -> Vec<&str> {
        match self {
            Self::Slope { point, .. } | Self::Angle { point, .. } => vec![point.as_str()],
            Self::Points { from, to } => vec![from.as_str(), to.as_str()],
        }
    }

    /// The point names, to change in place.
    pub fn points_mut(&mut self) -> Vec<&mut String> {
        match self {
            Self::Slope { point, .. } | Self::Angle { point, .. } => vec![point],
            Self::Points { from, to } => vec![from, to],
        }
    }

    /// Its slope or angle, if it has one.
    pub fn value(&self) -> Option<&ParamValue> {
        match self {
            Self::Slope { slope, .. } => Some(slope),
            Self::Angle { angle, .. } => Some(angle),
            Self::Points { .. } => None,
        }
    }

    fn value_mut(&mut self) -> Option<&mut ParamValue> {
        match self {
            Self::Slope { slope, .. } => Some(slope),
            Self::Angle { angle, .. } => Some(angle),
            Self::Points { .. } => None,
        }
    }

    /// The line as the corridor reads it, with its value worked out.
    pub(super) fn resolved(&self, v: impl Fn(&ParamValue) -> Result<f64>) -> Result<CrossLine> {
        Ok(match self {
            Self::Slope { point, slope } => CrossLine::Slope { point: point.clone(), slope: v(slope)? },
            Self::Angle { point, angle } => CrossLine::Angle { point: point.clone(), angle: v(angle)? },
            Self::Points { from, to } => CrossLine::Points { from: from.clone(), to: to.clone() },
        })
    }

    /// The line given another way, through the same place where it can:
    /// `placed` gives a point's place, to work a slope or an angle out
    /// from the second point of a two-point line, and a second point for a
    /// line given by a slope (the first earlier point not on its point).
    pub fn switched(&self, by: LineBy, placed: &dyn Fn(&str) -> Option<(f64, f64)>, earlier: &[String]) -> Self {
        let first = self.points()[0].to_owned();
        // The line's direction, (dx, dy), where it is known.
        let dir = match self {
            Self::Slope { slope: ParamValue::Number(s), .. } => Some((1.0, s / 100.0)),
            Self::Angle { angle: ParamValue::Number(a), .. } => Some((a.to_radians().cos(), a.to_radians().sin())),
            Self::Points { from, to } => placed(from).zip(placed(to)).map(|(p, q)| (q.0 - p.0, q.1 - p.1)),
            _ => None,
        };
        match by {
            LineBy::Slope => {
                let slope = dir.filter(|d| d.0.abs() > 1e-12).map_or(0.0, |d| d.1 / d.0 * 100.0);
                Self::Slope { point: first, slope: num(slope) }
            }
            LineBy::Angle => {
                let angle = dir.map_or(0.0, |d| d.1.atan2(d.0).to_degrees().rem_euclid(180.0));
                Self::Angle { point: first, angle: num(angle) }
            }
            LineBy::Points => {
                if let Self::Points { .. } = self {
                    return self.clone();
                }
                // A second point on the line, where an earlier one lies on
                // it; else the next earlier point.
                let at = placed(&first);
                let on_line = |name: &str| match (at, dir, placed(name)) {
                    (Some(p), Some(d), Some(q)) => {
                        let len = d.0.hypot(d.1);
                        len > 1e-12 && ((q.0 - p.0) * d.1 - (q.1 - p.1) * d.0).abs() / len <= 1e-6 && (q.0 - p.0).hypot(q.1 - p.1) > 1e-9
                    }
                    _ => false,
                };
                let to = earlier
                    .iter()
                    .find(|n| **n != first && on_line(n))
                    .or_else(|| earlier.iter().find(|n| **n != first))
                    .cloned()
                    .unwrap_or_else(|| ORIGIN.to_owned());
                Self::Points { from: first, to }
            }
        }
    }
}

fn num(v: f64) -> ParamValue {
    let v = (v * 1e9).round() / 1e9;
    ParamValue::Number(if v == 0.0 { 0.0 } else { v })
}

/// The line through `p` and `q` as a slope (or an angle when vertical).
fn line_through(point: &str, p: (f64, f64), q: (f64, f64)) -> IntersectLine {
    let (dx, dy) = (q.0 - p.0, q.1 - p.1);
    if dx.abs() <= super::MERGE_TOLERANCE {
        IntersectLine::Angle { point: point.to_owned(), angle: num(90.0) }
    } else {
        IntersectLine::Slope { point: point.to_owned(), slope: num(dy / dx * 100.0) }
    }
}

impl RuleTemplate {
    /// The points an Intersection rule's lines go through (none for the
    /// other rules).
    pub fn points_read(&self) -> Vec<&str> {
        match self {
            Self::Intersection { a, b } => a.points().into_iter().chain(b.points()).collect(),
            _ => Vec::new(),
        }
    }

    /// Rename a point the rule's lines go through. Returns whether any did.
    pub fn rename_point(&mut self, old: &str, new: &str) -> bool {
        let Self::Intersection { a, b } = self else { return false };
        let mut changed = false;
        for name in a.points_mut().into_iter().chain(b.points_mut()) {
            if name == old {
                *name = new.to_owned();
                changed = true;
            }
        }
        changed
    }

    /// The rule with `values` in place of its own, in the order of
    /// [`Self::values`], keeping what is not a value (an Intersection's
    /// points). `None` when the count is not the rule's.
    pub fn with_values(&self, values: Vec<ParamValue>) -> Option<Self> {
        match self {
            Self::Intersection { a, b } => {
                if values.len() != self.values().len() {
                    return None;
                }
                let (mut a, mut b) = (a.clone(), b.clone());
                let mut v = values.into_iter();
                for slot in [a.value_mut(), b.value_mut()].into_iter().flatten() {
                    *slot = v.next()?;
                }
                Some(Self::Intersection { a, b })
            }
            _ => Self::from_values(self.kind(), values),
        }
    }
}

impl Subassembly {
    /// An Intersection rule that keeps point `index` where the bones place
    /// it: one line through its start (`from`, the origin when none) and
    /// the point, the other through the nearest earlier point off that
    /// line and the point. `None` when the point has no fixed place, or no
    /// earlier point lies off the first line.
    pub(super) fn intersection_through(&self, index: usize, from: Option<&str>) -> Option<RuleTemplate> {
        let bones = self.bones().ok()?;
        let at = bones.get(&self.points[index].name)?;
        let start = from.unwrap_or(ORIGIN);
        let p = bones.get(start)?;
        if (at.0 - p.0).hypot(at.1 - p.1) <= super::MERGE_TOLERANCE {
            return None;
        }
        let a = line_through(start, p, at);
        // The other line: an earlier point off the first line, nearest the
        // point first.
        let (dx, dy) = (at.0 - p.0, at.1 - p.1);
        let len = dx.hypot(dy);
        let mut others: Vec<(&str, (f64, f64))> = std::iter::once(ORIGIN)
            .chain(self.points[..index].iter().map(|q| q.name.as_str()))
            .filter(|n| *n != start)
            .filter_map(|n| bones.get(n).map(|q| (n, q)))
            .filter(|(_, q)| ((q.0 - p.0) * dy - (q.1 - p.1) * dx).abs() / len > super::MERGE_TOLERANCE)
            .collect();
        others.sort_by(|x, y| (x.1 .0 - at.0).hypot(x.1 .1 - at.1).total_cmp(&(y.1 .0 - at.0).hypot(y.1 .1 - at.1)));
        let (name, q) = *others.first()?;
        Some(RuleTemplate::Intersection { a, b: line_through(name, q, at) })
    }

    /// A new point where the lines of links `first` and `second` (numbers
    /// from 1) meet, named the first free `P<n>` (`AP<n>` when
    /// `auxiliary`) and put last in the file, starting from the first
    /// link's start. Refused when the lines do not meet, with the reason.
    pub fn add_intersection(&self, first: usize, second: usize, auxiliary: bool) -> Result<PointEdit> {
        let link = |n: usize| match n.checked_sub(1).and_then(|i| self.links.get(i)) {
            Some(l) => Ok(l),
            None => err(format!("Subassembly '{}' has no link {n}", self.name)),
        };
        let (a, b) = (link(first)?, link(second)?);
        if first == second {
            return err("Pick two different links: a point is where their lines meet");
        }
        let name = if auxiliary { self.free_aux_point_name() } else { self.free_point_name() };
        let from = (a.from != ORIGIN).then(|| a.from.clone());
        let rule = RuleTemplate::Intersection {
            a: IntersectLine::Points { from: a.from.clone(), to: a.to.clone() },
            b: IntersectLine::Points { from: b.from.clone(), to: b.to.clone() },
        };
        let mut sub = self.clone();
        sub.points.push(PointTemplate { rme: Vec::new(),
            name: name.clone(),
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
            auxiliary,
        });
        let bones = sub.bones()?;
        if let Some((_, why)) = bones.missed.iter().find(|(n, _)| *n == name) {
            return err(format!("Links {first} and {second} give no point: {why}"));
        }
        if bones.get(&name).is_none() {
            return err(format!("Links {first} and {second} give no point without a ground: one of their points is placed by the ground"));
        }
        Ok(PointEdit { sub, notes: Vec::new(), added: Some(name) })
    }

    /// Check an Intersection's lines: each point named is the origin or a
    /// point earlier in the file (`index` is the point's place).
    pub(super) fn check_intersection(&self, index: usize, point: &str, rule: &RuleTemplate) -> Result<()> {
        for name in rule.points_read() {
            if name == ORIGIN {
                continue;
            }
            match self.points.iter().position(|q| q.name == name) {
                Some(j) if j < index => {}
                Some(_) => {
                    return err(format!(
                        "Point '{point}' meets a line through '{name}', which comes later in the file; a line can go only through earlier points"
                    ))
                }
                None => return err(format!("Point '{point}' meets a line through '{name}', which is not a point of this piece")),
            }
        }
        if let RuleTemplate::Intersection { a, b } = rule {
            for line in [a, b] {
                if let IntersectLine::Points { from, to } = line {
                    if from == to {
                        return err(format!("Point '{point}': a line through two points needs two different points ('{from}' twice)"));
                    }
                }
            }
        }
        Ok(())
    }
}

/// The values of an Intersection worked out with these parameters, for a
/// caller with a map.
pub(super) fn resolve_lines(a: &IntersectLine, b: &IntersectLine, parameters: &HashMap<&str, f64>, point: &str) -> Result<(CrossLine, CrossLine)> {
    let v = |x: &ParamValue| x.value(parameters, point);
    Ok((a.resolved(v)?, b.resolved(v)?))
}
