// SPDX-License-Identifier: GPL-3.0-or-later
//! Profile labels in profile views (Civil 3D's profile label sets): grades
//! on tangents, PVI and vertical curve stacks, BVC/EVC ticks, and high and
//! low points, on `C-PROF-LBL`. Positions are in view units (vertical
//! exaggeration applies to them, never to the numbers shown).

use crate::pview::{Frame, ProfileView};
use civil_engine::alignment::Alignment;
use civil_engine::names::find_stored;
use civil_engine::profile::{pvi_report, Profile, PviRow, ProfileData, Source};
use ocs_plugin_api::host::codec::entities::{Line, LwPolyline, Text, TextHorizontalAlignment as H, TextVerticalAlignment as V};
use ocs_plugin_api::host::codec::types::{Color, Vector2, Vector3};
use ocs_plugin_api::host::EntityType;

pub const LAYER_PROF_LBL: &str = "C-PROF-LBL";

/// Which profile labels are drawn (`profilelabels.json`; all on by default).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProfileLabelSet {
    pub grades: bool,
    pub curves: bool,
    pub bvc_evc: bool,
    pub high_low: bool,
}

impl Default for ProfileLabelSet {
    fn default() -> Self {
        Self { grades: true, curves: true, bvc_evc: true, high_low: true }
    }
}

/// A grade (fraction) as "+2.00%".
pub fn grade_text(g: f64) -> String {
    let pct = g * 100.0;
    let pct = if pct.abs() < 0.005 { 0.0 } else { pct };
    format!("{}{pct:.2}%", if pct >= 0.0 { "+" } else { "" })
}

/// The lines of a PVI's box label, left to right: `STA:` and `Elev:` with
/// three decimals, then K and the curve's length when the PVI has a curve.
pub fn pvi_lines(a: &Alignment, fmt: crate::draw::StationFormat, r: &PviRow) -> Vec<String> {
    let mut out = vec![
        format!("STA: {}", fmt.format(a.internal_to_station(r.station))),
        format!("Elev: {:.3}", r.elevation),
    ];
    if let Some(c) = &r.curve {
        if c.k.is_finite() {
            out.push(format!("K {:.2}", c.k));
        }
        out.push(format!("LVC {:.2}", c.length));
    }
    out
}

/// "BVC STA 1+130.00 EL 102.400" (or EVC).
pub fn end_text(a: &Alignment, fmt: crate::draw::StationFormat, what: &str, (s, z): (f64, f64)) -> String {
    format!("{what} STA {} EL {z:.3}", fmt.format(a.internal_to_station(s)))
}

/// "HIGH PT 1+140.00 EL 102.950" on a crest, "LOW PT …" on a sag.
pub fn high_low_text(a: &Alignment, fmt: crate::draw::StationFormat, crest: bool, (s, z): (f64, f64)) -> String {
    format!("{} PT {} EL {z:.3}", if crest { "HIGH" } else { "LOW" }, fmt.format(a.internal_to_station(s)))
}

/// Whether the stack of a PVI goes up: crest, or no grade change.
pub fn stack_up(r: &PviRow) -> bool {
    match (r.grade_in, r.grade_out) {
        (Some(g1), Some(g2)) => g2 <= g1,
        _ => true,
    }
}

/// A grade label's insertion point and rotation at a spot on its tangent:
/// `along` is the fraction from the first PVI to the second, and `side` +1
/// puts the text above the drawn line, -1 below it, clearing the line by
/// half a text height either way.
pub fn grade_place_at(p0: (f64, f64), p1: (f64, f64), h: f64, along: f64, side: f64) -> ((f64, f64), f64) {
    let (dx, dy) = (p1.0 - p0.0, p1.1 - p0.1);
    let ang = dy.atan2(dx);
    let (sin, cos) = ang.sin_cos();
    let at = (p0.0 + dx * along, p0.1 + dy * along);
    // Above: the text's bottom half a height off the line. Below: its top
    // half a height off the line, so it hangs under it.
    let off = if side > 0.0 { 0.5 * h } else { -1.5 * h };
    ((at.0 - sin * off, at.1 + cos * off), ang)
}

/// The PVI label box's padding and line spacing, in text heights, and the
/// leader from the PVI to the box.
const BOX_PAD: f64 = 0.5;
const BOX_GAP: f64 = 1.5;
const BOX_LEADER: f64 = 4.0;
/// The pen advance of each printable ASCII character in Liberation Sans
/// Regular (the face `CIVIL` names on Linux, #2415), in the host's 9-unit
/// cap-height space. Read from `LiberationSans-Regular.ttf`: the `hmtx`
/// advances scaled by 9 / 1409, 1409 being the `yMax` of the capital `A`'s
/// outline, which is how the host measures a TrueType face's text height
/// (`ttf_glyph::capital_units`). The face has no extra letter spacing: each
/// advance already ends at the next glyph's pen. Index 0 is `' '`, its word
/// spacing. The host justifies text on this pen advance box (`[0, advance]`),
/// not on the ink, so this is the width to lay out and size labels with
/// (measured on the host: the advance runs 0.7–2.5% wider than the ink).
const LIBERATION_ADVANCE: [f64; 95] = [
    3.63449, 3.63449, 4.64372, 7.27537, 7.27537, 11.63165, 8.72534, 2.49752, 4.35628, 4.35628, 5.09084, 7.63946,
    3.63449, 4.35628, 3.63449, 3.63449, 7.27537, 7.27537, 7.27537, 7.27537, 7.27537, 7.27537, 7.27537, 7.27537,
    7.27537, 7.27537, 3.63449, 3.63449, 7.63946, 7.63946, 7.63946, 7.27537, 13.27963, 8.72534, 8.72534, 9.44713,
    9.44713, 8.72534, 7.99077, 10.17530, 9.44713, 3.63449, 6.54081, 8.72534, 7.27537, 10.89709, 9.44713, 10.17530,
    8.72534, 10.17530, 9.44713, 8.72534, 7.99077, 9.44713, 8.72534, 12.34705, 8.72534, 8.72534, 7.99077, 3.63449,
    3.63449, 3.63449, 6.13840, 7.27537, 4.35628, 7.27537, 7.27537, 6.54081, 7.27537, 7.27537, 3.63449, 7.27537,
    7.27537, 2.90632, 2.90632, 6.54081, 2.90632, 10.89709, 7.27537, 7.27537, 7.27537, 7.27537, 4.35628, 6.54081,
    3.63449, 7.27537, 6.54081, 9.44713, 6.54081, 6.54081, 6.54081, 4.36906, 3.39815, 4.36906, 7.63946,
];
/// A missing glyph's pen advance (the face's `?`).
const LIBERATION_MISSING: f64 = 7.27537;
/// `Δ` (U+0394), drawn in curve labels (`draw.rs` segment text): `hmtx` 1368
/// × 9 / 1409. It is not the missing glyph's `?` (7.27537).
const LIBERATION_DELTA: f64 = 8.73811;
/// `°` (U+00B0), drawn in the `dms` angle text: `hmtx` 819 × 9 / 1409.
const LIBERATION_DEGREE: f64 = 5.23137;

/// `·` (U+00B7), between the parts of a region label: `hmtx` 682 × 9 / 1409.
const LIBERATION_MIDDOT: f64 = 4.35628;
/// `→` (U+2192), between a region label's stations: `hmtx` 2048 × 9 / 1409.
const LIBERATION_ARROW: f64 = 13.08162;

/// One character's pen advance in the 9-unit cap-height space.
fn advance(c: char) -> f64 {
    match c {
        '·' => LIBERATION_MIDDOT,
        '→' => LIBERATION_ARROW,
        'Δ' => LIBERATION_DELTA,
        '°' => LIBERATION_DEGREE,
        ' '..='~' => LIBERATION_ADVANCE[c as usize - ' ' as usize],
        _ => LIBERATION_MISSING,
    }
}

/// The pen width of `s` at text height `h`, in drawing units.
pub(crate) fn width(value: &str, h: f64) -> f64 {
    let units: f64 = value.chars().map(advance).sum();
    units / 9.0 * h
}
/// ACI 8, grey: the box and its leader, readable on light and dark.
const BOX_COLOR: i16 = 8;

/// Where a PVI's box label goes, in view units: the box's lower-left and
/// upper-right corners, where each line's text starts (left to right), and
/// the leader's far end at the box.
#[derive(Debug, Clone, PartialEq)]
pub struct BoxPlace {
    pub min: (f64, f64),
    pub max: (f64, f64),
    pub at: Vec<(f64, f64)>,
    pub end: (f64, f64),
}

/// The box above (crest) or below (sag) the PVI, its lines written at 90°
/// reading bottom to top, with a leader back to the PVI.
#[cfg(test)]
pub fn box_place(pvi: (f64, f64), lines: &[String], up: bool, h: f64) -> BoxPlace {
    let pad = BOX_PAD * h;
    let n = lines.len().max(1);
    let box_w = 2.0 * pad + h + (n - 1) as f64 * BOX_GAP * h;
    let depth = lines.iter().map(|s| width(s, h)).fold(0.0_f64, f64::max) + 2.0 * pad;
    let sign = if up { 1.0 } else { -1.0 };
    let end = (pvi.0, pvi.1 + sign * BOX_LEADER * h);
    let (bottom, top) = if up { (end.1, end.1 + depth) } else { (end.1 - depth, end.1) };
    let left = pvi.0 - box_w / 2.0;
    let at = (0..n).map(|i| (left + pad + 0.5 * h + i as f64 * BOX_GAP * h, bottom + pad)).collect();
    BoxPlace { min: (left, bottom), max: (left + box_w, top), at, end }
}

/// A PVI's label: the thin grey box, its lines at 90°, and the vertical
/// leader from the PVI to the box.
#[cfg(test)]
pub fn pvi_box(pvi: (f64, f64), lines: &[String], up: bool, h: f64) -> Vec<EntityType> {
    pvi_box_at(pvi, lines, h, &box_place(pvi, lines, up, h))
}

/// A PVI's box label at an arbitrary placement: its lines in that box, and
/// a leader from the PVI to the nearest point of the box's near edge.
fn pvi_box_at(pvi: (f64, f64), lines: &[String], h: f64, place: &BoxPlace) -> Vec<EntityType> {
    let mut out = vec![grey_line(pvi, place.end)];
    let mut pl = LwPolyline::new();
    for p in [place.min, (place.max.0, place.min.1), place.max, (place.min.0, place.max.1)] {
        pl.add_point(Vector2::new(p.0, p.1));
    }
    pl.is_closed = true;
    pl.common.layer = LAYER_PROF_LBL.into();
    pl.common.color = Color::from_index(BOX_COLOR);
    out.push(EntityType::LwPolyline(pl));
    for (s, at) in lines.iter().zip(&place.at) {
        out.push(text(s.clone(), *at, h, std::f64::consts::FRAC_PI_2, H::Left, V::Middle));
    }
    out
}

/// Clearance left between labels that must not touch, in text heights.
pub(crate) const LABEL_CLEAR: f64 = 0.5;

/// An oriented rectangle around a drawn label, in view units: its centre,
/// half its length along the text's baseline, half its height, and the
/// baseline's angle. Text is measured at the host face's advances ([`width`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LabelRect {
    cx: f64,
    cy: f64,
    hw: f64,
    hh: f64,
    rot: f64,
}

impl LabelRect {
    /// The rectangle a text of `s` at `at` covers, with the same insertion
    /// and alignment rules as the host's TEXT.
    fn text(s: &str, at: (f64, f64), h: f64, rot: f64, ha: H, va: V) -> Self {
        let w = width(s, h);
        let (sin, cos) = rot.sin_cos();
        let ha_off = match ha {
            H::Right => -w / 2.0,
            H::Center | H::Middle => 0.0,
            _ => w / 2.0,
        };
        let va_off = match va {
            V::Top => -h / 2.0,
            V::Middle => 0.0,
            _ => h / 2.0,
        };
        Self { cx: at.0 + cos * ha_off - sin * va_off, cy: at.1 + sin * ha_off + cos * va_off, hw: w / 2.0, hh: h / 2.0, rot }
    }

    /// The rectangle a drawn TEXT covers.
    pub(crate) fn from_text(t: &Text) -> Self {
        Self::text(&t.value, (t.insertion_point.x, t.insertion_point.y), t.height, t.rotation, t.horizontal_alignment, t.vertical_alignment)
    }

    /// The rectangle a PVI's axis-aligned box covers.
    fn from_box(min: (f64, f64), max: (f64, f64)) -> Self {
        Self { cx: (min.0 + max.0) / 2.0, cy: (min.1 + max.1) / 2.0, hw: (max.0 - min.0) / 2.0, hh: (max.1 - min.1) / 2.0, rot: 0.0 }
    }

    /// Its bounding box: (min x, min y, max x, max y).
    fn aabb(&self) -> (f64, f64, f64, f64) {
        let (sin, cos) = self.rot.sin_cos();
        let hx = self.hw * cos.abs() + self.hh * sin.abs();
        let hy = self.hw * sin.abs() + self.hh * cos.abs();
        (self.cx - hx, self.cy - hy, self.cx + hx, self.cy + hy)
    }

    /// Whether the whole rectangle is inside the axis-aligned box with
    /// corners `min` and `max` (a hair of slack for rounding).
    fn inside(&self, min: (f64, f64), max: (f64, f64)) -> bool {
        let b = self.aabb();
        b.0 >= min.0 - 1e-9 && b.1 >= min.1 - 1e-9 && b.2 <= max.0 + 1e-9 && b.3 <= max.1 + 1e-9
    }
}

/// A rectangle's centre and half-width projected on `axis`.
fn spread(r: &LabelRect, axis: (f64, f64)) -> (f64, f64) {
    let (sin, cos) = r.rot.sin_cos();
    let c = r.cx * axis.0 + r.cy * axis.1;
    let hw = r.hw * (cos * axis.0 + sin * axis.1).abs() + r.hh * (-sin * axis.0 + cos * axis.1).abs();
    (c, hw)
}

/// Whether two labels overlap with `gap` between them: the separating-axis
/// test on their own four axes, so a rotated grade is measured along its line.
fn overlaps(a: &LabelRect, b: &LabelRect, gap: f64) -> bool {
    let (sa, ca) = a.rot.sin_cos();
    let (sb, cb) = b.rot.sin_cos();
    [(ca, sa), (-sa, ca), (cb, sb), (-sb, cb)].into_iter().all(|axis| {
        let (pa, ra) = spread(a, axis);
        let (pb, rb) = spread(b, axis);
        (pa - pb).abs() < ra + rb + gap
    })
}

/// A leader as a zero-thickness rectangle, so the same overlap test covers
/// it. Leaders are checked at `gap = 0`: two that start at the same point
/// (a tick and a box at a curve's PVI, say) would otherwise read as struck
/// however wide their angle.
fn leader_rect(a: (f64, f64), b: (f64, f64)) -> LabelRect {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    LabelRect { cx: (a.0 + b.0) / 2.0, cy: (a.1 + b.1) / 2.0, hw: 0.5 * dx.hypot(dy), hh: 0.0, rot: dy.atan2(dx) }
}

/// Whether a line segment crosses the rectangle's ink (Liang–Barsky in the
/// rectangle's own axes, so a rotated grade is measured along its baseline).
/// Touching an edge at one point is clear.
pub(crate) fn crosses_line(r: &LabelRect, a: (f64, f64), b: (f64, f64)) -> bool {
    let (x0, y0, x1, y1) = r.aabb();
    if a.0.max(b.0) < x0 || a.0.min(b.0) > x1 || a.1.max(b.1) < y0 || a.1.min(b.1) > y1 {
        return false;
    }
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (px, py) = (a.0 - r.cx, a.1 - r.cy);
    let (sin, cos) = r.rot.sin_cos();
    let (mut t0, mut t1): (f64, f64) = (0.0, 1.0);
    for (pos, d, half) in [(px * cos + py * sin, dx * cos + dy * sin, r.hw), (-px * sin + py * cos, -dx * sin + dy * cos, r.hh)] {
        if d.abs() < 1e-12 {
            if pos < -half || pos > half {
                return false;
            }
        } else {
            let (mut e0, mut e1) = ((-half - pos) / d, (half - pos) / d);
            if e0 > e1 {
                std::mem::swap(&mut e0, &mut e1);
            }
            t0 = t0.max(e0);
            t1 = t1.min(e1);
            if t0 > t1 {
                return false;
            }
        }
    }
    t1 - t0 > 1e-9
}

/// The drawn profile lines of a view as segment endpoints in view units: the
/// linework a grade label keeps off when it has a spot that does. The lines
/// are the ones `pview::profile_entities` draws, clipped to each column, so
/// the label and the drawing agree on where a profile is.
fn profile_segments(f: &Frame, v: &ProfileView, profiles: &[ProfileData]) -> Vec<((f64, f64), (f64, f64))> {
    let mut out = Vec::new();
    for p in profiles {
        for e in crate::pview::profile_entities(f, v, p) {
            if let EntityType::LwPolyline(pl) = e {
                for w in pl.vertices.windows(2) {
                    let a = (w[0].location.x, w[0].location.y);
                    let b = (w[1].location.x, w[1].location.y);
                    out.push((a, b));
                }
            }
        }
    }
    out
}

/// Every TEXT in the drawing now, on every layer: the labels a command is
/// about to draw keep clear of them. The caller erases what it is about to
/// replace first, so the texts of a drawing being redrawn do not count
/// against its new labels.
pub(crate) fn document_texts(host: &mut dyn ocs_plugin_api::host::HostApi) -> Vec<Text> {
    texts_on_layers(host, &[])
}

/// The TEXTs on `layers` (every layer when empty), read a page at a time
/// through the host's entity query instead of `host.document()`, which sends
/// the whole drawing: over about 45 MB that message kills the plugin (#2531).
/// A host that cannot answer the query (a mock, an older host) is read through
/// `document()`, which finds the same texts.
pub(crate) fn texts_on_layers(host: &mut dyn ocs_plugin_api::host::HostApi, layers: &[&str]) -> Vec<Text> {
    const PAGE: u64 = 2000;
    let mut out = Vec::new();
    let filters: Vec<Option<&str>> = if layers.is_empty() { vec![None] } else { layers.iter().map(|l| Some(*l)).collect() };
    for layer in filters {
        let mut offset = 0u64;
        loop {
            let mut query = serde_json::json!({"type": "Text", "offset": offset, "limit": PAGE});
            if let Some(l) = layer {
                query["layer"] = l.into();
            }
            let Ok(page) = host.query_entities(&query.to_string()) else {
                return texts_from_document(host, layers);
            };
            for e in &page.entities {
                if let EntityType::Text(t) = e {
                    out.push(t.clone());
                }
            }
            match page.next_offset {
                Some(next) if next > offset && !page.entities.is_empty() => offset = next,
                _ => break,
            }
        }
    }
    out
}

fn texts_from_document(host: &dyn ocs_plugin_api::host::HostApi, layers: &[&str]) -> Vec<Text> {
    host.document()
        .entities()
        .filter_map(|e| match e {
            EntityType::Text(t) if layers.is_empty() || layers.contains(&t.common.layer.as_str()) => Some(t.clone()),
            _ => None,
        })
        .collect()
}

/// The footprints of the texts a label must keep clear of: those already in
/// the drawing, plus the ones drawn since. The same overlap rule as the
/// label boxes themselves, so a rotated text is measured along its baseline.
#[derive(Debug, Default)]
pub(crate) struct TextSpace {
    kept: Vec<LabelRect>,
}

impl TextSpace {
    pub(crate) fn with_texts(texts: &[Text]) -> Self {
        Self { kept: texts.iter().map(LabelRect::from_text).collect() }
    }

    /// Keep `t` unless it overlaps one in the space with less than `gap`
    /// between them; adds it when kept.
    pub(crate) fn keep(&mut self, t: &Text, gap: f64) -> bool {
        if !self.is_clear(t, gap) {
            return false;
        }
        self.kept.push(LabelRect::from_text(t));
        true
    }

    /// Whether `t` stands at least `gap` clear of every label in the space.
    pub(crate) fn is_clear(&self, t: &Text, gap: f64) -> bool {
        let r = LabelRect::from_text(t);
        !self.kept.iter().any(|k| overlaps(&r, k, gap))
    }
}


/// Put a PVI's box label inside the grid without overlapping a label already
/// `placed`: on its natural side (above a crest, below a sag) first, pushed
/// away from the PVI until it clears every label, then on the other side.
/// `None` when the grid has no room for it, and the label is left out.
fn fit_box(pvi: (f64, f64), lines: &[String], up: bool, h: f64, min: (f64, f64), max: (f64, f64), placed: &[LabelRect]) -> Option<BoxPlace> {
    let pad = BOX_PAD * h;
    let n = lines.len().max(1);
    let box_w = 2.0 * pad + h + (n - 1) as f64 * BOX_GAP * h;
    let depth = lines.iter().map(|s| width(s, h)).fold(0.0, f64::max) + 2.0 * pad;
    if box_w > max.0 - min.0 || depth > max.1 - min.1 {
        return None;
    }
    let gap = LABEL_CLEAR * h;
    let step = box_w + gap;
    let base = pvi.0.clamp(min.0 + box_w / 2.0, max.0 - box_w / 2.0);
    // The PVI's own column first, then fanned out to either side, so a box
    // whose leader would strike one placed before it can go around instead
    // of through.
    let mut xs = vec![base];
    for k in 1..=4 {
        for side in [-1.0, 1.0] {
            let x = (base + side * k as f64 * step).clamp(min.0 + box_w / 2.0, max.0 - box_w / 2.0);
            if !xs.contains(&x) {
                xs.push(x);
            }
        }
    }
    for side_up in [up, !up] {
        for &cx in &xs {
            let left = cx - box_w / 2.0;
            let mut offset = BOX_LEADER * h;
            loop {
                let (bottom, top) = if side_up { (pvi.1 + offset, pvi.1 + offset + depth) } else { (pvi.1 - offset - depth, pvi.1 - offset) };
                if bottom < min.1 || top > max.1 {
                    break;
                }
                let rect = LabelRect::from_box((left, bottom), (left + box_w, top));
                let end = (pvi.0.clamp(left, left + box_w), if side_up { bottom } else { top });
                let leader = leader_rect(pvi, end);
                let (mut lowest, mut highest, mut hit) = (f64::MAX, f64::MIN, false);
                for other in placed {
                    if overlaps(&rect, other, gap) || overlaps(&leader, other, 0.0) {
                        let b = other.aabb();
                        lowest = lowest.min(b.1);
                        highest = highest.max(b.3);
                        hit = true;
                    }
                }
                if !hit {
                    let at = (0..n).map(|i| (left + pad + 0.5 * h + i as f64 * BOX_GAP * h, bottom + pad)).collect();
                    return Some(BoxPlace { min: (left, bottom), max: (left + box_w, top), at, end });
                }
                // Past every label it hits; both sides move away from the PVI. A
                // hair beyond the exact gap, because rounding can leave a box
                // sitting on the boundary and reading as touching, which would
                // stall the loop and drop a box that has room.
                let nudge = 1e-9 * (1.0 + pvi.1.abs());
                let next = if side_up { highest - pvi.1 + gap } else { pvi.1 - lowest + gap } + nudge;
                if !(next > offset) {
                    break; // rounding left it in place: no room this side
                }
                offset = next;
            }
        }
    }
    None
}

/// A tick's entities, the rectangle its text covers and the leader it draws,
/// on the given side.
fn tick_at(at: (f64, f64), up: bool, s: String, h: f64) -> (Vec<EntityType>, LabelRect, LabelRect) {
    let sign = if up { 1.0 } else { -1.0 };
    let end = (at.0, at.1 + sign * 2.0 * h);
    let ha = if up { H::Left } else { H::Right };
    // The text is rotated, so half a height plus the clearance off the line
    // at `at.0` puts all of it beside the station's grid line.
    let anchor = (end.0 + (0.5 + LABEL_CLEAR) * h, end.1 + sign * 0.5 * h);
    let rect = LabelRect::text(&s, anchor, h, std::f64::consts::FRAC_PI_2, ha, V::Middle);
    (vec![line(at, end), text(s, anchor, h, std::f64::consts::FRAC_PI_2, ha, V::Middle)], rect, leader_rect(at, end))
}

/// Draw a tick on its natural side when it stays above the grid's foot and
/// clear of every label placed, else on the other side; nothing when neither
/// side works. Above the grid's top is free space, as it was before.
fn add_tick(out: &mut Vec<EntityType>, placed: &mut Vec<LabelRect>, at: (f64, f64), up: bool, s: String, h: f64, foot: f64, gap: f64) {
    for side_up in [up, !up] {
        let (entities, rect, leader) = tick_at(at, side_up, s.clone(), h);
        if rect.aabb().1 < foot - 1e-9
            || placed.iter().any(|r| overlaps(&rect, r, gap) || overlaps(&leader, r, 0.0))
        {
            continue;
        }
        placed.push(rect);
        placed.push(leader);
        out.extend(entities);
        return;
    }
}

/// The labels of every design profile in view `v`, laid out so no two
/// overlap: PVI boxes are staggered inside the grid with leaders, and a grade
/// label on a tangent too short for it, or any label that would still land on
/// one placed before it, is left out. `avoid` holds the texts already in the
/// drawing (another view's included): a label that would land on one of
/// those is moved or left out too.
pub fn labels(v: &ProfileView, a: &Alignment, profiles: &[ProfileData], set: &ProfileLabelSet, fmt: crate::draw::StationFormat, h: f64, avoid: &[Text]) -> Vec<EntityType> {
    let frame = Frame::new(a, profiles, v);
    let inside = |s: f64| s >= frame.sta0 - 1e-6 && s <= frame.sta1 + 1e-6;
    // The grid's foot and top: PVI boxes stay between them, clear of the
    // bands under the foot. Ticks may rise above the top (free space).
    let min = (v.origin[0], v.origin[1]);
    let max = (v.origin[0] + (frame.sta1 - frame.sta0), v.origin[1] + (frame.top - frame.datum) * v.vexag);
    let gap = LABEL_CLEAR * h;
    let mut out = Vec::new();
    let mut placed: Vec<LabelRect> = avoid.iter().map(LabelRect::from_text).collect();
    let rows: Vec<(Vec<PviRow>, Profile)> = profiles
        .iter()
        .filter(|p| p.source == Source::Layout)
        .filter_map(|p| Some((pvi_report(&p.pvis).ok()?, p.profile().ok()?)))
        .collect();
    // 1. Curve ends and high/low points: natural side when it fits, else the
    //    other side, else left out. They sit on fixed points, so they are
    //    placed first and the boxes go around them.
    for (rs, prof) in &rows {
        let on = |s: f64| prof.elevation_at(s).map(|z| frame.xy(v, s, z));
        for r in rs.iter().filter(|r| r.grade_in.is_some() && r.grade_out.is_some() && inside(r.station)) {
            let up = stack_up(r);
            let Some(c) = &r.curve else { continue };
            if set.bvc_evc {
                for (what, se) in [("BVC", c.bvc), ("EVC", c.evc)] {
                    if let Some(p) = on(se.0) {
                        add_tick(&mut out, &mut placed, p, up, end_text(a, fmt, what, se), h, min.1, gap);
                    }
                }
            }
            if set.high_low {
                if let Some(hl) = c.high_low.filter(|hl| hl.0 > c.bvc.0 + 1e-6 && hl.0 < c.evc.0 - 1e-6) {
                    if let Some(p) = on(hl.0) {
                        add_tick(&mut out, &mut placed, p, up, high_low_text(a, fmt, up, hl), h, min.1, gap);
                    }
                }
            }
        }
    }
    // 2. PVI boxes: staggered inside the grid, each with a leader to its PVI.
    if set.curves {
        for (rs, _) in &rows {
            for r in rs.iter().filter(|r| r.grade_in.is_some() && r.grade_out.is_some() && inside(r.station)) {
                let pvi = frame.xy(v, r.station, r.elevation);
                if pvi.1 < min.1 - 1e-9 || pvi.1 > max.1 + 1e-9 {
                    continue; // the profile is cut off there
                }
                let lines = pvi_lines(a, fmt, r);
                let Some(place) = fit_box(pvi, &lines, stack_up(r), h, min, max, &placed) else { continue };
                placed.push(LabelRect::from_box(place.min, place.max));
                placed.push(leader_rect(pvi, place.end));
                out.extend(pvi_box_at(pvi, &lines, h, &place));
            }
        }
    }
    // 3. Grades: no label on a tangent too short to hold it, and none over a
    //    label already placed. A tangent with room keeps its grade: the label
    //    tries spots along it, above and below the line, before the spot it
    //    would take first (the middle, above) is given up on. A spot clear of
    //    the drawn profile lines (this profile's, another's, the EG's) is
    //    preferred; when no spot is clear, the first that clears the labels
    //    is used, so a grade near crowded linework is moved, never dropped.
    let lines = if set.grades { profile_segments(&frame, v, profiles) } else { Vec::new() };
    if set.grades {
        for (rs, _) in &rows {
            for w in rs.windows(2) {
                let (Some(g), true) = (w[0].grade_out, inside(w[0].station) && inside(w[1].station)) else { continue };
                // Both ends at the datum of the column under the segment's middle, so on a
                // split view the label sits on, and parallel to, the grade drawn there.
                let d = frame.datum_at((w[0].station + w[1].station) / 2.0);
                let (p0, p1) = (frame.xy_at(v, w[0].station, w[0].elevation, d), frame.xy_at(v, w[1].station, w[1].elevation, d));
                let label = grade_text(g);
                let need = width(&label, h);
                let len = (p1.0 - p0.0).hypot(p1.1 - p0.1);
                if len < need + h {
                    continue;
                }
                // Where along the tangent the label's centre may go and stay
                // wholly on it, from the middle outwards; above the line
                // first (the usual side), then below it. Two passes: the
                // first wants a spot clear of the profile lines too, the
                // second (no such spot) only clear of the labels, so the
                // grade is still drawn over the linework.
                let (first, last) = (need / (2.0 * len), 1.0 - need / (2.0 * len));
                let mut place = None;
                'search: for line_free in [true, false] {
                    for k in [0.5, 0.25, 0.75, 0.125, 0.375, 0.625, 0.875, 0.0, 1.0] {
                        for side in [1.0, -1.0] {
                            let (at, rot) = grade_place_at(p0, p1, h, first + k * (last - first), side);
                            let rect = LabelRect::text(&label, at, h, rot, H::Center, V::Bottom);
                            if !rect.inside(min, max) || placed.iter().any(|r| overlaps(&rect, r, gap)) {
                                continue;
                            }
                            if line_free && lines.iter().any(|&(a, b)| crosses_line(&rect, a, b)) {
                                continue;
                            }
                            place = Some((at, rot, rect));
                            break 'search;
                        }
                    }
                }
                let Some((at, rot, rect)) = place else { continue };
                placed.push(rect);
                out.push(text(label, at, h, rot, H::Center, V::Bottom));
            }
        }
    }
    out
}

fn line(a: (f64, f64), b: (f64, f64)) -> EntityType {
    let mut l = Line::from_points(Vector3::new(a.0, a.1, 0.0), Vector3::new(b.0, b.1, 0.0));
    l.common.layer = LAYER_PROF_LBL.into();
    EntityType::Line(l)
}

fn grey_line(a: (f64, f64), b: (f64, f64)) -> EntityType {
    let mut l = line(a, b);
    if let EntityType::Line(l) = &mut l {
        l.common.color = Color::from_index(BOX_COLOR);
    }
    l
}

fn text(s: String, at: (f64, f64), h: f64, rot: f64, ha: H, va: V) -> EntityType {
    let p = Vector3::new(at.0, at.1, 0.0);
    let mut t = Text::with_value(s, p).with_height(h).with_rotation(rot);
    t.horizontal_alignment = ha;
    t.vertical_alignment = va;
    t.alignment_point = Some(p);
    t.common.layer = LAYER_PROF_LBL.into();
    EntityType::Text(t)
}

/// Profile data band (`C-PROF-BAND`): a two-row frame under the grid,
/// with the elevations of a surface (EG) and a layout (FG) profile at the
/// major stations and at the FG's PVIs, Civil 3D's "Elevations and
/// Stations" band with "at geometry points" on.
pub const LAYER_PROF_BAND: &str = "C-PROF-BAND";

/// Gap between the grid's bottom and the band (clear of station labels),
/// and the height of each row, in text heights.
const BAND_GAP: f64 = 3.0;
const BAND_ROW: f64 = 8.0;

/// The band's height below the grid's bottom line, gap included: what the
/// view grows by when it has a band.
pub fn band_height(h: f64) -> f64 {
    (BAND_GAP + 2.0 * BAND_ROW) * h
}

/// The band's profiles (surface, layout) for a view, by its `Band` setting;
/// `None` when it has no band.
pub fn band_profiles<'a>(v: &ProfileView, profiles: &'a [ProfileData]) -> Option<(Option<&'a ProfileData>, Option<&'a ProfileData>)> {
    use crate::pview::Band;
    let names: Vec<&str> = profiles.iter().map(|p| p.name.as_str()).collect();
    // The pair is a stored reference: exact, then ignoring case (find_stored).
    let named = |n: &str| (!n.is_empty()).then(|| find_stored(&names, n).map(|i| &profiles[i])).flatten();
    let pair = match &v.band {
        Band::Off => return None,
        Band::Auto => (
            profiles.iter().find(|p| matches!(p.source, Source::Surface { .. })),
            profiles.iter().find(|p| p.source == Source::Layout),
        ),
        Band::Pair { surface, layout } => (named(surface), named(layout)),
    };
    (pair.0.is_some() || pair.1.is_some()).then_some(pair)
}

/// The band's stations (internal): the view's major ticks and both ends,
/// plus the layout profile's PVIs inside the view, sorted, within 1 mm merged.
pub fn band_stations(sta0: f64, sta1: f64, major: f64, pvis: &[f64]) -> Vec<f64> {
    let mut out = vec![sta0, sta1];
    if major > 0.0 {
        let mut s = (sta0 / major).ceil() * major;
        while s < sta1 {
            out.push(s);
            s += major;
        }
    }
    out.extend(pvis.iter().copied().filter(|s| *s >= sta0 - 1e-6 && *s <= sta1 + 1e-6));
    out.sort_by(f64::total_cmp);
    out.dedup_by(|b, a| (*b - *a).abs() < 1e-3);
    out
}

/// Elevation text of a band cell.
pub fn band_text(z: f64) -> String {
    format!("{z:.3}")
}

/// The band stations whose values are drawn: a value is 90° text one text
/// height wide, so one closer than 1.5 text heights to the value kept before
/// it is left out. Both rows use the same list, so they stay in line.
pub fn thin_stations(stations: &[f64], x: impl Fn(f64) -> f64, h: f64) -> Vec<f64> {
    let mut out = Vec::new();
    let mut last: Option<f64> = None;
    for &s in stations {
        let sx = x(s);
        if last.map_or(true, |l| (sx - l).abs() >= (1.0 + LABEL_CLEAR) * h) {
            out.push(s);
            last = Some(sx);
        }
    }
    out
}

/// Y of the band's lines for a grid bottom at `y0`: top, middle, bottom.
pub fn band_rows(y0: f64, h: f64) -> [f64; 3] {
    let top = y0 - BAND_GAP * h;
    [top, top - BAND_ROW * h, y0 - band_height(h)]
}

fn band_line(out: &mut Vec<EntityType>, a: (f64, f64), b: (f64, f64)) {
    let mut l = Line::from_points(Vector3::new(a.0, a.1, 0.0), Vector3::new(b.0, b.1, 0.0));
    l.common.layer = LAYER_PROF_BAND.into();
    out.push(EntityType::Line(l));
}

fn band_text_t(s: String, at: (f64, f64), h: f64, rot: f64, ha: H, va: V) -> Text {
    let EntityType::Text(mut t) = text(s, at, h, rot, ha, va) else { unreachable!() };
    t.common.layer = LAYER_PROF_BAND.into();
    t
}

/// A band's frame: horizontal lines at `ys` and both ends.
fn band_frame(out: &mut Vec<EntityType>, x0: f64, x1: f64, ys: &[f64]) {
    for &y in ys {
        band_line(out, (x0, y), (x1, y));
    }
    for x in [x0, x1] {
        band_line(out, (x, ys[0]), (x, ys[ys.len() - 1]));
    }
}

/// The bands of view `v`, stacked under the grid in `v.bands` order. A band
/// with nothing to show is left out and takes no room. `avoid` holds the
/// texts already in the drawing: a band value or title that would land on
/// one is left out, as a label is.
pub fn band(v: &ProfileView, a: &Alignment, profiles: &[ProfileData], major: f64, fmt: crate::draw::StationFormat, h: f64, avoid: &[Text]) -> Vec<EntityType> {
    use crate::pview::BandKind;
    let frame = Frame::new(a, profiles, v);
    let (x0, mut y) = frame.xy(v, frame.sta0, frame.datum);
    // Staggered station labels reach below the first row: clear them.
    y -= crate::pview::label_extra_depth(v, a, profiles, major, fmt, h);
    let x = |s: f64| frame.xy(v, s, frame.datum).0;
    let mut out = Vec::new();
    let mut space = TextSpace::with_texts(avoid);
    for kind in &v.bands {
        let used = match kind {
            BandKind::Data => data_band(&mut out, &mut space, v, &frame, profiles, major, y, h),
            BandKind::Vert => {
                let fg = band_profiles(v, profiles).and_then(|p| p.1).or_else(|| profiles.iter().find(|p| p.source == Source::Layout));
                match fg.and_then(|p| pvi_report(&p.pvis).ok().map(|r| (p, r))) {
                    Some((p, rows)) => geometry_band(&mut out, &mut space, &format!("VERTICAL GEOMETRY ({})", p.name), &vert_pieces(&rows), (frame.sta0, frame.sta1), x0, &x, y, h),
                    None => false,
                }
            }
            BandKind::Horiz => geometry_band(&mut out, &mut space, "HORIZONTAL GEOMETRY", &horiz_pieces(a), (frame.sta0, frame.sta1), x0, &x, y, h),
        };
        if used {
            y -= match kind {
                BandKind::Data => band_height(h),
                _ => geo_band_height(h),
            };
        }
    }
    out
}

/// The profile data band with its gap at the top `y0`; false when it has nothing to show.
fn data_band(out: &mut Vec<EntityType>, space: &mut TextSpace, v: &ProfileView, frame: &Frame, profiles: &[ProfileData], major: f64, y0: f64, h: f64) -> bool {
    let Some((eg, fg)) = band_profiles(v, profiles) else { return false };
    let x0 = frame.xy(v, frame.sta0, frame.datum).0;
    let x1 = frame.xy(v, frame.sta1, frame.datum).0;
    let ys = band_rows(y0, h);
    band_frame(out, x0, x1, &ys);
    let fg_pvis: Vec<f64> = fg.map(|p| p.pvis.iter().map(|q| q.station).collect()).unwrap_or_default();
    // A value at the view's first or last station is centred on the frame's
    // end line; move it in so its rotated text sits inside. Thinning uses
    // the moved-in positions: stations near an end would otherwise pass the
    // spacing test and then be clamped onto each other (#2461).
    let inset = (0.5 + LABEL_CLEAR) * h;
    let x_at = |s: f64| {
        let x = frame.xy(v, s, frame.datum).0;
        if x1 - x0 >= 2.0 * inset { x.clamp(x0 + inset, x1 - inset) } else { x }
    };
    let stations = thin_stations(&band_stations(frame.sta0, frame.sta1, major, &fg_pvis), x_at, h);
    // The values take their profile's colour (EG red, FG green, as the
    // lines); the row titles stay by layer.
    for (row, (title, prof, color)) in [("EXISTING", eg, crate::pview::EG_COLOR), ("DESIGN", fg, crate::pview::FG_COLOR)].into_iter().enumerate() {
        let mid = (ys[row] + ys[row + 1]) / 2.0;
        let name = prof.map(|p| format!("{title} ({})", p.name)).unwrap_or_else(|| title.to_string());
        let top = band_text_t(name, (x0 - h, mid), h, 0.0, H::Right, V::Middle);
        if space.keep(&top, LABEL_CLEAR * h) {
            out.push(EntityType::Text(top));
        }
        let Some(prof) = prof.and_then(|p| p.profile().ok()) else { continue };
        for &s in &stations {
            if let Some(z) = prof.elevation_at(s) {
                let mut t = band_text_t(band_text(z), (x_at(s), mid), h, std::f64::consts::FRAC_PI_2, H::Center, V::Middle);
                t.common.color = Color::from_index(color);
                if space.keep(&t, LABEL_CLEAR * h) {
                    out.push(EntityType::Text(t));
                }
            }
        }
    }
    true
}

/// Geometry bands: one row of `GEO_ROW` text heights, after a `BAND_GAP`;
/// symbols rise or drop `GEO_RISE` from the row's middle line.
const GEO_ROW: f64 = 8.0;
const GEO_RISE: f64 = 2.0;

/// A geometry band's height, gap included.
pub fn geo_band_height(h: f64) -> f64 {
    (BAND_GAP + GEO_ROW) * h
}

/// One piece of a geometry band, between two internal stations.
#[derive(Debug, Clone, PartialEq)]
pub enum GeoShape {
    /// On the middle line (tangent, line).
    Flat,
    /// A trapezoid raised (`up`: crest, right turn) or lowered; with no
    /// ramp on a side that joins a spiral (or a curve turning the same
    /// way) at the raised level.
    Raised { up: bool, ramp_in: bool, ramp_out: bool },
    /// A slope from the middle line to the raised (or lowered) level, or
    /// back when `entering` is false (spirals).
    Slope { up: bool, entering: bool },
}

#[derive(Debug, Clone, PartialEq)]
pub struct GeoPiece {
    pub s0: f64,
    pub s1: f64,
    pub shape: GeoShape,
    pub text: String,
}

/// FG tangents (grade, between curve ends or PVIs) and vertical curves (L).
pub fn vert_pieces(rows: &[PviRow]) -> Vec<GeoPiece> {
    let mut out = Vec::new();
    let mut at = rows.first().map_or(0.0, |r| r.station);
    for (i, r) in rows.iter().enumerate() {
        let (b, e) = r.curve.as_ref().map_or((r.station, r.station), |c| (c.bvc.0, c.evc.0));
        if i > 0 {
            if let Some(g) = rows[i - 1].grade_out {
                if b > at + 1e-6 {
                    out.push(GeoPiece { s0: at, s1: b, shape: GeoShape::Flat, text: grade_text(g) });
                }
            }
        }
        if let Some(c) = &r.curve {
            if c.length > 1e-6 {
                out.push(GeoPiece { s0: b, s1: e, shape: GeoShape::Raised { up: stack_up(r), ramp_in: true, ramp_out: true }, text: format!("L={:.2}", c.length) });
            }
        }
        at = e;
    }
    out
}

/// The alignment's lines, curves (R, raised for right turns) and spirals (Ls).
pub fn horiz_pieces(a: &Alignment) -> Vec<GeoPiece> {
    use civil_engine::alignment::{Element, Rotation};
    let mut s = a.internal_start();
    let mut out = Vec::new();
    for el in &a.elements {
        let len = el.length();
        let (shape, text) = match el {
            Element::Line(_) => (GeoShape::Flat, String::new()),
            Element::Curve(c) => (GeoShape::Raised { up: c.rotation == Rotation::Cw, ramp_in: true, ramp_out: true }, format!("R={:.2}", c.radius)),
            Element::Spiral(sp) => (GeoShape::Slope { up: sp.rotation == Rotation::Cw, entering: sp.radius_start > sp.radius_end }, format!("Ls={:.2}", sp.length)),
        };
        out.push(GeoPiece { s0: s, s1: s + len, shape, text });
        s += len;
    }
    // Join curves flush with a neighbour already at their level.
    let level = |p: Option<&GeoPiece>| match p.map(|p| &p.shape) {
        Some(GeoShape::Slope { up, .. }) | Some(GeoShape::Raised { up, .. }) => Some(*up),
        _ => None,
    };
    for i in 0..out.len() {
        let (before, after) = (level(i.checked_sub(1).and_then(|j| out.get(j))), level(out.get(i + 1)));
        if let GeoShape::Raised { up, ramp_in, ramp_out } = &mut out[i].shape {
            *ramp_in = before != Some(*up);
            *ramp_out = after != Some(*up);
        }
    }
    out
}

/// A piece's polyline in band coordinates (x from `x0`..`x1`, middle line
/// at `mid`), and where its text goes (centre, middle).
pub fn geo_symbol(p: &GeoShape, x0: f64, x1: f64, mid: f64, h: f64) -> (Vec<(f64, f64)>, (f64, f64)) {
    let rise = GEO_RISE * h;
    let cx = (x0 + x1) / 2.0;
    match *p {
        GeoShape::Flat => (vec![(x0, mid), (x1, mid)], (cx, mid + h)),
        GeoShape::Raised { up, ramp_in, ramp_out } => {
            let y = if up { mid + rise } else { mid - rise };
            let w = h.min((x1 - x0) / 4.0);
            let mut pts = if ramp_in { vec![(x0, mid), (x0 + w, y)] } else { vec![(x0, y)] };
            pts.extend(if ramp_out { vec![(x1 - w, y), (x1, mid)] } else { vec![(x1, y)] });
            (pts, (cx, (mid + y) / 2.0))
        }
        GeoShape::Slope { up, entering } => {
            let y = if up { mid + rise } else { mid - rise };
            let pts = if entering { vec![(x0, mid), (x1, y)] } else { vec![(x0, y), (x1, mid)] };
            // On the other side of the middle line from the slope.
            (pts, (cx, if up { mid - h } else { mid + h }))
        }
    }
}

/// Draw one geometry band with its top gap at `y0`; false when it has no pieces.
#[allow(clippy::too_many_arguments)]
fn geometry_band(out: &mut Vec<EntityType>, space: &mut TextSpace, title: &str, pieces: &[GeoPiece], (sta0, sta1): (f64, f64), x0: f64, x: &dyn Fn(f64) -> f64, y0: f64, h: f64) -> bool {
    if pieces.is_empty() {
        return false;
    }
    let top = y0 - BAND_GAP * h;
    let bottom = top - GEO_ROW * h;
    let mid = (top + bottom) / 2.0;
    band_frame(out, x0, x(sta1), &[top, bottom]);
    let t = band_text_t(title.to_string(), (x0 - h, mid), h, 0.0, H::Right, V::Middle);
    if space.keep(&t, LABEL_CLEAR * h) {
        out.push(EntityType::Text(t));
    }
    for p in pieces {
        let (s0, s1) = (p.s0.max(sta0), p.s1.min(sta1));
        if s1 <= s0 + 1e-9 {
            continue;
        }
        // A piece cut by the view's end is drawn as far as the view goes.
        let (pts, at) = geo_symbol(&p.shape, x(s0), x(s1), mid, h);
        for w in pts.windows(2) {
            band_line(out, w[0], w[1]);
        }
        if !p.text.is_empty() {
            let t = band_text_t(p.text.clone(), at, h, 0.0, H::Center, V::Middle);
            if space.keep(&t, LABEL_CLEAR * h) {
                out.push(EntityType::Text(t));
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::AlignmentData;
    use civil_engine::profile::{Pvi, VCurve};

    /// [`super::labels`] in the default station format.
    fn labels(v: &ProfileView, a: &Alignment, profiles: &[ProfileData], set: &ProfileLabelSet, h: f64, avoid: &[Text]) -> Vec<EntityType> {
        super::labels(v, a, profiles, set, crate::draw::StationFormat::default(), h, avoid)
    }

    /// [`super::band`] in the default station format.
    fn band(v: &ProfileView, a: &Alignment, profiles: &[ProfileData], major: f64, h: f64, avoid: &[Text]) -> Vec<EntityType> {
        super::band(v, a, profiles, major, crate::draw::StationFormat::default(), h, avoid)
    }
    use civil_engine::Point;

    fn setup() -> (Alignment, ProfileData) {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 400.0), None)];
        let a = Alignment::new(&AlignmentData { sta_start: Some(1000.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let l40 = Some(VCurve::Parabola { length: Some(40.0), k: None });
        // The #62 smoke profile: crest at 1+150 (+2/−2), sag at 1+300 (−2/+7).
        let pvis = vec![Pvi::new(1000.0, 100.0), Pvi { curve: l40, ..Pvi::new(1150.0, 103.0) }, Pvi { curve: l40, ..Pvi::new(1300.0, 100.0) }, Pvi::new(1400.0, 107.0)];
        (a, ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis, gaps: vec![], offset_of: None, superimposed_of: None })
    }

    #[test]
    fn texts() {
        assert_eq!((grade_text(0.02), grade_text(-0.015), grade_text(0.0), grade_text(-0.00001)), ("+2.00%".into(), "-1.50%".into(), "+0.00%".into(), "+0.00%".into()));
        let (a, p) = setup();
        let rows = pvi_report(&p.pvis).unwrap();
        let fmt = crate::draw::StationFormat::default();
        assert_eq!(pvi_lines(&a, fmt, &rows[1]), ["STA: 1+150.00", "Elev: 103.000", "K 10.00", "LVC 40.00"]);
        let c = rows[1].curve.as_ref().unwrap();
        assert_eq!(end_text(&a, fmt, "BVC", c.bvc), "BVC STA 1+130.00 EL 102.600");
        assert_eq!(end_text(&a, fmt, "EVC", c.evc), "EVC STA 1+170.00 EL 102.600");
        assert_eq!(high_low_text(&a, fmt, true, c.high_low.unwrap()), "HIGH PT 1+150.00 EL 102.800");
        // The alignment's station format reaches every profile label.
        let imperial = crate::draw::StationFormat::parse("00+00.00").unwrap();
        assert_eq!(pvi_lines(&a, imperial, &rows[1])[0], "STA: 11+50.00");
        assert_eq!(end_text(&a, imperial, "BVC", c.bvc), "BVC STA 11+30.00 EL 102.600");
        assert_eq!(high_low_text(&a, imperial, true, c.high_low.unwrap()), "HIGH PT 11+50.00 EL 102.800");
        // No curve: station and elevation only.
        let none = PviRow { curve: None, ..rows[1].clone() };
        assert_eq!(pvi_lines(&a, fmt, &none), ["STA: 1+150.00", "Elev: 103.000"]);
        assert!(stack_up(&rows[1]) && !stack_up(&rows[2]));
    }

    #[test]
    fn placement() {
        // A +2% tangent over 150 m drawn ×10: 20% as drawn, 11.31°.
        let v = ProfileView::new("V", "A", [0.0, 0.0]);
        let (a, p) = setup();
        let f = Frame::new(&a, std::slice::from_ref(&p), &v);
        let (p0, p1) = (f.xy(&v, 1000.0, 100.0), f.xy(&v, 1150.0, 103.0));
        let ((x, y), rot) = grade_place_at(p0, p1, 2.0, 0.5, 1.0);
        assert!((rot - 0.2f64.atan()).abs() < 1e-12);
        let mid = ((p0.0 + p1.0) / 2.0, (p0.1 + p1.1) / 2.0);
        assert!(((x - mid.0).hypot(y - mid.1) - 1.0).abs() < 1e-9 && y > mid.1 && x < mid.0, "offset normal to the line, above it");
        // Crest: the box 4 h above the PVI, centred on it, its two lines
        // side by side starting inside the bottom of the box.
        let lines = ["STA: 1+000.000".to_string(), "Elev: 100.000".to_string()];
        let up = box_place((10.0, 50.0), &lines, true, 2.0);
        assert_eq!(up.end, (10.0, 58.0));
        assert_eq!((up.min.0 + up.max.0) / 2.0, 10.0);
        assert_eq!(up.min.1, up.end.1);
        assert!(up.max.1 > up.min.1);
        assert_eq!(up.at.len(), 2);
        assert!(up.at[0].1 > up.min.1 && up.at[1].1 == up.at[0].1);
        assert!(up.at[0].0 > up.min.0 && up.at[1].0 > up.at[0].0);
        // Sag: the box below the PVI.
        let down = box_place((10.0, 50.0), &lines, false, 2.0);
        assert_eq!(down.end, (10.0, 42.0));
        assert_eq!(down.max.1, 42.0);
        assert!(down.min.1 < down.max.1 && down.at[0].1 > down.min.1);
    }

    #[test]
    fn text_widths_match_the_hosts_typeface() {
        // Ink widths of 1 m high text rendered by OCS 2026.44 with `CIVIL` in
        // Liberation Sans, measured from the per-string zoom shots of #2419.
        // The advance is what the host lays out and justifies on; it runs a
        // little wider than the ink (the glyphs' side bearings), which the
        // box's pad absorbs.
        for (s, ink) in [
            ("STA: 0+330.003", 10.4164),
            ("Elev: 576.912", 8.7080),
            ("BVC STA 1+130.00 EL 102.600", 20.4175),
            ("+2.00%", 4.8486),
            ("MMMM: 888.888", 10.7372),
        ] {
            let w = width(s, 1.0);
            assert!(w >= ink, "{s:?}: advance {w} narrower than the host's ink {ink}");
            assert!(w <= ink * 1.03, "{s:?}: advance {w} over the host's ink {ink} by more than 3%");
        }
        // Narrow punctuation, wide capitals and lowercase: no flat average.
        assert!(width(".", 1.0) < width("A", 1.0));
        assert!(width("Elev:", 1.0) < width("MMMM:", 1.0));
        // The box leaves the full pad past the longest line's advance.
        let lines = ["STA: 1+149.688".to_string(), "Elev: 100.000".to_string()];
        let place = box_place((0.0, 0.0), &lines, true, 1.0);
        assert!((place.max.1 - place.min.1 - (width(&lines[0], 1.0) + 1.0)).abs() < 1e-9, "{place:?}");
        // A longer line makes a longer box.
        let long = ["STA: 11+149.688".to_string()];
        let short = ["STA: 1+149.688".to_string()];
        let (a, b) = (box_place((0.0, 0.0), &long, true, 1.0), box_place((0.0, 0.0), &short, true, 1.0));
        assert!(a.max.1 - a.min.1 > b.max.1 - b.min.1);
    }

    #[test]
    fn delta_and_degree_measure_with_their_own_advances() {
        // Curve labels draw `Δ` and `dms` draws `°`; both have real
        // Liberation advances (`hmtx` 1368 and 819 × 9 / 1409), not the
        // missing glyph's `?` (#2430).
        // Measured at the table's own scale, `h` = 9 (the cap height).
        let (delta, degree) = (width("Δ", 9.0), width("°", 9.0));
        assert!((delta - 8.73811).abs() < 1e-9, "{delta}");
        assert!((degree - 5.23137).abs() < 1e-9, "{degree}");
        // They are not the `?` fallback, and they compose with ASCII.
        assert!((delta - width("?", 9.0)).abs() > 1.0);
        assert!((width("Δ 40°", 9.0) - (delta + width(" 40", 9.0) + degree)).abs() < 1e-9);
        // A real curve label's width differs from the same text measured
        // with both glyphs as `?` by exactly the two advance differences.
        let label = "Δ 40°00'00.0\"  T 72.794";
        let as_questions = label.replace('Δ', "?").replace('°', "?");
        let diff = delta + degree - 2.0 * width("?", 9.0);
        assert!((width(label, 9.0) - width(&as_questions, 9.0) - diff).abs() < 1e-9);
    }

    #[test]
    fn tick_text_stands_beside_its_line() {
        let at = (10.0, 50.0);
        for up in [true, false] {
            let (_, rect, leader) = tick_at(at, up, "BVC STA 1+130.00 EL 102.600".into(), 2.0);
            let b = rect.aabb();
            // The station line and the tick's own leader both sit at at.0,
            // and the whole text, clearance included, is to the right.
            assert!(b.0 > at.0 + 1e-9, "up {up}: {b:?} touches {at:?}");
            assert!((b.0 - at.0) >= LABEL_CLEAR * 2.0 - 1e-9, "up {up}: {b:?}");
            let l = leader.aabb();
            assert!((l.0 - at.0).abs() < 1e-9 && (l.2 - at.0).abs() < 1e-9, "leader stays on the station line: {l:?}");
        }
    }

    #[test]
    fn band_end_values_stay_inside_the_frame() {
        let (a, fg) = setup();
        let profiles = std::slice::from_ref(&fg);
        let v = ProfileView::new("V", "A", [0.0, 0.0]);
        let f = Frame::new(&a, profiles, &v);
        let (x0, x1) = (v.origin[0], v.origin[0] + (f.sta1 - f.sta0));
        let es = band(&v, &a, profiles, 100.0, 2.0, &[]);
        let mut values = 0;
        for e in &es {
            let EntityType::Text(t) = e else { continue };
            if t.rotation == 0.0 {
                continue; // the row titles, deliberately left of the frame
            }
            let r = LabelRect::text(&t.value, (t.insertion_point.x, t.insertion_point.y), t.height, t.rotation, t.horizontal_alignment, t.vertical_alignment);
            let b = r.aabb();
            assert!(b.0 >= x0 - 1e-6 && b.2 <= x1 + 1e-6, "{:?} at {b:?} straddles {}..{x1}", t.value, x0);
            values += 1;
        }
        assert!(values > 0, "the band has values to check");
    }

    /// #2461: two band values near the view's end are thinned on the
    /// positions they are drawn at. The end value is moved in to stay inside
    /// the frame, and doing that after the spacing test (as before) put it
    /// on top of a neighbour that had passed.
    #[test]
    fn band_values_moved_in_at_the_end_stay_apart() {
        let (a, fg) = setup();
        let pvis = vec![Pvi::new(1000.0, 100.0), Pvi::new(1399.3, 101.0), Pvi::new(1400.0, 101.0)];
        let fg = ProfileData { pvis, ..fg };
        let v = ProfileView::new("V", "A", [0.0, 0.0]);
        let es = band(&v, &a, std::slice::from_ref(&fg), 100.0, 0.4, &[]);
        let texts: Vec<EntityType> = es.iter().filter(|e| matches!(e, EntityType::Text(_))).cloned().collect();
        assert!(!texts.is_empty());
        let clashes = crate::draw::overlapping_texts(&texts);
        assert!(clashes.is_empty(), "values moved in at the end overlap: {clashes:?}");
    }

    /// #2461: a label does not land on text already in the drawing — here a
    /// block no PVI box or band value has room beside, so both are left out.
    #[test]
    fn labels_and_band_keep_clear_of_drawn_text() {
        let (a, fg) = setup();
        let profiles = std::slice::from_ref(&fg);
        let v = ProfileView::new("V", "A", [0.0, 0.0]);
        let mut huge = Text::with_value("M".repeat(2000), Vector3::new(200.0, 40.0, 0.0)).with_height(200.0);
        huge.horizontal_alignment = H::Center;
        huge.vertical_alignment = V::Middle;
        let es = labels(&v, &a, profiles, &ProfileLabelSet::default(), 2.0, std::slice::from_ref(&huge));
        let kept: Vec<EntityType> = es.into_iter().filter(|e| matches!(e, EntityType::Text(_))).collect();
        assert!(kept.is_empty(), "no label has room beside the drawn text: {kept:?}");
        let es = band(&v, &a, profiles, 100.0, 2.0, std::slice::from_ref(&huge));
        let kept: Vec<EntityType> = es.into_iter().filter(|e| matches!(e, EntityType::Text(_))).collect();
        assert!(kept.is_empty(), "no band value has room beside the drawn text: {kept:?}");
    }

    #[test]
    fn pvi_label_is_a_grey_box_with_rotated_lines() {
        let lines = ["STA: 1+150.000".to_string(), "Elev: 103.000".to_string()];
        let es = pvi_box((10.0, 50.0), &lines, true, 2.0);
        let texts: Vec<&Text> = es.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t) } else { None }).collect();
        assert_eq!(texts.iter().map(|t| t.value.as_str()).collect::<Vec<_>>(), ["STA: 1+150.000", "Elev: 103.000"]);
        assert!(texts.iter().all(|t| (t.rotation - std::f64::consts::FRAC_PI_2).abs() < 1e-12));
        let boxes: Vec<&LwPolyline> = es.iter().filter_map(|e| if let EntityType::LwPolyline(p) = e { Some(p) } else { None }).collect();
        assert_eq!(boxes.len(), 1);
        assert!(boxes[0].is_closed);
        assert_eq!(boxes[0].common.color, Color::from_index(8));
        assert_eq!(boxes[0].vertices.len(), 4);
        let leader: Vec<&Line> = es.iter().filter_map(|e| if let EntityType::Line(l) = e { Some(l) } else { None }).collect();
        assert_eq!(leader.len(), 1);
        assert_eq!(leader[0].common.color, Color::from_index(8));
    }

    /// SPLIT=ON: a grade whose PVIs sit in different columns is labelled at the
    /// datum of the column under its middle, parallel to the line drawn there.
    #[test]
    fn grade_label_across_split_step() {
        let (a, _) = setup();
        // FG 1+000..1+400 at +10% (40 m relief), HEIGHT=10: datums step every 100 m.
        let pvis = vec![Pvi::new(1000.0, 100.0), Pvi::new(1400.0, 140.0)];
        let p = ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis, gaps: vec![], offset_of: None, superimposed_of: None };
        let mut v = ProfileView::new("V", "A", [0.0, 0.0]);
        v.height = Some(10.0);
        v.split = Some(100.0);
        let f = Frame::new(&a, std::slice::from_ref(&p), &v);
        assert!(f.columns.len() > 1 && f.datum_at(1000.0) != f.datum_at(1400.0), "{:?}", f.columns.iter().map(|c| c.datum).collect::<Vec<_>>());
        let set = ProfileLabelSet { curves: false, ..Default::default() };
        let es = labels(&v, &a, std::slice::from_ref(&p), &set, 2.0, &[]);
        let t = es.iter().find_map(|e| if let EntityType::Text(t) = e { (t.value == "+10.00%").then_some(t) } else { None }).expect("grade label");
        // Parallel to the drawn grade: 10% × vexag.
        assert!((t.rotation - (0.1 * v.vexag).atan()).abs() < 1e-9, "{} vs {}", t.rotation, (0.1 * v.vexag).atan());
        // On the line drawn in the middle column: half a text height above its midpoint.
        let mid = f.xy(&v, 1200.0, 120.0);
        let ang = (0.1 * v.vexag).atan();
        let want = (mid.0 - ang.sin(), mid.1 + ang.cos());
        let at = t.alignment_point.map(|p| (p.x, p.y)).unwrap();
        assert!((at.0 - want.0).hypot(at.1 - want.1) < 1e-9, "{at:?} vs {want:?}");
    }

    #[test]
    fn entities_and_label_set() {
        let v = ProfileView::new("V", "A", [0.0, 0.0]);
        let (a, p) = setup();
        let all = labels(&v, &a, std::slice::from_ref(&p), &ProfileLabelSet::default(), 2.0, &[]);
        let strings: Vec<String> = all.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t.value.clone()) } else { None }).collect();
        // 3 grades, 2 stacks of 4, 4 BVC/EVC, the crest's high and the sag's low point.
        assert_eq!(strings.len(), 3 + 8 + 4 + 2, "{strings:?}");
        assert!(strings.iter().any(|s| s.starts_with("LOW PT 1+288.89 EL 100.311")), "{strings:?}");
        assert!(strings.contains(&"+7.00%".to_string()) && strings.contains(&"HIGH PT 1+150.00 EL 102.800".to_string()));
        assert!(all.iter().all(|e| match e {
            EntityType::Text(t) => t.common.layer == LAYER_PROF_LBL,
            EntityType::Line(l) => l.common.layer == LAYER_PROF_LBL,
            EntityType::LwPolyline(p) => p.common.layer == LAYER_PROF_LBL,
            _ => false,
        }));
        let off = ProfileLabelSet { curves: false, ..Default::default() };
        let n = labels(&v, &a, std::slice::from_ref(&p), &off, 2.0, &[]).iter().filter(|e| matches!(e, EntityType::Text(_))).count();
        assert_eq!(n, 3 + 4 + 2);
        // Surface profiles get no labels.
        let eg = ProfileData { source: Source::Surface { surface: "EG".into(), offset: 0.0 }, ..p };
        assert!(labels(&v, &a, &[eg], &ProfileLabelSet::default(), 2.0, &[]).is_empty());
    }

    #[test]
    fn band_pieces() {
        // Ticks every 100 from 1000 to 1400, PVIs at 1150 and 1300.0004 (merged with 1300).
        assert_eq!(band_stations(1000.0, 1400.0, 100.0, &[1000.0, 1150.0, 1300.0004, 1600.0]), [1000.0, 1100.0, 1150.0, 1200.0, 1300.0, 1400.0]);
        assert_eq!(band_stations(1000.0, 1250.0, 100.0, &[]), [1000.0, 1100.0, 1200.0, 1250.0]);
        assert_eq!(band_text(102.6), "102.600");
        assert_eq!(band_rows(0.0, 2.0), [-6.0, -22.0, -38.0]);
        assert_eq!(band_height(2.0), 38.0);
        let (a, fg) = setup();
        let eg = ProfileData { name: "EG".into(), source: Source::Surface { surface: "S".into(), offset: 0.0 }, pvis: vec![civil_engine::profile::Pvi::new(1100.0, 99.0), civil_engine::profile::Pvi::new(1200.0, 101.0)], ..fg.clone() };
        let profiles = [eg, fg];
        let mut v = ProfileView::new("V", "A", [0.0, 0.0]);
        let (e, f) = band_profiles(&v, &profiles).unwrap();
        assert_eq!((e.unwrap().name.as_str(), f.unwrap().name.as_str()), ("EG", "FG"));
        let texts = |v: &ProfileView| -> Vec<(String, f64)> {
            band(v, &a, &profiles, 100.0, 2.0, &[]).into_iter().filter_map(|e| if let EntityType::Text(t) = e { Some((t.value.clone(), t.insertion_point.x)) } else { None }).collect()
        };
        let t = texts(&v);
        // Stations 1000 1100 1150 1200 1300 1400: EG exists 1100..1200 only (3 cells), FG at all 6; plus 2 titles.
        assert_eq!(t.len(), 2 + 3 + 6, "{t:?}");
        assert!(t.contains(&("EXISTING (EG)".into(), -2.0)) && t.contains(&("DESIGN (FG)".into(), -2.0)));
        assert!(t.contains(&("100.000".into(), 150.0)), "EG at 1150: {t:?}");
        assert!(t.contains(&("102.000".into(), 100.0)), "FG at 1100 on the +2% tangent");
        v.band = crate::pview::Band::parse("-").unwrap();
        assert!(band(&v, &a, &profiles, 100.0, 2.0, &[]).is_empty());
        v.band = crate::pview::Band::parse("NOPE:FG").unwrap();
        let t = texts(&v);
        assert_eq!(t.len(), 2 + 6, "missing EG profile: empty row, title only");
        assert!(t.iter().any(|(s, _)| s == "EXISTING"));
        assert!(crate::pview::Band::parse("EG").is_err());
    }

    #[test]
    fn geometry_bands() {
        let (a, fg) = setup();
        let rows = pvi_report(&fg.pvis).unwrap();
        let v = vert_pieces(&rows);
        let shapes: Vec<(f64, f64, &GeoShape, &str)> = v.iter().map(|p| (p.s0, p.s1, &p.shape, p.text.as_str())).collect();
        assert_eq!(
            shapes,
            [
                (1000.0, 1130.0, &GeoShape::Flat, "+2.00%"),
                (1130.0, 1170.0, &GeoShape::Raised { up: true, ramp_in: true, ramp_out: true }, "L=40.00"),
                (1170.0, 1280.0, &GeoShape::Flat, "-2.00%"),
                (1280.0, 1320.0, &GeoShape::Raised { up: false, ramp_in: true, ramp_out: true }, "L=40.00"),
                (1320.0, 1400.0, &GeoShape::Flat, "+7.00%"),
            ]
        );
        // Crest raised, sag lowered; text inside, half way.
        let (pts, at) = geo_symbol(&GeoShape::Raised { up: true, ramp_in: true, ramp_out: true }, 0.0, 40.0, 10.0, 2.0);
        assert_eq!((pts, at), (vec![(0.0, 10.0), (2.0, 14.0), (38.0, 14.0), (40.0, 10.0)], (20.0, 12.0)));
        let (pts, at) = geo_symbol(&GeoShape::Raised { up: false, ramp_in: true, ramp_out: true }, 0.0, 40.0, 10.0, 2.0);
        assert_eq!((pts[1].1, at.1), (6.0, 8.0));
        // Next to spirals: flush at the raised level on that side.
        let (pts, _) = geo_symbol(&GeoShape::Raised { up: true, ramp_in: false, ramp_out: true }, 0.0, 40.0, 10.0, 2.0);
        assert_eq!(pts, vec![(0.0, 14.0), (38.0, 14.0), (40.0, 10.0)]);
        let (pts, _) = geo_symbol(&GeoShape::Raised { up: true, ramp_in: false, ramp_out: false }, 0.0, 40.0, 10.0, 2.0);
        assert_eq!(pts, vec![(0.0, 14.0), (40.0, 14.0)]);
        // Spirals: entering slopes away from the line, leaving back to it; text on the other side.
        let (pts, at) = geo_symbol(&GeoShape::Slope { up: true, entering: true }, 0.0, 60.0, 10.0, 2.0);
        assert_eq!((pts, at), (vec![(0.0, 10.0), (60.0, 14.0)], (30.0, 8.0)));
        let (pts, _) = geo_symbol(&GeoShape::Slope { up: false, entering: false }, 0.0, 60.0, 10.0, 2.0);
        assert_eq!(pts, vec![(0.0, 6.0), (60.0, 10.0)]);
        // Horizontal: a straight alignment is one flat piece; spirals and left/right curves.
        assert_eq!(horiz_pieces(&a).iter().map(|p| &p.shape).collect::<Vec<_>>(), [&GeoShape::Flat]);
        use civil_engine::alignment::build::{from_pis, Pi};
        use civil_engine::alignment::AlignmentData;
        use civil_engine::Point;
        // N then NE then N: a right turn then a left turn, R 200 with no spirals.
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), Some(200.0)), Pi::new(Point::new(1000.0, 500.0), Some(200.0)), Pi::new(Point::new(1500.0, 500.0), None)];
        let b = Alignment::new(&AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let h = horiz_pieces(&b);
        let curves: Vec<(&GeoShape, &str)> = h.iter().filter(|p| !matches!(p.shape, GeoShape::Flat)).map(|p| (&p.shape, p.text.as_str())).collect();
        let ramps = GeoShape::Raised { up: true, ramp_in: true, ramp_out: true };
        assert_eq!(curves, [(&ramps, "R=200.00"), (&GeoShape::Raised { up: false, ramp_in: true, ramp_out: true }, "R=200.00")]);
        assert!((h.last().unwrap().s1 - b.internal_start() - b.length).abs() < 1e-6, "pieces run the alignment's length");
        // A right turn with 60 m spirals: in (entering), curve, out (leaving), all raised.
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi { spiral_in: 60.0, spiral_out: 60.0, ..Pi::new(Point::new(500.0, 0.0), Some(200.0)) }, Pi::new(Point::new(1000.0, 500.0), None)];
        let c = Alignment::new(&AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let shapes: Vec<(GeoShape, String)> = horiz_pieces(&c).into_iter().map(|p| (p.shape, p.text)).collect();
        assert_eq!(
            shapes,
            [
                (GeoShape::Flat, String::new()),
                (GeoShape::Slope { up: true, entering: true }, "Ls=60.00".into()),
                (GeoShape::Raised { up: true, ramp_in: false, ramp_out: false }, "R=200.00".into()),
                (GeoShape::Slope { up: true, entering: false }, "Ls=60.00".into()),
                (GeoShape::Flat, String::new()),
            ]
        );
    }

    #[test]
    fn bands_stack_in_order() {
        let (a, fg) = setup();
        let mut v = ProfileView::new("V", "A", [0.0, 0.0]);
        v.bands = crate::pview::BandKind::parse_list("HORIZ,vert").unwrap();
        let titles = |v: &ProfileView| -> Vec<(String, f64)> {
            band(v, &a, std::slice::from_ref(&fg), 100.0, 2.0, &[]).into_iter().filter_map(|e| if let EntityType::Text(t) = e { (t.horizontal_alignment == H::Right).then(|| (t.value.clone(), t.insertion_point.y)) } else { None }).collect()
        };
        // Horizontal first (its middle 3h + 4h under the grid), then vertical one band lower.
        assert_eq!(titles(&v), [("HORIZONTAL GEOMETRY".to_string(), -14.0), ("VERTICAL GEOMETRY (FG)".to_string(), -36.0)]);
        // Data (FG only: no surface profile) on top, then vertical.
        v.bands = crate::pview::BandKind::parse_list("DATA,VERT").unwrap();
        let t = titles(&v);
        assert_eq!(t.last().unwrap(), &("VERTICAL GEOMETRY (FG)".to_string(), -38.0 - 14.0));
        assert!(crate::pview::BandKind::parse_list("DATA,PLAN").is_err());
        assert_eq!(crate::pview::BandKind::parse_list("data,DATA").unwrap(), [crate::pview::BandKind::Data]);
    }

    /// The data band's EG values are red and FG values green; the row
    /// titles and the geometry bands stay by layer.
    #[test]
    fn data_band_values_take_the_profile_colours() {
        let (a, fg) = setup();
        let mut eg = fg.clone();
        (eg.name, eg.source) = ("EG".into(), Source::Surface { surface: "S".into(), offset: 0.0 });
        eg.pvis = vec![Pvi::new(1000.0, 99.0), Pvi::new(1400.0, 101.0)];
        let mut v = ProfileView::new("V", "A", [0.0, 0.0]);
        v.bands = crate::pview::BandKind::parse_list("DATA,VERT,HORIZ").unwrap();
        let es = band(&v, &a, &[eg, fg], 100.0, 2.0, &[]);
        let texts: Vec<&Text> = es.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t) } else { None }).collect();
        let ys = band_rows(0.0, 2.0);
        let (eg_mid, fg_mid) = ((ys[0] + ys[1]) / 2.0, (ys[1] + ys[2]) / 2.0);
        let values = |mid: f64| texts.iter().filter(|t| t.rotation != 0.0 && (t.insertion_point.y - mid).abs() < 1e-6).map(|t| t.common.color).collect::<Vec<_>>();
        let (e, f) = (values(eg_mid), values(fg_mid));
        assert!(!e.is_empty() && !f.is_empty(), "{e:?} {f:?}");
        assert!(e.iter().all(|c| *c == Color::Index(1)), "EG red: {e:?}");
        assert!(f.iter().all(|c| *c == Color::Index(3)), "FG green: {f:?}");
        // Everything else in the bands (titles, geometry text) is by layer.
        let others: Vec<_> = texts.iter().filter(|t| t.rotation == 0.0).map(|t| (t.value.clone(), t.common.color)).collect();
        assert!(others.len() >= 4 && others.iter().all(|(_, c)| *c == Color::ByLayer), "{others:?}");
    }

    /// The labels that land on each other: boxes, texts and leaders. A text
    /// inside a box is that box's own, and so is a leader that ends on its
    /// edge; leaders that share an endpoint may touch there.
    fn clashing(es: &[EntityType]) -> Vec<String> {
        let mut boxes = Vec::new();
        let mut texts = Vec::new();
        let mut leaders: Vec<(LabelRect, (f64, f64), (f64, f64))> = Vec::new();
        for e in es {
            match e {
                EntityType::LwPolyline(p) if p.is_closed => {
                    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
                    for v in &p.vertices {
                        (x0, y0, x1, y1) = (x0.min(v.location.x), y0.min(v.location.y), x1.max(v.location.x), y1.max(v.location.y));
                    }
                    boxes.push(LabelRect::from_box((x0, y0), (x1, y1)));
                }
                EntityType::Text(t) => texts.push((
                    LabelRect::text(&t.value, (t.insertion_point.x, t.insertion_point.y), t.height, t.rotation, t.horizontal_alignment, t.vertical_alignment),
                    t.value.clone(),
                )),
                EntityType::Line(l) => {
                    let (a, b) = ((l.start.x, l.start.y), (l.end.x, l.end.y));
                    leaders.push((leader_rect(a, b), a, b));
                }
                _ => {}
            }
        }
        let on_edge = |p: (f64, f64), b: &LabelRect| {
            let (x0, y0, x1, y1) = b.aabb();
            let e = 1e-6;
            let inside = p.0 >= x0 - e && p.0 <= x1 + e && p.1 >= y0 - e && p.1 <= y1 + e;
            inside && ((p.0 - x0).abs() <= e || (p.0 - x1).abs() <= e || (p.1 - y0).abs() <= e || (p.1 - y1).abs() <= e)
        };
        let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() <= 1e-6 && (a.1 - b.1).abs() <= 1e-6;
        let mut out = Vec::new();
        for (i, (ri, ni)) in texts.iter().enumerate() {
            let own_box = boxes.iter().any(|b| {
                let (bb, tb) = (b.aabb(), ri.aabb());
                tb.0 >= bb.0 && tb.1 >= bb.1 && tb.2 <= bb.2 && tb.3 <= bb.3
            });
            if own_box {
                continue;
            }
            for b in &boxes {
                if overlaps(ri, b, 0.0) {
                    out.push(format!("{ni:?} on a box"));
                }
            }
            for (rj, nj) in texts.iter().skip(i + 1) {
                if overlaps(ri, rj, 0.0) {
                    out.push(format!("{ni:?} on {nj:?}"));
                }
            }
            for (r, _, _) in &leaders {
                if overlaps(ri, r, 0.0) {
                    out.push(format!("{ni:?} on a leader"));
                }
            }
        }
        for (i, bi) in boxes.iter().enumerate() {
            for bj in boxes.iter().skip(i + 1) {
                if overlaps(bi, bj, 0.0) {
                    out.push("box on box".into());
                }
            }
            for (r, a, b) in &leaders {
                if !on_edge(*a, bi) && !on_edge(*b, bi) && overlaps(bi, r, 0.0) {
                    out.push("box on a leader".into());
                }
            }
        }
        for (i, (ri, a, b)) in leaders.iter().enumerate() {
            for (rj, c, d) in leaders.iter().skip(i + 1) {
                if !near(*a, *c) && !near(*a, *d) && !near(*b, *c) && !near(*b, *d) && overlaps(ri, rj, 0.0) {
                    out.push(format!("leader {a:?}-{b:?} on leader {c:?}-{d:?}"));
                }
            }
        }
        out
    }

    fn dense() -> (Alignment, ProfileData) {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 250.0), None)];
        let a = Alignment::new(&AlignmentData { sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let curve = Some(VCurve::Parabola { length: Some(4.0), k: None });
        let pvis = (0..=25)
            .map(|i| Pvi { curve: (i % 3 == 0 && i > 0 && i < 25).then(|| curve.clone().unwrap()), ..Pvi::new(i as f64 * 10.0, if i % 2 == 0 { 100.0 } else { 101.2 }) })
            .collect();
        (a, ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis, gaps: vec![], offset_of: None, superimposed_of: None })
    }

    /// Crowded PVIs: no box lands on another box or on a tick or grade
    /// label, whatever fits; a box that cannot fit inside the grid is left
    /// out instead of drawn over the band below it.
    #[test]
    fn crowded_labels_never_overlap() {
        let (a, p) = dense();
        let v = ProfileView::new("V", "A", [0.0, 0.0]);
        let es = labels(&v, &a, std::slice::from_ref(&p), &ProfileLabelSet::default(), 2.0, &[]);
        assert!(clashing(&es).is_empty(), "{:?}", clashing(&es));
        let boxes = es.iter().filter(|e| matches!(e, EntityType::LwPolyline(_))).count();
        assert!(boxes > 1, "the grid holds some boxes: {boxes}");
        // A grid too short for one box: nothing is drawn outside it.
        let mut short = ProfileView::new("V", "A", [0.0, 0.0]);
        short.datum = Some(100.0);
        short.height = Some(1.0);
        let es = labels(&short, &a, std::slice::from_ref(&p), &ProfileLabelSet { grades: false, bvc_evc: false, high_low: false, ..Default::default() }, 2.0, &[]);
        assert!(es.iter().all(|e| !matches!(e, EntityType::LwPolyline(_))), "a box taller than the grid is left out");
    }

    /// A grade needs a tangent long enough to hold its label; the same grade
    /// on a long tangent keeps it.
    #[test]
    fn short_tangents_get_no_grade_label() {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 400.0), None)];
        let a = Alignment::new(&AlignmentData { sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let pvis = vec![Pvi::new(0.0, 100.0), Pvi::new(5.0, 100.0), Pvi::new(105.0, 102.0), Pvi::new(205.0, 102.0)];
        let p = ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis, gaps: vec![], offset_of: None, superimposed_of: None };
        let v = ProfileView::new("V", "A", [0.0, 0.0]);
        let es = labels(&v, &a, std::slice::from_ref(&p), &ProfileLabelSet::default(), 2.0, &[]);
        let texts: Vec<&str> = es.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t.value.as_str()) } else { None }).collect();
        // Tangents 0..5 (too short), 5..105 (+2 %) and 105..205 (flat).
        assert_eq!(texts.iter().filter(|t| **t == "+0.00%").count(), 1, "only the long flat tangent is labelled: {texts:?}");
        assert!(texts.contains(&"+2.00%"), "{texts:?}");
    }

    /// A +1% tangent over 400 m, drawn ×10, with a view at the origin.
    fn one_tangent() -> (Alignment, ProfileData) {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 400.0), None)];
        let a = Alignment::new(&AlignmentData { sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let p = ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(400.0, 104.0)], gaps: vec![], offset_of: None, superimposed_of: None };
        (a, p)
    }

    /// A text already in the drawing, centred, at least `w` wide and two
    /// high, that the labels keep clear of.
    fn blocking(at: (f64, f64), w: f64) -> Text {
        let chars = (w / width("M", 2.0)).ceil() as usize;
        let mut t = Text::with_value("M".repeat(chars), Vector3::new(at.0, at.1, 0.0)).with_height(2.0);
        t.horizontal_alignment = H::Center;
        t.vertical_alignment = V::Middle;
        t
    }

    /// The grade label's rectangle in a label set's entities.
    fn grade_rect(es: &[EntityType], value: &str) -> Option<LabelRect> {
        es.iter().find_map(|e| match e {
            EntityType::Text(t) if t.value == value => Some(LabelRect::text(&t.value, (t.insertion_point.x, t.insertion_point.y), t.height, t.rotation, t.horizontal_alignment, t.vertical_alignment)),
            _ => None,
        })
    }

    /// The tangent's line, endpoints and the label rects at its middle on
    /// each side, in the test view.
    fn tangent_fixture() -> (Alignment, ProfileData, ProfileView, (f64, f64), (f64, f64), LabelRect, LabelRect) {
        let (a, p) = one_tangent();
        let v = ProfileView::new("V", "A", [0.0, 0.0]);
        let f = Frame::new(&a, std::slice::from_ref(&p), &v);
        let d = f.datum_at(200.0);
        let (p0, p1) = (f.xy_at(&v, 0.0, 100.0, d), f.xy_at(&v, 400.0, 104.0, d));
        let rect = |side| {
            let (at, rot) = grade_place_at(p0, p1, 2.0, 0.5, side);
            LabelRect::text("+1.00%", at, 2.0, rot, H::Center, V::Bottom)
        };
        (a, p, v, p0, p1, rect(1.0), rect(-1.0))
    }

    /// Midpoint above blocked by a drawn text: the grade keeps its place on
    /// the other side of the line instead of being dropped.
    #[test]
    fn a_blocked_grade_drops_below_the_line() {
        let (a, p, v, p0, p1, above, below) = tangent_fixture();
        let avoid = [blocking((above.cx, above.cy), above.hw * 2.0 + 1.0)];
        let es = labels(&v, &a, std::slice::from_ref(&p), &ProfileLabelSet::default(), 2.0, &avoid);
        let r = grade_rect(&es, "+1.00%").expect("the grade is still drawn");
        assert!((r.cx - above.cx).abs() < 1.0, "it stays at the middle: {r:?}");
        assert!(r.cy < above.cy - 2.0 && (r.cy - below.cy).abs() < 1.0, "it is below the line: {r:?} vs {below:?}");
        let slope = (p1.1 - p0.1) / (p1.0 - p0.0);
        assert!(r.cy < p0.1 + slope * (r.cx - p0.0), "the drawn line is above it");
    }

    /// Both sides at the midpoint blocked: the grade moves along its tangent,
    /// where there is room, rather than being dropped.
    #[test]
    fn a_blocked_grade_slides_along_its_tangent() {
        let (a, p, v, p0, p1, above, below) = tangent_fixture();
        let avoid = [blocking((above.cx, above.cy), above.hw * 2.0 + 1.0), blocking((below.cx, below.cy), below.hw * 2.0 + 1.0)];
        let es = labels(&v, &a, std::slice::from_ref(&p), &ProfileLabelSet::default(), 2.0, &avoid);
        let r = grade_rect(&es, "+1.00%").expect("the grade is still drawn");
        assert!((r.cx - above.cx).abs() > 20.0, "it left the blocked middle: {r:?}");
        let slope = (p1.1 - p0.1) / (p1.0 - p0.0);
        assert!(r.cy > p0.1 + slope * (r.cx - p0.0) + 1.0, "it stays above the line: {r:?}");
    }

    /// A +2 % tangent with a surface line crossing it at the middle: the
    /// grade label at its usual spot (the middle, above) would sit on the
    /// EG, while a spot further along the tangent is clear of it.
    fn crossed_by_eg() -> (Alignment, Vec<ProfileData>) {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 400.0), None)];
        let a = Alignment::new(&AlignmentData { sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let fg = ProfileData {
            name: "FG".into(),
            alignment: "A".into(),
            desc: None,
            source: Source::Layout,
            pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(200.0, 104.0), Pvi::new(400.0, 100.0)],
            gaps: vec![],
            offset_of: None,
            superimposed_of: None,
        };
        // Crosses FG at station 100 (both 102) and falls away below it.
        let eg = ProfileData {
            name: "EG".into(),
            alignment: "A".into(),
            desc: None,
            source: Source::Surface { surface: "S".into(), offset: 0.0 },
            pvis: vec![Pvi::new(0.0, 104.0), Pvi::new(400.0, 96.0)],
            gaps: vec![],
            offset_of: None,
            superimposed_of: None,
        };
        (a, vec![fg, eg])
    }

    /// A profile following the design line `dz` above or below it, so it
    /// crosses every label of the usual clearance band.
    fn along_fg(name: &str, dz: f64) -> ProfileData {
        ProfileData {
            name: name.into(),
            alignment: "A".into(),
            desc: None,
            source: Source::Surface { surface: name.into(), offset: 0.0 },
            pvis: vec![Pvi::new(0.0, 100.0 + dz), Pvi::new(200.0, 104.0 + dz), Pvi::new(400.0, 100.0 + dz)],
            gaps: vec![],
            offset_of: None,
            superimposed_of: None,
        }
    }

    /// The profile linework a view draws, as segments.
    fn drawn_profile_segments(f: &Frame, v: &ProfileView, profiles: &[ProfileData]) -> Vec<((f64, f64), (f64, f64))> {
        let mut out = Vec::new();
        for p in profiles {
            for e in crate::pview::profile_entities(f, v, p) {
                if let EntityType::LwPolyline(pl) = e {
                    for w in pl.vertices.windows(2) {
                        out.push(((w[0].location.x, w[0].location.y), (w[1].location.x, w[1].location.y)));
                    }
                }
            }
        }
        out
    }

    fn on_a_line(r: &LabelRect, segs: &[((f64, f64), (f64, f64))]) -> bool {
        segs.iter().any(|&(a, b)| crosses_line(r, a, b))
    }

    #[test]
    fn a_grade_stands_clear_of_a_profile_line() {
        let (a, profiles) = crossed_by_eg();
        let v = ProfileView::new("V", "A", [0.0, 0.0]);
        let es = labels(&v, &a, &profiles, &ProfileLabelSet::default(), 2.0, &[]);
        let r = grade_rect(&es, "+2.00%").expect("the grade is drawn");
        let f = Frame::new(&a, &profiles, &v);
        let segs = drawn_profile_segments(&f, &v, &profiles);
        assert!(!segs.is_empty(), "the profiles draw linework");
        // The usual spot (the middle, above) really is on the EG; the
        // drawn label is not, because a clear spot along the tangent exists.
        let d = f.datum_at(100.0);
        let (p0, p1) = (f.xy_at(&v, 0.0, 100.0, d), f.xy_at(&v, 200.0, 104.0, d));
        let (at, rot) = grade_place_at(p0, p1, 2.0, 0.5, 1.0);
        let usual = LabelRect::text("+2.00%", at, 2.0, rot, H::Center, V::Bottom);
        assert!(on_a_line(&usual, &segs), "the usual spot is on a line");
        assert!(!on_a_line(&r, &segs), "the grade stands clear of the EG: {r:?}");
        assert!(clashing(&es).is_empty(), "{:?}", clashing(&es));
    }

    /// With a line along each side of the tangent, no spot is clear, so the
    /// grade is still drawn rather than dropped.
    #[test]
    fn a_grade_with_no_clear_spot_is_drawn_anyway() {
        let (a, profiles) = crossed_by_eg();
        let mut profiles = profiles;
        profiles.push(along_fg("EG2", 0.2));
        profiles.push(along_fg("EG3", -0.2));
        let v = ProfileView::new("V", "A", [0.0, 0.0]);
        let es = labels(&v, &a, &profiles, &ProfileLabelSet::default(), 2.0, &[]);
        let r = grade_rect(&es, "+2.00%").expect("the grade is not dropped");
        let f = Frame::new(&a, &profiles, &v);
        let segs = drawn_profile_segments(&f, &v, &profiles);
        assert!(on_a_line(&r, &segs), "with no clear spot it stays over a line: {r:?}");
        assert!(clashing(&es).is_empty(), "{:?}", clashing(&es));
    }

    /// Band values at stations closer than a text height are thinned.
    #[test]
    fn close_band_stations_are_thinned() {
        assert_eq!(thin_stations(&[0.0, 0.5, 4.0, 7.0], |s| s, 2.0), [0.0, 4.0, 7.0]);
        assert_eq!(thin_stations(&[10.0, 20.0, 30.0], |s| s, 2.0), [10.0, 20.0, 30.0]);
    }

    /// A grade label's text: say "+2.00%" or "-0.30%".
    fn is_grade_text(s: &str) -> bool {
        s.strip_suffix('%').is_some_and(|n| n.parse::<f64>().is_ok())
    }

    /// The tangents a grade label is due on in one view, with the length and
    /// the label width of each: (p0, p1, text, length, need).
    fn view_tangents(v: &ProfileView, a: &Alignment, profiles: &[ProfileData], h: f64) -> Vec<((f64, f64), (f64, f64), String, f64, f64)> {
        let f = Frame::new(a, profiles, v);
        let inside = |s: f64| s >= f.sta0 - 1e-6 && s <= f.sta1 + 1e-6;
        let mut out = Vec::new();
        for p in profiles.iter().filter(|p| p.source == Source::Layout) {
            let Ok(rs) = pvi_report(&p.pvis) else { continue };
            for w in rs.windows(2) {
                let (Some(g), true) = (w[0].grade_out, inside(w[0].station) && inside(w[1].station)) else { continue };
                let d = f.datum_at((w[0].station + w[1].station) / 2.0);
                let (p0, p1) = (f.xy_at(v, w[0].station, w[0].elevation, d), f.xy_at(v, w[1].station, w[1].elevation, d));
                let s = grade_text(g);
                let need = width(&s, h);
                out.push((p0, p1, s, (p1.0 - p0.0).hypot(p1.1 - p0.1), need));
            }
        }
        out
    }

    /// The user's real views' grade labels at the project's scale and at
    /// 1:200 and 1:1000 (task #2491): every tangent longer than twice its
    /// label's width keeps its grade, on one side of the line or the other,
    /// at a spot along it that clears the labels already placed. Prints the
    /// counts; ignores the projects' absent ones.
    #[test]
    #[ignore = "needs the user's ~/CivilProjects; prints grade counts"]
    fn real_views_keep_grades_on_long_tangents() {
        let root = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join("CivilProjects");
        let mut missing = Vec::new();
        for project in ["FP_CEPA", "Cad_Test"] {
            if !root.join(project).is_dir() {
                eprintln!("skipped: no {project} project");
                continue;
            }
            let p = crate::project::Project::open(&root, project).unwrap();
            let ts = p.text_scale();
            for (label, scale) in [("default", ts.scale), ("1:200", 200.0), ("1:1000", 1000.0)] {
                let project_h = crate::project::TextScale { paper_mm: ts.paper_mm, scale }.height();
                for v in p.profile_views() {
                    let Ok(ad) = p.alignment(&v.alignment) else { continue };
                    let Ok(a) = Alignment::new(&ad) else { continue };
                    let profiles = p.profiles(&v.alignment);
                    let set = p.label_set_for(&v.alignment);
                    let h = v.text_height_or(if set.text_height_set { set.text_height } else { project_h });
                    let tangents = view_tangents(&v, &a, &profiles, h);
                    let es = labels(&v, &a, &profiles, &p.profile_label_set(), h, &[]);
                    let drawn: Vec<&Text> = es.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t) } else { None }).filter(|t| is_grade_text(&t.value)).collect();
                    let long = tangents.iter().filter(|t| t.3 > 2.0 * t.4).count();
                    // A tangent's own label: the same value, at most a label
                    // height off its line either way, and along the tangent.
                    let mut used = vec![false; drawn.len()];
                    let mut long_missing = 0;
                    for (p0, p1, text, len, need) in &tangents {
                        if *len <= 2.0 * *need {
                            continue;
                        }
                        let (dx, dy) = (p1.0 - p0.0, p1.1 - p0.1);
                        let u = (dx / len, dy / len);
                        let mut found = false;
                        for (i, t) in drawn.iter().enumerate() {
                            if used[i] || t.value != *text {
                                continue;
                            }
                            let r = LabelRect::text(&t.value, (t.insertion_point.x, t.insertion_point.y), t.height, t.rotation, t.horizontal_alignment, t.vertical_alignment);
                            let (vx, vy) = (r.cx - p0.0, r.cy - p0.1);
                            let along = vx * u.0 + vy * u.1;
                            let perp = vx * u.1 - vy * u.0;
                            if along >= -1e-6 && along <= len + 1e-6 && perp.abs() <= 2.0 * h + 1e-6 {
                                used[i] = true;
                                found = true;
                                break;
                            }
                        }
                        if !found {
                            long_missing += 1;
                            missing.push(format!("{project} {label} view {}: {text} over {len:.2} (need {need:.2})", v.name));
                        }
                    }
                    println!(
                        "{project:8} {label:7} view {:8} h {h:.3}: tangents {:2} long {:2} drawn {:2} long without a grade {}",
                        v.name,
                        tangents.len(),
                        long,
                        drawn.len(),
                        long_missing
                    );
                }
            }
        }
        assert!(missing.is_empty(), "long tangents without a grade label:\n{}", missing.join("\n"));
    }

    /// The user's real views (FP_CEPA and Cad_Test): read-only, no box lands
    /// outside its grid or on another label.
    #[test]
    #[ignore = "needs the user's ~/CivilProjects"]
    fn real_views_lay_out_cleanly() {
        let root = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join("CivilProjects");
        for project in ["FP_CEPA", "Cad_Test"] {
            if !root.join(project).is_dir() {
                eprintln!("skipped: no {project} project");
                continue;
            }
            let p = crate::project::Project::open(&root, project).unwrap();
            for v in p.profile_views() {
                let Ok(ad) = p.alignment(&v.alignment) else { continue };
                let Ok(a) = Alignment::new(&ad) else { continue };
                let profiles = p.profiles(&v.alignment);
                let h = v.text_height_or(p.label_set_for(&v.alignment).text_height);
                let es = labels(&v, &a, &profiles, &p.profile_label_set(), h, &[]);
                let bad = clashing(&es);
                assert!(bad.is_empty(), "{project} view {} (h {h}): {bad:?}", v.name);
                let f = Frame::new(&a, &profiles, &v);
                let (min, max) = ((v.origin[0], v.origin[1]), (v.origin[0] + (f.sta1 - f.sta0), v.origin[1] + (f.top - f.datum) * v.vexag));
                // Band values at the end stations stay inside the frame;
                // only the row titles, which belong left of it, may not be.
                let major = p.label_set_for(&v.alignment).major_station;
                for e in band(&v, &a, &profiles, major, h, &[]) {
                    let EntityType::Text(t) = e else { continue };
                    let r = LabelRect::text(&t.value, (t.insertion_point.x, t.insertion_point.y), t.height, t.rotation, t.horizontal_alignment, t.vertical_alignment);
                    let b = r.aabb();
                    for (x, side) in [(min.0, "left"), (max.0, "right")] {
                        assert!(
                            !(b.0 < x - 1e-6 && b.2 > x + 1e-6),
                            "{project} view {}: band text {:?} straddles the {side} frame at {x}",
                            v.name,
                            t.value
                        );
                    }
                }
                for e in &es {
                    let EntityType::LwPolyline(pl) = e else { continue };
                    if !pl.is_closed { continue; }
                    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
                    for q in &pl.vertices {
                        (x0, y0, x1, y1) = (x0.min(q.location.x), y0.min(q.location.y), x1.max(q.location.x), y1.max(q.location.y));
                    }
                    assert!(x0 >= min.0 - 1e-6 && y0 >= min.1 - 1e-6 && x1 <= max.0 + 1e-6 && y1 <= max.1 + 1e-6,
                        "{project} view {}: box {x0},{y0}..{x1},{y1} outside {min:?}..{max:?}", v.name);
                }
            }
        }
    }
}
