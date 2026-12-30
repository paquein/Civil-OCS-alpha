// SPDX-License-Identifier: GPL-3.0-or-later
//! The Report Creator's small, safe expression language: a column or a
//! filter computes a value from a row's fields. Nothing here can touch a
//! file, loop or call out; an expression is a tree of numbers, texts,
//! field names, operators and a fixed set of functions.
//!
//! ```text
//! [FG Elevation] - [EG Elevation]        a field with spaces goes in [ ]
//! Offset * 2                             a one-word field as it is
//! round(Elevation, 2)                    abs min max round floor ceil sqrt
//! if(Cut_Fill > 0, "Fill", "Cut")        if(test, then, else); _ reads as a space
//! Code & " at " & Station                & joins texts
//! Offset >= -5 and Offset <= 5           = != < <= > >= and or not
//! isempty(Ground)                        isempty(x), contains(text, part)
//! ```
//!
//! Values are numbers, texts or empty. Arithmetic on an empty value is
//! empty (a point off the surface has no cut/fill, not 0); division by
//! zero is empty too. A comparison is 1 or 0; `and`, `or`, `not` and
//! `if` read 0, empty and "" as false. Numbers are plain decimals
//! (`2.5`, `1e3`); a percent field holds a fraction (2 % is 0.02).

use crate::report::Cell;

/// A parsed expression.
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Num(f64),
    Text(String),
    Field(String),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Bin(Op, Box<Expr>, Box<Expr>),
    Call(Func, Vec<Expr>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
    Join,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Func {
    Abs,
    Min,
    Max,
    Round,
    Floor,
    Ceil,
    Sqrt,
    If,
    IsEmpty,
    Contains,
}

impl Func {
    const ALL: [(&'static str, Func); 10] = [
        ("abs", Func::Abs),
        ("min", Func::Min),
        ("max", Func::Max),
        ("round", Func::Round),
        ("floor", Func::Floor),
        ("ceil", Func::Ceil),
        ("sqrt", Func::Sqrt),
        ("if", Func::If),
        ("isempty", Func::IsEmpty),
        ("contains", Func::Contains),
    ];

    fn named(name: &str) -> Option<Func> {
        Self::ALL.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, f)| *f)
    }

    fn name(self) -> &'static str {
        Self::ALL.iter().find(|(_, f)| *f == self).map_or("?", |(n, _)| n)
    }

    /// Smallest and largest argument count.
    fn arity(self) -> (usize, usize) {
        match self {
            Func::Min | Func::Max => (1, usize::MAX),
            Func::Round => (1, 2),
            Func::If => (3, 3),
            Func::Contains => (2, 2),
            _ => (1, 1),
        }
    }
}

/// The names an expression list of the function names, for the window's
/// hint line.
pub const FUNCTIONS: &str = "abs, min, max, round(x, decimals), floor, ceil, sqrt, if(test, then, else), isempty, contains(text, part)";

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Text(String),
    Name(String),
    /// A `[bracketed name]`: always a field.
    Field(String),
    Sym(&'static str),
}

fn tokens(src: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(char::is_ascii_digit)) {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                let mut j = i + 1;
                if j < chars.len() && (chars[j] == '+' || chars[j] == '-') {
                    j += 1;
                }
                if j < chars.len() && chars[j].is_ascii_digit() {
                    i = j;
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let text: String = chars[start..i].iter().collect();
            let v: f64 = text.parse().map_err(|_| format!("'{text}' is not a number"))?;
            out.push(Tok::Num(v));
            continue;
        }
        if c == '"' || c == '\'' {
            let quote = c;
            let mut text = String::new();
            i += 1;
            loop {
                match chars.get(i) {
                    None => return Err(format!("a text opened with {quote} is not closed")),
                    Some(&q) if q == quote => {
                        // A doubled quote is one quote inside the text.
                        if chars.get(i + 1) == Some(&quote) {
                            text.push(quote);
                            i += 2;
                            continue;
                        }
                        i += 1;
                        break;
                    }
                    Some(&ch) => {
                        text.push(ch);
                        i += 1;
                    }
                }
            }
            out.push(Tok::Text(text));
            continue;
        }
        if c == '[' {
            let end = chars[i + 1..].iter().position(|&ch| ch == ']').ok_or("a field opened with [ is not closed with ]")?;
            let name: String = chars[i + 1..i + 1 + end].iter().collect();
            if name.trim().is_empty() {
                return Err("[ ] needs a field name inside".into());
            }
            out.push(Tok::Field(name.trim().to_owned()));
            i += end + 2;
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '.') {
                i += 1;
            }
            out.push(Tok::Name(chars[start..i].iter().collect()));
            continue;
        }
        let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
        let sym = match two.as_str() {
            "<=" => Some("<="),
            ">=" => Some(">="),
            "!=" | "<>" => Some("!="),
            "==" => Some("="),
            "&&" => Some("and"),
            "||" => Some("or"),
            _ => None,
        };
        if let Some(s) = sym {
            out.push(Tok::Sym(s));
            i += 2;
            continue;
        }
        let one = match c {
            '+' => "+",
            '-' => "-",
            '*' => "*",
            '/' => "/",
            '%' => "%",
            '^' => "^",
            '&' => "&",
            '=' => "=",
            '<' => "<",
            '>' => ">",
            '!' => "not",
            '(' => "(",
            ')' => ")",
            ',' => ",",
            other => return Err(format!("'{other}' is not part of an expression")),
        };
        out.push(Tok::Sym(one));
        i += 1;
    }
    Ok(out)
}

struct Parser {
    toks: Vec<Tok>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at)
    }

    fn sym(&self, s: &str) -> bool {
        match self.peek() {
            Some(Tok::Sym(t)) => *t == s,
            Some(Tok::Name(n)) => (s == "and" || s == "or" || s == "not") && n.eq_ignore_ascii_case(s),
            _ => false,
        }
    }

    fn eat(&mut self, s: &str) -> bool {
        if self.sym(s) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn or(&mut self) -> Result<Expr, String> {
        let mut l = self.and()?;
        while self.eat("or") {
            l = Expr::Bin(Op::Or, Box::new(l), Box::new(self.and()?));
        }
        Ok(l)
    }

    fn and(&mut self) -> Result<Expr, String> {
        let mut l = self.not()?;
        while self.eat("and") {
            l = Expr::Bin(Op::And, Box::new(l), Box::new(self.not()?));
        }
        Ok(l)
    }

    fn not(&mut self) -> Result<Expr, String> {
        if self.eat("not") {
            return Ok(Expr::Not(Box::new(self.not()?)));
        }
        self.cmp()
    }

    fn cmp(&mut self) -> Result<Expr, String> {
        let l = self.add()?;
        for (s, op) in [("=", Op::Eq), ("!=", Op::Ne), ("<=", Op::Le), (">=", Op::Ge), ("<", Op::Lt), (">", Op::Gt)] {
            if self.eat(s) {
                return Ok(Expr::Bin(op, Box::new(l), Box::new(self.add()?)));
            }
        }
        Ok(l)
    }

    fn add(&mut self) -> Result<Expr, String> {
        let mut l = self.mul()?;
        loop {
            let op = if self.eat("+") {
                Op::Add
            } else if self.eat("-") {
                Op::Sub
            } else if self.eat("&") {
                Op::Join
            } else {
                return Ok(l);
            };
            l = Expr::Bin(op, Box::new(l), Box::new(self.mul()?));
        }
    }

    fn mul(&mut self) -> Result<Expr, String> {
        let mut l = self.unary()?;
        loop {
            let op = if self.eat("*") {
                Op::Mul
            } else if self.eat("/") {
                Op::Div
            } else if self.eat("%") {
                Op::Rem
            } else {
                return Ok(l);
            };
            l = Expr::Bin(op, Box::new(l), Box::new(self.unary()?));
        }
    }

    fn unary(&mut self) -> Result<Expr, String> {
        if self.eat("-") {
            return Ok(Expr::Neg(Box::new(self.unary()?)));
        }
        if self.eat("+") {
            return self.unary();
        }
        let base = self.atom()?;
        if self.eat("^") {
            return Ok(Expr::Bin(Op::Pow, Box::new(base), Box::new(self.unary()?)));
        }
        Ok(base)
    }

    fn atom(&mut self) -> Result<Expr, String> {
        let Some(t) = self.peek().cloned() else { return Err("the expression ends too soon".into()) };
        self.at += 1;
        match t {
            Tok::Num(v) => Ok(Expr::Num(v)),
            Tok::Text(s) => Ok(Expr::Text(s)),
            Tok::Field(n) => Ok(Expr::Field(n)),
            Tok::Name(n) => {
                if self.sym("(") {
                    let f = Func::named(&n).ok_or_else(|| format!("'{n}' is not a function (there are {FUNCTIONS})"))?;
                    self.at += 1;
                    let mut args = Vec::new();
                    if !self.eat(")") {
                        loop {
                            args.push(self.or()?);
                            if self.eat(")") {
                                break;
                            }
                            if !self.eat(",") {
                                return Err(format!("{}(…): a ',' or ')' is missing", f.name()));
                            }
                        }
                    }
                    let (lo, hi) = f.arity();
                    if args.len() < lo || args.len() > hi {
                        let want = if lo == hi { format!("{lo}") } else if hi == usize::MAX { format!("{lo} or more") } else { format!("{lo} to {hi}") };
                        return Err(format!("{}() takes {want} values, not {}", f.name(), args.len()));
                    }
                    return Ok(Expr::Call(f, args));
                }
                match n.to_ascii_lowercase().as_str() {
                    "true" => Ok(Expr::Num(1.0)),
                    "false" => Ok(Expr::Num(0.0)),
                    "and" | "or" | "not" => Err(format!("'{n}' needs a value before or after it")),
                    _ => Ok(Expr::Field(n)),
                }
            }
            Tok::Sym("(") => {
                let e = self.or()?;
                if !self.eat(")") {
                    return Err("a '(' is not closed".into());
                }
                Ok(e)
            }
            Tok::Sym(s) => Err(format!("'{s}' is out of place")),
        }
    }
}

/// Parse `src`, or say what is wrong with it.
pub fn parse(src: &str) -> Result<Expr, String> {
    if src.trim().is_empty() {
        return Err("the expression is empty".into());
    }
    let mut p = Parser { toks: tokens(src)?, at: 0 };
    let e = p.or()?;
    if p.at < p.toks.len() {
        let rest = match &p.toks[p.at] {
            Tok::Num(v) => format!("{v}"),
            Tok::Text(t) => format!("\"{t}\""),
            Tok::Name(n) | Tok::Field(n) => n.clone(),
            Tok::Sym(s) => (*s).to_owned(),
        };
        return Err(format!("'{rest}' is out of place (an operator missing?)"));
    }
    Ok(e)
}

impl Expr {
    /// Every field name the expression reads, in order, once each.
    pub fn fields(&self) -> Vec<String> {
        let mut out = Vec::new();
        self.walk(&mut |e| {
            if let Expr::Field(n) = e {
                if !out.contains(n) {
                    out.push(n.clone());
                }
            }
        });
        out
    }

    fn walk(&self, f: &mut dyn FnMut(&Expr)) {
        f(self);
        match self {
            Expr::Neg(a) | Expr::Not(a) => a.walk(f),
            Expr::Bin(_, a, b) => {
                a.walk(f);
                b.walk(f);
            }
            Expr::Call(_, args) => args.iter().for_each(|a| a.walk(f)),
            _ => {}
        }
    }

    /// The value on one row: `field` gives a field's value, `None` when
    /// there is no such field (an error naming it).
    pub fn eval(&self, field: &dyn Fn(&str) -> Option<Cell>) -> Result<Cell, String> {
        Ok(match self {
            Expr::Num(v) => Cell::Num(*v),
            Expr::Text(t) => Cell::Text(t.clone()),
            Expr::Field(n) => field(n).ok_or_else(|| format!("no field '{n}'"))?,
            Expr::Neg(a) => match a.eval(field)? {
                Cell::Empty => Cell::Empty,
                v => Cell::Num(-number(&v)?),
            },
            Expr::Not(a) => bool_cell(!truthy(&a.eval(field)?)),
            Expr::Bin(Op::And, a, b) => bool_cell(truthy(&a.eval(field)?) && truthy(&b.eval(field)?)),
            Expr::Bin(Op::Or, a, b) => bool_cell(truthy(&a.eval(field)?) || truthy(&b.eval(field)?)),
            Expr::Bin(op, a, b) => binary(*op, a.eval(field)?, b.eval(field)?)?,
            Expr::Call(Func::If, args) => {
                if truthy(&args[0].eval(field)?) {
                    args[1].eval(field)?
                } else {
                    args[2].eval(field)?
                }
            }
            Expr::Call(f, args) => {
                let vals = args.iter().map(|a| a.eval(field)).collect::<Result<Vec<_>, _>>()?;
                call(*f, &vals)?
            }
        })
    }
}

fn bool_cell(b: bool) -> Cell {
    Cell::Num(if b { 1.0 } else { 0.0 })
}

/// 0, empty and "" are false.
pub fn truthy(c: &Cell) -> bool {
    match c {
        Cell::Empty => false,
        Cell::Num(v) => *v != 0.0 && !v.is_nan(),
        Cell::Text(t) => !t.is_empty(),
    }
}

fn number(c: &Cell) -> Result<f64, String> {
    match c {
        Cell::Num(v) => Ok(*v),
        Cell::Text(t) => t.trim().parse::<f64>().map_err(|_| format!("\"{t}\" is not a number")),
        Cell::Empty => Ok(f64::NAN),
    }
}

/// A cell as text, numbers in their shortest exact form.
pub fn text_of(c: &Cell) -> String {
    match c {
        Cell::Empty => String::new(),
        Cell::Text(t) => t.clone(),
        Cell::Num(v) => {
            let r = (v * 1e9).round() / 1e9;
            format!("{}", r + 0.0)
        }
    }
}

/// Compare two cells: numbers as numbers, otherwise as text ignoring case.
/// Empty sorts after everything.
pub fn compare(a: &Cell, b: &Cell) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (Cell::Empty, Cell::Empty) => Ordering::Equal,
        (Cell::Empty, _) => Ordering::Greater,
        (_, Cell::Empty) => Ordering::Less,
        (Cell::Num(x), Cell::Num(y)) => x.total_cmp(y),
        _ => {
            if let (Ok(x), Ok(y)) = (number(a), number(b)) {
                return x.total_cmp(&y);
            }
            text_of(a).to_lowercase().cmp(&text_of(b).to_lowercase())
        }
    }
}

/// Whether two cells are the same value (a number and a text that reads
/// as it are the same).
fn same(a: &Cell, b: &Cell) -> bool {
    match (a, b) {
        (Cell::Empty, Cell::Empty) => true,
        (Cell::Empty, Cell::Text(t)) | (Cell::Text(t), Cell::Empty) => t.is_empty(),
        (Cell::Empty, _) | (_, Cell::Empty) => false,
        (Cell::Num(x), Cell::Num(y)) => (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1.0),
        _ => match (number(a), number(b)) {
            (Ok(x), Ok(y)) => (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1.0),
            _ => text_of(a).eq_ignore_ascii_case(&text_of(b)),
        },
    }
}

fn binary(op: Op, a: Cell, b: Cell) -> Result<Cell, String> {
    use std::cmp::Ordering;
    match op {
        Op::Join => return Ok(Cell::Text(format!("{}{}", text_of(&a), text_of(&b)))),
        Op::Eq => return Ok(bool_cell(same(&a, &b))),
        Op::Ne => return Ok(bool_cell(!same(&a, &b))),
        Op::Lt | Op::Le | Op::Gt | Op::Ge => {
            if matches!(a, Cell::Empty) || matches!(b, Cell::Empty) {
                return Ok(bool_cell(false));
            }
            let o = compare(&a, &b);
            let r = match op {
                Op::Lt => o == Ordering::Less,
                Op::Le => o != Ordering::Greater,
                Op::Gt => o == Ordering::Greater,
                _ => o != Ordering::Less,
            };
            return Ok(bool_cell(r));
        }
        _ => {}
    }
    // `+` with a text that is not a number joins, as & does.
    if op == Op::Add && (matches!(&a, Cell::Text(t) if t.trim().parse::<f64>().is_err()) || matches!(&b, Cell::Text(t) if t.trim().parse::<f64>().is_err())) {
        return Ok(Cell::Text(format!("{}{}", text_of(&a), text_of(&b))));
    }
    if matches!(a, Cell::Empty) || matches!(b, Cell::Empty) {
        return Ok(Cell::Empty);
    }
    let (x, y) = (number(&a)?, number(&b)?);
    let v = match op {
        Op::Add => x + y,
        Op::Sub => x - y,
        Op::Mul => x * y,
        Op::Div => x / y,
        Op::Rem => x % y,
        Op::Pow => x.powf(y),
        _ => unreachable!("handled above"),
    };
    Ok(if v.is_finite() { Cell::Num(v) } else { Cell::Empty })
}

fn call(f: Func, vals: &[Cell]) -> Result<Cell, String> {
    let num = |k: usize| -> Result<Option<f64>, String> {
        match &vals[k] {
            Cell::Empty => Ok(None),
            c => number(c).map(Some).map_err(|e| format!("{}(): {e}", f.name())),
        }
    };
    let out = match f {
        Func::IsEmpty => return Ok(bool_cell(matches!(&vals[0], Cell::Empty) || matches!(&vals[0], Cell::Text(t) if t.is_empty()))),
        Func::Contains => return Ok(bool_cell(text_of(&vals[0]).to_lowercase().contains(&text_of(&vals[1]).to_lowercase()))),
        Func::Min | Func::Max => {
            let mut best: Option<f64> = None;
            for k in 0..vals.len() {
                if let Some(v) = num(k)? {
                    best = Some(match best {
                        None => v,
                        Some(b) if f == Func::Min => b.min(v),
                        Some(b) => b.max(v),
                    });
                }
            }
            best
        }
        Func::Round => {
            let d = if vals.len() > 1 { num(1)?.unwrap_or(0.0) } else { 0.0 };
            if !(0.0..=12.0).contains(&d) {
                return Err(format!("round(): {d} decimals; give 0 to 12"));
            }
            let s = 10f64.powi(d.round() as i32);
            num(0)?.map(|v| (v * s).round() / s)
        }
        Func::Abs => num(0)?.map(f64::abs),
        Func::Floor => num(0)?.map(f64::floor),
        Func::Ceil => num(0)?.map(f64::ceil),
        Func::Sqrt => num(0)?.map(f64::sqrt),
        Func::If => unreachable!("evaluated lazily"),
    };
    Ok(out.filter(|v| v.is_finite()).map_or(Cell::Empty, Cell::Num))
}
