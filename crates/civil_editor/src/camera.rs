// SPDX-License-Identifier: GPL-3.0-only
//! The plan canvas camera: which world point sits at the centre of the
//! viewport, and how many screen points one metre takes.
//!
//! World coordinates are the engine's (northing, easting), northing
//! positive north. The screen is egui's: x right, y down. North is up, so a
//! larger northing is a smaller screen y. All of this is plain arithmetic on
//! egui's `Rect`/`Pos2`, with no window needed, so it is tested directly.

use civil_engine::Point;
use eframe::egui::{Pos2, Rect};

/// Screen points (pixels at the default scale) per world metre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    /// The world point at the viewport's centre.
    pub center: Point,
    /// Screen points per metre; always finite and positive.
    pub scale: f64,
}

impl Camera {
    /// A camera showing `bounds` (world min/max) with `margin` screen points
    /// around it, each margin capped to a fifth of the rect's
    /// matching dimension. A short pane (the plan above the profile in the
    /// Both layout) would leave a negative height with a fixed margin,
    /// crushing the scale to a sliver. A degenerate bounds (a single point,
    /// or a line) still gets a usable scale: the fitting axis decides, and an
    /// empty bounds falls back to 1 point per metre.
    pub fn fit_capped(bounds: Option<(Point, Point)>, rect: Rect, margin: f32) -> Self {
        let margin = eframe::egui::Vec2::new(
            margin.min(rect.width() * 0.2),
            margin.min(rect.height() * 0.2),
        );
        Self::fit_margins(bounds, rect, margin)
    }

    /// A camera showing `bounds` with a margin per axis.
    pub fn fit_margins(bounds: Option<(Point, Point)>, rect: Rect, margin: eframe::egui::Vec2) -> Self {
        let Some((min, max)) = bounds else {
            return Self { center: Point::new(0.0, 0.0), scale: 1.0 };
        };
        let center = Point::new((min.n + max.n) / 2.0, (min.e + max.e) / 2.0);
        let avail_w = (rect.width() - 2.0 * margin.x).max(1.0) as f64;
        let avail_h = (rect.height() - 2.0 * margin.y).max(1.0) as f64;
        let width_m = (max.e - min.e).abs();
        let height_m = (max.n - min.n).abs();
        let sx = if width_m > 0.0 { avail_w / width_m } else { f64::INFINITY };
        let sy = if height_m > 0.0 { avail_h / height_m } else { f64::INFINITY };
        let mut scale = sx.min(sy);
        if !scale.is_finite() || scale <= 0.0 {
            scale = 1.0;
        }
        Self { center, scale }
    }

    /// The screen position of a world point.
    pub fn world_to_screen(&self, p: Point, rect: Rect) -> Pos2 {
        let c = rect.center();
        Pos2::new(
            c.x + ((p.e - self.center.e) * self.scale) as f32,
            c.y - ((p.n - self.center.n) * self.scale) as f32,
        )
    }

    /// The world point under a screen position.
    pub fn screen_to_world(&self, p: Pos2, rect: Rect) -> Point {
        let c = rect.center();
        Point::new(
            self.center.n + (c.y - p.y) as f64 / self.scale,
            self.center.e + (p.x - c.x) as f64 / self.scale,
        )
    }

    /// Drag the plan by a screen delta (the pointer's movement). The plan
    /// follows the pointer: moving the pointer right by `dx` moves the
    /// centre left by `dx` screen points.
    pub fn pan(&mut self, delta: eframe::egui::Vec2) {
        self.center.e -= delta.x as f64 / self.scale;
        self.center.n += delta.y as f64 / self.scale;
    }

    /// Multiply the zoom by `factor`, keeping the world point under
    /// `pointer` where it is on screen (CAD wheel zoom at the cursor).
    pub fn zoom_at(&mut self, pointer: Pos2, factor: f64, rect: Rect) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let before = self.screen_to_world(pointer, rect);
        let scale = (self.scale * factor).clamp(1e-9, 1e9);
        let c = rect.center();
        self.center.e = before.e - (pointer.x - c.x) as f64 / scale;
        self.center.n = before.n + (pointer.y - c.y) as f64 / scale;
        self.scale = scale;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect() -> Rect {
        Rect::from_min_size(Pos2::new(0.0, 0.0), eframe::egui::vec2(800.0, 600.0))
    }

    #[test]
    fn fit_centres_and_scales_with_margin() {
        let bounds = Some((Point::new(0.0, 0.0), Point::new(50.0, 100.0)));
        let cam = Camera::fit_margins(bounds, rect(), eframe::egui::Vec2::splat(40.0));
        // 720 screen points across 100 m is tighter than 520 across 50 m.
        assert!((cam.scale - 7.2).abs() < 1e-9);
        assert_eq!(cam.center, Point::new(25.0, 50.0));
        let lo = cam.world_to_screen(Point::new(0.0, 0.0), rect());
        let hi = cam.world_to_screen(Point::new(50.0, 100.0), rect());
        assert!((lo.x - 40.0).abs() < 1e-3);
        assert!((hi.x - 760.0).abs() < 1e-3);
        // The width fits with the 40-point margin; the height is centred
        // with more room (50 m at 7.2 points/m is 360 points).
        assert!((lo.y - 480.0).abs() < 1e-3); // south end, below centre
        assert!((hi.y - 120.0).abs() < 1e-3); // north end, above centre
    }

    #[test]
    fn empty_and_degenerate_bounds_stay_usable() {
        let empty = Camera::fit_margins(None, rect(), eframe::egui::Vec2::splat(40.0));
        assert_eq!(empty.scale, 1.0);
        let point = Camera::fit_margins(Some((Point::new(7.0, 9.0), Point::new(7.0, 9.0))), rect(), eframe::egui::Vec2::splat(40.0));
        assert_eq!(point.center, Point::new(7.0, 9.0));
        assert!(point.scale.is_finite() && point.scale > 0.0);
        let vertical = Camera::fit_margins(Some((Point::new(0.0, 5.0), Point::new(50.0, 5.0))), rect(), eframe::egui::Vec2::splat(40.0));
        assert!((vertical.scale - 10.4).abs() < 1e-9); // 520 / 50 m
    }

    #[test]
    fn a_short_pane_keeps_a_capped_margin_and_usable_scale() {
        // The Both layout's profile half: 800 x 70 points, an 880 m
        // alignment 13 m of drawn elevation tall. A fixed 46-point margin
        // leaves 1 point of height and shrinks the 880 m span to ~26 px.
        let short = Rect::from_min_size(Pos2::new(0.0, 0.0), eframe::egui::vec2(800.0, 70.0));
        let bounds = Some((Point::new(0.0, 0.0), Point::new(13.0, 880.0)));
        let cam = Camera::fit_capped(bounds, short, 46.0);
        assert!((cam.scale - 708.0 / 880.0).abs() < 1e-9, "{}", cam.scale);
        let width = (cam.world_to_screen(Point::new(0.0, 880.0), short).x
            - cam.world_to_screen(Point::new(0.0, 0.0), short).x)
            .abs();
        assert!((width - 708.0).abs() < 1e-3, "{width}");
        // A tall pane keeps the full margin.
        let tall = Rect::from_min_size(Pos2::new(0.0, 0.0), eframe::egui::vec2(800.0, 400.0));
        let cam = Camera::fit_capped(bounds, tall, 46.0);
        assert!((cam.scale - 708.0 / 880.0).abs() < 1e-9, "{}", cam.scale);
    }

    #[test]
    fn screen_and_world_round_trip() {
        let cam = Camera { center: Point::new(1000.0, 2000.0), scale: 3.5 };
        for p in [Pos2::new(0.0, 0.0), Pos2::new(123.0, 456.0), Pos2::new(800.0, 600.0)] {
            let w = cam.screen_to_world(p, rect());
            let back = cam.world_to_screen(w, rect());
            assert!((back.x - p.x).abs() < 1e-3);
            assert!((back.y - p.y).abs() < 1e-3);
        }
    }

    #[test]
    fn zoom_keeps_the_world_point_under_the_pointer() {
        let mut cam = Camera { center: Point::new(10.0, 20.0), scale: 2.0 };
        let pointer = Pos2::new(600.0, 120.0);
        let before = cam.screen_to_world(pointer, rect());
        cam.zoom_at(pointer, 1.5, rect());
        let after = cam.screen_to_world(pointer, rect());
        assert!((after.n - before.n).abs() < 1e-9);
        assert!((after.e - before.e).abs() < 1e-9);
        assert!((cam.scale - 3.0).abs() < 1e-9);
    }

    #[test]
    fn zoom_factor_is_clamped_and_ignores_bad_input() {
        let mut cam = Camera { center: Point::new(0.0, 0.0), scale: 2.0 };
        cam.zoom_at(rect().center(), 0.0, rect());
        assert_eq!(cam.scale, 2.0);
        cam.zoom_at(rect().center(), f64::NAN, rect());
        assert_eq!(cam.scale, 2.0);
        cam.zoom_at(rect().center(), 1e30, rect());
        assert_eq!(cam.scale, 1e9);
    }

    #[test]
    fn pan_follows_the_pointer() {
        let mut cam = Camera { center: Point::new(0.0, 0.0), scale: 2.0 };
        let point = Point::new(10.0, 20.0);
        let before = cam.world_to_screen(point, rect());
        cam.pan(eframe::egui::vec2(30.0, -12.0));
        let after = cam.world_to_screen(point, rect());
        assert!((after.x - (before.x + 30.0)).abs() < 1e-4);
        assert!((after.y - (before.y - 12.0)).abs() < 1e-4);
        assert!((cam.center.e - -15.0).abs() < 1e-9);
        assert!((cam.center.n - -6.0).abs() < 1e-9);
    }
}
