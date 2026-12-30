// SPDX-License-Identifier: GPL-3.0-only
//! The Assembly tab's looks (SPEC F4.6): the shapes' F3 colours in the
//! view, a section thumbnail per library subassembly, the dimension line
//! under the selected piece, the total width each side, and the glow of a
//! drop target. What is measured is plain functions (tested here); the
//! painters only draw it.

use civil_engine::corridor::{swatch_rgb, Placed, Side};
use civil_engine::subassembly::{AssemblyFile, PCodeLibrary, Piece, PieceGeometry, Subassembly, ASSEMBLY_VERSION};
use eframe::egui::{self, Align2, Color32, FontId};

use super::shapes::fill_colour;
use crate::theme;

/// How strong a shape's colour fills in the section view.
const FILL_STRENGTH: f32 = 0.5;

/// Shape `i` of a placed section in its F3 colour: the colour set on its
/// subassembly, else the steady colour of its material, as the
/// Subassembly tab shows it.
pub(super) fn placed_shape_colour(placed: &Placed, i: usize) -> Color32 {
    let own = placed.shape_info.get(i).and_then(|info| info.look.as_ref()).and_then(|look| swatch_rgb(look.color));
    match (own, placed.shapes.get(i)) {
        (Some([r, g, b]), _) => Color32::from_rgb(r, g, b),
        (None, Some((name, material, _))) => fill_colour(if material.is_empty() { name } else { material }),
        (None, None) => theme::PRIMARY,
    }
}

/// The fill of a shape of colour `colour`, and its edge.
pub(super) fn shape_paint(colour: Color32) -> (Color32, egui::Stroke) {
    (colour.gamma_multiply(FILL_STRENGTH), egui::Stroke::new(1.0, colour))
}

// ---------------------------------------------------------------------------
// Thumbnails
// ---------------------------------------------------------------------------

/// A subassembly's section, small: its shapes in their colours and its
/// links, in section metres, with their box.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Thumb {
    pub shapes: Vec<(Color32, Vec<(f64, f64)>)>,
    pub links: Vec<[(f64, f64); 2]>,
    /// (min x, min y, max x, max y).
    pub bounds: (f64, f64, f64, f64),
}

/// The thumbnail of library subassembly `name`, placed alone at the
/// origin with its default values. `None` when it cannot be placed (its
/// file is damaged, or nothing of it is placed): the row then shows its
/// name only.
pub(super) fn thumb(name: &str, subs: &[Subassembly], codes: &PCodeLibrary) -> Option<Thumb> {
    let alone = AssemblyFile {
        version: ASSEMBLY_VERSION,
        name: name.to_owned(),
        pieces: vec![Piece { subassembly: name.to_owned(), side: None, attach: None, values: Vec::new(), mirror: false }],
    };
    let resolved = alone.resolve_with(subs, codes).ok()?;
    // A piece that ties to the ground (a daylight) places nothing without
    // one: it is drawn against flat ground 1 m under the origin.
    let flat = |_: f64| Some(-1.0);
    let placed = resolved.place(None).ok().filter(|p| !p.links.is_empty()).or_else(|| resolved.place(Some(&flat)).ok())?;
    let links: Vec<[(f64, f64); 2]> = placed
        .links
        .iter()
        .filter_map(|(a, b)| {
            let (_, ax, ay) = placed.points.get(*a)?;
            let (_, bx, by) = placed.points.get(*b)?;
            Some([(*ax, *ay), (*bx, *by)])
        })
        .collect();
    let shapes: Vec<(Color32, Vec<(f64, f64)>)> =
        placed.shapes.iter().enumerate().filter(|(_, s)| s.2.len() >= 3).map(|(i, s)| (placed_shape_colour(&placed, i), s.2.clone())).collect();
    let mut all = links.iter().flatten().chain(shapes.iter().flat_map(|(_, ring)| ring.iter())).copied().filter(|(x, y)| x.is_finite() && y.is_finite());
    let first = all.next()?;
    let bounds = all.fold((first.0, first.1, first.0, first.1), |b, (x, y)| (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y)));
    Some(Thumb { shapes, links, bounds })
}

/// Where section point (x, y) of a thumbnail falls in `rect`: the whole
/// section fitted inside with a 2 px margin, centred, height up. The
/// height is stretched up to 3 times so a thin pavement still reads.
pub(super) fn thumb_place(t: &Thumb, rect: egui::Rect) -> impl Fn((f64, f64)) -> egui::Pos2 {
    let (x0, y0, x1, y1) = t.bounds;
    let inner = rect.shrink(2.0);
    let (w, h) = ((x1 - x0).max(1e-6), (y1 - y0).max(1e-6));
    let sx = f64::from(inner.width()) / w;
    let sy = (f64::from(inner.height()) / h).min(sx * 3.0);
    let sx = sx.min(sy * 20.0);
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let c = inner.center();
    move |(x, y)| egui::pos2(c.x + ((x - cx) * sx) as f32, c.y - ((y - cy) * sy) as f32)
}

/// Draw a thumbnail in `rect`.
pub(super) fn paint_thumb(painter: &egui::Painter, rect: egui::Rect, t: &Thumb) {
    let at = thumb_place(t, rect);
    for (colour, ring) in &t.shapes {
        let pts: Vec<egui::Pos2> = ring.iter().map(|p| at(*p)).collect();
        painter.add(theme::filled_polygon(&pts, colour.gamma_multiply(0.8)));
    }
    for [a, b] in &t.links {
        painter.line_segment([at(*a), at(*b)], egui::Stroke::new(1.0, theme::TEXT));
    }
}

// ---------------------------------------------------------------------------
// The dimension line
// ---------------------------------------------------------------------------

/// What the dimension line under a placed piece says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Dimension {
    /// The piece's least and greatest offset, and its lowest height.
    pub x0: f64,
    pub x1: f64,
    pub low: f64,
    /// Its width in plan (m).
    pub width: f64,
    /// The fall of its top from the inner edge to the outer one (%, minus
    /// is down going outwards); `None` for a piece with no width.
    pub slope: Option<f64>,
    /// Its height (m), said instead of the slope when it has no width.
    pub height: f64,
}

/// A placed piece measured: its width and the slope of its top, going
/// outwards from the centreline. `None` for a piece with no points.
pub(super) fn dimension(g: &PieceGeometry) -> Option<Dimension> {
    let pts: Vec<(f64, f64)> = g
        .points
        .iter()
        .map(|(_, x, y)| (*x, *y))
        .chain(g.links.iter().flatten().copied())
        .chain(g.shapes.iter().flatten().copied())
        .filter(|(x, y)| x.is_finite() && y.is_finite())
        .collect();
    let (first, rest) = pts.split_first()?;
    let (x0, low, x1, high) = rest.iter().fold((first.0, first.1, first.0, first.1), |b, (x, y)| (b.0.min(*x), b.1.min(*y), b.2.max(*x), b.3.max(*y)));
    let width = x1 - x0;
    // The top at an edge: the highest point on it.
    let top = |edge: f64| pts.iter().filter(|(x, _)| (x - edge).abs() < 1e-6).map(|(_, y)| *y).fold(f64::NEG_INFINITY, f64::max);
    let (inner, outer) = match g.side {
        Side::Left => (x1, x0),
        Side::Right => (x0, x1),
    };
    let slope = (width > 1e-6).then(|| (top(outer) - top(inner)) / width * 100.0);
    Some(Dimension { x0, x1, low, width, slope, height: high - low })
}

/// `3.50 m · -2.0 %`; a piece with no width says its height (`0.15 m high`).
pub(super) fn dimension_text(d: &Dimension) -> String {
    // `-0.0` reads as a mistake: a flat top is `0.0 %`.
    let tidy = |v: f64, places: i32| {
        let k = 10f64.powi(places);
        let r = (v * k).round() / k;
        if r == 0.0 { 0.0 } else { r }
    };
    match d.slope {
        Some(slope) => format!("{:.2} m \u{00b7} {:.1} %", tidy(d.width, 2), tidy(slope, 1)),
        None => format!("{:.2} m high", tidy(d.height, 2)),
    }
}

/// How far under the piece (screen pixels) its dimension line runs.
const DIMENSION_DROP: f32 = 16.0;

/// The dimension line under a placed piece: a thin line from edge to edge
/// with a tick at each end and the text centred under it.
pub(super) fn paint_dimension(painter: &egui::Painter, screen: &dyn Fn(f64, f64) -> egui::Pos2, d: &Dimension) {
    let y = screen(d.x0, d.low).y + DIMENSION_DROP;
    let (a, b) = (egui::pos2(screen(d.x0, d.low).x, y), egui::pos2(screen(d.x1, d.low).x, y));
    let stroke = egui::Stroke::new(1.0, theme::TEXT);
    painter.line_segment([a, b], stroke);
    for end in [a, b] {
        painter.line_segment([end + egui::vec2(0.0, -4.0), end + egui::vec2(0.0, 4.0)], stroke);
        // The witness line up to the piece, faint.
        painter.line_segment([end + egui::vec2(0.0, -4.0), end + egui::vec2(0.0, 4.0 - DIMENSION_DROP)], egui::Stroke::new(1.0, theme::DIVIDER));
    }
    let galley = painter.layout_no_wrap(dimension_text(d), FontId::monospace(11.0), theme::TEXT_STRONG);
    let mid = egui::pos2((a.x + b.x) / 2.0, y + 5.0);
    let r = egui::Rect::from_min_size(egui::pos2(mid.x - galley.size().x / 2.0, mid.y), galley.size()).expand2(egui::vec2(4.0, 1.0));
    painter.rect_filled(r, 3.0, theme::CANVAS.gamma_multiply(0.85));
    painter.galley(egui::pos2(mid.x - galley.size().x / 2.0, mid.y), galley, theme::TEXT_STRONG);
}

// ---------------------------------------------------------------------------
// Totals
// ---------------------------------------------------------------------------

/// The assembly's width left and right of the centreline (m, both ≥ 0).
pub(super) fn side_widths(placed: &Placed) -> (f64, f64) {
    let xs = placed.points.iter().map(|(_, x, _)| *x).filter(|x| x.is_finite());
    xs.fold((0.0, 0.0), |(l, r): (f64, f64), x| (l.max(-x), r.max(x)))
}

/// `Left 5.75 m  ·  Right 5.75 m  ·  Total 11.50 m`.
pub(super) fn totals_text(placed: &Placed) -> String {
    let (left, right) = side_widths(placed);
    format!("Left {left:.2} m  \u{00b7}  Right {right:.2} m  \u{00b7}  Total {:.2} m", left + right)
}

/// The totals at the bottom of the view, on a pill so they read over the
/// section.
pub(super) fn paint_totals(painter: &egui::Painter, rect: egui::Rect, placed: &Placed) {
    if placed.points.is_empty() {
        return;
    }
    let galley = painter.layout_no_wrap(totals_text(placed), FontId::monospace(11.0), theme::TEXT);
    let size = galley.size() + egui::vec2(20.0, 8.0);
    let pill = egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.max.y - size.y / 2.0 - 10.0), size);
    painter.rect_filled(pill, size.y / 2.0, theme::RAISED);
    painter.rect_stroke(pill, size.y / 2.0, egui::Stroke::new(1.0, theme::DIVIDER), egui::StrokeKind::Inside);
    painter.text(pill.center(), Align2::CENTER_CENTER, totals_text(placed), FontId::monospace(11.0), theme::TEXT);
}

// ---------------------------------------------------------------------------
// Glow
// ---------------------------------------------------------------------------

/// The breath of a glowing drop target at `time` seconds: 0 to 1, once
/// every 1.2 s.
pub(super) fn pulse(time: f64) -> f32 {
    (0.5 - 0.5 * (time * std::f64::consts::TAU / 1.2).cos()) as f32
}

/// A drop target at `at`: a ring of radius `r` with a soft halo that
/// breathes; `on` (the pointer is on it) is brighter and filled.
pub(super) fn paint_glow_ring(painter: &egui::Painter, at: egui::Pos2, r: f32, on: bool, time: f64) {
    let p = pulse(time);
    let reach = if on { 10.0 } else { 5.0 + 3.0 * p };
    let strength = if on { 0.34 } else { 0.10 + 0.12 * p };
    for k in 1..=4 {
        let f = k as f32 / 4.0;
        painter.circle_stroke(at, r + reach * f, egui::Stroke::new(reach / 4.0 + 1.0, theme::PRIMARY.gamma_multiply(strength * (1.0 - f * 0.75))));
    }
    if on {
        painter.circle_filled(at, r, theme::PRIMARY.gamma_multiply(0.3));
    }
    painter.circle_stroke(at, r, egui::Stroke::new(if on { 2.5 } else { 1.5 }, theme::PRIMARY));
}

/// A piece a dragged subassembly would swap into, glowing: its outline
/// under a soft halo.
pub(super) fn paint_glow_piece(painter: &egui::Painter, screen: &dyn Fn(f64, f64) -> egui::Pos2, g: &PieceGeometry, time: f64) {
    let p = pulse(time);
    for (width, strength) in [(11.0, 0.10 + 0.06 * p), (7.0, 0.16 + 0.08 * p), (3.0, 0.9)] {
        for [a, b] in &g.links {
            painter.line_segment([screen(a.0, a.1), screen(b.0, b.1)], egui::Stroke::new(width, theme::PRIMARY.gamma_multiply(strength)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geometry(side: Side, points: &[(f64, f64)]) -> PieceGeometry {
        PieceGeometry {
            piece: 0,
            mirrored: false,
            side,
            points: points.iter().enumerate().map(|(i, (x, y))| (format!("P{i}"), *x, *y)).collect(),
            links: Vec::new(),
            shapes: Vec::new(),
        }
    }

    /// A 3.5 m lane falling 2 % outwards reads the same on both sides.
    #[test]
    fn the_dimension_line_reads_width_and_outward_slope() {
        let right = dimension(&geometry(Side::Right, &[(0.0, 0.0), (3.5, -0.07), (3.5, -0.27), (0.0, -0.2)])).unwrap();
        assert_eq!(dimension_text(&right), "3.50 m \u{00b7} -2.0 %");
        assert_eq!((right.x0, right.x1, right.low), (0.0, 3.5, -0.27));
        let left = dimension(&geometry(Side::Left, &[(0.0, 0.0), (-3.5, -0.07), (-3.5, -0.27), (0.0, -0.2)])).unwrap();
        assert_eq!(dimension_text(&left), "3.50 m \u{00b7} -2.0 %");
        // Away from the centreline too: the inner edge is the nearer one.
        let outer = dimension(&geometry(Side::Left, &[(-3.5, -0.07), (-5.5, 0.01)])).unwrap();
        assert_eq!(dimension_text(&outer), "2.00 m \u{00b7} 4.0 %");
    }

    /// A flat top is `0.0 %`, never `-0.0 %`; a piece with no width says
    /// its height; no points, no line.
    #[test]
    fn the_dimension_line_handles_flat_vertical_and_empty_pieces() {
        let flat = dimension(&geometry(Side::Right, &[(1.0, 0.5), (2.0, 0.5 - 1e-9)])).unwrap();
        assert_eq!(dimension_text(&flat), "1.00 m \u{00b7} 0.0 %");
        let wall = dimension(&geometry(Side::Right, &[(1.0, 0.0), (1.0, 0.15)])).unwrap();
        assert_eq!(wall.slope, None);
        assert_eq!(dimension_text(&wall), "0.15 m high");
        assert_eq!(dimension(&geometry(Side::Right, &[])), None);
    }

    #[test]
    fn the_totals_are_per_side_from_the_centreline() {
        let mut placed = Placed::default();
        placed.points = vec![("A".into(), -5.75, 0.1), ("B".into(), 4.0, -0.2), ("C".into(), 1.0, 0.0)];
        assert_eq!(side_widths(&placed), (5.75, 4.0));
        assert_eq!(totals_text(&placed), "Left 5.75 m  \u{00b7}  Right 4.00 m  \u{00b7}  Total 9.75 m");
        // One side only: the other is 0, not negative.
        placed.points = vec![("A".into(), 2.0, 0.0), ("B".into(), 3.0, 0.0)];
        assert_eq!(side_widths(&placed), (0.0, 3.0));
    }

    #[test]
    fn the_pulse_breathes_between_zero_and_one() {
        assert!(pulse(0.0).abs() < 1e-6);
        assert!((pulse(0.6) - 1.0).abs() < 1e-6);
        assert!((0..100).all(|k| (0.0..=1.0).contains(&pulse(f64::from(k) * 0.037))));
    }

    /// A thumbnail fits its box whatever the section's proportions, and
    /// keeps up as up.
    #[test]
    fn a_thumbnail_fits_its_box() {
        let t = Thumb { shapes: Vec::new(), links: vec![[(0.0, 0.0), (3.5, -0.07)], [(3.5, -0.07), (3.5, -0.3)]], bounds: (0.0, -0.3, 3.5, 0.0) };
        let rect = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(44.0, 22.0));
        let at = thumb_place(&t, rect);
        for p in t.links.iter().flatten() {
            assert!(rect.contains(at(*p)), "{p:?} at {:?}", at(*p));
        }
        assert!(at((0.0, 0.0)).y < at((0.0, -0.3)).y, "height is up");
        assert!(at((0.0, 0.0)).x < at((3.5, 0.0)).x);
        // A tall thin piece (a wall) is not stretched across the box.
        let wall = Thumb { shapes: Vec::new(), links: vec![[(0.0, 0.0), (0.01, 2.0)]], bounds: (0.0, 0.0, 0.01, 2.0) };
        let at = thumb_place(&wall, rect);
        assert!(rect.contains(at((0.0, 0.0))) && rect.contains(at((0.01, 2.0))));
        assert!((at((0.01, 2.0)).x - at((0.0, 0.0)).x).abs() < 10.0);
    }
}
