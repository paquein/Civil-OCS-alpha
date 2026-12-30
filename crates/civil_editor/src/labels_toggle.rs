// SPDX-License-Identifier: GPL-3.0-only
//! The **Labels** checkbox each canvas draws in its lower-left corner.
//!
//! The plan and the profile each carry one, in Plan, Profile and Both
//! modes. It is a real widget lying over the canvas, so a click or a drag
//! that starts on it belongs to the box: it must not pick, pan, or feed the
//! plan's Add PI or the profile's Add PVI. The canvases also test [`rect`]
//! themselves before acting, because a tool can be armed before the box's
//! widget rect is known to egui (the first frame after a mode switch).

use eframe::egui::{
    self, pos2, vec2, Align2, FontId, Painter, Rect, Response, Sense, Stroke, StrokeKind,
};

use crate::theme;

/// The box's width and height in screen points, its text included.
const WIDTH: f32 = 78.0;
const HEIGHT: f32 = 22.0;
/// The checkbox square inside the box, and the box's inner padding.
const BOX: f32 = 14.0;
const PAD: f32 = 6.0;
/// The box's distance from the canvas's left edge and from its bottom. The
/// bottom gap keeps it clear of the profile's station axis, whose labels
/// sit in the canvas's bottom ~18 points.
const LEFT: f32 = 12.0;
const BOTTOM: f32 = 28.0;

/// Where the Labels box sits on `canvas`: in its lower-left corner, clear
/// of the profile's station axis. The widget and the canvases' pick and pan
/// guards share this one rect.
pub fn rect(canvas: Rect) -> Rect {
    Rect::from_min_size(
        pos2(canvas.left() + LEFT, canvas.bottom() - BOTTOM - HEIGHT),
        vec2(WIDTH, HEIGHT),
    )
}

/// Draw the box and toggle `on` when it is clicked; `hint` is its hover
/// text. `key` gives the plan's and the profile's widgets different ids,
/// since Both mode draws both on one `Ui`.
pub fn show(
    ui: &egui::Ui,
    key: &str,
    painter: &Painter,
    canvas: Rect,
    on: &mut bool,
    hint: &str,
) -> Response {
    let at = rect(canvas);
    let response = ui.interact(at, ui.id().with(("labels-toggle", key)), Sense::click());
    if response.clicked() {
        *on = !*on;
    }
    let hovered = response.hovered();
    let response = response.on_hover_text(hint);

    let fill = if hovered { theme::CONTROL } else { theme::PANEL };
    painter.rect_filled(at, 4.0, fill);
    let border = if hovered { theme::PRIMARY } else { theme::DIVIDER };
    painter.rect_stroke(at, 4.0, Stroke::new(1.0, border), StrokeKind::Inside);

    let square =
        Rect::from_min_size(pos2(at.left() + PAD, at.center().y - BOX * 0.5), vec2(BOX, BOX));
    painter.rect_filled(square, 3.0, if *on { theme::PRIMARY } else { theme::CANVAS });
    let edge = if *on { theme::PRIMARY } else { theme::TEXT_DIM };
    painter.rect_stroke(square, 3.0, Stroke::new(1.0, edge), StrokeKind::Inside);
    if *on {
        let c = square.center();
        let tick = Stroke::new(1.6, theme::CANVAS);
        painter.line_segment([pos2(c.x - 4.0, c.y), pos2(c.x - 1.0, c.y + 3.0)], tick);
        painter.line_segment([pos2(c.x - 1.0, c.y + 3.0), pos2(c.x + 4.5, c.y - 3.5)], tick);
    }
    painter.text(
        pos2(square.right() + PAD, at.center().y),
        Align2::LEFT_CENTER,
        "Labels",
        FontId::proportional(theme::font::SMALL),
        theme::TEXT,
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Event, Modifiers, PointerButton, RawInput};

    fn canvas() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))
    }

    fn frame(ctx: &egui::Context, events: Vec<Event>, time: f64, on: &mut bool) {
        let input = RawInput {
            screen_rect: Some(canvas()),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let painter = ui.painter().with_clip_rect(canvas());
            show(ui, "test", &painter, canvas(), on, "hint");
        });
        output.textures_delta.clear();
    }

    #[test]
    fn the_box_sits_in_the_lower_left_corner_and_clears_the_station_axis() {
        let at = rect(canvas());
        assert!(at.left() >= canvas().left() + 10.0, "the left margin");
        assert!(at.left() < canvas().center().x, "the box is on the left");
        assert!(at.bottom() <= canvas().bottom() - 26.0, "the station axis is clear: {at:?}");
        assert!(at.top() > canvas().center().y, "the box is low: {at:?}");
        assert!(at.right() < canvas().center().x, "the box stays in the corner: {at:?}");
    }

    #[test]
    fn a_click_on_the_box_toggles_it_once() {
        let ctx = egui::Context::default();
        let mut on = true;
        let at = rect(canvas()).center();
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let mut time = 0.0;
        // Settle, so egui has the box's widget rect before the press.
        frame(&ctx, Vec::new(), time, &mut on);
        time += 1.0 / 60.0;
        frame(&ctx, vec![Event::PointerMoved(at)], time, &mut on);
        time += 1.0 / 60.0;
        frame(&ctx, vec![button(true)], time, &mut on);
        time += 1.0 / 60.0;
        frame(&ctx, vec![button(false)], time, &mut on);
        assert!(!on, "the click turned the Labels box off");

        // A second click turns it back on.
        time += 1.0 / 60.0;
        frame(&ctx, vec![Event::PointerMoved(at)], time, &mut on);
        time += 1.0 / 60.0;
        frame(&ctx, vec![button(true)], time, &mut on);
        time += 1.0 / 60.0;
        frame(&ctx, vec![button(false)], time, &mut on);
        assert!(on, "the second click turned it back on");
    }

    #[test]
    fn a_drag_across_the_box_does_not_toggle_it() {
        let ctx = egui::Context::default();
        let mut on = true;
        let at = rect(canvas()).center();
        let moved = at + vec2(80.0, 0.0);
        let button = |pressed, pos| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let mut time = 0.0;
        frame(&ctx, Vec::new(), time, &mut on);
        time += 1.0 / 60.0;
        frame(&ctx, vec![Event::PointerMoved(at)], time, &mut on);
        time += 1.0 / 60.0;
        frame(&ctx, vec![button(true, at)], time, &mut on);
        time += 1.0 / 60.0;
        frame(&ctx, vec![Event::PointerMoved(moved)], time, &mut on);
        time += 1.0 / 60.0;
        frame(&ctx, vec![button(false, moved)], time, &mut on);
        assert!(on, "a drag off the box left the label on");
    }
}
