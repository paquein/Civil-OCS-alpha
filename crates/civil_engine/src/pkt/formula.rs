// SPDX-License-Identifier: GPL-3.0-or-later
//! Civil 3D formulas kept as the composer's value expressions.
//!
//! [`translate`] rewrites a PKT formula (`P4.Y - 0.13`,
//! `Math.Abs(AP1.Y)`, `P1.DistanceTo("P2")`) into the text a rule value
//! holds (`subassembly/value_expr.rs`), or says why it cannot. The rest is
//! the text arithmetic the importer needs on such a value: a sign change,
//! a grade turned into the composer's percent, and the left-side mirror.
//!
//! The text is in the workflow's own frame until [`mirror`] runs: a left
//! PKT's `P4.X` is negative there, as Civil 3D gives it.

use std::collections::HashMap;

use super::{expr, ParamKind, Params};

/// The points an expression may read where it is written: those bound
/// before it in document order, but not the point being made.
pub(super) struct Names<'a> {
    /// Point name as written (lower-case) → the point's name in the file.
    pub(super) latest: Option<&'a HashMap<String, String>>,
    pub(super) own: &'a str,
}

impl Names<'_> {
    /// No point can be read (a value that must be a number now).
    pub(super) const NONE: Names<'static> = Names { latest: None, own: "" };

    fn point(&self, raw: &str) -> Result<String, String> {
        if raw.eq_ignore_ascii_case(crate::corridor::ORIGIN) {
            return Ok(crate::corridor::ORIGIN.to_owned());
        }
        let Some(name) = self.latest.and_then(|m| m.get(&raw.to_lowercase())) else {
            return Err(format!("it reads '{raw}', which is not a point placed before it"));
        };
        if name == self.own {
            return Err(format!("it reads its own point '{raw}'"));
        }
        if !is_atom(name) || name.contains('.') {
            return Err(format!("it reads point '{name}', whose name an expression cannot write"));
        }
        Ok(name.clone())
    }
}

/// `inner` (a formula without its brackets) in the composer's syntax, or
/// the reason the composer's value model cannot hold it.
///
/// Slope and grade parameters are stored in percent (`-grade × 100`), so
/// one read inside a formula is written `(Name/-100)`: the text then works
/// out to Civil 3D's number with the stored values.
pub(super) fn translate(inner: &str, params: &Params, names: &Names<'_>) -> Result<String, String> {
    let bytes = inner.as_bytes();
    let mut out = String::with_capacity(inner.len());
    let mut at = 0;
    while at < bytes.len() {
        let c = bytes[at];
        if c.is_ascii_whitespace() || matches!(c, b'+' | b'-' | b'*' | b'/' | b'(' | b')' | b',') {
            out.push(c as char);
            at += 1;
        } else if c.is_ascii_digit() || c == b'.' {
            let start = at;
            while at < bytes.len() && (bytes[at].is_ascii_digit() || bytes[at] == b'.') {
                at += 1;
            }
            out.push_str(&inner[start..at]);
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let mut words: Vec<&str> = Vec::new();
            loop {
                let start = at;
                while at < bytes.len() && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'_') {
                    at += 1;
                }
                words.push(&inner[start..at]);
                if bytes.get(at) == Some(&b'.') && bytes.get(at + 1).is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') {
                    at += 1;
                } else {
                    break;
                }
            }
            let called = inner[at..].trim_start().starts_with('(');
            match words.as_slice() {
                [math, f] if math.eq_ignore_ascii_case("Math") => match f.to_ascii_lowercase().as_str() {
                    f @ ("abs" | "min" | "max" | "sqrt") if called => out.push_str(f),
                    "pi" if !called => out.push_str("3.141592653589793"),
                    _ => return Err(format!("it uses 'Math.{f}', which the composer has no function for")),
                },
                [name] if called => return Err(format!("it calls '{name}', which the composer has no function for")),
                [name] => match params.canonical(name).map(|n| (params.kind(&n), n)) {
                    Some((Some(ParamKind::Length), n)) => out.push_str(&n),
                    Some((Some(ParamKind::Grade | ParamKind::Slope), n)) => out.push_str(&format!("({n}/-100)")),
                    Some((Some(ParamKind::Offset | ParamKind::Elevation | ParamKind::Surface), n)) => {
                        return Err(format!("it reads the target '{n}', which a value cannot read"))
                    }
                    Some((_, n)) => return Err(format!("it reads '{n}', which is not a number parameter")),
                    None => return Err(format!("it reads '{name}', which is not a parameter or a point of the file")),
                },
                [base, attr] => {
                    let lower = attr.to_ascii_lowercase();
                    let target = params
                        .canonical(base)
                        .filter(|n| matches!(params.kind(n), Some(ParamKind::Offset | ParamKind::Elevation | ParamKind::Surface)));
                    if let Some(target) = target {
                        return Err(format!("it reads the target value '{target}.{attr}', which a value cannot read"));
                    }
                    match lower.as_str() {
                        "x" | "y" | "offset" | "elevation" => {
                            let point = names.point(base)?;
                            let attr = match lower.as_str() {
                                "x" => "X",
                                "y" => "Y",
                                "offset" => "Offset",
                                _ => "Elevation",
                            };
                            out.push_str(&format!("{point}.{attr}"));
                        }
                        "distanceto" | "slopeto" => {
                            let (other, end) = quoted_argument(inner, at).ok_or_else(|| format!("its '{base}.{attr}' does not name one point in quotes"))?;
                            at = end;
                            let a = names.point(base)?;
                            let b = names.point(other)?;
                            if lower == "distanceto" {
                                out.push_str(&format!("sqrt(({b}.X-{a}.X)*({b}.X-{a}.X)+({b}.Y-{a}.Y)*({b}.Y-{a}.Y))"));
                            } else {
                                // Rise over run from the first point to the second.
                                out.push_str(&format!("(({b}.Y-{a}.Y)/({b}.X-{a}.X))"));
                            }
                        }
                        _ => return Err(format!("it reads '{base}.{attr}', which a value cannot read")),
                    }
                }
                _ => return Err(format!("it reads '{}', which a value cannot read", words.join("."))),
            }
        } else {
            let c = inner[at..].chars().next().unwrap_or('?');
            return Err(format!("it has '{c}', which is not arithmetic a value can hold"));
        }
    }
    let out = out.trim().to_owned();
    match expr::check_condition_syntax(&out) {
        Ok(()) => Ok(out),
        Err(e) => Err(format!("it does not read as arithmetic ({})", e.0)),
    }
}

/// A piece of a condition being translated.
enum Piece {
    Text(String),
    /// A comparison operator, in the composer's spelling.
    Compare(&'static str),
    /// A point's `.Y`, by the point's name in the file.
    Y(String),
}

/// A `FlowDecision` condition (without its brackets) as a placement
/// condition of the subassembly's `logic` block, or the reason it cannot be
/// one.
///
/// What it may read: number parameters, a point's `.Y` and `.Offset`, an
/// offset target's `.Offset`, the side (`side=left`), `Math.Abs/Min/Max/Sqrt`
/// and arithmetic, in comparisons joined by `And`/`Or`/`Not`. Civil 3D's
/// `P.Y` is measured from the subassembly's origin and a placement
/// condition's from the section's datum, so a `.Y` is written
/// `(P.Y - Origin.Y)`, except where the whole condition compares two of
/// them, which reads the same either way. `P.Offset` and a target's
/// `.Offset` are measured from the baseline in both.
pub(super) fn translate_condition(inner: &str, params: &Params, names: &Names<'_>) -> Result<String, String> {
    let bytes = inner.as_bytes();
    let mut out: Vec<Piece> = Vec::new();
    let text = |out: &mut Vec<Piece>, t: &str| match out.last_mut() {
        Some(Piece::Text(last)) => last.push_str(t),
        _ => out.push(Piece::Text(t.to_owned())),
    };
    let mut at = 0;
    while at < bytes.len() {
        let c = bytes[at];
        if c.is_ascii_whitespace() || matches!(c, b'+' | b'-' | b'*' | b'/' | b'(' | b')' | b',') {
            text(&mut out, &inner[at..at + 1]);
            at += 1;
        } else if matches!(c, b'<' | b'>' | b'=' | b'!') {
            let two = inner.get(at..at + 2).unwrap_or("");
            let (op, len) = match (two, c) {
                ("<=", _) => ("<=", 2),
                (">=", _) => (">=", 2),
                ("<>", _) | ("!=", _) => ("!=", 2),
                ("==", _) => ("==", 2),
                (_, b'<') => ("<", 1),
                (_, b'>') => (">", 1),
                (_, b'=') => ("==", 1),
                _ => return Err("it has '!', which a condition cannot hold".to_owned()),
            };
            out.push(Piece::Compare(op));
            at += len;
        } else if c.is_ascii_digit() || c == b'.' {
            let start = at;
            while at < bytes.len() && (bytes[at].is_ascii_digit() || bytes[at] == b'.') {
                at += 1;
            }
            text(&mut out, &inner[start..at]);
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let mut words: Vec<&str> = Vec::new();
            loop {
                let start = at;
                while at < bytes.len() && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'_') {
                    at += 1;
                }
                words.push(&inner[start..at]);
                if bytes.get(at) == Some(&b'.') && bytes.get(at + 1).is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') {
                    at += 1;
                } else {
                    break;
                }
            }
            let called = inner[at..].trim_start().starts_with('(');
            match words.as_slice() {
                [math, f] if math.eq_ignore_ascii_case("Math") => match f.to_ascii_lowercase().as_str() {
                    f @ ("abs" | "min" | "max" | "sqrt") if called => text(&mut out, f),
                    _ => return Err(format!("it uses 'Math.{f}', which the composer has no function for")),
                },
                [name] if called && !name.eq_ignore_ascii_case("not") => {
                    return Err(format!("it calls '{name}', which the composer has no function for"))
                }
                [name] => {
                    let lower = name.to_ascii_lowercase();
                    let param = params.canonical(name).map(|n| (params.kind(&n), n));
                    match (lower.as_str(), param) {
                        ("and" | "andalso", _) => text(&mut out, "and"),
                        ("or" | "orelse", _) => text(&mut out, "or"),
                        ("not", _) => text(&mut out, "not"),
                        // The workflow's own Side member is the piece's side.
                        ("side", None | Some((Some(ParamKind::Enum), _))) => text(&mut out, "side"),
                        ("left" | "right" | "true" | "false", None) => text(&mut out, &lower),
                        (_, Some((Some(ParamKind::Length | ParamKind::Integer | ParamKind::Bool), n))) => text(&mut out, &n),
                        (_, Some((Some(ParamKind::Grade | ParamKind::Slope), n))) => text(&mut out, &format!("({n}/-100)")),
                        (_, Some((Some(ParamKind::Offset | ParamKind::Elevation | ParamKind::Surface), n))) => {
                            return Err(format!("it reads the target '{n}' without saying what of it"))
                        }
                        (_, Some((_, n))) => return Err(format!("it reads '{n}', which is not a number parameter")),
                        (_, None) => return Err(format!("it reads '{name}', which is not a parameter or a point of the file")),
                    }
                }
                [base, attr] => {
                    let lower = attr.to_ascii_lowercase();
                    let target = params.canonical(base).map(|n| (params.kind(&n), n)).filter(|(kind, _)| {
                        matches!(kind, Some(ParamKind::Offset | ParamKind::Elevation | ParamKind::Surface))
                    });
                    match (target, lower.as_str()) {
                        (Some((Some(ParamKind::Offset), target)), "offset") => text(&mut out, &format!("{target}.OFFSET")),
                        (Some((_, target)), _) => {
                            return Err(format!("it reads the target value '{target}.{attr}', which a condition cannot read"))
                        }
                        (None, "y") => out.push(Piece::Y(names.point(base)?)),
                        (None, "offset") => text(&mut out, &format!("{}.OFFSET", names.point(base)?)),
                        (None, "distancetosurface") => {
                            return Err(format!("it asks '{base}.{attr}', a point's distance to a surface, which a condition cannot read"))
                        }
                        (None, _) => return Err(format!("it reads '{base}.{attr}', which a condition cannot read")),
                    }
                }
                _ => return Err(format!("it reads '{}', which a condition cannot read", words.join("."))),
            }
        } else {
            let c = inner[at..].chars().next().unwrap_or('?');
            return Err(format!("it has '{c}', which a condition cannot hold"));
        }
    }
    if !out.iter().any(|p| matches!(p, Piece::Compare(_))) {
        return Err("it is not a comparison".to_owned());
    }
    // Two elevations compared with each other need no common datum.
    let solid: Vec<&Piece> = out.iter().filter(|p| !matches!(p, Piece::Text(t) if t.trim().is_empty())).collect();
    let plain = matches!(solid.as_slice(), [Piece::Y(_), Piece::Compare(_), Piece::Y(_)]);
    let origin = crate::corridor::ORIGIN;
    let mut joined = String::new();
    for (i, piece) in out.iter().enumerate() {
        match piece {
            Piece::Text(t) => joined.push_str(t),
            Piece::Compare(op) => {
                joined.truncate(joined.trim_end().len());
                joined.push_str(&format!(" {op} "));
            }
            Piece::Y(point) if plain => joined.push_str(&format!("{point}.Y")),
            Piece::Y(point) if point == origin => joined.push('0'),
            // Alone in a call's parentheses it needs none of its own.
            Piece::Y(point)
                if joined.ends_with('(') && matches!(out.get(i + 1), Some(Piece::Text(next)) if next.starts_with(')')) =>
            {
                joined.push_str(&format!("{point}.Y - {origin}.Y"))
            }
            Piece::Y(point) => joined.push_str(&format!("({point}.Y - {origin}.Y)")),
        }
    }
    // One space between words, none doubled after a comparison.
    let joined = joined.split_whitespace().collect::<Vec<_>>().join(" ");
    match expr::check_condition_syntax(&joined) {
        Ok(()) => Ok(joined),
        Err(e) => Err(format!("it does not read as a condition ({})", e.0)),
    }
}

/// `("NAME")` at `at` (spaces allowed): the name and where the call ends.
fn quoted_argument(text: &str, at: usize) -> Option<(&str, usize)> {
    let rest = &text[at..];
    let open = rest.trim_start();
    let inside = open.strip_prefix('(')?.trim_start().strip_prefix('"')?;
    let close = inside.find('"')?;
    let name = &inside[..close];
    let after = inside[close + 1..].trim_start().strip_prefix(')')?;
    (!name.is_empty() && is_atom(name)).then_some((name, text.len() - after.len()))
}

/// A number, a name or a point reading: text a sign can sit before bare.
fn is_atom(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
}

/// Whether one pair of parentheses holds all of `text`.
fn wrapped(text: &str) -> bool {
    if !text.starts_with('(') || !text.ends_with(')') {
        return false;
    }
    let mut depth = 0usize;
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return i == text.len() - 1;
                }
            }
            _ => {}
        }
    }
    false
}

/// `text` as one factor: in parentheses unless it already is one.
fn factor(text: &str) -> String {
    let bare = text.strip_prefix('-').unwrap_or(text);
    if is_atom(bare) || wrapped(bare) {
        text.to_owned()
    } else {
        format!("({text})")
    }
}

/// `text` with its sign changed: `Width` → `-Width`, `-AX` → `AX`,
/// `P4.Y - 0.13` → `-(P4.Y - 0.13)` and back.
pub(crate) fn negate(text: &str) -> String {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix('-') {
        if is_atom(rest) && !rest.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
            return rest.to_owned();
        }
        if wrapped(rest) {
            return rest[1..rest.len() - 1].trim().to_owned();
        }
    }
    if is_atom(text) {
        format!("-{text}")
    } else {
        format!("-({text})")
    }
}

/// A Civil 3D grade formula (already translated) as the composer's
/// percent: `-(grade) × 100`.
pub(super) fn percent(grade: &str) -> String {
    format!("{}*100", factor(&negate(grade)))
}

/// `text` moved from a left workflow's frame to the composer's
/// outward-positive one: every `P.X` or `P.Offset` it reads changes sign,
/// as Civil 3D's own left and right readings do.
pub(super) fn mirror(text: &str) -> String {
    let text = text.trim();
    let reads_x = |word: &str| word.rsplit_once('.').is_some_and(|(_, a)| a.eq_ignore_ascii_case("X") || a.eq_ignore_ascii_case("Offset"));
    if is_atom(text) && reads_x(text) && text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
        return format!("-{text}");
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut last = 0;
    for span in expr::condition_name_spans(text) {
        let word = &text[span.clone()];
        if reads_x(word) {
            out.push_str(&text[last..span.start]);
            out.push_str(&format!("(-{word})"));
            last = span.end;
        }
    }
    out.push_str(&text[last..]);
    out
}

/// The points `text` reads (`P4` of `P4.Y`), each once.
pub(super) fn points_read(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    for name in expr::condition_names(text) {
        if let Some((base, _)) = name.rsplit_once('.') {
            if !found.contains(&base) {
                found.push(base);
            }
        }
    }
    found
}

/// What `text` works out to with the stored parameter values and the
/// points placed so far (`None` when it reads one that is not, or does not
/// work out).
pub(super) fn value(text: &str, params: &Params, positions: &HashMap<String, [f64; 2]>) -> Option<f64> {
    let lookup = |name: &str, _depth: usize| -> Option<f64> {
        let Some((base, attr)) = name.rsplit_once('.') else { return params.stored_value(name) };
        let at = positions.get(base).or_else(|| positions.iter().find(|(k, _)| k.eq_ignore_ascii_case(base)).map(|(_, v)| v))?;
        match attr.to_ascii_uppercase().as_str() {
            "X" | "OFFSET" => Some(at[0]),
            "Y" | "ELEVATION" => Some(at[1]),
            _ => None,
        }
    };
    expr::evaluate_condition(text, &lookup).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_and_parentheses_stay_readable() {
        assert_eq!(negate("Width"), "-Width");
        assert_eq!(negate("-AX"), "AX");
        assert_eq!(negate("P4.Y - 0.13"), "-(P4.Y - 0.13)");
        assert_eq!(negate("-(P4.Y - 0.13)"), "P4.Y - 0.13");
        assert_eq!(negate("-A+B"), "-(-A+B)");
        assert_eq!(negate("(A)+(B)"), "-((A)+(B))");
        assert_eq!(percent("-((P4.Y-P3.Y)/(P4.X-P3.X))"), "((P4.Y-P3.Y)/(P4.X-P3.X))*100");
        assert_eq!(percent("W/4"), "-(W/4)*100");
    }

    #[test]
    fn the_mirror_changes_the_sign_of_each_x_read() {
        assert_eq!(mirror("P4.X"), "-P4.X");
        assert_eq!(mirror("P4.Y - 0.13"), "P4.Y - 0.13");
        assert_eq!(mirror("P4.X - P3.Offset + W"), "(-P4.X) - (-P3.Offset) + W");
        assert_eq!(points_read("P4.X - P3.Offset + W + P4.Y"), ["P4", "P3"]);
    }
}
