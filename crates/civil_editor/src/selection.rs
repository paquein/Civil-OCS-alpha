// SPDX-License-Identifier: GPL-3.0-only
//! Picking an element in the plan and keeping the element table linked to
//! it. The element index is the one link: `AlignmentView::elements`, the
//! strokes of `Layer::EditedAlignment` and every table row share it.
//!
//! Hit-testing is plain screen arithmetic, so it is tested without a
//! window. The edited alignment's elements are picked for the table; a
//! background alignment is picked only to offer editing it instead, so
//! the other context layers are not a selection surface.

use civil_engine::alignment::build::Pi;
use civil_engine::edit_session::{Grip, GripInfo};
use civil_engine::view::{AlignmentView, Layer, PlanLine};
use civil_engine::Point;
use eframe::egui::{Pos2, Rect};

use crate::camera::Camera;

/// Screen points a click may miss a stroke by and still select it.
pub const PICK_TOLERANCE: f32 = 6.0;

/// Screen points a drag may miss a grip by and still grab it; grips are
/// drawn larger than strokes, so this is a little more generous.
pub const GRIP_TOLERANCE: f32 = 8.0;

/// Screen points the Add PI tool may miss a leg by and still place the PI
/// on it; the click has no competing target, so it is more forgiving than
/// an element pick.
pub const LEG_TOLERANCE: f32 = 12.0;

/// What is selected, and which view the selection came from so the other
/// one can follow it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Selection {
    /// Element index; `None` selects nothing.
    pub element: Option<usize>,
    /// A table row was clicked: pan the plan so its stroke is in view.
    pub reveal: bool,
    /// The plan was clicked: scroll the element table to its row.
    pub scroll_row: bool,
}

impl Selection {
    /// A row click selects the row's element and asks the plan to show
    /// its stroke.
    pub fn select_row(&mut self, index: usize) {
        *self = Self { element: Some(index), reveal: true, scroll_row: false };
    }

    /// A plan click selects the stroke's element, or clears the selection
    /// on empty space, and asks the table to show its row.
    pub fn select_canvas(&mut self, index: Option<usize>) {
        *self = Self { element: index, reveal: false, scroll_row: index.is_some() };
    }

    /// Clear the selection when its element is gone: an edit, undo or redo
    /// can leave fewer elements than the selected index.
    pub fn keep_within(&mut self, element_count: usize) {
        if self.element.is_some_and(|index| index >= element_count) {
            *self = Self::default();
        }
    }
}

/// The element whose stroke is nearest `pos`, within `tolerance` screen
/// points. At a joint, where two strokes meet, the earlier element wins.
pub fn hit_test(view: &AlignmentView, cam: &Camera, rect: Rect, pos: Pos2, tolerance: f32) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for layer in &view.layers {
        let Layer::EditedAlignment { elements } = layer else { continue };
        for stroke in elements {
            let Some(distance) = stroke_distance_sq(cam, rect, &stroke.points, pos) else { continue };
            if distance <= tolerance * tolerance && best.is_none_or(|(_, d)| distance < d) {
                best = Some((stroke.element, distance));
            }
        }
    }
    best.map(|(element, _)| element)
}

/// The background alignment whose stroke is nearest `pos`, within
/// `tolerance` screen points. The edited alignment is not considered: its
/// stroke wins at the call site. At a joint, where two alignments meet, the
/// earlier layer wins.
pub fn other_alignment_hit_test<'a>(
    view: &'a AlignmentView,
    cam: &Camera,
    rect: Rect,
    pos: Pos2,
    tolerance: f32,
) -> Option<&'a str> {
    let mut best: Option<(&str, f32)> = None;
    for layer in &view.layers {
        let Layer::OtherAlignment { name, line } = layer else { continue };
        let Some(distance) = polyline_distance_sq(cam, rect, line, pos) else { continue };
        if distance <= tolerance * tolerance && best.is_none_or(|(_, d)| distance < d) {
            best = Some((name.as_str(), distance));
        }
    }
    best.map(|(name, _)| name)
}

/// The squared screen distance from `pos` to the stroke's polyline, or
/// `None` when it has no points.
fn stroke_distance_sq(cam: &Camera, rect: Rect, points: &[Point], pos: Pos2) -> Option<f32> {
    let mut screen = points.iter().map(|&p| cam.world_to_screen(p, rect));
    let mut previous = screen.next()?;
    let mut best = (pos - previous).length_sq();
    for next in screen {
        best = best.min(segment_distance_sq(pos, previous, next));
        previous = next;
    }
    Some(best)
}

/// The squared screen distance from `pos` to a plan line, closing it back
/// to its first point when `closed`, or `None` when it has no points.
fn polyline_distance_sq(cam: &Camera, rect: Rect, line: &PlanLine, pos: Pos2) -> Option<f32> {
    let mut screen = line.points.iter().map(|&p| cam.world_to_screen(p, rect));
    let first = screen.next()?;
    let mut previous = first;
    let mut best = (pos - previous).length_sq();
    for next in screen {
        best = best.min(segment_distance_sq(pos, previous, next));
        previous = next;
    }
    if line.closed && previous != first {
        best = best.min(segment_distance_sq(pos, previous, first));
    }
    Some(best)
}

/// Squared distance from `p` to the segment `a`–`b`.
fn segment_distance_sq(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let ap = p - a;
    let len2 = ab.length_sq();
    if len2 <= f32::EPSILON {
        return ap.length_sq();
    }
    let t = (ap.dot(ab) / len2).clamp(0.0, 1.0);
    (ap - ab * t).length_sq()
}

/// The grip nearest `pos`, within `tolerance` screen points.
pub fn grip_hit_test(grips: &[GripInfo], cam: &Camera, rect: Rect, pos: Pos2, tolerance: f32) -> Option<Grip> {
    let mut best: Option<(Grip, f32)> = None;
    for info in grips {
        let distance = (pos - cam.world_to_screen(info.point, rect)).length_sq();
        if distance <= tolerance * tolerance && best.is_none_or(|(_, d)| distance < d) {
            best = Some((info.grip, distance));
        }
    }
    best.map(|(grip, _)| grip)
}

/// The PI whose grip is nearest `pos`, within `tolerance` screen points.
/// The PI grip, its curve's radius grip and its spiral grips all belong to
/// the PI; the alignment's start and end grips don't.
pub fn pi_grip_hit_test(grips: &[GripInfo], cam: &Camera, rect: Rect, pos: Pos2, tolerance: f32) -> Option<usize> {
    match grip_hit_test(grips, cam, rect, pos, tolerance)? {
        Grip::Pi { index } | Grip::Radius { index } | Grip::SpiralIn { index } | Grip::SpiralOut { index } => {
            Some(index)
        }
        Grip::Start | Grip::End => None,
    }
}

/// The leg of the PI polygon whose screen segment is nearest `pos`, within
/// `tolerance` screen points, and the world point on that leg under the
/// click. Leg `i` runs from PI `i` to PI `i + 1`; the Add PI tool places a
/// new PI there.
pub fn leg_hit_test(pis: &[Pi], cam: &Camera, rect: Rect, pos: Pos2, tolerance: f32) -> Option<(usize, Point)> {
    let mut best: Option<(usize, Point, f32)> = None;
    for (leg, pair) in pis.windows(2).enumerate() {
        let (a, b) = (pair[0].point, pair[1].point);
        let (sa, sb) = (cam.world_to_screen(a, rect), cam.world_to_screen(b, rect));
        let distance = segment_distance_sq(pos, sa, sb);
        if distance <= tolerance * tolerance && best.is_none_or(|(_, _, d)| distance < d) {
            // The camera scales both axes alike, so the screen foot is the
            // world foot; take it in world coordinates so the point handed
            // to the engine lies on the leg to f64 precision.
            let mut t = 0.0;
            let ab = Point::new(b.n - a.n, b.e - a.e);
            let len2 = ab.n * ab.n + ab.e * ab.e;
            if len2 > f64::EPSILON {
                let p = cam.screen_to_world(pos, rect);
                t = (((p.n - a.n) * ab.n + (p.e - a.e) * ab.e) / len2).clamp(0.0, 1.0);
            }
            best = Some((leg, Point::new(a.n + t * ab.n, a.e + t * ab.e), distance));
        }
    }
    best.map(|(leg, at, _)| (leg, at))
}

/// The world bounds of one element's stroke, for the plan to reveal it.
pub fn element_bounds(view: &AlignmentView, index: usize) -> Option<(Point, Point)> {
    let points = element_points(view, index)?;
    let mut min = Point::new(f64::INFINITY, f64::INFINITY);
    let mut max = Point::new(f64::NEG_INFINITY, f64::NEG_INFINITY);
    let mut any = false;
    for p in points {
        if p.n.is_finite() && p.e.is_finite() {
            min.n = min.n.min(p.n);
            min.e = min.e.min(p.e);
            max.n = max.n.max(p.n);
            max.e = max.e.max(p.e);
            any = true;
        }
    }
    any.then_some((min, max))
}

/// The camera centre that brings the element's stroke fully into `rect`,
/// keeping `margin` screen points clear, or `None` when it already is.
/// A stroke larger than the view is centred, which shows as much of it as
/// the zoom allows.
pub fn reveal_center(view: &AlignmentView, index: usize, cam: &Camera, rect: Rect, margin: f32) -> Option<Point> {
    let (min, max) = element_bounds(view, index)?;
    let inner = rect.shrink(margin);
    let corners = [min, Point::new(min.n, max.e), Point::new(max.n, min.e), max];
    let visible = corners.iter().all(|&p| inner.contains(cam.world_to_screen(p, rect)));
    (!visible).then(|| Point::new((min.n + max.n) / 2.0, (min.e + max.e) / 2.0))
}

/// One element's stroke points, found by its index.
fn element_points(view: &AlignmentView, index: usize) -> Option<&[Point]> {
    view.layers.iter().find_map(|layer| match layer {
        Layer::EditedAlignment { elements } => {
            elements.iter().find(|s| s.element == index).map(|s| s.points.as_slice())
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::view::{ElementKind, ElementRow, ElementStroke, PlanLine};
    use eframe::egui::pos2;

    fn point(n: f64, e: f64) -> Point {
        Point::new(n, e)
    }

    fn row(index: usize) -> ElementRow {
        ElementRow {
            index,
            kind: ElementKind::Line,
            sta_start: 0.0,
            sta_end: 100.0,
            length: 100.0,
            radius: None,
            spiral_a: None,
            delta: None,
        }
    }

    /// Three 100 m east–west lines: element 0 at easting 0, element 1
    /// continuing it at easting 0, and element 2 60 m east. A background
    /// alignment "Side" runs along easting 120.
    fn sample_view() -> AlignmentView {
        AlignmentView {
            name: "Main".into(),
            layers: vec![
                Layer::DrawingLines {
                    lines: vec![PlanLine { points: vec![point(0.0, 200.0), point(300.0, 200.0)], closed: false, layer: None }],
                },
                Layer::OtherAlignment {
                    name: "Side".into(),
                    line: PlanLine { points: vec![point(0.0, 120.0), point(100.0, 120.0)], closed: false, layer: None },
                },
                Layer::EditedAlignment {
                    elements: vec![
                        ElementStroke { element: 0, points: vec![point(0.0, 0.0), point(100.0, 0.0)] },
                        ElementStroke { element: 1, points: vec![point(100.0, 0.0), point(200.0, 0.0)] },
                        ElementStroke { element: 2, points: vec![point(0.0, 60.0), point(100.0, 60.0)] },
                    ],
                },
            ],
            elements: vec![row(0), row(1), row(2)],
            labels: Vec::new(),
            can_edit: true,
            message: None,
            warnings: Vec::new(),
        }
    }

    /// 800 x 600 points at 2 points per metre, centred on (50 N, 30 E):
    /// element 0 lies on screen x = 340, element 2 on x = 460.
    fn camera() -> Camera {
        Camera { center: point(50.0, 30.0), scale: 2.0 }
    }

    fn rect() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), eframe::egui::vec2(800.0, 600.0))
    }

    #[test]
    fn hit_test_picks_the_nearest_stroke() {
        let view = sample_view();
        let hit = |x: f32, y: f32| hit_test(&view, &camera(), rect(), pos2(x, y), PICK_TOLERANCE);
        assert_eq!(hit(340.0, 300.0), Some(0));
        assert_eq!(hit(340.0, 100.0), Some(1));
        assert_eq!(hit(465.0, 300.0), Some(2)); // 5 points off element 2
        assert_eq!(hit(400.0, 100.0), None); // 60 points from either stroke
    }

    #[test]
    fn hit_test_respects_the_tolerance_and_stroke_ends() {
        let view = sample_view();
        let hit = |x: f32, y: f32| hit_test(&view, &camera(), rect(), pos2(x, y), PICK_TOLERANCE);
        assert_eq!(hit(345.0, 300.0), Some(0)); // 5 points away
        assert_eq!(hit(350.0, 300.0), None); // 10 points away
        assert_eq!(hit(340.0, 400.0), Some(0)); // element 0's south end
        assert_eq!(hit(340.0, 0.0), Some(1)); // element 1's north end
    }

    #[test]
    fn hit_test_ignores_the_background_layers() {
        let view = sample_view();
        // The drawing line at easting 200 is at screen x = 740, mid-height:
        // close to it, but nothing in the edited alignment is near.
        assert_eq!(hit_test(&view, &camera(), rect(), pos2(740.0, 300.0), PICK_TOLERANCE), None);
        // The background alignment at easting 120 (screen x = 580) is not
        // an element stroke either.
        assert_eq!(hit_test(&view, &camera(), rect(), pos2(580.0, 300.0), PICK_TOLERANCE), None);
    }

    #[test]
    fn a_background_alignment_is_picked_by_its_stroke() {
        let view = sample_view();
        let hit = |x: f32, y: f32| {
            other_alignment_hit_test(&view, &camera(), rect(), pos2(x, y), PICK_TOLERANCE)
        };
        // "Side" runs along easting 120, at screen x = 580.
        assert_eq!(hit(580.0, 300.0), Some("Side"));
        assert_eq!(hit(585.0, 300.0), Some("Side")); // 5 points off
        assert_eq!(hit(550.0, 300.0), None); // 30 points off
        // The edited alignment's strokes are not background picks; the
        // click goes to the element hit test instead.
        assert_eq!(hit(340.0, 300.0), None);
        assert_eq!(hit(400.0, 300.0), None);
    }

    #[test]
    fn grip_hit_test_picks_the_nearest_grip_within_tolerance() {
        // The PI at (50 N, 30 E) is the screen centre; the radius grip at
        // (50 N, 45 E) sits 30 points east of it.
        let grips = [
            GripInfo { grip: Grip::Pi { index: 1 }, point: point(50.0, 30.0) },
            GripInfo { grip: Grip::Radius { index: 1 }, point: point(50.0, 45.0) },
        ];
        let hit = |x: f32, y: f32| grip_hit_test(&grips, &camera(), rect(), pos2(x, y), GRIP_TOLERANCE);
        assert_eq!(hit(404.0, 300.0), Some(Grip::Pi { index: 1 }));
        assert_eq!(hit(426.0, 300.0), Some(Grip::Radius { index: 1 }));
        assert_eq!(hit(415.0, 300.0), None); // 15 points from both
        assert_eq!(grip_hit_test(&[], &camera(), rect(), pos2(400.0, 300.0), GRIP_TOLERANCE), None);
    }

    #[test]
    fn a_pi_is_selected_by_any_of_its_grips_but_not_the_ends() {
        let grips = [
            GripInfo { grip: Grip::Start, point: point(0.0, 0.0) },
            GripInfo { grip: Grip::Pi { index: 1 }, point: point(0.0, 50.0) },
            GripInfo { grip: Grip::Radius { index: 1 }, point: point(0.0, 55.0) },
            GripInfo { grip: Grip::SpiralIn { index: 2 }, point: point(20.0, 50.0) },
            GripInfo { grip: Grip::SpiralOut { index: 2 }, point: point(30.0, 50.0) },
            GripInfo { grip: Grip::End, point: point(100.0, 100.0) },
        ];
        let hit = |x: f32, y: f32| pi_grip_hit_test(&grips, &camera(), rect(), pos2(x, y), GRIP_TOLERANCE);
        assert_eq!(hit(340.0, 400.0), None, "the start is not a PI");
        assert_eq!(hit(440.0, 400.0), Some(1), "the PI's own square");
        assert_eq!(hit(450.0, 400.0), Some(1), "the curve's radius diamond");
        assert_eq!(hit(440.0, 360.0), Some(2), "an entry-spiral triangle");
        assert_eq!(hit(540.0, 200.0), None, "the end is not a PI");
        assert_eq!(hit(400.0, 500.0), None, "empty space");
    }

    /// Two 50 m legs north, then a 50 m leg east and another north: the
    /// screen lines y = 400, x = 440, y = 300 and x = 540.
    fn leg_pis() -> Vec<Pi> {
        [(0.0, 0.0), (0.0, 50.0), (50.0, 50.0), (50.0, 100.0), (100.0, 100.0)]
            .into_iter()
            .map(|(n, e)| Pi::new(point(n, e), None))
            .collect()
    }

    #[test]
    fn a_leg_is_picked_at_the_click_and_the_point_lands_on_it() {
        let pis = leg_pis();
        let hit = |x: f32, y: f32| leg_hit_test(&pis, &camera(), rect(), pos2(x, y), PICK_TOLERANCE);
        assert_eq!(hit(390.0, 400.0), Some((0, point(0.0, 25.0))));
        assert_eq!(hit(440.0, 350.0), Some((1, point(25.0, 50.0))));
        assert_eq!(hit(490.0, 300.0), Some((2, point(50.0, 75.0))));
        assert_eq!(hit(540.0, 250.0), Some((3, point(75.0, 100.0))));
        // A click 5 points off leg 0 still lands on the leg itself.
        assert_eq!(hit(390.0, 395.0), Some((0, point(0.0, 25.0))));
        // Off the legs: between two legs, 25 points from each.
        assert_eq!(hit(415.0, 350.0), None);
        assert_eq!(hit(400.0, 500.0), None);
        // Past an end the point is clamped to the leg, not extended.
        assert_eq!(hit(335.0, 400.0), Some((0, point(0.0, 0.0))));
        assert_eq!(leg_hit_test(&pis[..1], &camera(), rect(), pos2(390.0, 400.0), PICK_TOLERANCE), None);
    }

    #[test]
    fn bounds_cover_the_stroke_and_reveal_pans_only_when_needed() {
        let view = sample_view();
        assert_eq!(element_bounds(&view, 0), Some((point(0.0, 0.0), point(100.0, 0.0))));
        assert_eq!(element_bounds(&view, 1), Some((point(100.0, 0.0), point(200.0, 0.0))));
        assert_eq!(element_bounds(&view, 9), None);

        // Fitted on the south end, element 0 is visible and stays put.
        let south = Camera { center: point(0.0, 0.0), scale: 2.0 };
        assert_eq!(reveal_center(&view, 0, &south, rect(), 24.0), None);
        // Element 1 runs off the top (north 200 is screen y = -100).
        assert_eq!(reveal_center(&view, 1, &south, rect(), 24.0), Some(point(150.0, 0.0)));
        // Panning 200 m east puts element 0 off the left edge.
        let east = Camera { center: point(50.0, 200.0), scale: 2.0 };
        assert_eq!(reveal_center(&view, 0, &east, rect(), 24.0), Some(point(50.0, 0.0)));
        assert_eq!(reveal_center(&view, 9, &east, rect(), 24.0), None);
    }

    #[test]
    fn row_and_canvas_clicks_link_the_same_index() {
        let mut selection = Selection::default();
        selection.select_row(2);
        assert_eq!(selection, Selection { element: Some(2), reveal: true, scroll_row: false });
        selection.select_canvas(Some(1));
        assert_eq!(selection, Selection { element: Some(1), reveal: false, scroll_row: true });
        selection.select_canvas(None);
        assert_eq!(selection, Selection { element: None, reveal: false, scroll_row: false });

        // The table row and the stroke it selects carry the same index.
        let view = sample_view();
        let hit = hit_test(&view, &camera(), rect(), pos2(340.0, 100.0), PICK_TOLERANCE).unwrap();
        assert_eq!(view.elements[hit].index, hit);
        assert_eq!(element_bounds(&view, hit), Some((point(100.0, 0.0), point(200.0, 0.0))));
    }

    #[test]
    fn a_selection_past_the_element_count_is_cleared() {
        let mut selection = Selection::default();
        selection.select_row(2);
        selection.keep_within(3);
        assert_eq!(selection.element, Some(2), "element 2 is still there");
        selection.keep_within(2);
        assert_eq!(selection, Selection::default(), "the chain no longer has element 2");

        // Empty space clears it too, and a surviving index keeps its flags.
        selection.select_canvas(Some(0));
        selection.keep_within(1);
        assert_eq!(selection, Selection { element: Some(0), reveal: false, scroll_row: true });
        selection.keep_within(0);
        assert_eq!(selection, Selection::default());
    }
}
