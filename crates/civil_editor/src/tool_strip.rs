// SPDX-License-Identifier: GPL-3.0-only
//! The tool strip: one line along the top of a canvas while a tool is
//! armed (Add PI, Add PVI, an Add curve ask), saying what the tool waits
//! for. It sits on the canvas, where the eyes are, not in the side column.
//!
//! A click the tool can't use (a miss) turns the strip amber and shows the
//! reason for [`MISS_SECONDS`]; then the hint is back. There is no box and
//! no Dismiss: the tool is still armed, and the next click answers it.
//!
//! The plan and the profile each own a [`ToolStrip`]. What it shows is
//! decided by [`ToolStrip::shown`], which takes the time, so the two-second
//! rule is tested without a window.

use eframe::egui::{self, pos2, vec2, Align2, FontId, Painter, Rect, Sense};

use crate::control::{self, Kind};
use crate::theme;

/// How long a miss stays on the strip, in seconds.
pub const MISS_SECONDS: f64 = 2.0;
/// The strip's height in screen points.
pub const HEIGHT: f32 = 26.0;

/// How the strip reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// What the armed tool waits for.
    Hint,
    /// Why the last click did nothing (amber).
    Miss,
}

/// A canvas's strip state: the miss being shown, if any.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolStrip {
    /// The miss text, and when it was first drawn (`None` until then: the
    /// click that misses is handled outside the frame that draws it).
    miss: Option<(String, Option<f64>)>,
}

impl ToolStrip {
    /// A click the armed tool could not use: show `reason` in amber for
    /// [`MISS_SECONDS`] from the next frame.
    pub fn miss(&mut self, reason: impl Into<String>) {
        self.miss = Some((reason.into(), None));
    }

    /// Forget the miss (the tool was used, cancelled or switched).
    pub fn clear(&mut self) {
        self.miss = None;
    }

    /// The miss waiting or showing, for the tests.
    #[cfg(test)]
    pub fn missed(&self) -> Option<&str> {
        self.miss.as_ref().map(|(text, _)| text.as_str())
    }

    /// What the strip shows at time `now` (seconds) for an armed tool's
    /// `hint`: nothing with no tool armed (a miss is then forgotten), the
    /// miss for its two seconds, the hint otherwise.
    pub fn shown(&mut self, hint: Option<&str>, now: f64) -> Option<(String, Tone)> {
        let Some(hint) = hint else {
            self.miss = None;
            return None;
        };
        if let Some((text, since)) = &mut self.miss {
            let since = *since.get_or_insert(now);
            if now - since < MISS_SECONDS {
                return Some((text.clone(), Tone::Miss));
            }
            self.miss = None;
        }
        Some((hint.to_owned(), Tone::Hint))
    }

    /// Seconds until a showing miss gives way to the hint.
    fn remaining(&self, now: f64) -> Option<f64> {
        let (_, since) = self.miss.as_ref()?;
        Some((MISS_SECONDS - (now - since.unwrap_or(now))).max(0.0))
    }

    /// Where the strip sits on `canvas`: its top edge, full width.
    pub fn rect(canvas: Rect) -> Rect {
        Rect::from_min_size(canvas.min, vec2(canvas.width(), HEIGHT.min(canvas.height())))
    }

    /// Draw the strip over `canvas` for an armed tool's `hint` (nothing with
    /// `None`). `key` tells the plan's strip from the profile's, since Both
    /// draws both on one `Ui`. The strip takes no click: a click on it is a
    /// click on the canvas under it.
    pub fn show(&mut self, ui: &egui::Ui, key: &str, painter: &Painter, canvas: Rect, hint: Option<&str>) {
        let now = ui.input(|input| input.time);
        let Some((text, tone)) = self.shown(hint, now) else { return };
        let at = Self::rect(canvas);
        let (fill, color) = match tone {
            Tone::Hint => (theme::PANEL, theme::TEXT),
            Tone::Miss => (theme::MISS_FILL, theme::MISS),
        };
        painter.rect_filled(at, 0.0, fill);
        painter.line_segment([at.left_bottom(), at.right_bottom()], egui::Stroke::new(1.0, if tone == Tone::Miss { theme::MISS } else { theme::DIVIDER }));
        painter.with_clip_rect(at).text(
            pos2(at.left() + 12.0, at.center().y),
            Align2::LEFT_CENTER,
            &text,
            FontId::proportional(theme::font::SMALL),
            color,
        );
        // Named for a client, with what it says and how.
        let response = ui.interact(at, ui.id().with(("tool-strip", key)), Sense::hover());
        let name = if key == "profile" { "Profile tool hint" } else { "Plan tool hint" };
        control::seen_value(response, name, Kind::Field, || match tone {
            Tone::Hint => text.clone(),
            Tone::Miss => format!("(miss) {text}"),
        });
        // Wake up when the miss is over, so the hint comes back without a
        // pointer move.
        if let Some(left) = self.remaining(now) {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(left + 0.02));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HINT: &str = "Add PI: click a leg to insert one, or past an end to extend. Esc cancels.";

    #[test]
    fn the_strip_shows_only_while_a_tool_is_armed() {
        let mut strip = ToolStrip::default();
        assert_eq!(strip.shown(None, 0.0), None);
        assert_eq!(strip.shown(Some(HINT), 0.0), Some((HINT.to_owned(), Tone::Hint)));
    }

    #[test]
    fn a_miss_is_amber_for_two_seconds_then_the_hint_is_back() {
        let mut strip = ToolStrip::default();
        strip.miss("Click on a leg of the alignment to place the PI");
        // The two seconds run from the first frame that draws it, not from
        // the click.
        let miss = Some(("Click on a leg of the alignment to place the PI".to_owned(), Tone::Miss));
        assert_eq!(strip.shown(Some(HINT), 10.0), miss);
        assert_eq!(strip.shown(Some(HINT), 11.9), miss);
        assert_eq!(strip.remaining(11.5), Some(0.5));
        assert_eq!(strip.shown(Some(HINT), 12.0), Some((HINT.to_owned(), Tone::Hint)));
        assert_eq!(strip.missed(), None, "the miss is forgotten once shown");
        assert_eq!(strip.shown(Some(HINT), 12.5), Some((HINT.to_owned(), Tone::Hint)));
    }

    #[test]
    fn a_second_miss_starts_its_own_two_seconds() {
        let mut strip = ToolStrip::default();
        strip.miss("first");
        assert_eq!(strip.shown(Some(HINT), 0.0).unwrap().1, Tone::Miss);
        strip.miss("second");
        assert_eq!(strip.shown(Some(HINT), 1.5), Some(("second".to_owned(), Tone::Miss)));
        assert_eq!(strip.shown(Some(HINT), 3.4).unwrap().1, Tone::Miss, "1.9 s after the second miss");
        assert_eq!(strip.shown(Some(HINT), 3.6).unwrap().1, Tone::Hint);
    }

    #[test]
    fn disarming_the_tool_forgets_the_miss() {
        let mut strip = ToolStrip::default();
        strip.miss("off the line");
        assert_eq!(strip.shown(None, 0.0), None, "no tool, no strip");
        assert_eq!(strip.shown(Some(HINT), 0.1), Some((HINT.to_owned(), Tone::Hint)), "arming again starts clean");
        strip.miss("off the line");
        strip.clear();
        assert_eq!(strip.shown(Some(HINT), 0.2).unwrap().1, Tone::Hint);
    }

    #[test]
    fn the_strip_lies_along_the_top_of_the_canvas() {
        let canvas = Rect::from_min_size(pos2(40.0, 60.0), vec2(800.0, 400.0));
        let at = ToolStrip::rect(canvas);
        assert_eq!(at.min, canvas.min);
        assert_eq!(at.width(), 800.0);
        assert_eq!(at.height(), HEIGHT);
        // A sliver of a canvas never gets a strip taller than itself.
        let thin = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 10.0));
        assert_eq!(ToolStrip::rect(thin).height(), 10.0);
    }
}
