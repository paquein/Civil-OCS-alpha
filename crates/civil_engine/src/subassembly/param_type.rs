// SPDX-License-Identifier: LGPL-2.1-or-later
//! Subassembly Parameter types: Civil 3D Subassembly Composer's input
//! parameter types (Double, Integer, Boolean, String, Enumeration, Side).
//!
//! A [`Parameter`] says its [`ParamType`]; the value stays a
//! [`ParameterValue`] (a number or expression, `true`/`false`, or text), so
//! old files of plain numbers load and write unchanged. Every type reads as
//! a number where arithmetic needs one (Yes/No 1 or 0, Side left -1, right 1,
//! none 0, Choice its position from 0, Text 0); conditions compare a Text or
//! Choice with words (`CurbType = Mountable`), a Yes/No with `true`/`false`
//! and a Side with `left`/`right`/`none` (see `check_condition`).

use serde::{Deserialize, Serialize};

use super::{Parameter, ParameterValue};

/// Civil 3D Subassembly Composer's input parameter types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ParamType {
    /// A Double, possibly an expression over the other parameters.
    #[default]
    Number,
    /// A whole number.
    Integer,
    /// Yes/No (Boolean): 1 or 0 in arithmetic, `true`/`false` in conditions.
    YesNo,
    /// A String; compared with `=` / `!=` in conditions.
    Text,
    /// An Enumeration: one of a named list of values.
    Choice,
    /// Left, Right or None: -1, 1 or 0, compared with `left`/`right`/`none`.
    Side,
}

impl ParamType {
    pub const ALL: [ParamType; 6] = [Self::Number, Self::Integer, Self::YesNo, Self::Text, Self::Choice, Self::Side];

    pub fn is_number(&self) -> bool {
        *self == Self::Number
    }

    /// The name the composer shows.
    pub fn label(self) -> &'static str {
        match self {
            Self::Number => "Number",
            Self::Integer => "Integer",
            Self::YesNo => "Yes/No",
            Self::Text => "Text",
            Self::Choice => "Choice",
            Self::Side => "Side",
        }
    }

    /// Whether the value is a number or an expression over numbers.
    pub fn numeric(self) -> bool {
        matches!(self, Self::Number | Self::Integer)
    }
}

/// What a Number parameter measures (Civil 3D's Double with a unit). A
/// label only: values are stored as today (a slope in %).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum NumberUnit {
    #[default]
    None,
    Distance,
    Slope,
    Angle,
}

impl NumberUnit {
    pub const ALL: [NumberUnit; 4] = [Self::None, Self::Distance, Self::Slope, Self::Angle];

    pub fn is_none(&self) -> bool {
        *self == Self::None
    }

    /// The unit's short label (`m`, `%`, `deg`; `-` for none).
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "-",
            Self::Distance => "m",
            Self::Slope => "%",
            Self::Angle => "deg",
        }
    }
}

/// A Side parameter's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideValue {
    Left,
    Right,
    None,
}

impl SideValue {
    pub const ALL: [SideValue; 3] = [Self::Left, Self::Right, Self::None];

    /// `Left`, `Right` or `None`, any case.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "none" => Some(Self::None),
            _ => None,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Right => "Right",
            Self::None => "None",
        }
    }

    /// As a condition reads `side`: left -1, right 1, none 0.
    pub fn number(self) -> f64 {
        match self {
            Self::Left => -1.0,
            Self::Right => 1.0,
            Self::None => 0.0,
        }
    }
}

/// A Yes/No word: `true`/`false`, `yes`/`no` (any case).
pub fn yes_no_word(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" => Some(true),
        "false" | "no" => Some(false),
        _ => None,
    }
}

/// A value's text: an expression's text, a number written out, a Yes/No
/// as `true`/`false`.
fn text_of(value: &ParameterValue) -> String {
    match value {
        ParameterValue::Expression(t) => t.trim().to_owned(),
        ParameterValue::Number(n) => format!("{n}"),
        ParameterValue::Bool(b) => format!("{b}"),
    }
}

impl Parameter {
    /// A Number parameter (no unit) with `value`.
    pub fn new(name: impl Into<String>, value: impl Into<ParameterValue>) -> Self {
        Self { name: name.into(), kind: ParamType::Number, unit: NumberUnit::None, choices: Vec::new(), value: value.into() }
    }

    /// A parameter of `kind` with `value` (and `choices` for a Choice).
    pub fn typed(name: impl Into<String>, kind: ParamType, value: impl Into<ParameterValue>, choices: Vec<String>) -> Self {
        Self { name: name.into(), kind, unit: NumberUnit::None, choices, value: value.into() }
    }

    /// Whether the value is an expression naming `name` (only a Number or
    /// Integer is an expression; a Text's words are not names).
    pub fn uses(&self, name: &str) -> bool {
        self.kind.numeric() && self.value.uses(name)
    }

    /// Follow a rename through the value's expression (a Number or Integer
    /// only; a Text, Choice or Side value is left as written).
    pub fn follow_rename(&mut self, old: &str, new: &str) {
        if self.kind.numeric() {
            self.value.follow_rename(old, new);
        }
    }

    /// The number `value` reads as for this definition, or why it cannot:
    /// Yes/No 1 or 0, Side left -1, right 1, none 0, Choice its position
    /// (from 0) in the list, Text 0. `None` for a Number or Integer whose
    /// value is an expression (the resolver works it out).
    pub fn typed_number(&self, value: &ParameterValue) -> Option<std::result::Result<f64, String>> {
        let name = &self.name;
        Some(match self.kind {
            ParamType::Number | ParamType::Integer => match value {
                ParameterValue::Number(v) if self.kind == ParamType::Integer && v.fract() != 0.0 => {
                    Err(format!("Parameter '{name}' is an Integer, but {v} is not a whole number"))
                }
                ParameterValue::Number(v) => Ok(*v),
                ParameterValue::Bool(b) => Err(format!("Parameter '{name}' is a number, but its value is '{b}'")),
                ParameterValue::Expression(_) => return None,
            },
            ParamType::YesNo => match value {
                ParameterValue::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
                ParameterValue::Number(v) if *v == 0.0 || *v == 1.0 => Ok(*v),
                other => match yes_no_word(&text_of(other)) {
                    Some(b) => Ok(if b { 1.0 } else { 0.0 }),
                    None => Err(format!("Parameter '{name}' is Yes/No, but its value is '{}'", text_of(other))),
                },
            },
            ParamType::Text => Ok(0.0),
            ParamType::Choice => {
                let t = text_of(value);
                if self.choices.is_empty() {
                    Err(format!("Parameter '{name}' is a Choice with no choices"))
                } else {
                    match self.choices.iter().position(|c| c.trim().eq_ignore_ascii_case(&t)) {
                        Some(i) => Ok(i as f64),
                        None => Err(format!("Parameter '{name}': '{t}' is not one of its choices ({})", self.choices.join(", "))),
                    }
                }
            }
            ParamType::Side => match SideValue::parse(&text_of(value)) {
                Some(side) => Ok(side.number()),
                None => Err(format!("Parameter '{name}' is a Side, but '{}' is not Left, Right or None", text_of(value))),
            },
        })
    }

    /// The text `value` reads as for a Text or Choice definition (a Choice
    /// spelled as its list spells it), for conditions; `None` otherwise.
    pub fn typed_text(&self, value: &ParameterValue) -> Option<String> {
        let t = text_of(value);
        match self.kind {
            ParamType::Text => Some(t),
            ParamType::Choice => Some(self.choices.iter().find(|c| c.trim().eq_ignore_ascii_case(&t)).map(|c| c.trim().to_owned()).unwrap_or(t)),
            _ => None,
        }
    }

    /// The definition's own checks: a Choice has choices, none blank or
    /// listed twice, and its value is one of them; a Yes/No, Side or
    /// Integer value reads as its type.
    pub fn type_problem(&self) -> Option<String> {
        if self.kind == ParamType::Choice {
            for (i, c) in self.choices.iter().enumerate() {
                if c.trim().is_empty() {
                    return Some(format!("Parameter '{}' has a blank choice", self.name));
                }
                if self.choices[..i].iter().any(|d| d.trim().eq_ignore_ascii_case(c.trim())) {
                    return Some(format!("Parameter '{}' lists the choice '{c}' twice", self.name));
                }
            }
        }
        if !self.choices.is_empty() && self.kind != ParamType::Choice {
            return Some(format!("Parameter '{}' has choices but is not a Choice", self.name));
        }
        match self.typed_number(&self.value) {
            Some(Err(e)) => Some(e),
            _ => None,
        }
    }

    /// `value` as the composer shows it for this type: Yes/No as `Yes` or
    /// `No`, a Side as `Left`/`Right`/`None`, a Choice as its list spells
    /// it, a number or expression as written.
    pub fn shown(&self, value: &ParameterValue) -> String {
        match self.kind {
            ParamType::YesNo => match self.typed_number(value) {
                Some(Ok(n)) => if n != 0.0 { "Yes" } else { "No" }.to_owned(),
                _ => text_of(value),
            },
            ParamType::Side => SideValue::parse(&text_of(value)).map_or_else(|| text_of(value), |s| s.word().to_owned()),
            ParamType::Text | ParamType::Choice => self.typed_text(value).unwrap_or_default(),
            ParamType::Number | ParamType::Integer => value.to_string(),
        }
    }

    /// The value a user typed into a cell, read for this type: Yes/No from
    /// `yes`/`no`/`true`/`false`/`1`/`0`, a number or an expression for a
    /// Number or Integer, the text itself otherwise. `None` when it does
    /// not read (a Yes/No of `maybe`).
    pub fn parse_value(&self, typed: &str) -> Option<ParameterValue> {
        let t = typed.trim();
        match self.kind {
            ParamType::Number | ParamType::Integer => {
                if t.is_empty() {
                    return None;
                }
                Some(t.parse::<f64>().map_or_else(|_| ParameterValue::Expression(t.to_owned()), ParameterValue::Number))
            }
            ParamType::YesNo => match t {
                "1" => Some(ParameterValue::Bool(true)),
                "0" => Some(ParameterValue::Bool(false)),
                _ => yes_no_word(t).map(ParameterValue::Bool),
            },
            ParamType::Side => SideValue::parse(t).map(|s| ParameterValue::Expression(s.word().to_owned())),
            ParamType::Choice => self.choices.iter().find(|c| c.trim().eq_ignore_ascii_case(t)).map(|c| ParameterValue::Expression(c.trim().to_owned())),
            ParamType::Text => Some(ParameterValue::Expression(typed.to_owned())),
        }
    }

    /// A corridor region override typed for this parameter: a finite number
    /// for a Number (a whole one for an Integer), else as
    /// [`Self::parse_value`] reads it. The error says what it should be.
    pub fn read_override(&self, typed: &str) -> std::result::Result<ParameterValue, String> {
        let t = typed.trim();
        if self.kind.numeric() {
            return match t.parse::<f64>() {
                Ok(v) if v.is_finite() && (self.kind == ParamType::Number || v.fract() == 0.0) => Ok(ParameterValue::Number(v)),
                _ if self.kind == ParamType::Integer => Err(format!("'{t}' is not a whole number for {}", self.name)),
                _ => Err(format!("'{t}' is not a number for {}", self.name)),
            };
        }
        let value = self.parse_value(t).ok_or_else(|| format!("'{t}' is not a {} value for {} ({})", self.kind.label(), self.name, self.condition_words().join(", ")))?;
        match self.typed_number(&value) {
            Some(Err(e)) => Err(e),
            _ => Ok(value),
        }
    }

    /// The words a condition may compare this parameter with: a Choice's
    /// list, `true`/`false` for a Yes/No, `left`/`right`/`none` for a Side;
    /// empty for the others.
    pub fn condition_words(&self) -> Vec<String> {
        match self.kind {
            ParamType::Choice => self.choices.iter().map(|c| c.trim().to_owned()).collect(),
            ParamType::YesNo => vec!["true".into(), "false".into()],
            ParamType::Side => vec!["left".into(), "right".into(), "none".into()],
            _ => Vec::new(),
        }
    }

    /// This parameter changed to `kind`, its value carried over where it
    /// reads and a default otherwise: a Choice starts with two choices and
    /// the first, a Side with Right, a Yes/No with No.
    pub fn retyped(&self, kind: ParamType) -> Parameter {
        let mut out = self.clone();
        out.kind = kind;
        let number = match self.typed_number(&self.value) {
            Some(Ok(n)) if self.kind.numeric() || self.kind == ParamType::YesNo => Some(n),
            _ => None,
        };
        out.value = match kind {
            ParamType::Number if self.kind.numeric() => self.value.clone(),
            ParamType::Number => ParameterValue::Number(number.unwrap_or(0.0)),
            ParamType::Integer => ParameterValue::Number(number.map_or(0.0, f64::round)),
            ParamType::YesNo => ParameterValue::Bool(number.is_some_and(|n| n != 0.0)),
            ParamType::Text => ParameterValue::Expression(text_of(&self.value)),
            ParamType::Choice => {
                if out.choices.is_empty() {
                    out.choices = vec!["Choice1".to_owned(), "Choice2".to_owned()];
                }
                ParameterValue::Expression(out.choices[0].clone())
            }
            ParamType::Side => ParameterValue::Expression("Right".to_owned()),
        };
        if kind != ParamType::Choice {
            out.choices.clear();
        }
        if kind != ParamType::Number {
            out.unit = NumberUnit::None;
        }
        out
    }
}
