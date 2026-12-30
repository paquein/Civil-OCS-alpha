// SPDX-License-Identifier: LGPL-2.1-or-later
//! Rule values that are expressions (`Width-0.1`, `P4.Y - 0.13`). The text
//! sits where a parameter's name does ([`ParamValue::Name`]), so a file with
//! plain numbers and names reads and writes as before. The reader is the
//! PKT one (`crate::pkt::expr`): `+ - * /`, parentheses, unary signs,
//! `abs`, `sqrt`, `min`, `max`, `if`, numbers, and the piece's Subassembly
//! Parameters (any case).
//!
//! An expression may also read a point placed earlier in the file, or
//! `Origin`: `P4.X` (or `P4.Offset`), metres outwards from the piece's
//! origin, and `P4.Y` (or `P4.Elevation`), metres above it. Such a value is
//! worked out at each section, after the points it reads are placed
//! (`corridor::ValueExpr`), so it follows a point that moves with a slope,
//! a target or superelevation.

use std::collections::HashMap;

use super::{parameter_like, ParamValue, PointTemplate, RuleKind, RuleTemplate, Subassembly};
use crate::corridor::{Condition, Rule, ValueExpr, ORIGIN, VALUE_ATTRIBUTES};
use crate::pkt::expr;
use crate::{err, Result};

/// A rule value that waits for the points it reads.
#[derive(Debug, Clone)]
pub(super) struct LaterValue {
    /// Its place among the rule template's values.
    pub(super) index: usize,
    /// Its place among the placed rule's numbers, and the factor to it.
    pub(super) field: usize,
    pub(super) scale: f64,
    pub(super) text: String,
    pub(super) params: Vec<(String, f64)>,
    /// The name as written and the file's point it means; `Origin` is
    /// always bound.
    pub(super) points: Vec<(String, String)>,
}

impl LaterValue {
    /// As the corridor reads it, with each point named by `placed`.
    pub(super) fn placed(&self, placed: impl Fn(&str) -> String) -> ValueExpr {
        ValueExpr {
            field: self.field,
            scale: self.scale,
            expr: Condition {
                text: self.text.clone(),
                params: self.params.clone(),
                points: self.points.iter().map(|(written, local)| (written.clone(), placed(local))).collect(),
                targets: Vec::new(),
                found: Vec::new(),
            },
        }
    }
}

/// A parameter's value by the name as written: exact, else ignoring case.
pub(super) fn parameter_value(parameters: &HashMap<&str, f64>, name: &str) -> Option<f64> {
    parameters.get(name).copied().or_else(|| parameters.iter().find(|(have, _)| have.eq_ignore_ascii_case(name)).map(|(_, v)| *v))
}

/// The text of a value that is neither a number nor one (signed) name.
fn expression_text(value: &ParamValue) -> Option<&str> {
    let ParamValue::Name(text) = value else { return None };
    let text = text.trim();
    if text.parse::<f64>().is_ok() {
        return None;
    }
    let name = text.strip_prefix(['-', '+']).unwrap_or(text);
    let plain = !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_');
    (!plain).then_some(text)
}

impl ParamValue {
    /// Whether the value is an expression: not a number, not one name.
    pub fn is_expression(&self) -> bool {
        expression_text(self).is_some()
    }

    /// Whether an expression reads the Subassembly Parameter `name` (any
    /// case). A plain name is the caller's to compare.
    pub fn expression_reads(&self, name: &str) -> bool {
        expression_text(self).is_some_and(|text| expr::condition_name_spans(text).into_iter().any(|span| text[span].eq_ignore_ascii_case(name)))
    }

    /// Whether an expression reads point `point` (`P4.Y`).
    pub fn reads_point(&self, point: &str) -> bool {
        expression_text(self).is_some_and(|text| {
            expr::condition_name_spans(text)
                .into_iter()
                .any(|span| text[span].rsplit_once('.').is_some_and(|(base, _)| base.eq_ignore_ascii_case(point)))
        })
    }

    /// Follow a rename through an expression: a Subassembly Parameter's
    /// (`point: false`) or a point's (`point: true`, the part before the
    /// dot). Returns whether the text changed.
    pub fn follow_rename(&mut self, old: &str, new: &str, point: bool) -> bool {
        let Some(text) = expression_text(self).map(str::to_owned) else { return false };
        let mut updated = String::with_capacity(text.len());
        let mut last = 0;
        for span in expr::condition_name_spans(&text) {
            let word = &text[span.clone()];
            let end = match (point, word.rsplit_once('.')) {
                (true, Some((base, _))) if base.eq_ignore_ascii_case(old) => span.start + base.len(),
                (false, None) if word.eq_ignore_ascii_case(old) => span.end,
                _ => continue,
            };
            updated.push_str(&text[last..span.start]);
            updated.push_str(new);
            last = end;
        }
        if last == 0 {
            return false;
        }
        updated.push_str(&text[last..]);
        *self = Self::Name(updated);
        true
    }
}

/// Whether `text` reads as a rule value expression, by its syntax alone.
pub fn check_value_syntax(text: &str) -> Result<()> {
    expr::check_condition_syntax(text).map_err(|e| crate::Error(e.0.replace("the condition", "the value")))
}

impl RuleTemplate {
    /// Where the template's `index`-th value goes in the placed rule's
    /// numbers, and the factor to it: a depth is held as a ΔY downwards.
    fn field_of(&self, index: usize) -> (usize, f64) {
        match self.kind() {
            RuleKind::Depth => (1, -1.0),
            _ => (index, 1.0),
        }
    }
}

impl Subassembly {
    /// The point's rule with its numbers, and the values that must wait for
    /// other points (with a stand-in number in the rule). `index` is the
    /// point's place in the file: a value may read only points before it.
    pub(super) fn resolve_rule(&self, index: usize, p: &PointTemplate, parameters: &HashMap<&str, f64>) -> Result<(Rule, Vec<LaterValue>)> {
        let mut later = Vec::new();
        let mut stand_in: Vec<ParamValue> = Vec::new();
        for (i, value) in p.rule.values().into_iter().enumerate() {
            match self.later_value(index, &p.name, value, parameters)? {
                Some(mut found) => {
                    found.index = i;
                    (found.field, found.scale) = p.rule.field_of(i);
                    later.push(found);
                    stand_in.push(ParamValue::Number(1.0));
                }
                None => stand_in.push(value.clone()),
            }
        }
        if later.is_empty() {
            return Ok((p.rule.rule(parameters, &p.name)?, later));
        }
        let template = p.rule.with_values(stand_in).expect("the rule's own count");
        Ok((template.rule(parameters, &p.name)?, later))
    }

    /// `value` as one that waits for points, when it reads any.
    fn later_value(&self, index: usize, point: &str, value: &ParamValue, parameters: &HashMap<&str, f64>) -> Result<Option<LaterValue>> {
        let Some(text) = expression_text(value) else { return Ok(None) };
        // A parameter may have a dot in its name; it is then no point reading.
        let sign_less = text.strip_prefix(['-', '+']).unwrap_or(text);
        if parameter_value(parameters, sign_less).is_some() {
            return Ok(None);
        }
        let names = expr::condition_names(text);
        if !names.iter().any(|name| name.contains('.')) {
            return Ok(None);
        }
        let fail = |what: String| -> Result<Option<LaterValue>> { err(format!("Point '{point}', value '{text}': {what}")) };
        if let Err(e) = check_value_syntax(text) {
            return fail(e.0);
        }
        let mut found = LaterValue {
            index: 0,
            field: 0,
            scale: 1.0,
            text: text.to_owned(),
            params: Vec::new(),
            points: vec![(ORIGIN.to_owned(), ORIGIN.to_owned())],
        };
        for name in names {
            let Some((base, attr)) = name.rsplit_once('.') else {
                match parameter_value(parameters, name) {
                    Some(v) => found.params.push((name.to_owned(), v)),
                    None => {
                        let hint = parameter_like(&self.parameters, name).map(|near| format!(" Did you mean {near}?")).unwrap_or_default();
                        return fail(format!("'{name}' is not a Subassembly Parameter of this piece.{hint}"));
                    }
                }
                continue;
            };
            if !VALUE_ATTRIBUTES.contains(&attr.to_ascii_uppercase().as_str()) {
                return fail(format!("'{name}' is not a point reading; use .X or .Y (or .Offset, .Elevation)"));
            }
            if base.eq_ignore_ascii_case(ORIGIN) {
                if base != ORIGIN {
                    found.points.push((base.to_owned(), ORIGIN.to_owned()));
                }
                continue;
            }
            let at = self
                .points
                .iter()
                .position(|q| q.name == base)
                .or_else(|| self.points.iter().position(|q| q.name.eq_ignore_ascii_case(base)));
            match at {
                Some(j) if j < index => {
                    if !found.points.iter().any(|(written, _)| written == base) {
                        found.points.push((base.to_owned(), self.points[j].name.clone()));
                    }
                }
                Some(_) => {
                    return fail(format!(
                        "'{name}' reads point '{base}', which is not placed before '{point}'; a value can read only points earlier in the file"
                    ))
                }
                None => return fail(format!("'{name}' names '{base}', which is not a point of this piece")),
            }
        }
        Ok(Some(found))
    }

    /// What the `index`-th value of `point`'s rule comes to now, with the
    /// file's own parameter values and the bones as placed: the number
    /// behind a name or an expression, for the composer's hint.
    pub fn rule_value_now(&self, point: &str, index: usize) -> Result<f64> {
        let Some(at) = self.points.iter().position(|p| p.name == point) else {
            return err(format!("Subassembly '{}' has no point '{point}'", self.name));
        };
        let parameters = self.parameters_by_name(&[])?;
        let template = &self.points[at];
        let (_, later) = self.resolve_rule(at, template, &parameters)?;
        let values = template.rule.values();
        let Some(value) = values.get(index) else { return err(format!("Point '{point}' has no value {}", index + 1)) };
        let Some(found) = later.iter().find(|l| l.index == index) else {
            return value.value(&parameters, point);
        };
        let bones = self.bones()?;
        let placed: HashMap<&str, (f64, f64)> = bones.points.iter().map(|(name, x, y)| (name.as_str(), (*x, *y))).collect();
        let mut expr = found.placed(str::to_owned);
        expr.scale = 1.0;
        match expr.value(point, 1.0, &placed)? {
            Some(v) => Ok(v),
            None => err(format!("Point '{point}', value '{}': a point it reads has no place without a ground", found.text)),
        }
    }
}
