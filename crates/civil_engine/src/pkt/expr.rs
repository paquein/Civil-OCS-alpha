// SPDX-License-Identifier: LGPL-2.1-or-later
//! A small expression reader for the formulas Civil 3D PKT workflows write
//! between square brackets (`[X1]`, `[-ESPESOR]`, `[ASPHALT_WIDTH/2]`).
//!
//! It understands arithmetic over numbers and named parameters (`+ - * /`,
//! parentheses and unary signs), comparisons (`< <= > >= == !=`), the words
//! `and`, `or` and `not`, and the calls `if(cond, a, b)`, `min(a, b, ...)`,
//! `max(a, b, ...)`, `abs(x)` and `sqrt(x)`. A comparison or a logical word gives 1 for
//! true and 0 for false, and any nonzero number is true. Only the branch of
//! `if` taken is worked out, so `if(X > 0, 1/X, 0)` with `X = 0` reads, and
//! an `and`/`or` side the other has already settled is read but not worked
//! out. Every worked-out step of a sum, product or sign must be finite, not
//! only the answer: a `1/0` under another division (`1/(1/X)`) is refused
//! rather than folded into 0.
//!
//! It is the one reader for everything typed as an expression (user-choices,
//! PKT conditions 2): parameter values ([`evaluate`]: names only), rule
//! values and placement conditions ([`evaluate_condition`]: also dotted
//! readings such as `P1.Y`, `P1.OFFSET`, `Edge.OFFSET`, and the side, which
//! the caller's lookup works out at a section). What each context may name
//! is the caller's to check (`subassembly/value_expr.rs`,
//! `Subassembly::check_condition`). A formula this reader cannot read is
//! reported by the importer and its point is placed at a default (composer
//! plan, PKT import).
//!
//! The words `and`, `or` and `not`, and the call names `if`, `min`, `max`,
//! `abs` and `sqrt` directly before a `(`, are reserved: an expression cannot use them
//! as parameter names there.
//!
//! The reader is deliberately separate from any XML or ZIP work, so it can
//! never run, load or resolve anything from the file: it sees only text the
//! caller passes in, and named parameters come from the caller's map.

use crate::{err, Result};

/// How deep parentheses and signs may nest before the reader refuses.
///
/// Real formulas nest a handful of levels; the limit only catches text
/// that would otherwise recurse until the stack overflowed (`((((…` or
/// `----…`). It is one budget, shared with the subassembly parameter
/// resolver: the reader starts from the depth the resolver has already
/// spent, so long expression chains cannot add a second limit of their own.
pub(crate) const MAX_DEPTH: usize = 64;

/// Read `text` as one expression. `lookup` returns a named parameter's
/// value, matching the caller's rules (the importer matches names ignoring
/// case), and gets the reader's current depth so a caller that follows
/// expressions through it shares the one [`MAX_DEPTH`] budget instead of
/// adding a second one. `start_depth` is the depth the caller has already
/// spent (0 for an expression read on its own). A name it does not know, a
/// syntax error, or a result that is not a finite number is refused with a
/// message naming the text. A name inside a branch of `if` that is not taken
/// is never looked up, so it is neither refused nor followed.
pub(crate) fn evaluate(text: &str, start_depth: usize, lookup: &dyn Fn(&str, usize) -> Option<f64>) -> Result<f64> {
    let mut parser = Parser { bytes: text.as_bytes(), at: 0, text, lookup, depth: start_depth, dotted: false };
    let value = parser.expression(true)?;
    parser.space();
    if parser.at != parser.bytes.len() {
        return err(format!("the formula '{text}' has more after position {}", parser.at + 1));
    }
    if !value.is_finite() {
        return err(format!("the formula '{text}' is not a finite number"));
    }
    Ok(value)
}

/// Read `text` as a placement condition (a subassembly's `logic` block), a
/// separate context from the value boxes: besides plain names (parameters,
/// `side`, `left`, `right`) a name may carry a dotted attribute, `P1.Y`,
/// `P1.OFFSET`, `P1.CUT`, `Edge.OFFSET`, which `lookup` receives whole. A lone
/// `=` compares like `==` here (`side = left`). `lookup` returns `None` for a
/// name that cannot be worked out now (a point not placed, no ground); that
/// refuses the text, and the caller reads the refusal as "condition fails".
/// Only the branch of an `if`/`and`/`or` that is taken is looked up.
pub(crate) fn evaluate_condition(text: &str, lookup: &dyn Fn(&str, usize) -> Option<f64>) -> Result<f64> {
    let mut parser = Parser { bytes: text.as_bytes(), at: 0, text, lookup, depth: 0, dotted: true };
    let value = parser.expression(true)?;
    parser.space();
    if parser.at != parser.bytes.len() {
        return err(format!("the condition '{text}' has more after position {}", parser.at + 1));
    }
    if !value.is_finite() {
        return err(format!("the condition '{text}' is not a finite number"));
    }
    Ok(value)
}

/// Whether `text` reads as a placement condition, checking only its syntax:
/// no name is looked up and no value worked out, so a file can be checked
/// before any point is placed. The error says what is wrong.
pub(crate) fn check_condition_syntax(text: &str) -> Result<()> {
    let never = |_: &str, _: usize| None;
    let mut parser = Parser { bytes: text.as_bytes(), at: 0, text, lookup: &never, depth: 0, dotted: true };
    parser.expression(false)?;
    parser.space();
    if parser.at != parser.bytes.len() {
        return err(format!("the condition '{text}' has more after position {}", parser.at + 1));
    }
    Ok(())
}

/// The names a placement condition writes, whole (`P1.Y`, `MaxCut`, `side`),
/// in order of first use, as [`evaluate_condition`] reads them. The words the
/// reader reads as keywords are not names. The scan is lexical.
pub(crate) fn condition_names(text: &str) -> Vec<&str> {
    let mut found: Vec<&str> = Vec::new();
    for span in condition_name_spans(text) {
        if !found.contains(&&text[span.clone()]) {
            found.push(&text[span]);
        }
    }
    found
}

/// Every place [`condition_names`] finds a name, repeats included, as the
/// byte range of the whole name (`P1.Y`, `MaxCut`). The composer follows a
/// rename through a condition with these.
pub(crate) fn condition_name_spans(text: &str) -> Vec<std::ops::Range<usize>> {
    let bytes = text.as_bytes();
    let mut at = 0;
    let mut found: Vec<std::ops::Range<usize>> = Vec::new();
    while at < bytes.len() {
        let c = bytes[at];
        if c.is_ascii_digit() || c == b'.' {
            at = number_end(bytes, at);
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let start = at;
            while at < bytes.len() && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'_') {
                at += 1;
            }
            let word_end = at;
            // A dotted attribute: `.` directly followed by a letter or `_`.
            if bytes.get(at) == Some(&b'.') && bytes.get(at + 1).is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') {
                at += 1;
                while at < bytes.len() && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'_') {
                    at += 1;
                }
                found.push(start..at);
            } else if !is_reserved_word(&text[start..word_end], bytes, word_end) {
                found.push(start..word_end);
            }
        } else {
            at += 1;
        }
    }
    found
}

/// `text` with the side written as its keyword: `side == -1` becomes
/// `side == left` and `side == 1` becomes `side == right` (also after `=`
/// and `!=`). The reader takes both spellings, since `left` is -1 and
/// `right` is 1; a file keeps the keyword (user-choices, PKT conditions 3).
/// Only a whole comparison of the bare word with the bare number is
/// rewritten: `side == 1 + x`, `2 * side == 1` and `-1 == side` stay as
/// written (and still read by number).
pub(crate) fn side_keywords(text: &str) -> String {
    let bytes = text.as_bytes();
    let skip_space = |mut at: usize| {
        while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
            at += 1;
        }
        at
    };
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for span in condition_name_spans(text) {
        if &text[span.clone()] != "side" || span.start < copied {
            continue;
        }
        // Nothing may bind the word tighter than the comparison does.
        let before = text[..span.start].trim_end();
        if before.ends_with(['+', '-', '*', '/', '.']) {
            continue;
        }
        let mut at = skip_space(span.end);
        let op_len = if text[at..].starts_with("==") || text[at..].starts_with("!=") {
            2
        } else if text[at..].starts_with('=') {
            1
        } else {
            continue;
        };
        at = skip_space(at + op_len);
        let number_start = at;
        let negative = match bytes.get(at) {
            Some(b'-') => {
                at += 1;
                true
            }
            Some(b'+') => {
                at += 1;
                false
            }
            _ => false,
        };
        if bytes.get(at) != Some(&b'1') {
            continue;
        }
        at += 1;
        if bytes.get(at) == Some(&b'.') {
            at += 1;
            while bytes.get(at) == Some(&b'0') {
                at += 1;
            }
        }
        // The number must end there, and the comparison with it.
        if bytes.get(at).is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_')) {
            continue;
        }
        if bytes.get(skip_space(at)).is_some_and(|c| matches!(c, b'+' | b'-' | b'*' | b'/')) {
            continue;
        }
        out.push_str(&text[copied..number_start]);
        out.push_str(if negative { "left" } else { "right" });
        copied = at;
    }
    out.push_str(&text[copied..]);
    out
}

/// The parameter names `text` writes, as the reader reads them, with the
/// byte range each one occupies. A name starts with an ASCII letter or `_`
/// and continues with letters, digits and `_`; a name that would sit inside
/// a number's exponent (`1e3`) is part of the number, not a name. The words
/// the reader reads as keywords are not names: `and`, `or` and `not`, and
/// `if`, `min`, `max` or `abs` directly before a `(`. The scan is lexical,
/// so it also works on text the reader refuses. The composer uses this to
/// follow a parameter's rename through expressions and to name the users a
/// delete would break.
pub(crate) fn names(text: &str) -> Vec<(std::ops::Range<usize>, &str)> {
    let bytes = text.as_bytes();
    let mut at = 0;
    let mut found = Vec::new();
    while at < bytes.len() {
        let c = bytes[at];
        if c.is_ascii_digit() || c == b'.' {
            at = number_end(bytes, at);
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let start = at;
            while at < bytes.len() && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'_') {
                at += 1;
            }
            let word = &text[start..at];
            if !is_reserved_word(word, bytes, at) {
                found.push((start..at, word));
            }
        } else {
            at += 1;
        }
    }
    found
}

/// Whether `word` (ending at `end` in `bytes`) is read as a keyword rather
/// than a parameter name: `and`, `or` and `not` always, and a call name
/// when the next non-space byte is a `(`.
fn is_reserved_word(word: &str, bytes: &[u8], end: usize) -> bool {
    match word {
        "and" | "or" | "not" => true,
        _ if call_named(word).is_some() => {
            let mut at = end;
            while at < bytes.len() && bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            bytes.get(at).copied() == Some(b'(')
        }
        _ => false,
    }
}

/// The end of the number starting at `start`, as [`Parser::number`] reads
/// it: digits, a fractional part, and an exponent only when a digit follows
/// the `e`. Scanning always moves past at least one byte.
fn number_end(bytes: &[u8], start: usize) -> usize {
    let mut at = start;
    while at < bytes.len() && bytes[at].is_ascii_digit() {
        at += 1;
    }
    if at < bytes.len() && bytes[at] == b'.' {
        at += 1;
        while at < bytes.len() && bytes[at].is_ascii_digit() {
            at += 1;
        }
    }
    if at < bytes.len() && (bytes[at] == b'e' || bytes[at] == b'E') {
        let mut probe = at + 1;
        if probe < bytes.len() && (bytes[probe] == b'+' || bytes[probe] == b'-') {
            probe += 1;
        }
        if probe < bytes.len() && bytes[probe].is_ascii_digit() {
            at = probe + 1;
            while at < bytes.len() && bytes[at].is_ascii_digit() {
                at += 1;
            }
        }
    }
    // A lone '.' is no number, but the reader reads it as one (and refuses
    // the text); stepping past it keeps the scan moving.
    at.max(start + 1)
}

/// One of the reader's calls, after its name.
#[derive(Clone, Copy)]
enum Call {
    If,
    Min,
    Max,
    Abs,
    Sqrt,
}

/// The call `word` names, when it is one. The call words are read
/// case-sensitively, like the words `and`, `or` and `not`.
fn call_named(word: &str) -> Option<Call> {
    match word {
        "if" => Some(Call::If),
        "min" => Some(Call::Min),
        "max" => Some(Call::Max),
        "abs" => Some(Call::Abs),
        "sqrt" => Some(Call::Sqrt),
        _ => None,
    }
}

/// One comparison operator.
#[derive(Clone, Copy)]
enum Comparison {
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
    Equal,
    NotEqual,
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
    text: &'a str,
    lookup: &'a dyn Fn(&str, usize) -> Option<f64>,
    /// How many levels are being read right now: the caller's spent ones
    /// plus the signs and parentheses opened here.
    depth: usize,
    /// Reading a placement condition: a name may carry a dotted attribute
    /// (`P1.Y`) and a lone `=` compares.
    dotted: bool,
}

impl Parser<'_> {
    fn space(&mut self) {
        while self.at < self.bytes.len() && self.bytes[self.at].is_ascii_whitespace() {
            self.at += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.space();
        self.bytes.get(self.at).copied()
    }

    /// The whole expression: `or`s of `and`s of comparisons, loosest first,
    /// so `a > 1 and b > 2 or c` groups as `((a > 1) and (b > 2)) or c`.
    /// `ev` is whether the value is wanted: a side of `if` or of `and`/`or`
    /// that cannot change the answer is still read (a malformed formula is
    /// refused wherever it sits) but not worked out, so a name or a division
    /// there is neither looked up nor refused.
    fn expression(&mut self, ev: bool) -> Result<f64> {
        self.or(ev)
    }

    /// `or`s, left to right.
    fn or(&mut self, ev: bool) -> Result<f64> {
        let mut value = self.and(ev)?;
        while self.word("or") {
            let left = value;
            let left_true = if ev { self.truth(left)? } else { false };
            let right = self.and(ev && !left_true)?;
            if ev {
                value = if left_true || self.truth(right)? { 1.0 } else { 0.0 };
            }
        }
        Ok(value)
    }

    /// `and`s, left to right.
    fn and(&mut self, ev: bool) -> Result<f64> {
        let mut value = self.not(ev)?;
        while self.word("and") {
            let left = value;
            let left_true = if ev { self.truth(left)? } else { false };
            let right = self.not(ev && left_true)?;
            if ev {
                value = if left_true && self.truth(right)? { 1.0 } else { 0.0 };
            }
        }
        Ok(value)
    }

    /// `not`, which applies to the comparison after it (`not X > 2` is
    /// `not (X > 2)`). Repeated `not`s nest and spend the depth budget.
    fn not(&mut self, ev: bool) -> Result<f64> {
        if !self.word("not") {
            return self.comparison(ev);
        }
        self.deeper()?;
        let value = self.not(ev);
        self.depth -= 1;
        let value = value?;
        if !ev {
            return Ok(0.0);
        }
        Ok(if self.truth(value)? { 0.0 } else { 1.0 })
    }

    /// One comparison, if any: `a < b`, `a == b`. Comparisons do not chain:
    /// `0 < X < 5` is refused, because it would silently compare a 1/0 answer
    /// with `5`; write `0 < X and X < 5`.
    fn comparison(&mut self, ev: bool) -> Result<f64> {
        let left = self.sum(ev)?;
        let Some(op) = self.comparison_op() else {
            self.refuse_lone_equals()?;
            return Ok(left);
        };
        let right = self.sum(ev)?;
        if self.comparison_op().is_some() {
            return err(format!(
                "the formula '{}' chains comparisons; compare one pair at a time, joined with 'and'",
                self.text
            ));
        }
        if !ev {
            return Ok(0.0);
        }
        let left = self.value(left)?;
        let right = self.value(right)?;
        let answer = match op {
            Comparison::Less => left < right,
            Comparison::LessOrEqual => left <= right,
            Comparison::Greater => left > right,
            Comparison::GreaterOrEqual => left >= right,
            Comparison::Equal => left == right,
            Comparison::NotEqual => left != right,
        };
        Ok(if answer { 1.0 } else { 0.0 })
    }

    /// Take one comparison operator at the current position, if any.
    fn comparison_op(&mut self) -> Option<Comparison> {
        self.space();
        let rest = self.bytes.get(self.at..)?;
        // `<>` is not a comparison here: leaving it lets the caller say to
        // write `!=`, instead of failing on the `>` that follows.
        if rest.starts_with(b"<>") {
            return None;
        }
        let (len, op) = if rest.starts_with(b"<=") {
            (2, Comparison::LessOrEqual)
        } else if rest.starts_with(b">=") {
            (2, Comparison::GreaterOrEqual)
        } else if rest.starts_with(b"==") {
            (2, Comparison::Equal)
        } else if rest.starts_with(b"!=") {
            (2, Comparison::NotEqual)
        } else if self.dotted && rest.starts_with(b"=") {
            (1, Comparison::Equal)
        } else if rest.starts_with(b"<") {
            (1, Comparison::Less)
        } else if rest.starts_with(b">") {
            (1, Comparison::Greater)
        } else {
            return None;
        };
        self.at += len;
        Some(op)
    }

    /// Refuse `=` where `==` was meant, and `<>` where `!=` was meant, with
    /// a reason that says what to write rather than only where the text
    /// stopped being arithmetic.
    fn refuse_lone_equals(&mut self) -> Result<()> {
        self.space();
        match (self.bytes.get(self.at).copied(), self.bytes.get(self.at + 1).copied()) {
            (Some(b'<'), Some(b'>')) => {
                err(format!("the formula '{}' uses '<>'; write '!=' for not equal", self.text))
            }
            (Some(b'='), next) if next != Some(b'=') => {
                err(format!("the formula '{}' uses '='; write '==' to compare", self.text))
            }
            _ => Ok(()),
        }
    }

    /// A worked-out value used as a condition: zero is false, any other
    /// number true, and one that is not finite is refused.
    fn truth(&self, value: f64) -> Result<bool> {
        if !value.is_finite() {
            return err(format!("the formula '{}' has a condition that is not a finite number", self.text));
        }
        Ok(value != 0.0)
    }

    /// A value worked out inside the formula, refused unless it is finite.
    fn value(&self, value: f64) -> Result<f64> {
        if !value.is_finite() {
            return err(format!("the formula '{}' has a value that is not a finite number", self.text));
        }
        Ok(value)
    }

    /// Sums and differences, left to right. Every worked-out step must be
    /// finite, not only the answer: `1/(1/X)` with `X = 0` would otherwise
    /// turn its `1/0` into 0 through `1/inf`. A side not worked out is left
    /// alone, so an untaken branch may still hold a division by zero.
    fn sum(&mut self, ev: bool) -> Result<f64> {
        let mut value = self.product(ev)?;
        loop {
            match self.peek() {
                Some(b'+') => {
                    self.at += 1;
                    value += self.product(ev)?;
                    if ev {
                        value = self.value(value)?;
                    }
                }
                Some(b'-') => {
                    self.at += 1;
                    value -= self.product(ev)?;
                    if ev {
                        value = self.value(value)?;
                    }
                }
                _ => return Ok(value),
            }
        }
    }

    /// Products and quotients, left to right, each worked-out step finite
    /// like a sum's.
    fn product(&mut self, ev: bool) -> Result<f64> {
        let mut value = self.unary(ev)?;
        loop {
            match self.peek() {
                Some(b'*') => {
                    self.at += 1;
                    value *= self.unary(ev)?;
                    if ev {
                        value = self.value(value)?;
                    }
                }
                Some(b'/') => {
                    self.at += 1;
                    value /= self.unary(ev)?;
                    if ev {
                        value = self.value(value)?;
                    }
                }
                _ => return Ok(value),
            }
        }
    }

    /// One more level of nesting — a sign, a parenthesis, a `not` or a call —
    /// refused past [`MAX_DEPTH`] rather than recursing until the stack
    /// overflows on a long `((((`, `----` or `not not not …`.
    fn deeper(&mut self) -> Result<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return err(format!("the formula nests more than {MAX_DEPTH} levels deep"));
        }
        Ok(())
    }

    /// A signed factor.
    fn unary(&mut self, ev: bool) -> Result<f64> {
        match self.peek() {
            Some(b'+') => {
                self.at += 1;
                self.deeper()?;
                let value = self.unary(ev);
                self.depth -= 1;
                value
            }
            Some(b'-') => {
                self.at += 1;
                self.deeper()?;
                let value = self.unary(ev);
                self.depth -= 1;
                let value = value?;
                // A sign of a finite number is finite, but the number it is
                // given can be a literal too large to hold (`-1e999`).
                if ev {
                    self.value(-value)
                } else {
                    Ok(-value)
                }
            }
            _ => self.factor(ev),
        }
    }

    /// A number, a parameter name, a call or a parenthesised expression.
    fn factor(&mut self, ev: bool) -> Result<f64> {
        let text = self.text;
        match self.peek() {
            Some(b'(') => {
                self.at += 1;
                self.deeper()?;
                let value = self.expression(ev);
                self.depth -= 1;
                let value = value?;
                if self.peek() != Some(b')') {
                    return err(format!("the formula '{text}' is missing a ')'"));
                }
                self.at += 1;
                Ok(value)
            }
            Some(c) if c.is_ascii_digit() || c == b'.' => self.number(),
            Some(c) if c.is_ascii_alphabetic() || c == b'_' => {
                let start = self.at;
                while self.at < self.bytes.len() {
                    let c = self.bytes[self.at];
                    if c.is_ascii_alphanumeric() || c == b'_' {
                        self.at += 1;
                    } else {
                        break;
                    }
                }
                let mut word = &text[start..self.at];
                if self.dotted
                    && self.bytes.get(self.at) == Some(&b'.')
                    && self.bytes.get(self.at + 1).is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
                {
                    self.at += 1;
                    while self.at < self.bytes.len() && (self.bytes[self.at].is_ascii_alphanumeric() || self.bytes[self.at] == b'_') {
                        self.at += 1;
                    }
                    word = &text[start..self.at];
                }
                // A call word is a call only directly before a '('; a
                // parameter may still be named `min` and used as `min + 1`.
                if let Some(call) = call_named(word) {
                    if self.open_paren() {
                        return self.call(call, ev);
                    }
                }
                if !ev {
                    return Ok(0.0);
                }
                match (self.lookup)(word, self.depth) {
                    Some(v) => Ok(v),
                    None => err(format!("the formula '{text}' uses '{word}', which is not a number parameter")),
                }
            }
            Some(c) => err(format!("the formula '{text}' has '{}', which is not arithmetic", c as char)),
            None => err(format!("the formula '{text}' ends early")),
        }
    }

    /// Whether a `(` comes next, after spaces, without taking it.
    fn open_paren(&mut self) -> bool {
        self.space();
        self.bytes.get(self.at).copied() == Some(b'(')
    }

    /// Take `word` at the current position when it is a whole word: `and`
    /// is taken in `1 and 2`, not in `1 android`. Spaces before it are
    /// skipped either way.
    fn word(&mut self, word: &str) -> bool {
        self.space();
        let Some(rest) = self.bytes.get(self.at..) else { return false };
        if !rest.starts_with(word.as_bytes()) {
            return false;
        }
        let end = self.at + word.len();
        if self.bytes.get(end).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_') {
            return false;
        }
        self.at = end;
        true
    }

    /// A call after its name. The `(` spends one level of the depth budget,
    /// like a parenthesised expression.
    fn call(&mut self, call: Call, ev: bool) -> Result<f64> {
        self.space();
        self.at += 1; // '('
        self.deeper()?;
        let value = match call {
            Call::If => self.if_call(ev),
            Call::Min => self.min_or_max(ev, false),
            Call::Max => self.min_or_max(ev, true),
            Call::Abs => self.abs_call(ev),
            Call::Sqrt => self.sqrt_call(ev),
        };
        self.depth -= 1;
        value
    }

    /// `if(cond, a, b)`: its condition, then `a` when it is true and `b`
    /// when it is false. Both branches are read, but only the one taken is
    /// worked out, so `if(X > 0, 1/X, 0)` reads with `X = 0`.
    fn if_call(&mut self, ev: bool) -> Result<f64> {
        if self.peek() == Some(b')') {
            return self.bad_arguments("if", Some(0), "3 arguments");
        }
        let condition = self.expression(ev)?;
        if self.peek() != Some(b',') {
            return self.bad_arguments("if", Some(1), "3 arguments");
        }
        self.at += 1;
        let condition_true = if ev { self.truth(condition)? } else { false };
        let yes_ev = ev && condition_true;
        let yes = self.expression(yes_ev)?;
        if self.peek() != Some(b',') {
            return self.bad_arguments("if", Some(2), "3 arguments");
        }
        self.at += 1;
        let no = self.expression(ev && !condition_true)?;
        if self.peek() != Some(b')') {
            return self.bad_arguments("if", None, "3 arguments");
        }
        self.at += 1;
        Ok(if yes_ev { yes } else if ev { no } else { 0.0 })
    }

    /// `min(a, b, ...)` or `max(a, b, ...)`, over two or more arguments.
    fn min_or_max(&mut self, ev: bool, maximum: bool) -> Result<f64> {
        let name = if maximum { "max" } else { "min" };
        if self.peek() == Some(b')') {
            return self.bad_arguments(name, Some(0), "at least 2 arguments");
        }
        let mut values = Vec::new();
        loop {
            values.push(self.expression(ev)?);
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(b')') => {
                    self.at += 1;
                    break;
                }
                _ => return self.bad_arguments(name, None, "at least 2 arguments"),
            }
        }
        if values.len() < 2 {
            return self.bad_arguments(name, Some(values.len()), "at least 2 arguments");
        }
        if !ev {
            return Ok(0.0);
        }
        let mut best = self.value(values[0])?;
        for value in &values[1..] {
            let value = self.value(*value)?;
            best = if maximum { best.max(value) } else { best.min(value) };
        }
        Ok(best)
    }

    /// `abs(x)`, over exactly one argument.
    fn abs_call(&mut self, ev: bool) -> Result<f64> {
        if self.peek() == Some(b')') {
            return self.bad_arguments("abs", Some(0), "1 argument");
        }
        let value = self.expression(ev)?;
        if self.peek() != Some(b')') {
            return self.bad_arguments("abs", None, "1 argument");
        }
        self.at += 1;
        if !ev {
            return Ok(0.0);
        }
        Ok(self.value(value)?.abs())
    }

    /// `sqrt(x)`, over exactly one argument that is not negative.
    fn sqrt_call(&mut self, ev: bool) -> Result<f64> {
        if self.peek() == Some(b')') {
            return self.bad_arguments("sqrt", Some(0), "1 argument");
        }
        let value = self.expression(ev)?;
        if self.peek() != Some(b')') {
            return self.bad_arguments("sqrt", None, "1 argument");
        }
        self.at += 1;
        if !ev {
            return Ok(0.0);
        }
        let value = self.value(value)?;
        if value < 0.0 {
            return err(format!("the formula '{}' takes the square root of a negative number", self.text));
        }
        Ok(value.sqrt())
    }

    /// A call with the wrong number of arguments, refused with the reason
    /// and, when it is known, the count read.
    fn bad_arguments(&self, name: &str, count: Option<usize>, takes: &str) -> Result<f64> {
        match count {
            Some(n) => err(format!(
                "the formula '{}' calls '{name}' with {n} {}; it takes {takes}",
                self.text,
                if n == 1 { "argument" } else { "arguments" }
            )),
            None => err(format!("the formula '{}' calls '{name}', which takes {takes}", self.text)),
        }
    }

    /// A decimal number, with an optional fractional part and exponent.
    fn number(&mut self) -> Result<f64> {
        let start = self.at;
        while self.at < self.bytes.len() && self.bytes[self.at].is_ascii_digit() {
            self.at += 1;
        }
        if self.at < self.bytes.len() && self.bytes[self.at] == b'.' {
            self.at += 1;
            while self.at < self.bytes.len() && self.bytes[self.at].is_ascii_digit() {
                self.at += 1;
            }
        }
        let mantissa_end = self.at;
        if self.at < self.bytes.len() && (self.bytes[self.at] == b'e' || self.bytes[self.at] == b'E') {
            let mut probe = self.at + 1;
            if probe < self.bytes.len() && (self.bytes[probe] == b'+' || self.bytes[probe] == b'-') {
                probe += 1;
            }
            if probe < self.bytes.len() && self.bytes[probe].is_ascii_digit() {
                self.at = probe + 1;
                while self.at < self.bytes.len() && self.bytes[self.at].is_ascii_digit() {
                    self.at += 1;
                }
            }
        }
        let text = &self.text[start..self.at];
        if self.at == mantissa_end && start == self.at {
            return err(format!("the formula '{}' has no number at position {}", self.text, start + 1));
        }
        match text.parse::<f64>() {
            Ok(v) => Ok(v),
            Err(_) => err(format!("the formula '{}' has '{text}', which is not a number", self.text)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn params() -> HashMap<&'static str, f64> {
        HashMap::from([("X1", 1.0), ("Y1", 0.1), ("ESPESOR", 0.12), ("ASPHALT_WIDTH", 4.0)])
    }

    fn read(text: &str) -> Result<f64> {
        let p = params();
        let lookup = |name: &str, _depth: usize| p.get(name).copied();
        evaluate(text, 0, &lookup)
    }

    #[test]
    fn numbers_names_and_arithmetic() {
        assert_eq!(read("0.001").unwrap(), 0.001);
        assert_eq!(read("-0.38").unwrap(), -0.38);
        assert_eq!(read("X1").unwrap(), 1.0);
        assert_eq!(read("-Y1").unwrap(), -0.1);
        assert_eq!(read("ASPHALT_WIDTH/2").unwrap(), 2.0);
        assert_eq!(read("-ASPHALT_WIDTH/2").unwrap(), -2.0);
        assert_eq!(read("X1+0.16").unwrap(), 1.16);
        assert_eq!(read("-(X1-Y1)").unwrap(), -0.9);
        assert_eq!(read("2*(X1+1)/4").unwrap(), 1.0);
        assert_eq!(read("  X1  ").unwrap(), 1.0);
        assert_eq!(read("1e-3").unwrap(), 0.001);
        assert_eq!(read("(ESPESOR)").unwrap(), 0.12);
    }

    #[test]
    fn unknown_names_and_bad_syntax_are_refused() {
        assert!(read("p1.y").is_err());
        assert!(read("Math.ABS(X1)").is_err());
        assert!(read("X2").is_err());
        assert!(read("").is_err());
        assert!(read("1+").is_err());
        assert!(read("(X1").is_err());
        assert!(read("X1)").is_err());
        assert!(read("1 2").is_err());
        assert!(read("Infinity").is_err());
        assert!(read("'TOP'").is_err());
    }

    /// Comparisons and the words `and`, `or` and `not` give 1 for true and
    /// 0 for false; arithmetic binds tighter, comparisons next, then `not`,
    /// `and` and `or`.
    #[test]
    fn comparisons_and_logical_words_read_to_one_or_zero() {
        assert_eq!(read("X1 > 0").unwrap(), 1.0);
        assert_eq!(read("X1 >= 1").unwrap(), 1.0);
        assert_eq!(read("X1 < 1").unwrap(), 0.0);
        assert_eq!(read("X1 <= 0.5").unwrap(), 0.0);
        assert_eq!(read("X1 == 1").unwrap(), 1.0);
        assert_eq!(read("X1 != 1").unwrap(), 0.0);
        assert_eq!(read("1 + 1 == 2").unwrap(), 1.0, "arithmetic first");
        assert_eq!(read("-1 < 0").unwrap(), 1.0, "a sign is not a comparison");
        assert_eq!(read("1 < 2 and 2 < 3").unwrap(), 1.0);
        assert_eq!(read("1 < 2 and 3 < 2").unwrap(), 0.0);
        assert_eq!(read("1 < 2 or 3 < 2").unwrap(), 1.0);
        assert_eq!(read("0 < X1 and X1 <= 1").unwrap(), 1.0);
        assert_eq!(read("not 1 < 2").unwrap(), 0.0, "not applies to the comparison");
        assert_eq!(read("not not X1").unwrap(), 1.0);
        assert_eq!(read("0 or 0 and 1").unwrap(), 0.0, "and binds tighter than or");
        // Any nonzero number is true, and each word's answer is 1 or 0.
        assert_eq!(read("not -2").unwrap(), 0.0);
        assert_eq!(read("not 0").unwrap(), 1.0);
        assert_eq!(read("-2 and 3").unwrap(), 1.0);
        assert_eq!(read("2 or 0").unwrap(), 1.0);
    }

    /// `if` works out its condition and only the branch it takes. The other
    /// branch is still read — a syntax error there is refused — but names
    /// and divisions in it are not looked at.
    #[test]
    fn if_works_out_only_the_branch_taken() {
        assert_eq!(read("if(1, 2, 3)").unwrap(), 2.0);
        assert_eq!(read("if(0, 2, 3)").unwrap(), 3.0);
        assert_eq!(read("if(2, 1, 0)").unwrap(), 1.0, "any nonzero condition is true");
        assert_eq!(read("if(X1 > 0, X1*10, 99)").unwrap(), 10.0);
        assert_eq!(read("if(X1 > 1, 99, 1/X1)").unwrap(), 1.0);
        // X = 0: 1/X is never worked out, so it is no division by zero.
        let zero = |name: &str, _depth: usize| (name == "X").then_some(0.0);
        assert_eq!(evaluate("if(X > 0, 1/X, 0)", 0, &zero).unwrap(), 0.0);
        assert_eq!(evaluate("if(X > 0, 1/X, 5)", 0, &zero).unwrap(), 5.0);
        // Nor is a name in the branch not taken looked up or refused.
        assert_eq!(read("if(X1 > 0, 5, Nope)").unwrap(), 5.0);
        assert_eq!(read("if(X1 < 0, Nope, 6)").unwrap(), 6.0);
        assert_eq!(read("if(1, if(0, 1, 2), 3)").unwrap(), 2.0);
        // The untaken branch is still read, and the condition must be finite.
        assert!(read("if(1, 2, 3+)").is_err());
        let e = read("if(1/0, 1, 2)").expect_err("a non-finite condition");
        assert!(e.to_string().contains("value that is not a finite number"), "{e}");
        let e = evaluate("if(infinity, 1, 2)", 0, &|_, _| Some(f64::INFINITY)).expect_err("a non-finite condition");
        assert!(e.to_string().contains("condition that is not a finite number"), "{e}");
        let e = read("0 > 1 or 0/0 > 1").expect_err("a non-finite comparison");
        assert!(e.to_string().contains("value that is not a finite number"), "{e}");
    }

    /// An `and` or `or` whose left side already settles the answer reads the
    /// right side, but does not look up or work out what is in it.
    #[test]
    fn and_or_leave_a_settled_side_unworked() {
        assert_eq!(read("1 > 0 or Nope").unwrap(), 1.0);
        assert_eq!(read("1 < 0 and Nope").unwrap(), 0.0);
        assert_eq!(evaluate("1 > 0 or 1/X > 1", 0, &|_, _| Some(0.0)).unwrap(), 1.0);
        assert_eq!(evaluate("1 < 0 and 1/X > 1", 0, &|_, _| Some(0.0)).unwrap(), 0.0);
        // A side that is worked out still refuses what is not a number.
        assert!(read("0 > 0 or Nope").is_err());
        assert!(read("1 > 0 and Nope").is_err());
    }

    /// `min`, `max` and `abs`, and the reason a call with the wrong number
    /// of arguments is refused.
    #[test]
    fn min_max_and_abs_read_their_arguments() {
        assert_eq!(read("min(3, 1)").unwrap(), 1.0);
        assert_eq!(read("max(3, 1)").unwrap(), 3.0);
        assert_eq!(read("min(3, 1, 2)").unwrap(), 1.0);
        assert_eq!(read("max(3, 1, -2)").unwrap(), 3.0);
        assert_eq!(read("abs(-3)").unwrap(), 3.0);
        assert_eq!(read("abs(0.5 * -2)").unwrap(), 1.0);
        assert_eq!(read("sqrt(3*3 + 4*4)").unwrap(), 5.0);
        assert!(read("sqrt(-1)").is_err());
        assert_eq!(read("min(X1 + 1, 1) + max(3, 4)").unwrap(), 5.0);
        for (text, word) in [
            ("if(1, 2)", "if"),
            ("if(1)", "if"),
            ("if()", "if"),
            ("if(1, 2, 3, 4)", "if"),
            ("min(1)", "min"),
            ("max()", "max"),
            ("abs()", "abs"),
            ("abs(1, 2)", "abs"),
        ] {
            let e = read(text).expect_err(text);
            let message = e.to_string();
            assert!(message.contains(&format!("'{word}'")) && message.contains("argument"), "{message}");
        }
        // A call argument that is not a finite number is refused too.
        let e = read("min(1/0, 2)").expect_err("a non-finite argument");
        assert!(e.to_string().contains("value that is not a finite number"), "{e}");
    }

    /// The comparisons that do not exist are refused with what to write
    /// instead, and a chain of comparisons says to join them with `and`.
    #[test]
    fn comparison_mistakes_are_refused_with_a_reason() {
        let message = |text: &str| read(text).expect_err(text).to_string();
        assert!(message("X1 = 1").contains("write '=='"), "{}", message("X1 = 1"));
        assert!(message("X1 <> 1").contains("write '!='"), "{}", message("X1 <> 1"));
        assert!(message("0 < X1 < 5").contains("chains comparisons"), "{}", message("0 < X1 < 5"));
    }

    /// Keywords are not parameter names; a parameter that shares a call's
    /// name still reads when it is not called.
    #[test]
    fn keywords_are_not_parameter_names() {
        let words = |text: &str| names(text).into_iter().map(|(_, name)| name.to_owned()).collect::<Vec<_>>();
        assert_eq!(words("if(A > 0, min(B, C), abs(D))"), vec!["A", "B", "C", "D"]);
        assert_eq!(words("A and B or not C"), vec!["A", "B", "C"]);
        assert_eq!(words("min (B)"), vec!["B"], "a space before '(' still calls");
        assert_eq!(words("min + max"), vec!["min", "max"], "bare words are names");
        assert_eq!(words("android + notify"), vec!["android", "notify"]);
        let p = HashMap::from([("min", 5.0), ("abs", 2.0), ("notable", 1.5)]);
        let lookup = |name: &str, _depth: usize| p.get(name).copied();
        assert_eq!(evaluate("min + abs", 0, &lookup).unwrap(), 7.0);
        assert_eq!(evaluate("notable * 2", 0, &lookup).unwrap(), 3.0);
    }

    #[test]
    fn a_result_that_is_not_finite_is_refused() {
        assert!(read("X1/0").is_err());
        assert!(read("0/0").is_err());
    }

    /// A step worked out inside a sum, product or sign must be finite too,
    /// not only the answer: `1/(1/X)` with `X = 0` would otherwise turn its
    /// `1/0 = inf` into `1/inf = 0` and read as 0.
    #[test]
    fn a_step_that_is_not_finite_is_refused_before_it_can_cancel() {
        let zero = |name: &str, _depth: usize| (name == "X").then_some(0.0);
        let e = evaluate("1/(1/X)", 0, &zero).expect_err("1/0 under another division");
        assert!(e.to_string().contains("value that is not a finite number"), "{e}");
        assert_eq!(evaluate("1/(1/X)", 0, &|_, _| Some(2.0)).unwrap(), 2.0, "a finite step reads");
        // A literal too large to hold, product overflow and sum overflow are
        // all refused; a large finite value still reads.
        assert!(read("1e999").is_err());
        assert!(read("-1e999").is_err(), "a sign of a value that is not finite");
        assert!(read("1e308 * 10").is_err());
        assert!(read("1e308 + 1e308").is_err());
        assert_eq!(read("-1e308").unwrap(), -1e308);
        // A division by zero in a side that is not worked out is still fine.
        assert_eq!(evaluate("if(X > 0, 1/(1/X), 5)", 0, &zero).unwrap(), 5.0);
        assert_eq!(evaluate("1 > 0 or 1/(1/X) > 1", 0, &zero).unwrap(), 1.0);
    }

    /// Very deep nesting is refused with a message, not by recursing until
    /// the stack overflows; ordinary formulas, including many side-by-side
    /// parentheses and signs, are far shallower and still read.
    #[test]
    fn very_deep_nesting_is_refused_with_a_message() {
        for text in [
            format!("{}1{}", "(".repeat(100_000), ")".repeat(100_000)),
            format!("{}1", "-".repeat(100_000)),
            format!("{}1", "not ".repeat(100_000)),
        ] {
            let e = read(&text).expect_err("100000 levels of nesting");
            assert!(e.to_string().contains("nests more than 64 levels deep"), "{e}");
        }
        // Nesting below the limit reads, as do many siblings at one level.
        assert_eq!(read(&format!("{}1{}", "(".repeat(MAX_DEPTH - 1), ")".repeat(MAX_DEPTH - 1))).unwrap(), 1.0);
        assert_eq!(read(&format!("{}1", "-".repeat(MAX_DEPTH - 1))).unwrap(), -1.0, "63 signs is odd");
        assert_eq!(read(&vec!["(1)"; 100].join("+")).unwrap(), 100.0, "100 siblings are one level deep");
        // A caller that has already spent depth leaves less of the budget:
        // one parenthesis or a call at the limit is refused, a plain number
        // is not.
        assert_eq!(evaluate("1", MAX_DEPTH, &|_, _| None).unwrap(), 1.0);
        assert_eq!(evaluate("(1)", MAX_DEPTH - 1, &|_, _| None).unwrap(), 1.0);
        for text in ["(1)", "abs(1)", "if(1, 1, 1)", "not 1"] {
            let e = evaluate(text, MAX_DEPTH, &|_, _| None).unwrap_err();
            assert!(e.to_string().contains("more than 64 levels deep"), "{text}: {e}");
        }
    }

    #[test]
    fn names_match_by_the_callers_rules_not_the_readers() {
        // The importer's lookup ignores case; the reader itself just calls it.
        let p = params();
        let upper = |name: &str, _depth: usize| p.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| *v);
        assert_eq!(evaluate("asphalt_width/2", 0, &upper).unwrap(), 2.0);
        assert!(read("asphalt_width/2").is_err());
    }

    /// The words an expression writes are its parameter names, as the
    /// reader reads them: numbers (and their exponents) are not names, and
    /// names inside longer names are not separate words.
    #[test]
    fn the_names_an_expression_writes_are_its_parameter_words() {
        let words = |text: &str| names(text).into_iter().map(|(range, name)| (range, name.to_owned())).collect::<Vec<_>>();
        assert_eq!(
            words("Width/2 + Half*(Edge - 0.25)"),
            vec![(0..5, "Width".to_owned()), (10..14, "Half".to_owned()), (16..20, "Edge".to_owned())]
        );
        // A number's exponent is part of the number; 'E3' after it is not.
        assert_eq!(words("1e3 + E3"), vec![(6..8, "E3".to_owned())]);
        assert_eq!(words("1.5E-2"), Vec::new());
        // '_' starts a name, digits continue one; a number before a name
        // leaves the name whole.
        assert_eq!(words("_a2 + b2*3"), vec![(0..3, "_a2".to_owned()), (6..8, "b2".to_owned())]);
        // The exact text is found, so a caller can rewrite those ranges.
        let text = "WidthExtra + Width";
        let ranges: Vec<_> = names(text).into_iter().filter(|(_, name)| *name == "Width").map(|(range, _)| range).collect();
        assert_eq!(ranges, vec![13..18], "only the whole name matches");
    }

    /// Road's component designer has the same comparisons and logic as
    /// nodes (`logic_nodes.py`); the golden file is their answers
    /// (`tools/logic_dump.py`). The condition reader must give the same
    /// truth for every one, and the same number through `if`.
    #[test]
    fn conditions_match_roads_logic_nodes() {
        let golden: serde_json::Value = serde_json::from_str(include_str!("../../tests/golden/logic_nodes.json")).unwrap();
        let cases = golden["cases"].as_array().unwrap();
        assert!(cases.len() >= 250, "{} cases", cases.len());
        let none = |_: &str, _: usize| None;
        for case in cases {
            let text = case["expr"].as_str().unwrap();
            let want = case["value"].as_f64().unwrap();
            let got = evaluate_condition(text, &none).unwrap_or_else(|e| panic!("{text}: {e}"));
            assert_eq!(got, want, "{} `{text}`", case["node"]);
            // A value box reads the same expression the same way.
            assert_eq!(evaluate(text, 0, &none).unwrap(), want, "value box `{text}`");
        }
    }

    #[test]
    fn the_side_is_stored_as_its_keyword() {
        assert_eq!(side_keywords("side == -1"), "side == left");
        assert_eq!(side_keywords("side == 1"), "side == right");
        assert_eq!(side_keywords("side = +1"), "side = right");
        assert_eq!(side_keywords("side != -1.0 and P1.Y > 0"), "side != left and P1.Y > 0");
        assert_eq!(side_keywords("Edge.OFFSET < 0 or (side==-1)"), "Edge.OFFSET < 0 or (side==left)");
        assert_eq!(side_keywords("side == left"), "side == left", "already a keyword");
        // Not a whole comparison of the word with -1 or 1: left as written.
        for kept in ["side == 10", "side == 1.5", "side == 1 + X1", "2 * side == 1", "side == -1 * X1", "-1 == side", "side < 1", "inside == 1", "P1.side == 1", "side == 1e3"] {
            assert_eq!(side_keywords(kept), kept);
        }
        // Both spellings read the same on each side.
        for (sign, left, right) in [(-1.0, 1.0, 0.0), (1.0, 0.0, 1.0)] {
            let lookup = move |name: &str, _: usize| match name {
                "side" => Some(sign),
                "left" => Some(-1.0),
                "right" => Some(1.0),
                _ => None,
            };
            for (text, want) in [("side == left", left), ("side == -1", left), ("side = left", left), ("side == right", right), ("side == 1", right)] {
                assert_eq!(evaluate_condition(text, &lookup).unwrap(), want, "{text} on side {sign}");
                assert_eq!(evaluate_condition(&side_keywords(text), &lookup).unwrap(), want, "{text} stored, on side {sign}");
            }
        }
    }
}
