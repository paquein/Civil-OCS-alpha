// SPDX-License-Identifier: GPL-3.0-or-later
//! Survey figures from coded point descriptions (WC10, field to finish).
//!
//! Road has no figures, so there are no golden values: the tests are worked
//! out by hand. A point's raw description names its figure in its first
//! word; its second word, when it is `BEG`, `END` or `CLS`, starts a new
//! figure of that code, ends the open one, or ends it closed. Any other
//! second word is a note and doesn't split the figure. Points join in
//! point-number order.
//!
//! A second word can also be `BCV` (begin curve), `ECV` (end curve) or
//! `RECT` (rectangle): the points from `BCV` to `ECV` become one true
//! circular arc through the first, middle and last of them, and a `RECT`
//! figure of 3 points becomes a rectangle whose third point sets the width
//! across the first side. Civil 3D's names are the defaults; a project's
//! `figure_codes.txt` renames them ([`parse_code_set`]).

use std::collections::HashMap;

use crate::names::find_named;
use crate::points::CogoPoint;
use crate::{err, Result};

/// A drawing command in a description's second word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Join {
    /// `BEG`: starts a new figure of the code.
    Beg,
    /// `END`: ends the open figure after this point.
    End,
    /// `CLS`: ends it, joining its last point back to its first.
    Cls,
    /// `BCV`: this point begins a curve.
    BegCurve,
    /// `ECV`: this point ends the curve; the figure goes on.
    EndCurve,
    /// `RECT`: this third point makes the figure a rectangle and ends it.
    Rect,
}

/// The six commands, in the order [`CodeSet::words`] gives their words.
const JOINS: [(&str, Join); 6] = [
    ("BEG", Join::Beg),
    ("END", Join::End),
    ("CLS", Join::Cls),
    ("BCV", Join::BegCurve),
    ("ECV", Join::EndCurve),
    ("RECT", Join::Rect),
];

/// The words that give a description's second word its meaning, by command
/// (`BEG`, `END`, `CLS`, `BCV`, `ECV`, `RECT`). The defaults are Civil 3D's
/// linework codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeSet {
    words: [String; 6],
}

impl Default for CodeSet {
    fn default() -> Self {
        Self { words: JOINS.map(|(name, _)| name.to_owned()) }
    }
}

impl CodeSet {
    /// The word for each command, in the order `BEG`, `END`, `CLS`, `BCV`,
    /// `ECV`, `RECT`.
    pub fn words(&self) -> &[String; 6] {
        &self.words
    }

    fn parse(&self, word: &str) -> Option<Join> {
        self.words.iter().position(|w| w.eq_ignore_ascii_case(word)).map(|i| JOINS[i].1)
    }
}

/// Reads a project's code-set file: one `NAME=word` line per command, with
/// `NAME` one of `BEG`, `END`, `CLS`, `BCV`, `ECV`, `RECT`; blank lines and
/// `#` comments are skipped. A command not named keeps its default. A bad
/// line (no `=`, an unknown name, a word that is empty, holds a space or is
/// already another command's) is named in the second result and ignored.
pub fn parse_code_set(text: &str) -> (CodeSet, Vec<String>) {
    let mut set = CodeSet::default();
    let mut bad: Vec<String> = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let at = i + 1;
        let Some((name, word)) = line.split_once('=') else {
            bad.push(format!("line {at} '{line}': expected NAME=word"));
            continue;
        };
        let (name, word) = (name.trim().to_ascii_uppercase(), word.trim());
        let Some(slot) = JOINS.iter().position(|(n, _)| *n == name) else {
            bad.push(format!("line {at} '{line}': unknown command '{name}' (BEG, END, CLS, BCV, ECV, RECT)"));
            continue;
        };
        if word.is_empty() || word.split_whitespace().count() != 1 {
            bad.push(format!("line {at} '{line}': give one word"));
            continue;
        }
        if set.words.iter().enumerate().any(|(k, w)| k != slot && w.eq_ignore_ascii_case(word)) {
            bad.push(format!("line {at} '{line}': '{word}' is already another command's word"));
            continue;
        }
        set.words[slot] = word.to_owned();
    }
    (set, bad)
}

/// One vertex of a figure.
#[derive(Debug, Clone, PartialEq)]
pub struct FigurePoint {
    /// The point's number in the project.
    pub number: u32,
    /// Northing, easting and elevation. A point with no elevation is at 0.
    pub position: [f64; 3],
    /// The project point had an elevation. When it did not, `position[2]` is
    /// 0 and [`Figure::length3d`] is not reliable.
    pub has_elevation: bool,
}

/// A circular arc between two neighbouring vertices of a figure
/// (`BCV` … `ECV`): `points[from]` to `points[from + 1]` run along it, not
/// straight. Angles are in the drawing's x = easting, y = northing frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Curve {
    /// The index in [`Figure::points`] of the curve's first vertex.
    pub from: usize,
    /// Northing and easting of the centre.
    pub center: [f64; 2],
    pub radius: f64,
    /// Counter-clockwise start and end angles (radians, as an arc entity
    /// takes them), from the centre; the arc runs from `start` up to `end`.
    pub start_angle: f64,
    pub end_angle: f64,
    /// The angle swept (radians, 0 to 2π).
    pub sweep: f64,
    /// The points that were between the two ends, whose positions fix the
    /// arc: they are not vertices of the figure.
    pub between: Vec<u32>,
}

/// A run of points with one code, in point-number order.
#[derive(Debug, Clone, PartialEq)]
pub struct Figure {
    /// The code as the figure's first point spells it.
    pub code: String,
    /// The points, in drawing order.
    pub points: Vec<FigurePoint>,
    /// `CLS` joined the last point back to the first.
    pub closed: bool,
    /// The segments that are arcs (see [`Curve`]).
    pub curves: Vec<Curve>,
}

impl Figure {
    fn curve_at(&self, i: usize) -> Option<&Curve> {
        self.curves.iter().find(|c| c.from == i)
    }

    /// The plan length of the segment from vertex `i` to the next
    /// (wrapping): an arc's length, else the straight distance.
    fn plan_segment(&self, i: usize) -> f64 {
        if let Some(c) = self.curve_at(i) {
            return c.radius * c.sweep;
        }
        let (a, b) = (&self.points[i], &self.points[(i + 1) % self.points.len()]);
        (b.position[0] - a.position[0]).hypot(b.position[1] - a.position[1])
    }

    /// The segments, as the vertex each starts at: the last one is the
    /// closing one when closed.
    fn segments(&self) -> std::ops::Range<usize> {
        let n = self.points.len();
        0..if n < 2 { 0 } else if self.closed { n } else { n - 1 }
    }

    /// Plan length: the segments' horizontal lengths (arcs along the arc),
    /// plus the closing one when closed.
    pub fn plan_length(&self) -> f64 {
        self.segments().map(|i| self.plan_segment(i)).sum()
    }

    /// The numbers of the figure's points the project gave no elevation for:
    /// they sit at 0, so [`Figure::length3d`] is not reliable. Empty when
    /// every point has an elevation.
    pub fn points_without_elevation(&self) -> Vec<u32> {
        let mut v: Vec<u32> = self.points.iter().filter(|p| !p.has_elevation).map(|p| p.number).collect();
        // A RECT's two new corners share the third point's number.
        v.sort_unstable();
        v.dedup();
        v
    }

    /// 3D length: the segments' slope lengths (an arc's length along the
    /// arc, with the end elevations' difference), plus the closing one when
    /// closed. Unreliable when a point has no elevation: see
    /// [`Figure::points_without_elevation`].
    pub fn length3d(&self) -> f64 {
        self.segments()
            .map(|i| {
                let dz = self.points[(i + 1) % self.points.len()].position[2] - self.points[i].position[2];
                self.plan_segment(i).hypot(dz)
            })
            .sum()
    }
}

/// A figure that ended with fewer than 2 points: reported, not made.
#[derive(Debug, Clone, PartialEq)]
pub struct ShortFigure {
    pub code: String,
    /// The point numbers it had.
    pub numbers: Vec<u32>,
}

/// What a set of descriptions made.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Figures {
    /// The figures, in the order their first point came.
    pub figures: Vec<Figure>,
    /// Figures that ended with fewer than 2 points.
    pub short: Vec<ShortFigure>,
    /// Things the descriptions asked for that could not be done (a curve
    /// with no end, a rectangle of other than 3 points, …): each is drawn
    /// as plain straight linework instead.
    pub notes: Vec<String>,
}

/// What building the figures has gathered so far.
struct State {
    /// A slot per figure in the order its first point came: filled when it
    /// reaches 2 points, empty when reported short.
    slots: Vec<Option<Figure>>,
    short: Vec<ShortFigure>,
    notes: Vec<String>,
    /// The points of the curve being read (`BCV` first), by code.
    curving: HashMap<String, Vec<FigurePoint>>,
}

impl State {
    fn figure(&mut self, i: usize) -> &mut Figure {
        self.slots[i].as_mut().expect("an open figure's slot")
    }

    /// A curve with no `ECV` before the figure ended: its points join
    /// straight.
    fn flush_curve(&mut self, key: &str, i: usize) {
        let Some(buf) = self.curving.remove(key) else { return };
        let begin = buf[0].number;
        let code = self.figure(i).code.clone();
        self.notes.push(format!("{code}: curve from point {begin} has no end code, so its points are joined straight"));
        self.figure(i).points.extend(buf.into_iter().skip(1));
    }

    /// The curve `buf` (begin, the points between, end) is read: one arc.
    fn make_curve(&mut self, i: usize, buf: Vec<FigurePoint>) {
        let code = self.figure(i).code.clone();
        let (a, c) = (&buf[0], &buf[buf.len() - 1]);
        let straight = |this: &mut Self, why: String| {
            this.notes.push(format!("{code}: {why}, so its points are joined straight"));
            this.figure(i).points.extend(buf.iter().skip(1).cloned());
        };
        if buf.len() < 3 {
            return straight(self, format!("curve from point {} to {} has no point between", a.number, c.number));
        }
        let b = &buf[buf.len() / 2];
        let Some((center, radius)) = circle3(a.position, b.position, c.position) else {
            return straight(self, format!("curve from point {} to {} runs in a straight line", a.number, c.number));
        };
        // xy frame: x = easting, y = northing.
        let (bx, by) = (b.position[1] - a.position[1], b.position[0] - a.position[0]);
        let (cx, cy) = (c.position[1] - b.position[1], c.position[0] - b.position[0]);
        let ccw = bx * cy - by * cx > 0.0;
        let ang = |p: &FigurePoint| (p.position[0] - center[0]).atan2(p.position[1] - center[1]);
        let tau = std::f64::consts::TAU;
        let (ta, tc) = (ang(a), ang(c));
        let (start_angle, end_angle, sweep) = if ccw {
            (ta, tc, (tc - ta).rem_euclid(tau))
        } else {
            (tc, ta, (ta - tc).rem_euclid(tau))
        };
        // The points between lie on the arc through the first, middle and
        // last; one that is off it by more than 5 cm is named.
        let off: Vec<u32> = buf[1..buf.len() - 1]
            .iter()
            .filter(|p| ((p.position[0] - center[0]).hypot(p.position[1] - center[1]) - radius).abs() > 0.05)
            .map(|p| p.number)
            .collect();
        if !off.is_empty() {
            self.notes.push(format!(
                "{code}: {} {} {} more than 0.05 m off the arc through points {}, {} and {}",
                crate::format::one_or(off.len(), "point", "points"),
                crate::points::describe_numbers(&off),
                crate::format::one_or(off.len(), "is", "are"),
                a.number,
                b.number,
                c.number
            ));
        }
        // The arc is drawn flat at its first point's elevation.
        if a.has_elevation && c.has_elevation && (a.position[2] - c.position[2]).abs() > 0.001 {
            self.notes.push(format!(
                "{code}: curve from point {} to {} is drawn flat at point {}'s elevation, but its ends differ by {:.3} m",
                a.number,
                c.number,
                a.number,
                (c.position[2] - a.position[2]).abs()
            ));
        }
        let between = buf[1..buf.len() - 1].iter().map(|p| p.number).collect();
        let fig = self.figure(i);
        fig.points.push(c.clone());
        let from = fig.points.len() - 2;
        fig.curves.push(Curve { from, center, radius, start_angle, end_angle, sweep, between });
    }

    /// The figure of `key` at slot `i` ends: a curve left open joins
    /// straight, then a figure under 2 points is reported.
    fn end(&mut self, key: &str, i: usize) {
        self.flush_curve(key, i);
        finish(&mut self.slots, &mut self.short, i);
    }
}

/// The centre (northing, easting) and radius of the circle through three
/// points (northing, easting, …), or `None` when they run straight.
fn circle3(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> Option<([f64; 2], f64)> {
    // x = easting, y = northing, with `a` as the origin for precision.
    let (bx, by) = (b[1] - a[1], b[0] - a[0]);
    let (cx, cy) = (c[1] - a[1], c[0] - a[0]);
    let d = 2.0 * (bx * cy - by * cx);
    let scale = bx.hypot(by).max(cx.hypot(cy));
    if d.abs() <= 1e-9 * scale * scale {
        return None;
    }
    let (b2, c2) = (bx * bx + by * by, cx * cx + cy * cy);
    let ux = (cy * b2 - by * c2) / d;
    let uy = (bx * c2 - cx * b2) / d;
    let r = ux.hypot(uy);
    // A radius of 1000 km or more is a straight line to a survey.
    (r.is_finite() && r < 1e6).then_some(([a[0] + uy, a[1] + ux], r))
}

/// The figures among `points`, in point-number order. `codes`, when given,
/// keeps only those codes; an unknown one is refused with the codes the
/// points have. `set` gives the words that start, end and close figures and
/// curves. A point whose description has no first word is not a figure
/// point. Fails when no point has a figure code at all.
pub fn build(points: &[&CogoPoint], codes: Option<&[String]>, set: &CodeSet) -> Result<Figures> {
    let mut ordered: Vec<&CogoPoint> = points.to_vec();
    ordered.sort_by_key(|p| p.number);

    let available = codes_of(&ordered);
    if available.is_empty() {
        return err("No point description gives a figure code");
    }
    let wanted = match codes {
        None => None,
        Some(list) => {
            let mut out: Vec<String> = Vec::new();
            for c in list {
                let c = c.trim();
                match find_named(&available, c) {
                    Some(i) if !out.iter().any(|w: &String| w.eq_ignore_ascii_case(&available[i])) => out.push(available[i].clone()),
                    Some(_) => {}
                    None => return err(format!("No figure code '{c}' (codes: {})", available.join(", "))),
                }
            }
            if out.is_empty() {
                return err("CODE= names no figure code");
            }
            Some(out)
        }
    };
    let keep = |code: &str| wanted.as_ref().is_none_or(|w| w.iter().any(|c| c.eq_ignore_ascii_case(code)));

    // `open` maps a code in any case to its open figure's slot.
    let mut st = State { slots: Vec::new(), short: Vec::new(), notes: Vec::new(), curving: HashMap::new() };
    let mut open: HashMap<String, usize> = HashMap::new();

    for p in &ordered {
        let Some(code) = code_of(p) else { continue };
        if !keep(code) {
            continue;
        }
        let key = code.to_lowercase();
        let join = p.desc.split_whitespace().nth(1).and_then(|w| set.parse(w));
        // BEG ends the open figure before its own point joins; END, CLS and
        // RECT take their point first and end after it.
        if join == Some(Join::Beg) {
            if let Some(i) = open.remove(&key) {
                st.end(&key, i);
            }
        }
        let i = match open.get(&key) {
            Some(&i) => i,
            None => {
                st.slots.push(Some(Figure { code: code.to_owned(), points: Vec::new(), closed: false, curves: Vec::new() }));
                open.insert(key.clone(), st.slots.len() - 1);
                st.slots.len() - 1
            }
        };
        let fp = FigurePoint {
            number: p.number,
            position: [p.northing, p.easting, p.elevation.unwrap_or(0.0)],
            has_elevation: p.elevation.is_some(),
        };
        if join == Some(Join::EndCurve) {
            if let Some(mut buf) = st.curving.remove(&key) {
                buf.push(fp);
                st.make_curve(i, buf);
                continue;
            }
            st.notes.push(format!("{code}: point {} ends a curve that was never begun, so it is a plain point", p.number));
        } else if st.curving.contains_key(&key) {
            if join.is_none() {
                // A point inside a curve: it shapes the arc, it is no vertex.
                st.curving.get_mut(&key).expect("a curve being read").push(fp);
                continue;
            }
            st.flush_curve(&key, i);
        }
        st.figure(i).points.push(fp.clone());
        if join == Some(Join::BegCurve) {
            st.curving.insert(key.clone(), vec![fp]);
        }
        match join {
            Some(Join::End) => {
                open.remove(&key);
                st.end(&key, i);
            }
            Some(Join::Cls) => {
                st.figure(i).closed = true;
                open.remove(&key);
                st.end(&key, i);
            }
            Some(Join::Rect) => {
                if let Err(why) = make_rect(st.figure(i)) {
                    st.notes.push(format!("{code}: {why}, so the figure just ends at point {}", p.number));
                }
                open.remove(&key);
                st.end(&key, i);
            }
            _ => {}
        }
    }
    // A figure still open at the last point ends there, as with END. The
    // slots are finished in order so the report doesn't follow a hash.
    let mut left: Vec<(usize, String)> = open.into_iter().map(|(k, i)| (i, k)).collect();
    left.sort_unstable();
    for (i, key) in left {
        st.end(&key, i);
    }
    Ok(Figures { figures: st.slots.into_iter().flatten().collect(), short: st.short, notes: st.notes })
}

/// A figure of 3 points becomes a rectangle: the first side is kept and the
/// third point sets the width across it (the third point is moved onto the
/// perpendicular, and a fourth corner is added). The new corners take the
/// third point's number and elevation.
fn make_rect(f: &mut Figure) -> std::result::Result<(), String> {
    if !f.curves.is_empty() {
        return Err("a figure with a curve can't be a rectangle".into());
    }
    if f.points.len() != 3 {
        return Err(format!("a rectangle takes 3 points, this has {}", f.points.len()));
    }
    let (p1, p2, p3) = (f.points[0].clone(), f.points[1].clone(), f.points[2].clone());
    let (dn, de) = (p2.position[0] - p1.position[0], p2.position[1] - p1.position[1]);
    let side = dn.hypot(de);
    if side < 1e-9 {
        return Err("a rectangle's first two points are the same place".into());
    }
    // Unit normal to the first side: the first side rotated a quarter turn
    // counter-clockwise (northing, easting).
    let (wn, we) = (-de / side, dn / side);
    let width = (p3.position[0] - p1.position[0]) * wn + (p3.position[1] - p1.position[1]) * we;
    if width.abs() < 1e-9 {
        return Err("a rectangle's third point is on the line of its first side".into());
    }
    let corner = |from: &FigurePoint| FigurePoint {
        number: p3.number,
        position: [from.position[0] + width * wn, from.position[1] + width * we, p3.position[2]],
        has_elevation: p3.has_elevation,
    };
    f.points = vec![p1.clone(), p2.clone(), corner(&p2), corner(&p1)];
    f.closed = true;
    Ok(())
}

/// The figure codes in `ordered`, each spelling once, in first-point order.
fn codes_of(points: &[&CogoPoint]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in points {
        let Some(code) = code_of(p) else { continue };
        if !out.iter().any(|c| c.eq_ignore_ascii_case(code)) {
            out.push(code.to_owned());
        }
    }
    out
}

/// A point's figure code: its description's first word.
fn code_of(p: &CogoPoint) -> Option<&str> {
    p.desc.split_whitespace().next()
}

/// A figure ended: keep it when it has 2 or more points, else report it.
fn finish(slots: &mut [Option<Figure>], short: &mut Vec<ShortFigure>, i: usize) {
    let Some(figure) = slots[i].take() else { return };
    if figure.points.len() >= 2 {
        slots[i] = Some(figure);
    } else {
        short.push(ShortFigure { code: figure.code, numbers: figure.points.iter().map(|p| p.number).collect() });
    }
}
