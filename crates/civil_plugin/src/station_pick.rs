//! F1.3: picking a station on a corridor's alignment, the building block of
//! the region Add / Split picks and `RD_CORRIDOR`'s From/To picks. It is
//! a helper the interactive commands hold, not a command itself: they ask
//! it for the preview while the cursor moves and for the station a click
//! gives.
//!
//! While the cursor moves, a tick runs across the corridor's width at the
//! station under it, with the station stroked beside it (preview wires
//! carry no text, so the label is drawn with a small line font). A pick
//! snaps (A5) to a geometry point or another region's boundary within 1 m
//! (the tick turns amber and the label names it), otherwise to 0.01 m.
//!
//! Typed stations at the prompt (A6) are not possible yet: OCS hands a
//! plugin's pick step only points, and turns a bare typed number into a
//! direct-distance point (host `PluginInteractiveAdapter` has no
//! `on_text_input`). Stations are typed in the Add / Split dialogs and
//! `RD_CORRREGION` instead.

use civil_engine::alignment::{Alignment, Side};
use civil_engine::corridor_region_edit::{snap_station, Snap};
use civil_engine::format::format_station;
use civil_engine::Point;
use ocs_plugin_api::host::PreviewWire;

/// The tick's colour, and the colour when the pick has snapped.
/// One preview language for every Civil pick and drag
/// (`docs/ux-interaction.md`): cyan is what a click here gives, amber is a
/// snap, red is a place the command will refuse.
pub const TICK: [f32; 4] = [0.30, 0.85, 1.0, 1.0];
pub const SNAPPED: [f32; 4] = [1.0, 0.70, 0.15, 1.0];
pub const REFUSED: [f32; 4] = [1.0, 0.25, 0.25, 1.0];
/// A fainter cyan for context under the cursor (a region's outline).
pub const CONTEXT: [f32; 4] = [0.30, 0.85, 1.0, 0.6];

/// `wires` in the refusal colour.
pub fn refused(mut wires: Vec<PreviewWire>) -> Vec<PreviewWire> {
    for w in &mut wires {
        match w {
            PreviewWire::Polyline { color, .. } | PreviewWire::Circle { color, .. } | PreviewWire::Arc { color, .. } => *color = Some(REFUSED),
        }
    }
    wires
}

/// A station pick on one alignment.
pub struct StationPick {
    pub alignment: Alignment,
    /// The tick's reach left and right of the alignment (the corridor's
    /// width, or a default when it has none yet).
    pub left: f64,
    pub right: f64,
    /// Other regions' boundaries, which a pick snaps to.
    pub boundaries: Vec<f64>,
    /// The label's text height.
    pub text_height: f64,
}

impl StationPick {
    /// The snapped station of a point on the plan: the station it projects
    /// to (the nearest end beyond the alignment), snapped (A5).
    pub fn station_at(&self, pt: [f64; 3]) -> Option<(f64, Snap)> {
        // Point is (n, e): the drawing is (x = e, y = n).
        let p = Point::new(pt[1], pt[0]);
        let raw = match self.alignment.station_offset(p) {
            Some((s, _)) => s,
            None => self.alignment.station_offset_or_vertex(p)?.0,
        };
        Some(snap_station(&self.alignment, raw, &self.boundaries))
    }

    /// The preview at a snapped station: the tick, a ring on the alignment
    /// when it snapped, and the label.
    pub fn wires_at(&self, station: f64, snap: &Snap) -> Vec<PreviewWire> {
        let Ok((on, left)) = self.alignment.orthogonal_at_station(station, Side::Left) else { return Vec::new() };
        let color = if *snap == Snap::Rounded { TICK } else { SNAPPED };
        // Point is (n, e); the drawing is (x = e, y = n).
        let at = |d: f64| [on.e + left.e * d, on.n + left.n * d, 0.0];
        let mut out = vec![PreviewWire::Polyline { points: vec![at(self.left), at(-self.right)], color: Some(color) }];
        if *snap != Snap::Rounded {
            out.push(PreviewWire::Circle { center: at(0.0), radius: 0.4 * self.text_height, color: Some(color) });
        }
        let mut text = format_station(station, 2);
        if !snap.label().is_empty() {
            text = format!("{text} {}", snap.label());
        }
        // Beside the tick's left end, reading left to right.
        let end = at(self.left);
        out.extend(stroke_text(&text, [end[0] + 0.5 * self.text_height, end[1] + 0.5 * self.text_height], self.text_height, color));
        out
    }

    /// The preview under the cursor.
    pub fn wires(&self, pt: [f64; 3]) -> Vec<PreviewWire> {
        match self.station_at(pt) {
            Some((s, snap)) => self.wires_at(s, &snap),
            None => Vec::new(),
        }
    }
}

/// The drawn text height the preview marks are sized from, as f64 bits;
/// 0 until a command has run in a project.
static TEXT_HEIGHT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The mark size before any project is known (and in tests): 1 m.
pub const DEFAULT_MARK: f64 = 1.0;

/// Tell the previews the current project's drawn text height. Called at
/// every command start (`lib.rs`), so a pick's crosses, frames and corner
/// marks are as large as the labels around them whatever the drawing
/// scale (ux-interaction break 6). Preview wires have no screen-space size
/// in API 14; the text height is the one size the user chose.
pub fn set_text_height(h: f64) {
    if h.is_finite() && h > 0.0 {
        TEXT_HEIGHT.store(h.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }
}

/// How large a preview mark is drawn (a cross's width): the project's
/// drawn text height. Tests get [`DEFAULT_MARK`] whatever ran before.
pub fn mark_size() -> f64 {
    if cfg!(test) {
        return DEFAULT_MARK;
    }
    match f64::from_bits(TEXT_HEIGHT.load(std::sync::atomic::Ordering::Relaxed)) {
        h if h > 0.0 => h,
        _ => DEFAULT_MARK,
    }
}

/// How close to the last mark a click must land to take it back, as a
/// fraction of the mark size (the drawn text height): the middle of the
/// cross. A whole text height was metres at a large drawing scale, so two
/// points 2 m apart could not be picked one after the other (user-choices
/// B1). Preview wires have no screen-space size, so the text height is
/// still the measure.
pub const TAKE_BACK_RADIUS: f64 = 0.25;

/// D4, the stand-in for "Undo" inside a pick (OCS gives a plugin's prompt
/// no keywords): is a click at `pt` on the mark of the last pick? Within
/// [`TAKE_BACK_RADIUS`] mark sizes of its centre.
pub fn on_last_mark(last: Option<[f64; 3]>, pt: [f64; 3]) -> bool {
    last.is_some_and(|l| (l[0] - pt[0]).hypot(l[1] - pt[1]) <= TAKE_BACK_RADIUS * mark_size())
}

/// What every pick with take-back says once there is something to take
/// back.
pub const TAKE_BACK_HINT: &str = " (click the last mark again to remove it)";

/// The take-back hint once `picked` clicks are marked, else nothing.
pub fn take_back_hint(picked: usize) -> &'static str {
    if picked > 0 { TAKE_BACK_HINT } else { "" }
}

/// A click at `pt` in a pick that applies at Enter and keeps a mark and a
/// typed line per click: on the last mark it takes that click back (D4)
/// and says so (`true`); anywhere else the caller adds the click.
pub fn took_back<T>(marks: &mut Vec<[f64; 3]>, lines: &mut Vec<T>, pt: [f64; 3]) -> bool {
    if !on_last_mark(marks.last().copied(), pt) {
        return false;
    }
    marks.pop();
    lines.pop();
    true
}

/// [`picked_marks`] at the standard size, the last mark red while the
/// cursor is on it: a click there removes it ([`on_last_mark`]).
pub fn marks_with_take_back(picks: &[[f64; 3]], cursor: [f64; 3]) -> Vec<PreviewWire> {
    let mut out = picked_marks(picks, mark_size());
    if on_last_mark(picks.last().copied(), cursor) {
        let n = out.len();
        for w in &mut out[n - 2..] {
            if let PreviewWire::Polyline { color, .. } = w {
                *color = Some(REFUSED);
            }
        }
    }
    out
}

/// What a corner pick will place, following the cursor (ux-interaction
/// break 3): the frame when its size is known before the click (`w` and
/// `h`), its near edge when only the width is (`w`), and always a corner
/// mark, an L two marks long that opens the way the thing will grow.
/// `anchor_top`: `corner` is the upper-left corner (tables, legends), so
/// the frame hangs down from it; otherwise it is the lower-left (views).
pub fn frame(corner: [f64; 3], w: Option<f64>, h: Option<f64>, anchor_top: bool) -> Vec<PreviewWire> {
    let (x, y) = (corner[0], corner[1]);
    let up = if anchor_top { -1.0 } else { 1.0 };
    let m = 2.0 * mark_size();
    let mut out = Vec::new();
    match (w.filter(|w| w.is_finite() && *w > 0.0), h.filter(|h| h.is_finite() && *h > 0.0)) {
        (Some(w), Some(h)) => {
            let y1 = y + up * h;
            out.push(PreviewWire::Polyline { points: vec![[x, y, 0.0], [x + w, y, 0.0], [x + w, y1, 0.0], [x, y1, 0.0], [x, y, 0.0]], color: Some(TICK) });
        }
        (Some(w), None) => {
            out.push(PreviewWire::Polyline { points: vec![[x, y, 0.0], [x + w, y, 0.0], [x + w, y + up * m.min(w), 0.0]], color: Some(TICK) });
        }
        _ => {}
    }
    out.push(PreviewWire::Polyline { points: vec![[x, y + up * m, 0.0], [x, y, 0.0], [x + m, y, 0.0]], color: Some(TICK) });
    out
}

/// A cross at every point already clicked in a pick that applies at Enter,
/// `size` across: the clicks stay visible until Enter draws the real thing.
pub fn picked_marks(picks: &[[f64; 3]], size: f64) -> Vec<PreviewWire> {
    let r = size / 2.0;
    picks
        .iter()
        .flat_map(|p| {
            [
                PreviewWire::Polyline { points: vec![[p[0] - r, p[1] - r, 0.0], [p[0] + r, p[1] + r, 0.0]], color: Some(TICK) },
                PreviewWire::Polyline { points: vec![[p[0] - r, p[1] + r, 0.0], [p[0] + r, p[1] - r, 0.0]], color: Some(TICK) },
            ]
        })
        .collect()
}

/// The line through the points already clicked and on to the cursor: the
/// rubber band of a pick that draws a chain.
pub fn picked_chain(picks: &[[f64; 3]], cursor: [f64; 3]) -> Vec<PreviewWire> {
    if picks.is_empty() {
        return Vec::new();
    }
    let mut points: Vec<[f64; 3]> = picks.iter().map(|p| [p[0], p[1], 0.0]).collect();
    points.push([cursor[0], cursor[1], 0.0]);
    vec![PreviewWire::Polyline { points, color: Some(TICK) }]
}

/// One glyph of the line font on a 4 × 6 grid, as strokes.
fn glyph(c: char) -> &'static [&'static [(f32, f32)]] {
    const RECT: &[(f32, f32)] = &[(0., 0.), (4., 0.), (4., 6.), (0., 6.), (0., 0.)];
    match c.to_ascii_uppercase() {
        '0' => &[RECT],
        '1' => &[&[(2., 0.), (2., 6.), (1., 5.)]],
        '2' => &[&[(0., 6.), (4., 6.), (4., 3.), (0., 3.), (0., 0.), (4., 0.)]],
        '3' => &[&[(0., 6.), (4., 6.), (4., 0.), (0., 0.)], &[(0., 3.), (4., 3.)]],
        '4' => &[&[(0., 6.), (0., 3.), (4., 3.)], &[(4., 6.), (4., 0.)]],
        '5' | 'S' => &[&[(4., 6.), (0., 6.), (0., 3.), (4., 3.), (4., 0.), (0., 0.)]],
        '6' => &[&[(4., 6.), (0., 6.), (0., 0.), (4., 0.), (4., 3.), (0., 3.)]],
        '7' => &[&[(0., 6.), (4., 6.), (4., 0.)]],
        '8' => &[RECT, &[(0., 3.), (4., 3.)]],
        '9' => &[&[(4., 3.), (0., 3.), (0., 6.), (4., 6.), (4., 0.), (0., 0.)]],
        '+' => &[&[(2., 1.), (2., 5.)], &[(0., 3.), (4., 3.)]],
        '-' => &[&[(0., 3.), (4., 3.)]],
        '.' => &[&[(1.5, 0.), (2.5, 0.), (2.5, 1.), (1.5, 1.), (1.5, 0.)]],
        'B' => &[&[(0., 0.), (0., 6.), (3., 6.), (4., 5.), (4., 4.), (3., 3.), (0., 3.)], &[(3., 3.), (4., 2.), (4., 1.), (3., 0.), (0., 0.)]],
        'C' => &[&[(4., 6.), (0., 6.), (0., 0.), (4., 0.)]],
        'D' => &[&[(0., 0.), (0., 6.), (3., 6.), (4., 5.), (4., 1.), (3., 0.), (0., 0.)]],
        'E' => &[&[(4., 6.), (0., 6.), (0., 0.), (4., 0.)], &[(0., 3.), (3., 3.)]],
        'G' => &[&[(4., 6.), (0., 6.), (0., 0.), (4., 0.), (4., 3.), (2., 3.)]],
        'I' => &[&[(2., 0.), (2., 6.)], &[(1., 6.), (3., 6.)], &[(1., 0.), (3., 0.)]],
        'L' => &[&[(0., 6.), (0., 0.), (4., 0.)]],
        'M' => &[&[(0., 0.), (0., 6.), (2., 3.), (4., 6.), (4., 0.)]],
        'N' => &[&[(0., 0.), (0., 6.), (4., 0.), (4., 6.)]],
        'P' => &[&[(0., 0.), (0., 6.), (4., 6.), (4., 3.), (0., 3.)]],
        'R' => &[&[(0., 0.), (0., 6.), (4., 6.), (4., 3.), (0., 3.)], &[(2., 3.), (4., 0.)]],
        'T' => &[&[(0., 6.), (4., 6.)], &[(2., 6.), (2., 0.)]],
        _ => &[],
    }
}

/// `text` as preview strokes, its lower-left corner at `at`, `h` high.
/// Characters the font lacks leave a space.
pub fn stroke_text(text: &str, at: [f64; 2], h: f64, color: [f32; 4]) -> Vec<PreviewWire> {
    let unit = h / 6.0;
    let mut out = Vec::new();
    for (i, c) in text.chars().enumerate() {
        let x0 = at[0] + i as f64 * 6.0 * unit;
        for stroke in glyph(c) {
            out.push(PreviewWire::Polyline { points: stroke.iter().map(|&(x, y)| [x0 + x as f64 * unit, at[1] + y as f64 * unit, 0.0]).collect(), color: Some(color) });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_corner_pick_shows_the_frame_it_will_place() {
        // A view: the whole rectangle, up and right of the corner.
        let view = frame([10.0, 20.0, 0.0], Some(100.0), Some(30.0), false);
        assert_eq!(polyline(&view[0]), [[10.0, 20.0, 0.0], [110.0, 20.0, 0.0], [110.0, 50.0, 0.0], [10.0, 50.0, 0.0], [10.0, 20.0, 0.0]]);
        assert_eq!(polyline(&view[1]), [[10.0, 22.0, 0.0], [10.0, 20.0, 0.0], [12.0, 20.0, 0.0]], "and the corner mark");
        // Only the width known: the near edge, closed at the far end.
        let edge = frame([0.0, 0.0, 0.0], Some(40.0), None, false);
        assert_eq!(polyline(&edge[0]), [[0.0, 0.0, 0.0], [40.0, 0.0, 0.0], [40.0, 2.0, 0.0]]);
        assert_eq!(edge.len(), 2);
        // No size: the corner mark alone; a table hangs down from it.
        let table = frame([5.0, 5.0, 0.0], None, None, true);
        assert_eq!(table.len(), 1);
        assert_eq!(polyline(&table[0]), [[5.0, 3.0, 0.0], [5.0, 5.0, 0.0], [7.0, 5.0, 0.0]]);
        assert_eq!(frame([0.0, 0.0, 0.0], Some(f64::NAN), Some(-1.0), false).len(), 1, "a bad size is no size");
    }

    /// A pick that keeps a typed line per click loses the line with the
    /// mark, and only a click on the last mark does it.
    #[test]
    fn a_pick_with_lines_takes_its_last_click_back_with_its_line() {
        let (mut marks, mut lines) = (vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]], vec!["a", "b"]);
        assert!(!took_back(&mut marks, &mut lines, [0.1, 0.0, 0.0]), "the first mark is not the last");
        assert_eq!((marks.len(), lines.len()), (2, 2));
        assert!(took_back(&mut marks, &mut lines, [10.2, 0.1, 0.0]));
        assert_eq!((marks.len(), lines), (1, vec!["a"]));
        assert_eq!((take_back_hint(0), take_back_hint(1)), ("", TAKE_BACK_HINT));
    }

    #[test]
    fn a_click_on_the_last_mark_takes_it_back_and_the_mark_says_so() {
        let picks = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]];
        assert!(on_last_mark(picks.last().copied(), [10.2, 0.1, 0.0]), "on the middle of the cross");
        // A point a text height away is a new pick, not a take-back
        // (user-choices B1): close points can follow each other.
        assert!(!on_last_mark(picks.last().copied(), [10.6, 0.5, 0.0]));
        assert!(!on_last_mark(picks.last().copied(), [10.3, 0.0, 0.0]), "past a quarter of the mark size");
        assert!(!on_last_mark(Some(picks[0]), [10.0, 0.0, 0.0]), "only the last one");
        assert!(!on_last_mark(None, [0.0, 0.0, 0.0]));
        let colour = |w: &PreviewWire| match w {
            PreviewWire::Polyline { color, .. } => *color,
            _ => None,
        };
        let away = marks_with_take_back(&picks, [50.0, 50.0, 0.0]);
        assert!(away.len() == 4 && away.iter().all(|w| colour(w) == Some(TICK)));
        let on = marks_with_take_back(&picks, [10.2, 0.1, 0.0]);
        assert_eq!(on.iter().map(colour).collect::<Vec<_>>(), [Some(TICK), Some(TICK), Some(REFUSED), Some(REFUSED)], "the last mark turns red under the cursor");
        assert!(marks_with_take_back(&[], [0.0, 0.0, 0.0]).is_empty());
    }
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::AlignmentData;
    use civil_engine::corridor_region_edit::geometry_stations;

    /// East along y = 0 to x = 300, a 100 m curve, then north.
    fn pick() -> StationPick {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 300.0), Some(100.0)), Pi::new(Point::new(300.0, 300.0), None)];
        let alignment = Alignment::new(&AlignmentData { name: Some("Bend".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        StationPick { alignment, left: 8.0, right: 6.0, boundaries: vec![120.0], text_height: 2.0 }
    }

    fn polyline(w: &PreviewWire) -> &[[f64; 3]] {
        match w {
            PreviewWire::Polyline { points, .. } => points,
            other => panic!("not a polyline: {other:?}"),
        }
    }

    #[test]
    fn a_click_gives_the_snapped_station_under_it() {
        let p = pick();
        // Point::new(n, e): the first leg runs east, y = 0.
        assert_eq!(p.station_at([55.555, 3.0, 0.0]), Some((55.56, Snap::Rounded)));
        assert_eq!(p.station_at([120.7, -2.0, 0.0]), Some((120.0, Snap::Boundary)));
        let pc = geometry_stations(&p.alignment)[1].0;
        assert_eq!(p.station_at([pc - 0.5, 0.0, 0.0]), Some((pc, Snap::Geometry("PC"))));
        assert_eq!(p.station_at([-40.0, 0.0, 0.0]).map(|s| s.0), Some(0.0), "before the start: the start");
    }

    #[test]
    fn the_tick_spans_the_corridor_and_the_label_names_the_snap() {
        let p = pick();
        let w = p.wires([50.0, 1.0, 0.0]);
        let tick = polyline(&w[0]);
        // Left of an eastward leg is north (+y).
        assert!((tick[0][0] - 50.0).abs() < 1e-6 && (tick[0][1] - 8.0).abs() < 1e-6, "{tick:?}");
        assert!((tick[1][0] - 50.0).abs() < 1e-6 && (tick[1][1] + 6.0).abs() < 1e-6, "{tick:?}");
        assert!(!w.iter().any(|x| matches!(x, PreviewWire::Circle { .. })), "no ring when it only rounds");
        assert!(w.iter().all(|x| x.color() == Some(TICK)));
        // "0+050.00": 8 characters, with strokes for all but none.
        let strokes = w.len() - 1;
        assert_eq!(strokes, stroke_text("0+050.00", [0.0, 0.0], 2.0, TICK).len());
        let snapped = p.wires([120.4, 0.0, 0.0]);
        assert!(snapped.iter().any(|x| matches!(x, PreviewWire::Circle { .. })), "a ring marks the snap");
        assert!(snapped.iter().all(|x| x.color() == Some(SNAPPED)), "amber when snapped");
        assert_eq!(snapped.len() - 2, stroke_text("0+120.00 RB", [0.0, 0.0], 2.0, SNAPPED).len());
    }

    #[test]
    fn clicks_waiting_for_enter_stay_on_screen() {
        let picks = [[1.0, 2.0, 0.0], [5.0, 2.0, 0.0]];
        assert_eq!(picked_marks(&picks, 1.0).len(), 4, "a cross per click");
        assert!(picked_chain(&[], [0.0; 3]).is_empty(), "nothing before the first click");
        let chain = picked_chain(&picks, [9.0, 9.0, 0.0]);
        assert_eq!(polyline(&chain[0]), [[1.0, 2.0, 0.0], [5.0, 2.0, 0.0], [9.0, 9.0, 0.0]]);
        assert!(refused(chain).iter().all(|w| w.color() == Some(REFUSED)));
    }

    #[test]
    fn the_line_font_has_every_character_a_label_uses() {
        for c in "0123456789+-.BEGNDPCTSRILM".chars() {
            assert!(!glyph(c).is_empty(), "{c}");
        }
        let w = stroke_text("1", [10.0, 20.0], 6.0, TICK);
        assert_eq!(polyline(&w[0]), [[12.0, 20.0, 0.0], [12.0, 26.0, 0.0], [11.0, 25.0, 0.0]]);
    }
}
