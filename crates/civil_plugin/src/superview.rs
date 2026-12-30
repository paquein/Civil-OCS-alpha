// SPDX-License-Identifier: GPL-3.0-or-later
//! The superelevation view (`RD_SUPERVIEW`): the cross slope of the left and
//! the right lane drawn against station, as a graph in plan, like the VB6
//! program's superelevation diagram. Station runs along x at 1 drawing unit
//! a metre; slope runs up y, `vscale` drawing units a percent, zero in the
//! middle. The rows are the project's own (`calculate_file`), so the balance
//! switch and the hand overrides show.
//!
//! The lane slope is piecewise linear between the critical stations
//! (`civil_engine::superelevation::cross_slopes`), so the line is exact with
//! one vertex per critical station, the ends of the alignment included.

use civil_engine::alignment::Alignment;
use civil_engine::superelevation::{cross_slopes, CurveSuper, SuperelevationSettings};
use ocs_plugin_api::host::codec::entities::{Line, LwPolyline, Text, TextHorizontalAlignment, TextVerticalAlignment};
use ocs_plugin_api::host::codec::types::{LineWeight, Vector2, Vector3};
use ocs_plugin_api::host::EntityType;


pub const LAYER_SUPER_GRID: &str = "C-SUPER-GRID";
pub const LAYER_SUPER_TEXT: &str = "C-SUPER-TEXT";
pub const LAYER_SUPER_LEFT: &str = "C-SUPER-LEFT";
pub const LAYER_SUPER_RIGHT: &str = "C-SUPER-RIGHT";
pub const SUPER_VIEW_LAYERS: [&str; 4] = [LAYER_SUPER_GRID, LAYER_SUPER_TEXT, LAYER_SUPER_LEFT, LAYER_SUPER_RIGHT];

/// Most grid lines a view may draw in one direction; a finer grid is refused
/// (it would draw millions of lines).
pub const MAX_GRID_LINES: f64 = 2000.0;

/// Where `RD_SUPERVIEW` drew an alignment's view and with which grid,
/// saved in the project (`superviews.json`) so `RD_LABELSIZE` can redraw it
/// in place. The text height is not saved: it is the label set's.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuperViewPlace {
    pub alignment: String,
    /// The lower-left corner (drawing x, y).
    pub origin: [f64; 2],
    pub hgrid: f64,
    pub vgrid: f64,
    pub vscale: f64,
}

/// How the view is laid out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SuperViewOptions {
    /// Station grid and label spacing, metres.
    pub hgrid: f64,
    /// Slope grid and label spacing, percent.
    pub vgrid: f64,
    /// Drawing units per percent of slope.
    pub vscale: f64,
    pub text_height: f64,
    /// The alignment's station format (`RD_ALIGNLABELS STAFORMAT=`).
    pub station_format: crate::draw::StationFormat,
}

impl SuperViewOptions {
    pub const DEFAULT_VGRID: f64 = 1.0;
    pub const DEFAULT_VSCALE: f64 = 10.0;

    /// Whether the view can be drawn: positive numbers, and a grid coarse
    /// enough for `length` metres of alignment.
    pub fn check(&self, length: f64) -> Result<(), String> {
        let positive = |k: &str, x: f64| if x.is_finite() && x > 0.0 { Ok(()) } else { Err(format!("{k}: give a number above 0")) };
        positive("HGRID", self.hgrid)?;
        positive("VGRID", self.vgrid)?;
        positive("VSCALE", self.vscale)?;
        positive("text height", self.text_height)?;
        if length / self.hgrid > MAX_GRID_LINES {
            return Err(format!("HGRID={}: that is more than {MAX_GRID_LINES} station lines over {length:.0} m; use a larger step", self.hgrid));
        }
        Ok(())
    }

    /// Whether the slope grid is coarse enough for slopes up to `max_slope`
    /// percent: at most [`MAX_GRID_LINES`] lines over the whole graph height.
    pub fn check_slopes(&self, max_slope: f64) -> Result<(), String> {
        if 2.0 * max_slope / self.vgrid > MAX_GRID_LINES {
            return Err(format!("VGRID={}: that is more than {MAX_GRID_LINES} slope lines over the {max_slope:.1}% the rows reach; use a larger step", self.vgrid));
        }
        Ok(())
    }
}

/// The largest slope magnitude among the vertices, percent.
pub fn max_slope(points: &[(f64, f64, f64)]) -> f64 {
    points.iter().flat_map(|&(_, l, r)| [l.abs(), r.abs()]).fold(0.0, f64::max)
}

/// The slope graph's vertices, one per critical station: (internal station,
/// left %, right %), the alignment's ends included, stations ascending.
pub fn slope_points(a: &Alignment, curves: &[CurveSuper], s: &SuperelevationSettings) -> Vec<(f64, f64, f64)> {
    let (x0, x1) = (a.internal_start(), a.internal_start() + a.length);
    let mut xs = vec![x0, x1];
    for c in curves {
        xs.extend(c.stations().into_iter().filter(|x| x.is_finite() && *x > x0 && *x < x1));
    }
    xs.sort_by(f64::total_cmp);
    xs.dedup_by(|p, q| (*p - *q).abs() < 1e-9);
    // Rows that overlap make `cross_slopes` jump where one curve's range
    // ends and another's shows: a straight line between the stations on
    // either side would draw slopes that never occur. A jump gets a vertex
    // just before it (the old curve's value) and one just after.
    const STEP: f64 = 1e-6;
    let mut out: Vec<(f64, f64, f64)> = Vec::with_capacity(xs.len());
    for x in xs {
        let (before, after) = (cross_slopes(curves, s, x - STEP), cross_slopes(curves, s, x + STEP));
        if x > x0 && x < x1 && ((before.0 - after.0).abs() > 1e-4 || (before.1 - after.1).abs() > 1e-4) {
            out.push((x - STEP, before.0, before.1));
            out.push((x + STEP, after.0, after.1));
        } else {
            let (l, r) = cross_slopes(curves, s, x);
            out.push((x, l, r));
        }
    }
    out
}

/// The largest slope magnitude drawn, rounded up to a whole grid step and at
/// least one step: the graph runs from minus this to plus this.
pub fn slope_range(points: &[(f64, f64, f64)], vgrid: f64) -> f64 {
    let m = max_slope(points);
    ((m / vgrid - 1e-9).ceil().max(1.0)) * vgrid
}

fn line(a: (f64, f64), b: (f64, f64), layer: &str) -> EntityType {
    let mut l = Line::from_points(Vector3::new(a.0, a.1, 0.0), Vector3::new(b.0, b.1, 0.0));
    l.common.layer = layer.into();
    EntityType::Line(l)
}

fn text(s: String, at: (f64, f64), h: f64, ha: TextHorizontalAlignment, va: TextVerticalAlignment, rotation: f64) -> EntityType {
    let p = Vector3::new(at.0, at.1, 0.0);
    let mut t = Text::with_value(s, p).with_height(h).with_rotation(rotation);
    t.horizontal_alignment = ha;
    t.vertical_alignment = va;
    t.alignment_point = Some(p);
    t.common.layer = LAYER_SUPER_TEXT.into();
    EntityType::Text(t)
}

fn path(points: &[(f64, f64)], layer: &str) -> EntityType {
    let mut pl = LwPolyline::new();
    for p in points {
        pl.add_point(Vector2::new(p.0, p.1));
    }
    pl.common.layer = layer.into();
    pl.common.line_weight = LineWeight::Value(35);
    EntityType::LwPolyline(pl)
}

/// A percent as a label: `+6`, `0`, `-2.5`.
fn percent(x: f64) -> String {
    let t = format!("{x:.2}");
    let t = t.trim_end_matches('0').trim_end_matches('.');
    if t == "0" || t == "-0" {
        "0".into()
    } else if x > 0.0 {
        format!("+{t}")
    } else {
        t.into()
    }
}

/// Every entity of the view of `a` with `curves`, its lower-left corner at
/// `origin`: the frame and grid with the station and slope labels, the zero
/// line, the two lanes' slope lines, and a tick with a label at the start
/// and end of every curve. `opts` must have passed [`SuperViewOptions::check`].
pub fn super_view_entities(a: &Alignment, curves: &[CurveSuper], s: &SuperelevationSettings, origin: [f64; 2], opts: &SuperViewOptions) -> Vec<EntityType> {
    use TextHorizontalAlignment as H;
    use TextVerticalAlignment as V;
    let h = opts.text_height;
    let pts = slope_points(a, curves, s);
    let range = slope_range(&pts, opts.vgrid);
    let (x0, len) = (a.internal_start(), a.length);
    let to_x = |internal: f64| origin[0] + (internal - x0);
    let to_y = |slope: f64| origin[1] + (slope + range) * opts.vscale;
    let (left, right, bottom, top) = (to_x(x0), to_x(x0 + len), to_y(-range), to_y(range));
    let mut out = Vec::new();

    // Frame.
    for (p, q) in [((left, bottom), (right, bottom)), ((right, bottom), (right, top)), ((right, top), (left, top)), ((left, top), (left, bottom))] {
        out.push(line(p, q, LAYER_SUPER_GRID));
    }
    // Slope lines and labels, both sides.
    let steps = (range / opts.vgrid).round() as i64;
    for k in -steps..=steps {
        let slope = k as f64 * opts.vgrid;
        let y = to_y(slope);
        if k != -steps && k != steps {
            out.push(line((left, y), (right, y), LAYER_SUPER_GRID));
        }
        out.push(text(percent(slope), (left - h * 0.5, y), h, H::Right, V::Middle, 0.0));
        out.push(text(percent(slope), (right + h * 0.5, y), h, H::Left, V::Middle, 0.0));
    }
    let mut zero = line((left, to_y(0.0)), (right, to_y(0.0)), LAYER_SUPER_GRID);
    zero.common_mut().line_weight = LineWeight::Value(35);
    out.push(zero);
    // Station lines and labels: the displayed stations that are multiples
    // of the grid step.
    let (s_first, s_last) = (a.internal_to_station(x0), a.internal_to_station(x0 + len));
    let mut k = (s_first / opts.hgrid - 1e-9).ceil();
    while k * opts.hgrid <= s_last + 1e-9 {
        let station = k * opts.hgrid;
        k += 1.0;
        let internal = a.station_to_internal(station);
        if internal < x0 - 1e-9 || internal > x0 + len + 1e-9 || a.in_equation_gap(station) {
            continue;
        }
        let x = to_x(internal);
        if x > left + 1e-9 && x < right - 1e-9 {
            out.push(line((x, bottom), (x, top), LAYER_SUPER_GRID));
        }
        // A full height below the frame: at half a height the first station
        // met the bottom slope label at the frame corner.
        out.push(text(opts.station_format.with_decimals(0).format(station), (x, bottom - h), h, H::Right, V::Middle, std::f64::consts::FRAC_PI_2));
    }
    // Lane lines: left first, so the right one is on top where they agree.
    out.push(path(&pts.iter().map(|&(x, l, _)| (to_x(x), to_y(l))).collect::<Vec<_>>(), LAYER_SUPER_LEFT));
    out.push(path(&pts.iter().map(|&(x, _, r)| (to_x(x), to_y(r))).collect::<Vec<_>>(), LAYER_SUPER_RIGHT));
    // Curve stations: a tick through the frame's top edge and the label above.
    for (i, c) in curves.iter().enumerate() {
        for (x, what) in [(c.start, "start"), (c.end, "end")] {
            let px = to_x(x);
            out.push(line((px, top), (px, top + h * 0.8), LAYER_SUPER_GRID));
            out.push(text(format!("C{} {what} {}", i + 1, opts.station_format.format(a.internal_to_station(x))), (px, top + h), h, H::Left, V::Middle, std::f64::consts::FRAC_PI_2));
        }
    }
    // Title and the key.
    let name = a.name.clone().unwrap_or_default();
    let title_y = bottom - h * 12.0;
    out.push(text(format!("{name}: cross slope (%) against station"), (left, title_y), h * 1.4, H::Left, V::Middle, 0.0));
    out.push(line((left, title_y - h * 2.0), (left + h * 4.0, title_y - h * 2.0), LAYER_SUPER_LEFT));
    out.push(text("left lane".into(), (left + h * 4.5, title_y - h * 2.0), h, H::Left, V::Middle, 0.0));
    out.push(line((left + h * 12.0, title_y - h * 2.0), (left + h * 16.0, title_y - h * 2.0), LAYER_SUPER_RIGHT));
    out.push(text("right lane".into(), (left + h * 16.5, title_y - h * 2.0), h, H::Left, V::Middle, 0.0));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::AlignmentData;
    use civil_engine::superelevation::{calculate, SuperelevationSettings};
    use civil_engine::Point;

    /// North 500 m, then a right-hand R 300 curve and 45° of turn, as in the
    /// engine's tests.
    fn alignment() -> Alignment {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), Some(300.0)), Pi::new(Point::new(1000.0, 500.0), None)];
        Alignment::new(&AlignmentData { name: Some("Main".into()), sta_start: Some(1000.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
    }

    fn opts() -> SuperViewOptions {
        SuperViewOptions { hgrid: 100.0, vgrid: 1.0, vscale: 10.0, text_height: 2.0, station_format: Default::default() }
    }

    fn polylines(e: &[EntityType], layer: &str) -> Vec<Vec<(f64, f64)>> {
        e.iter()
            .filter_map(|e| match e {
                EntityType::LwPolyline(p) if p.common.layer == layer => Some(p.vertices.iter().map(|v| (v.location.x, v.location.y)).collect()),
                _ => None,
            })
            .collect()
    }

    /// Hunt 47: an alignment whose length is NaN used to panic in the
    /// station sort (`partial_cmp().unwrap()`).
    #[test]
    fn a_nan_length_does_not_panic_the_station_sort() {
        let mut a = alignment();
        a.length = f64::NAN;
        let s = SuperelevationSettings { design_speed_kmh: 60.0, ..Default::default() };
        let _ = slope_points(&a, &[], &s);
    }

    /// The first station label stands half a height below the bottom slope
    /// label at the frame's corner; it used to touch it.
    #[test]
    fn the_first_station_clears_the_corner_slope_label() {
        let a = alignment();
        let s = SuperelevationSettings { design_speed_kmh: 60.0, ..Default::default() };
        let (curves, _) = calculate(&a, &s);
        let o = opts();
        let h = o.text_height;
        let ents = super_view_entities(&a, &curves, &s, [100.0, 50.0], &o);
        let at = |pred: &dyn Fn(&Text) -> bool| -> Vec<(f64, f64)> {
            ents.iter()
                .filter_map(|e| match e {
                    EntityType::Text(t) if pred(t) => t.alignment_point.map(|p| (p.x, p.y)),
                    _ => None,
                })
                .collect()
        };
        let station = at(&|t: &Text| t.value == "1+000")[0];
        let left = 100.0;
        assert!((station.0 - left).abs() < 1e-9);
        // The lowest left-hand slope label sits on the frame's bottom.
        let slope_bottom = at(&|t: &Text| t.value.ends_with('%') && t.horizontal_alignment == TextHorizontalAlignment::Right)
            .iter()
            .map(|p| p.1)
            .fold(f64::INFINITY, f64::min);
        // The rotated station text ends at its anchor (its top); the slope
        // text reaches half a height below its own.
        let gap = (slope_bottom - h / 2.0) - station.1;
        assert!(gap >= h / 2.0 - 1e-9, "gap {gap}");
        assert!(crate::draw::overlapping_texts(&ents).is_empty());
    }

    #[test]
    fn lane_lines_pass_through_the_hand_values() {
        let a = alignment();
        let s = SuperelevationSettings { design_speed_kmh: 60.0, ..Default::default() };
        let (curves, _) = calculate(&a, &s);
        let c = &curves[0];
        let e = c.e_design;
        assert!(e > 2.0, "a full-super curve: {e}");
        let origin = [100.0, 50.0];
        let ents = super_view_entities(&a, &curves, &s, origin, &opts());
        let left = &polylines(&ents, LAYER_SUPER_LEFT)[0];
        let right = &polylines(&ents, LAYER_SUPER_RIGHT)[0];
        // One vertex per distinct critical station plus the two ends.
        assert_eq!(left.len(), right.len());
        assert_eq!(left.len(), 10);
        let range = e.ceil();
        let y = |slope: f64| 50.0 + (slope + range) * 10.0;
        // Start: normal crown on both lanes, x at the alignment's start.
        assert_eq!(left[0], (100.0, y(-2.0)));
        assert_eq!(right[0], (100.0, y(-2.0)));
        let at = |line: &Vec<(f64, f64)>, x: f64| line.iter().find(|p| (p.0 - (100.0 + x - a.internal_start())).abs() < 1e-6).map(|p| p.1).unwrap();
        // A right-hand curve: the left lane is the outside one, up to +e at
        // full super while the right lane, inside, is down at -e.
        assert!((at(left, c.begin_full_super) - y(e)).abs() < 1e-9);
        assert!((at(right, c.begin_full_super) - y(-e)).abs() < 1e-9);
        assert!((at(left, c.end_full_super) - y(e)).abs() < 1e-9);
        // Level crown: the outside lane crosses zero.
        let zero = y(0.0);
        assert!(left.iter().chain(right).any(|p| (p.1 - zero).abs() < 1e-9 && (p.0 - (100.0 + c.level_crown - a.internal_start())).abs() < 1e-6));
        // The end of the line is the end of the alignment.
        assert!((left.last().unwrap().0 - (100.0 + a.length)).abs() < 1e-9);
    }

    /// Hunt 26: rows that overlap make the slopes jump; the lines must still
    /// pass through the slopes `cross_slopes` gives, between the vertices too.
    #[test]
    fn overlapping_rows_are_drawn_with_their_jump() {
        let a = alignment();
        let s = SuperelevationSettings { design_speed_kmh: 60.0, ..Default::default() };
        let (curves, _) = calculate(&a, &s);
        let mut second = curves[0].clone();
        let shift = (curves[0].end_normal_crown - curves[0].begin_normal_crown) * 0.5;
        for x in second.stations_mut() {
            *x += shift;
        }
        second.start += shift;
        second.end += shift;
        second.side = match second.side {
            civil_engine::alignment::Side::Left => civil_engine::alignment::Side::Right,
            civil_engine::alignment::Side::Right => civil_engine::alignment::Side::Left,
        };
        let rows = [curves[0].clone(), second];
        let pts = slope_points(&a, &rows, &s);
        assert!(pts.windows(2).all(|w| w[0].0 <= w[1].0), "ascending");
        let mut checked = 0;
        for w in pts.windows(2) {
            if w[1].0 - w[0].0 < 1e-3 {
                continue; // the jump itself
            }
            let mid = (w[0].0 + w[1].0) / 2.0;
            let (l, r) = cross_slopes(&rows, &s, mid);
            assert!((l - (w[0].1 + w[1].1) / 2.0).abs() < 1e-6 && (r - (w[0].2 + w[1].2) / 2.0).abs() < 1e-6, "between {} and {}: the line says {:.3}/{:.3}, the rows say {l:.3}/{r:.3}", w[0].0, w[1].0, (w[0].1 + w[1].1) / 2.0, (w[0].2 + w[1].2) / 2.0);
            checked += 1;
        }
        assert!(checked > 5);
        assert!(pts.windows(2).any(|w| w[1].0 - w[0].0 < 1e-3 && (w[0].1 - w[1].1).abs() > 1.0), "a jump was found");
    }

    #[test]
    fn range_rounds_up_to_the_grid() {
        let pts = [(0.0, -2.0, -2.0), (1.0, 5.2, -5.2)];
        assert_eq!(slope_range(&pts, 1.0), 6.0);
        assert_eq!(slope_range(&pts, 2.0), 6.0);
        assert_eq!(slope_range(&pts, 0.5), 5.5);
        // Exactly on a step stays; nothing drawn still has one step.
        assert_eq!(slope_range(&[(0.0, 6.0, -6.0)], 1.0), 6.0);
        assert_eq!(slope_range(&[(0.0, 0.0, 0.0)], 1.0), 1.0);
        assert_eq!(percent(6.0), "+6");
        assert_eq!(percent(0.0), "0");
        assert_eq!(percent(-2.5), "-2.5");
    }

    #[test]
    fn straight_alignment_is_flat_at_normal_crown() {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(300.0, 0.0), None)];
        let a = Alignment::new(&AlignmentData { name: Some("Str".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let s = SuperelevationSettings::default();
        let ents = super_view_entities(&a, &[], &s, [0.0, 0.0], &opts());
        let left = &polylines(&ents, LAYER_SUPER_LEFT)[0];
        // The range is 2 (the crown, on a 1% grid), so -2% is the bottom.
        assert_eq!(left, &vec![(0.0, 0.0), (300.0, 0.0)]);
    }

    /// Looking at it: with `SUPERVIEW_SVG=<file>` the sample view is written
    /// as an SVG (y flipped) for a person to open; otherwise this does nothing.
    #[test]
    fn dump_svg_when_asked() {
        let Ok(path) = std::env::var("SUPERVIEW_SVG") else { return };
        let a = alignment();
        let s = SuperelevationSettings { design_speed_kmh: 60.0, ..Default::default() };
        let (curves, _) = calculate(&a, &s);
        let ents = super_view_entities(&a, &curves, &s, [0.0, 0.0], &opts());
        let colour = |l: &str| match l {
            LAYER_SUPER_LEFT => "#0aa",
            LAYER_SUPER_RIGHT => "#d22",
            LAYER_SUPER_TEXT => "#222",
            _ => "#888",
        };
        let mut body = String::new();
        for e in &ents {
            match e {
                EntityType::Line(l) => body += &format!("<line x1='{}' y1='{}' x2='{}' y2='{}' stroke='{}' stroke-width='0.3'/>\n", l.start.x, -l.start.y, l.end.x, -l.end.y, colour(&l.common.layer)),
                EntityType::LwPolyline(p) => {
                    let pts: Vec<String> = p.vertices.iter().map(|v| format!("{},{}", v.location.x, -v.location.y)).collect();
                    body += &format!("<polyline points='{}' fill='none' stroke='{}' stroke-width='0.8'/>\n", pts.join(" "), colour(&p.common.layer));
                }
                EntityType::Text(t) => {
                    let (x, y) = (t.insertion_point.x, -t.insertion_point.y);
                    let anchor = match t.horizontal_alignment {
                        TextHorizontalAlignment::Right => "end",
                        TextHorizontalAlignment::Center => "middle",
                        _ => "start",
                    };
                    body += &format!(
                        "<text x='{x}' y='{y}' font-size='{}' text-anchor='{anchor}' dominant-baseline='central' font-family='sans-serif' transform='rotate({} {x} {y})'>{}</text>\n",
                        t.height,
                        -t.rotation.to_degrees(),
                        t.value.replace('&', "&amp;")
                    );
                }
                _ => {}
            }
        }
        let svg = format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='-30 -170 760 260' width='1900' height='650'><rect x='-30' y='-170' width='760' height='260' fill='white'/>\n{body}</svg>");
        std::fs::write(path, svg).unwrap();
    }

    #[test]
    fn check_refuses_bad_numbers() {
        assert!(opts().check(1000.0).is_ok());
        for bad in [SuperViewOptions { hgrid: 0.0, ..opts() }, SuperViewOptions { vgrid: -1.0, ..opts() }, SuperViewOptions { vscale: f64::NAN, ..opts() }] {
            assert!(bad.check(1000.0).is_err());
        }
        assert!(SuperViewOptions { hgrid: 0.01, ..opts() }.check(1000.0).is_err());
        // The slope grid: 6% on a 1% step is 12 lines; on 0.001 it is 12000.
        assert!(opts().check_slopes(6.0).is_ok());
        assert!(SuperViewOptions { vgrid: 0.001, ..opts() }.check_slopes(6.0).is_err());
        assert!(SuperViewOptions { vgrid: 0.006, ..opts() }.check_slopes(6.0).is_ok(), "exactly 2000 lines is allowed");
    }
}
