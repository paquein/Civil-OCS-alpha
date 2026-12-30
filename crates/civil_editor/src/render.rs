// SPDX-License-Identifier: GPL-3.0-only
//! Painting an [`AlignmentView`] and the numbers the bench reports about it.
//! The view model is toolkit-free (see `civil_engine::view`); this module is
//! the one place that turns its world coordinates into screen shapes.

use civil_engine::alignment::warnings::GeometryWarning;
use civil_engine::edit_session::{Grip, GripInfo};
use civil_engine::format::format_station;
use civil_engine::view::{AlignmentView, ElementStroke, Layer, PlanLabelKind, PlanLine};
use civil_engine::Point;
use eframe::egui::{pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke};

use crate::camera::Camera;
use crate::theme;

/// Which background layers the plan draws, and whether it draws its
/// labels. The edited alignment is always drawn: it is the window's
/// subject.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayerVisibility {
    pub drawing_lines: bool,
    pub contours: bool,
    pub points: bool,
    pub other_alignments: bool,
    /// The plan's PI and element labels.
    pub labels: bool,
}

impl Default for LayerVisibility {
    fn default() -> Self {
        Self { drawing_lines: true, contours: true, points: true, other_alignments: true, labels: true }
    }
}

/// Screen points for one metre, as a human-readable scale (metres per
/// 100 screen points), for the title bar.
pub fn metres_per_100px(scale: f64) -> f64 {
    if scale > 0.0 {
        100.0 / scale
    } else {
        0.0
    }
}

/// The world bounds of everything the plan draws, for `Fit`. Hidden layers
/// don't count, so fitting after switching a layer off zooms to what is
/// actually on screen.
pub fn plan_bounds(view: &AlignmentView, visibility: &LayerVisibility) -> Option<(Point, Point)> {
    let mut min = Point::new(f64::INFINITY, f64::INFINITY);
    let mut max = Point::new(f64::NEG_INFINITY, f64::NEG_INFINITY);
    let mut any = false;
    let mut add = |p: Point| {
        if p.n.is_finite() && p.e.is_finite() {
            min.n = min.n.min(p.n);
            min.e = min.e.min(p.e);
            max.n = max.n.max(p.n);
            max.e = max.e.max(p.e);
            any = true;
        }
    };
    for layer in &view.layers {
        match layer {
            // A picture is far larger than the work: Fit never frames it.
            Layer::Images { .. } => {}
            Layer::DrawingLines { lines } if visibility.drawing_lines => {
                lines.iter().for_each(|l| l.points.iter().copied().for_each(&mut add))
            }
            Layer::Contours { lines, .. } if visibility.contours => {
                lines.iter().for_each(|c| c.line.points.iter().copied().for_each(&mut add))
            }
            Layer::Points { points } if visibility.points => points.iter().for_each(|p| add(p.at)),
            Layer::OtherAlignment { line, .. } if visibility.other_alignments => {
                line.points.iter().copied().for_each(&mut add)
            }
            Layer::DrawingLines { .. } | Layer::Contours { .. } | Layer::Points { .. } | Layer::OtherAlignment { .. } => {}
            Layer::EditedAlignment { elements } => {
                elements.iter().for_each(|s| s.points.iter().copied().for_each(&mut add))
            }
        }
    }
    any.then_some((min, max))
}

/// The world bounds of the edited alignment alone, for `Fit`. Background
/// layers can sit far from it (the project's points, contours on a large
/// surface) and would zoom the plan out to make room for them. `None` when
/// the alignment has no geometry.
pub fn edited_bounds(view: &AlignmentView) -> Option<(Point, Point)> {
    let mut min = Point::new(f64::INFINITY, f64::INFINITY);
    let mut max = Point::new(f64::NEG_INFINITY, f64::NEG_INFINITY);
    let mut any = false;
    for layer in &view.layers {
        let Layer::EditedAlignment { elements } = layer else { continue };
        for stroke in elements {
            for &p in &stroke.points {
                if p.n.is_finite() && p.e.is_finite() {
                    min.n = min.n.min(p.n);
                    min.e = min.e.min(p.e);
                    max.n = max.n.max(p.n);
                    max.e = max.e.max(p.e);
                    any = true;
                }
            }
        }
    }
    any.then_some((min, max))
}

/// What `Fit` frames: the edited alignment when it has geometry, else every
/// visible layer.
pub fn fit_bounds(view: &AlignmentView, visibility: &LayerVisibility) -> Option<(Point, Point)> {
    edited_bounds(view).or_else(|| plan_bounds(view, visibility))
}

/// One plan layer's size, for the bench report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerStat {
    /// Layer kind and, where it has one, the surface or alignment name.
    pub layer: String,
    /// Polylines and their vertices.
    pub lines: usize,
    pub vertices: usize,
    /// Project points in the layer; 0 for the other layers.
    pub points: usize,
}

/// Count what the window will draw, layer by layer, for the bench report.
pub fn plan_stats(view: &AlignmentView) -> Vec<LayerStat> {
    view.layers
        .iter()
        .map(|layer| {
            let (name, lines, vertices, points) = match layer {
                Layer::Images { images } => ("images".to_owned(), images.len(), 0, 0),
                Layer::DrawingLines { lines } => (
                    "drawing lines".to_owned(),
                    lines.len(),
                    lines.iter().map(|l| l.points.len()).sum(),
                    0,
                ),
                Layer::Contours { surface, lines } => (
                    format!("contours: {surface}"),
                    lines.len(),
                    lines.iter().map(|c| c.line.points.len()).sum(),
                    0,
                ),
                Layer::Points { points } => ("points".to_owned(), 0, 0, points.len()),
                Layer::OtherAlignment { name, line } => {
                    (format!("other alignment: {name}"), 1, line.points.len(), 0)
                }
                Layer::EditedAlignment { elements } => (
                    "edited alignment".to_owned(),
                    elements.len(),
                    elements.iter().map(|e| e.points.len()).sum(),
                    0,
                ),
            };
            LayerStat { layer: name, lines, vertices, points }
        })
        .collect()
}

/// Paint every layer bottom to top, in screen coordinates derived from the
/// camera. Line widths are in screen points, so they stay readable while
/// zooming; line colours come from the OCS-matched theme. The selected
/// element gets a bright halo under its stroke, and so does a selected
/// background alignment.
pub fn paint_view(
    painter: &Painter,
    rect: Rect,
    cam: &Camera,
    view: &AlignmentView,
    visibility: &LayerVisibility,
    selected: Option<usize>,
    selected_other: Option<&str>,
) {
    paint_background(painter, rect, cam, view, visibility, selected_other);
    for layer in &view.layers {
        let Layer::EditedAlignment { elements } = layer else { continue };
        for stroke in elements {
            if selected == Some(stroke.element) {
                paint_polyline(painter, rect, cam, &stroke.points, false, theme::SELECTED, 5.0);
            }
            paint_polyline(painter, rect, cam, &stroke.points, false, theme::EDITED_ALIGNMENT, 2.0);
        }
    }
    if visibility.labels {
        paint_labels(painter, rect, cam, view);
    }
}

/// Gap between a label's lines, and between the label and its anchor, screen
/// points.
const LABEL_LINE_GAP: f32 = 2.0;
const LABEL_ANCHOR_GAP: f32 = 8.0;

/// Draw the plan's labels on top of the alignment: the PI blocks first,
/// then the element labels (see [`civil_engine::view::plan_labels`]). Each
/// is drawn at a fixed screen size, on the side its `away` gives. One that
/// would leave the canvas or touch a label already drawn is left out, as
/// the profile's grade labels are at a fit; zooming in brings the rest
/// back.
fn paint_labels(painter: &Painter, rect: Rect, cam: &Camera, view: &AlignmentView) {
    let mut drawn: Vec<Rect> = Vec::new();
    for label in &view.labels {
        let at = cam.world_to_screen(label.at, rect);
        if !rect.expand(1.0).contains(at) {
            continue;
        }
        let color = match label.kind {
            PlanLabelKind::Pi { .. } => theme::TEXT,
            PlanLabelKind::Element { .. } => theme::TEXT_DIM,
        };
        let font = FontId::monospace(10.0);
        let galleys: Vec<_> =
            label.lines.iter().map(|line| painter.layout_no_wrap(line.clone(), font.clone(), color)).collect();
        let width = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max);
        let height = galleys.iter().map(|g| g.size().y).sum::<f32>()
            + LABEL_LINE_GAP * (galleys.len().saturating_sub(1)) as f32;
        // The block's centre sits away from the anchor, far enough for the
        // half of it that faces the anchor to clear it.
        let (mut dx, mut dy) = (label.away.e as f32, -label.away.n as f32);
        let length = dx.hypot(dy);
        if length > 1e-6 {
            dx /= length;
            dy /= length;
        } else {
            (dx, dy) = (0.0, -1.0);
        }
        let push = dx.abs() * width / 2.0 + dy.abs() * height / 2.0 + LABEL_ANCHOR_GAP;
        let origin = pos2(at.x + dx * push - width / 2.0, at.y + dy * push - height / 2.0);
        let block = Rect::from_min_size(origin, vec2(width, height));
        if !rect.contains_rect(block) {
            continue;
        }
        let padded = block.expand(4.0);
        if drawn.iter().any(|other| other.intersects(padded)) {
            continue;
        }
        drawn.push(padded);
        let mut y = origin.y;
        for galley in galleys {
            let height = galley.size().y;
            painter.galley(pos2(origin.x, y), galley, color);
            y += height + LABEL_LINE_GAP;
        }
    }
}

/// Paint every layer except the edited alignment: the background the
/// tangent preview shows under its old and new geometry. `selected_other`
/// names a background alignment to halo.
fn paint_background(
    painter: &Painter,
    rect: Rect,
    cam: &Camera,
    view: &AlignmentView,
    visibility: &LayerVisibility,
    selected_other: Option<&str>,
) {
    for layer in &view.layers {
        match layer {
            Layer::Images { .. } => {}
            Layer::DrawingLines { lines } => {
                if !visibility.drawing_lines {
                    continue;
                }
                for line in lines {
                    paint_plan_line(painter, rect, cam, line, theme::DRAWING_LINE, 1.0);
                }
            }
            Layer::Contours { lines, .. } => {
                if !visibility.contours {
                    continue;
                }
                for contour in lines {
                    let color = if contour.major { theme::CONTOUR_MAJOR } else { theme::CONTOUR_MINOR };
                    paint_plan_line(painter, rect, cam, &contour.line, color, 1.0);
                }
            }
            Layer::Points { points } => {
                if !visibility.points {
                    continue;
                }
                let clip = rect.expand(4.0);
                for point in points {
                    let pos = cam.world_to_screen(point.at, rect);
                    if clip.contains(pos) {
                        painter.circle_filled(pos, 2.5, theme::POINT);
                    }
                }
            }
            Layer::OtherAlignment { name, line } => {
                if !visibility.other_alignments {
                    continue;
                }
                if selected_other == Some(name.as_str()) {
                    paint_plan_line(painter, rect, cam, line, theme::SELECTED, 5.0);
                }
                paint_plan_line(painter, rect, cam, line, theme::OTHER_ALIGNMENT, 1.5);
            }
            Layer::EditedAlignment { .. } => {}
        }
    }
}

/// Paint the Rebuild as Tangent preview: the background layers, the imported
/// alignment dim underneath, and the rebuilt one bright on top.
pub fn paint_tangent(
    painter: &Painter,
    rect: Rect,
    cam: &Camera,
    view: &AlignmentView,
    visibility: &LayerVisibility,
    old: &[ElementStroke],
    new: &[ElementStroke],
) {
    paint_background(painter, rect, cam, view, visibility, None);
    for stroke in old {
        paint_polyline(painter, rect, cam, &stroke.points, false, theme::TEXT_DIM, 1.5);
    }
    for stroke in new {
        paint_polyline(painter, rect, cam, &stroke.points, false, theme::EDITED_ALIGNMENT, 2.5);
    }
}

/// A ring on the plan at each geometry warning.
pub fn paint_warning_markers(painter: &Painter, rect: Rect, cam: &Camera, warnings: &[GeometryWarning]) {
    for w in warnings {
        let at = cam.world_to_screen(w.point, rect);
        painter.circle_stroke(at, 8.0, Stroke::new(2.0, theme::WARNING));
        painter.circle_filled(at, 2.0, theme::WARNING);
    }
}

/// The world bounds of the old and new tangent geometry together, for Fit.
pub fn tangent_bounds(old: &[ElementStroke], new: &[ElementStroke]) -> Option<(Point, Point)> {
    let mut min = Point::new(f64::INFINITY, f64::INFINITY);
    let mut max = Point::new(f64::NEG_INFINITY, f64::NEG_INFINITY);
    let mut any = false;
    for stroke in old.iter().chain(new) {
        for &p in &stroke.points {
            if p.n.is_finite() && p.e.is_finite() {
                min.n = min.n.min(p.n);
                min.e = min.e.min(p.e);
                max.n = max.n.max(p.n);
                max.e = max.e.max(p.e);
                any = true;
            }
        }
    }
    any.then_some((min, max))
}

/// The preview's legend in the canvas's top-left corner: the two colours and
/// the largest shift the table lists first.
pub fn paint_tangent_legend(painter: &Painter, rect: Rect, largest_shift: f64, largest_corner: usize) {
    let at = rect.min + vec2(14.0, 12.0);
    let size = vec2(262.0, 74.0);
    painter.rect_filled(Rect::from_min_size(at, size), 4.0, theme::PANEL);
    let mut y = at.y + 8.0;
    for (label, color) in [("Imported geometry", theme::TEXT_DIM), ("Rebuilt as tangent", theme::EDITED_ALIGNMENT)] {
        painter.line_segment([Pos2::new(at.x + 10.0, y + 7.0), Pos2::new(at.x + 30.0, y + 7.0)], Stroke::new(2.5, color));
        painter.text(
            Pos2::new(at.x + 38.0, y),
            Align2::LEFT_TOP,
            label,
            FontId::proportional(theme::font::SMALL),
            color,
        );
        y += 20.0;
    }
    painter.text(
        Pos2::new(at.x + 10.0, y + 2.0),
        Align2::LEFT_TOP,
        format!("Largest shift {largest_shift:.4} m at corner {largest_corner}"),
        FontId::proportional(theme::font::SMALL),
        theme::WARNING,
    );
}

/// A station linked from the profile pane: a ring on the alignment at that
/// station and its label. A pinned station (one that was clicked) is drawn
/// bright and closed; a hovered one is dimmer and open.
pub fn paint_station_marker(
    painter: &Painter,
    rect: Rect,
    cam: &Camera,
    point: Point,
    station: f64,
    pinned: bool,
) {
    let at = cam.world_to_screen(point, rect);
    let color = if pinned { theme::HIGHLIGHT } else { theme::SELECTED };
    painter.circle_stroke(at, if pinned { 6.0 } else { 5.0 }, Stroke::new(if pinned { 2.0 } else { 1.0 }, color));
    let label = format_station(station, 2);
    let galley = painter.layout_no_wrap(label, FontId::monospace(theme::font::TINY), color);
    let origin = at + vec2(9.0, -galley.size().y - 6.0);
    painter.rect_filled(Rect::from_min_size(origin, galley.size()).expand(2.0), 3.0, theme::PANEL);
    painter.galley(origin, galley, color);
}

/// Draw the session's grips over the plan: PI squares, radius diamonds,
/// spiral triangles and the alignment ends as dim squares. The grip being
/// dragged is white and larger.
pub fn paint_grips(painter: &Painter, rect: Rect, cam: &Camera, grips: &[GripInfo], active: Option<Grip>) {
    for info in grips {
        let at = cam.world_to_screen(info.point, rect);
        let is_active = active == Some(info.grip);
        let size = if is_active { 6.0 } else { 4.5 };
        let color = if is_active {
            theme::HIGHLIGHT
        } else {
            match info.grip {
                Grip::Pi { .. } => theme::PRIMARY,
                Grip::Radius { .. } => theme::POINT,
                Grip::SpiralIn { .. } | Grip::SpiralOut { .. } => theme::OTHER_ALIGNMENT,
                Grip::Start | Grip::End => theme::TEXT,
            }
        };
        match info.grip {
            Grip::Radius { .. } => {
                let corners = vec![
                    at + vec2(0.0, -size),
                    at + vec2(size, 0.0),
                    at + vec2(0.0, size),
                    at + vec2(-size, 0.0),
                ];
                painter.add(Shape::convex_polygon(corners, color, Stroke::NONE));
            }
            Grip::SpiralIn { .. } | Grip::SpiralOut { .. } => {
                let corners =
                    vec![at + vec2(0.0, -size), at + vec2(size, size), at + vec2(-size, size)];
                painter.add(Shape::convex_polygon(corners, color, Stroke::NONE));
            }
            Grip::Start | Grip::End | Grip::Pi { .. } => {
                painter.rect_filled(Rect::from_center_size(at, vec2(size * 2.0, size * 2.0)), 1.0, color);
            }
        }
    }
}

fn paint_plan_line(painter: &Painter, rect: Rect, cam: &Camera, line: &PlanLine, color: Color32, width: f32) {
    paint_polyline(painter, rect, cam, &line.points, line.closed, color, width);
}

fn paint_polyline(
    painter: &Painter,
    rect: Rect,
    cam: &Camera,
    points: &[Point],
    closed: bool,
    color: Color32,
    width: f32,
) {
    if points.len() < 2 {
        return;
    }
    let screen: Vec<Pos2> = points.iter().map(|&p| cam.world_to_screen(p, rect)).collect();
    let stroke = Stroke::new(width, color);
    if closed {
        painter.add(Shape::closed_line(screen, stroke));
    } else {
        painter.add(Shape::line(screen, stroke));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::view::{ContourLine, ElementStroke, PlanLabel, ViewPoint};
    use eframe::egui::{pos2, vec2};

    fn point(n: f64, e: f64) -> Point {
        Point::new(n, e)
    }

    fn sample_view() -> AlignmentView {
        AlignmentView {
            name: "Main".into(),
            layers: vec![
                Layer::Images { images: Vec::new() },
                Layer::DrawingLines {
                    lines: vec![PlanLine { points: vec![point(0.0, 0.0), point(0.0, 10.0)], closed: false, layer: None }],
                },
                Layer::Contours {
                    surface: "EG".into(),
                    lines: vec![ContourLine {
                        elevation: 100.0,
                        major: true,
                        line: PlanLine {
                            points: vec![point(5.0, -5.0), point(5.0, 5.0), point(15.0, 5.0)],
                            closed: true,
                            layer: None,
                        },
                    }],
                },
                Layer::Points {
                    points: vec![ViewPoint {
                        at: point(20.0, 20.0),
                        number: 1,
                        name: None,
                        elevation: Some(101.0),
                        desc: String::new(),
                        layer: None,
                    }],
                },
                Layer::OtherAlignment { name: "Side".into(), line: PlanLine { points: vec![point(1.0, 1.0), point(2.0, 2.0)], closed: false, layer: None } },
                Layer::EditedAlignment {
                    elements: vec![ElementStroke { element: 0, points: vec![point(0.0, 0.0), point(30.0, 0.0), point(30.0, 40.0)] }],
                },
            ],
            elements: Vec::new(),
            labels: Vec::new(),
            can_edit: true,
            message: None,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn tangent_bounds_cover_both_geometries() {
        let old = vec![ElementStroke { element: 0, points: vec![point(0.0, 0.0), point(10.0, 0.0)] }];
        let new = vec![ElementStroke { element: 0, points: vec![point(0.0, 0.0), point(0.0, 20.0)] }];
        let (min, max) = tangent_bounds(&old, &new).expect("both geometries have points");
        assert_eq!(min, point(0.0, 0.0));
        assert_eq!(max, point(10.0, 20.0));
        assert_eq!(tangent_bounds(&[], &[]), None);
    }

    #[test]
    fn bounds_cover_every_visible_layer() {
        let (min, max) = plan_bounds(&sample_view(), &LayerVisibility::default()).unwrap();
        // Drawing starts at the origin; the edited alignment reaches 30 m
        // north and 40 m east; contours go 5 m west and 15 m north.
        assert_eq!(min, point(0.0, -5.0));
        assert_eq!(max, point(30.0, 40.0));

        // Without the contours, the western reach is the drawing line at
        // easting 0; the points at (20, 20) are still inside.
        let only_plan = LayerVisibility { contours: false, ..Default::default() };
        let (min, max) = plan_bounds(&sample_view(), &only_plan).unwrap();
        assert_eq!(min, point(0.0, 0.0));
        assert_eq!(max, point(30.0, 40.0));

        // Hiding the background leaves just the edited alignment.
        let bare = LayerVisibility { drawing_lines: false, contours: false, points: false, other_alignments: false, labels: false };
        let (min, max) = plan_bounds(&sample_view(), &bare).unwrap();
        assert_eq!(min, point(0.0, 0.0));
        assert_eq!(max, point(30.0, 40.0));
    }

    #[test]
    fn bounds_of_an_empty_view_are_none() {
        let view = AlignmentView {
            name: "Empty".into(),
            layers: vec![Layer::Images { images: Vec::new() }],
            elements: Vec::new(),
            labels: Vec::new(),
            can_edit: false,
            message: Some("view-only".into()),
            warnings: Vec::new(),
        };
        assert_eq!(plan_bounds(&view, &LayerVisibility::default()), None);
    }

    #[test]
    fn fit_frames_the_edited_alignment_and_ignores_far_background() {
        let mut view = sample_view();
        for layer in &mut view.layers {
            if let Layer::Points { points } = layer {
                points[0].at = point(1000.0, 1000.0);
            }
        }
        // Fit frames the alignment (0..30 north, 0..40 east), not the far
        // points cloud that would zoom it out.
        assert_eq!(
            fit_bounds(&view, &LayerVisibility::default()),
            Some((point(0.0, 0.0), point(30.0, 40.0)))
        );
        assert_eq!(edited_bounds(&view), Some((point(0.0, 0.0), point(30.0, 40.0))));
        // The full plan bounds still include the background.
        let (_, max) = plan_bounds(&view, &LayerVisibility::default()).unwrap();
        assert_eq!(max, point(1000.0, 1000.0));

        // No alignment geometry: Fit falls back to the visible layers.
        view.set_edited(Vec::new(), Vec::new(), Vec::new());
        assert_eq!(edited_bounds(&view), None);
        assert_eq!(
            fit_bounds(&view, &LayerVisibility::default()),
            plan_bounds(&view, &LayerVisibility::default())
        );
    }

    #[test]
    fn stats_count_lines_vertices_and_points_per_layer() {
        let stats = plan_stats(&sample_view());
        let by_name = |n: &str| stats.iter().find(|s| s.layer == n).unwrap();
        assert_eq!(by_name("drawing lines").lines, 1);
        assert_eq!(by_name("drawing lines").vertices, 2);
        assert_eq!(by_name("contours: EG").lines, 1);
        assert_eq!(by_name("contours: EG").vertices, 3);
        assert_eq!(by_name("points").lines, 0);
        assert_eq!(by_name("points").vertices, 0);
        assert_eq!(by_name("points").points, 1);
        assert_eq!(by_name("other alignment: Side").vertices, 2);
        assert_eq!(by_name("edited alignment").lines, 1);
        assert_eq!(by_name("edited alignment").vertices, 3);
    }

    #[test]
    fn screen_mapping_puts_north_up() {
        let cam = Camera { center: point(0.0, 0.0), scale: 10.0 };
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        let north = cam.world_to_screen(point(10.0, 0.0), rect);
        let east = cam.world_to_screen(point(0.0, 10.0), rect);
        assert!((north.y - 200.0).abs() < 1e-4); // up from the centre
        assert!((north.x - 400.0).abs() < 1e-4);
        assert!((east.x - 500.0).abs() < 1e-4);
        assert!((east.y - 300.0).abs() < 1e-4);
    }

    #[test]
    fn scale_readout_is_metres_per_100_points() {
        assert!((metres_per_100px(2.0) - 50.0).abs() < 1e-9);
        assert_eq!(metres_per_100px(0.0), 0.0);
    }

    fn pi_label(at: Point, away: Point, number: usize) -> PlanLabel {
        PlanLabel {
            kind: PlanLabelKind::Pi { number },
            at,
            away,
            lines: vec![format!("PI {number}"), "STA 0+000.000".into(), "Δ 90°00'00.0\" L".into()],
        }
    }

    fn painted_text(output: &eframe::egui::FullOutput, text: &str) -> Option<Rect> {
        fn find(shape: &Shape, text: &str) -> Option<Rect> {
            match shape {
                Shape::Text(shape) if shape.galley.text() == text => {
                    Some(Rect::from_min_size(shape.pos, shape.galley.size()))
                }
                Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, text)),
                _ => None,
            }
        }
        output.shapes.iter().find_map(|clipped| find(&clipped.shape, text))
    }

    /// One headless frame of the plan, at a camera showing the sample view.
    fn paint_plan(view: &AlignmentView, visibility: LayerVisibility, rect: Rect) -> eframe::egui::FullOutput {
        let cam = Camera::fit_margins(edited_bounds(view), rect, vec2(40.0, 40.0));
        let ctx = eframe::egui::Context::default();
        let mut output = ctx.run_ui(
            eframe::egui::RawInput { screen_rect: Some(rect), ..Default::default() },
            |ui| paint_view(ui.painter(), rect, &cam, view, &visibility, None, None),
        );
        output.textures_delta.clear();
        output
    }

    #[test]
    fn the_labels_toggle_shows_and_hides_the_plan_labels() {
        let mut view = sample_view();
        view.labels = vec![
            pi_label(point(15.0, 20.0), point(1.0, 0.0), 2),
            PlanLabel {
                kind: PlanLabelKind::Element { index: 0 },
                at: point(5.0, 10.0),
                away: point(1.0, 0.0),
                lines: vec!["N 90°00'00.0\" E  L 30.00".into()],
            },
        ];
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        let on = paint_plan(&view, LayerVisibility::default(), rect);
        assert!(painted_text(&on, "PI 2").is_some(), "the PI block is drawn");
        assert!(painted_text(&on, "STA 0+000.000").is_some());
        assert!(painted_text(&on, "N 90°00'00.0\" E  L 30.00").is_some(), "the element label is drawn");
        let off = paint_plan(&view, LayerVisibility { labels: false, ..Default::default() }, rect);
        assert!(painted_text(&off, "PI 2").is_none(), "the checkbox hides the labels");
        assert!(painted_text(&off, "N 90°00'00.0\" E  L 30.00").is_none());
    }

    #[test]
    fn crowded_plan_labels_are_left_out_and_the_pi_block_wins() {
        let mut view = sample_view();
        // Both at the same point and side: one has to give way, and the PI
        // block comes first in the view's list.
        view.labels = vec![
            pi_label(point(15.0, 20.0), point(1.0, 0.0), 2),
            PlanLabel {
                kind: PlanLabelKind::Element { index: 0 },
                at: point(15.0, 20.0),
                away: point(1.0, 0.0),
                lines: vec!["N 90°00'00.0\" E  L 30.00".into()],
            },
        ];
        let output = paint_plan(&view, LayerVisibility::default(), Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0)));
        assert!(painted_text(&output, "PI 2").is_some());
        assert!(
            painted_text(&output, "N 90°00'00.0\" E  L 30.00").is_none(),
            "the element label touching the PI block is left out"
        );
    }
}
