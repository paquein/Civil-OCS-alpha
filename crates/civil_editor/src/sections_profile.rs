// SPDX-License-Identifier: GPL-3.0-only
//! The Section Viewer's **Profile** strip: the alignment's profiles over
//! the whole alignment, in a short strip above the section, with a marker
//! where the cut line is.
//!
//! The strip shares the station bar's horizontal mapping ([`Track`]), so
//! its marker stands over the bar's triangle and a click or drag on either
//! goes through the same path (`SectionsApp::scrub`). The profiles are read
//! once, when the window opens, like everything else it shows.
//!
//! Whether the strip is shown and how tall it is are the window's only
//! settings ([`Settings`]), kept per user in
//! `<config>/Civil-OCS/section-viewer.json`. A driven or screenshotted
//! window neither reads nor writes them.

use std::path::{Path, PathBuf};

use civil_engine::profile::{Profile, Source};
use civil_engine::project::Project;
use eframe::egui::{self, Align2, Color32, FontId, Painter, Pos2, Rect, Stroke};

use crate::theme;

/// The room each side of the track, for the end stations (station bar) and
/// the elevations and names (strip).
pub const TRACK_INSET: f32 = 80.0;
/// The strip's height when first turned on, and the least it shrinks to.
pub const DEFAULT_HEIGHT: f32 = 110.0;
pub const MIN_HEIGHT: f32 = 56.0;
/// The gap between the strip and the section under it.
pub const GAP: f32 = 6.0;

/// The horizontal mapping the station bar and the profile strip share:
/// internal stations `x0..x0 + span` across `left..left + width`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Track {
    pub left: f32,
    pub width: f32,
    pub x0: f64,
    pub span: f64,
}

impl Track {
    /// The track of a bar drawn in `rect`, for internal stations `x0..x1`.
    pub fn new(rect: Rect, x0: f64, x1: f64) -> Self {
        let width = (rect.width() - 2.0 * TRACK_INSET).max(1.0);
        Self { left: rect.left() + TRACK_INSET, width, x0, span: (x1 - x0).max(1e-9) }
    }

    pub fn right(&self) -> f32 {
        self.left + self.width
    }

    /// The screen x of internal station `internal`.
    pub fn x_of(&self, internal: f64) -> f32 {
        self.left + ((internal - self.x0) / self.span) as f32 * self.width
    }

    /// The internal station under screen x, held to the track's ends.
    pub fn internal_at(&self, x: f32) -> f64 {
        self.x0 + f64::from((x - self.left) / self.width).clamp(0.0, 1.0) * self.span
    }
}

/// What the window remembers between sessions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    pub show_profile: bool,
    pub profile_height: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self { show_profile: false, profile_height: DEFAULT_HEIGHT }
    }
}

impl Settings {
    /// Where a hand-opened window keeps them.
    pub fn user_path() -> PathBuf {
        civil_engine::paths::config_base().join("Civil-OCS").join("section-viewer.json")
    }

    /// The settings in `path`; the defaults for whatever is missing or
    /// unreadable.
    pub fn load(path: &Path) -> Self {
        let mut out = Self::default();
        let Some(v) = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) else { return out };
        if let Some(on) = v.get("showProfile").and_then(serde_json::Value::as_bool) {
            out.show_profile = on;
        }
        if let Some(h) = v.get("profileHeight").and_then(serde_json::Value::as_f64).filter(|h| h.is_finite()) {
            out.profile_height = (h as f32).clamp(MIN_HEIGHT, 2000.0);
        }
        out
    }

    /// Write them to `path`. A failure only means the next window opens
    /// with the old ones, so it is not reported.
    pub fn save(&self, path: &Path) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let v = serde_json::json!({ "showProfile": self.show_profile, "profileHeight": self.profile_height.round() });
        let _ = std::fs::write(path, format!("{v:#}\n"));
    }
}

/// One profile of the alignment, ready to draw.
pub struct StripLine {
    pub name: String,
    /// Sampled from a surface (existing ground), not laid out.
    pub ground: bool,
    profile: Profile,
    /// (internal station, elevation), one run between gaps.
    runs: Vec<Vec<(f64, f64)>>,
}

impl StripLine {
    pub fn colour(&self) -> Color32 {
        if self.ground {
            theme::PROFILE_GROUND
        } else {
            theme::PROFILE_DESIGN
        }
    }

    /// The elevation at internal station `internal`; `None` in a gap or off
    /// the profile's ends.
    pub fn elevation_at(&self, internal: f64) -> Option<f64> {
        self.profile.elevation_at(internal)
    }
}

/// The alignment's profiles as the strip draws them.
#[derive(Default)]
pub struct Strip {
    /// Ground profiles first, so the design lines are drawn over them.
    pub lines: Vec<StripLine>,
    /// The design profile the marker reads: the corridor's, else the first
    /// one laid out.
    pub design: Option<usize>,
    /// The lowest and highest elevation of any line.
    pub z: Option<(f64, f64)>,
}

impl Strip {
    /// Read `alignment`'s profiles: every design (laid out) profile and the
    /// existing ground along the centreline (surface profiles at offset 0).
    /// `prefer` names the design profile the marker reads, if it is there.
    pub fn load(project: &Project, alignment: &str, prefer: Option<&str>) -> Self {
        let mut lines: Vec<StripLine> = project
            .profiles(alignment)
            .into_iter()
            .filter_map(|data| {
                let ground = match &data.source {
                    Source::Layout => false,
                    Source::Surface { offset, .. } if offset.abs() < 1e-9 => true,
                    Source::Surface { .. } => return None,
                };
                let profile = data.profile().ok()?;
                let step = ((profile.end() - profile.start()) / 400.0).max(1.0);
                let runs = profile.polylines(step);
                Some(StripLine { name: data.name, ground, profile, runs })
            })
            .collect();
        lines.sort_by_key(|l| !l.ground);
        let named = prefer.and_then(|p| lines.iter().position(|l| !l.ground && l.name.eq_ignore_ascii_case(p)));
        let design = named.or_else(|| lines.iter().position(|l| !l.ground));
        let all = lines.iter().flat_map(|l| l.runs.iter().flatten()).map(|p| p.1);
        let z = all.fold(None, |acc: Option<(f64, f64)>, z| Some(acc.map_or((z, z), |(lo, hi)| (lo.min(z), hi.max(z)))));
        Self { lines, design, z }
    }

    /// The line the marker reads: the design profile, else the ground.
    pub fn marked(&self) -> Option<&StripLine> {
        self.design.and_then(|k| self.lines.get(k)).or(self.lines.first())
    }

    /// What the marker says at internal station `internal`, after the
    /// station: the marked profile's name and its elevation there.
    pub fn marker_text(&self, internal: f64) -> Option<String> {
        let line = self.marked()?;
        Some(match line.elevation_at(internal) {
            Some(z) => format!("{} {z:.3}", line.name),
            None => format!("{} —", line.name),
        })
    }
}

/// Draw the strip in `rect`. `marker` is the cut line's internal station and
/// `station` its displayed text; `covered` are the internal station ranges
/// that have a corridor region (drawn as a faint band along the bottom, with
/// gaps where there is none).
pub fn paint(painter: &Painter, rect: Rect, track: Track, strip: &Strip, marker: f64, station: &str, covered: &[(f64, f64)]) {
    painter.rect_filled(rect, 2.0, theme::PANEL);
    let font = FontId::proportional(theme::font::TINY);
    let (top, bottom) = (rect.top() + 18.0, rect.bottom() - 9.0);
    let x = track.x_of(marker);

    let Some((lo, hi)) = strip.z else {
        painter.text(rect.center(), Align2::CENTER_CENTER, "This alignment has no profile yet", FontId::proportional(theme::font::SMALL), theme::TEXT_DIM);
        painter.line_segment([Pos2::new(x, rect.top() + 2.0), Pos2::new(x, rect.bottom() - 2.0)], Stroke::new(1.0, theme::PRIMARY.gamma_multiply(0.5)));
        return;
    };
    // A flat profile still gets a band to sit in the middle of.
    let (lo, hi) = if hi - lo < 0.5 { ((lo + hi) / 2.0 - 0.25, (lo + hi) / 2.0 + 0.25) } else { (lo, hi) };
    let y_of = |z: f64| bottom - ((z - lo) / (hi - lo)) as f32 * (bottom - top).max(1.0);

    // Where a corridor region is.
    for (a, b) in covered {
        let y = rect.bottom() - 3.5;
        painter.line_segment([Pos2::new(track.x_of(*a), y), Pos2::new(track.x_of(*b), y)], Stroke::new(2.0, theme::TEXT_DIM.gamma_multiply(0.6)));
    }

    // The profile editor's colours and weights: ground under design.
    for line in &strip.lines {
        let stroke = Stroke::new(if line.ground { 1.5 } else { 2.0 }, line.colour());
        for run in &line.runs {
            let points: Vec<Pos2> = run.iter().map(|(s, z)| Pos2::new(track.x_of(*s), y_of(*z))).collect();
            painter.add(egui::Shape::line(points, stroke));
        }
    }

    // The elevation range on the left, the names on the right.
    painter.text(Pos2::new(track.left - 8.0, top), Align2::RIGHT_CENTER, format!("{hi:.1}"), font.clone(), theme::TEXT_DIM);
    painter.text(Pos2::new(track.left - 8.0, bottom), Align2::RIGHT_CENTER, format!("{lo:.1}"), font.clone(), theme::TEXT_DIM);
    let rows = (((rect.height() - 8.0) / 14.0).floor() as usize).max(1);
    for (k, line) in strip.lines.iter().rev().take(rows).enumerate() {
        let at = Pos2::new(track.right() + 8.0, rect.top() + 11.0 + 14.0 * k as f32);
        painter.text(at, Align2::LEFT_CENTER, &line.name, font.clone(), line.colour());
    }

    // The cut line.
    painter.line_segment([Pos2::new(x, rect.top() + 2.0), Pos2::new(x, rect.bottom() - 2.0)], Stroke::new(1.0, theme::PRIMARY));
    if let Some(z) = strip.marked().and_then(|l| l.elevation_at(marker)) {
        painter.circle(Pos2::new(x, y_of(z)), 3.5, theme::PRIMARY, Stroke::new(1.0, theme::PANEL));
    }
    let text = match strip.marker_text(marker) {
        Some(t) => format!("{station}  ·  {t}"),
        None => station.to_owned(),
    };
    let galley = painter.layout_no_wrap(text, font, theme::TEXT_STRONG);
    // To the right of the line, or to its left near the right end.
    let left = if x + 6.0 + galley.size().x <= track.right() + TRACK_INSET - 4.0 { x + 6.0 } else { x - 6.0 - galley.size().x };
    let at = Pos2::new(left, rect.top() + 3.0);
    painter.rect_filled(Rect::from_min_size(at, galley.size()).expand2(egui::vec2(3.0, 1.0)), 2.0, theme::PANEL.gamma_multiply(0.85));
    painter.galley(at, galley, theme::TEXT_STRONG);
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::profile::{ProfileData, Pvi};
    use civil_engine::test_support::TempDir;
    use eframe::egui::{pos2, vec2};

    fn track() -> Track {
        // A 1160-wide bar: the track is 1000 wide from x = 100.
        Track::new(Rect::from_min_size(pos2(20.0, 0.0), vec2(1160.0, 100.0)), 1000.0, 1400.0)
    }

    #[test]
    fn a_station_maps_to_x_and_back() {
        let t = track();
        assert_eq!((t.left, t.width), (100.0, 1000.0));
        assert_eq!(t.x_of(1000.0), 100.0);
        assert_eq!(t.x_of(1400.0), 1100.0);
        assert_eq!(t.x_of(1100.0), 350.0);
        for s in [1000.0, 1012.5, 1200.0, 1399.99, 1400.0] {
            assert!((t.internal_at(t.x_of(s)) - s).abs() < 1e-3, "{s}");
        }
    }

    #[test]
    fn x_off_the_track_is_held_to_its_ends() {
        let t = track();
        assert_eq!(t.internal_at(0.0), 1000.0);
        assert_eq!(t.internal_at(5000.0), 1400.0);
    }

    #[test]
    fn a_zero_length_or_tiny_bar_does_not_divide_by_zero() {
        let t = Track::new(Rect::from_min_size(pos2(0.0, 0.0), vec2(40.0, 30.0)), 5.0, 5.0);
        assert!(t.x_of(5.0).is_finite());
        assert!(t.internal_at(20.0).is_finite());
    }

    #[test]
    fn settings_round_trip_and_default_when_missing_or_damaged() {
        let dir = TempDir::new("section-viewer-settings");
        let path = dir.path().join("sub").join("section-viewer.json");
        assert_eq!(Settings::load(&path), Settings::default());
        assert!(!Settings::default().show_profile, "the strip is off until turned on");
        let s = Settings { show_profile: true, profile_height: 173.0 };
        s.save(&path);
        assert_eq!(Settings::load(&path), s);
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        std::fs::write(&path, r#"{"showProfile":true,"profileHeight":3}"#).unwrap();
        assert_eq!(Settings::load(&path), Settings { show_profile: true, profile_height: MIN_HEIGHT });
    }

    fn save(p: &Project, name: &str, source: Source, pvis: &[(f64, f64)], gaps: &[[f64; 2]]) {
        let data = ProfileData {
            name: name.to_owned(),
            alignment: "A".to_owned(),
            source,
            pvis: pvis.iter().map(|(s, z)| Pvi::new(*s, *z)).collect(),
            gaps: gaps.to_vec(),
            ..Default::default()
        };
        p.save_profile(&data).unwrap();
    }

    fn eg(offset: f64) -> Source {
        Source::Surface { surface: "EG".to_owned(), offset }
    }

    #[test]
    fn the_strip_reads_design_and_centreline_ground_and_marks_the_corridors_profile() {
        let dir = TempDir::new("section-viewer-strip");
        let p = Project::new("P", dir.path());
        save(&p, "FG", Source::Layout, &[(0.0, 100.0), (400.0, 104.0)], &[]);
        save(&p, "Alt", Source::Layout, &[(0.0, 90.0), (200.0, 110.0)], &[]);
        save(&p, "EG", eg(0.0), &[(0.0, 99.0), (100.0, 98.0), (300.0, 101.0), (400.0, 102.0)], &[[100.0, 300.0]]);
        save(&p, "EG left", eg(-5.0), &[(0.0, 50.0), (400.0, 50.0)], &[]);

        let strip = Strip::load(&p, "A", Some("fg"));
        let names: Vec<&str> = strip.lines.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["EG", "Alt", "FG"], "ground first; the offset ground profile is left out");
        assert_eq!(strip.marked().unwrap().name, "FG");
        assert_eq!(strip.z, Some((90.0, 110.0)));
        assert_eq!(strip.marker_text(100.0).unwrap(), "FG 101.000");

        // The ground has a gap from 100 to 300: two runs, nothing between.
        let ground = &strip.lines[0];
        assert!(ground.ground);
        assert_eq!(ground.runs.len(), 2);
        assert_eq!(ground.elevation_at(200.0), None);
        assert_eq!(ground.elevation_at(50.0), Some(98.5));

        // Without the corridor's profile the first design profile is read;
        // past its end the marker says so with a dash.
        let strip = Strip::load(&p, "A", None);
        assert_eq!(strip.marked().unwrap().name, "Alt");
        assert_eq!(strip.marker_text(300.0).unwrap(), "Alt —");
    }

    #[test]
    fn no_profile_is_an_empty_strip() {
        let dir = TempDir::new("section-viewer-strip-none");
        let p = Project::new("P", dir.path());
        let strip = Strip::load(&p, "A", None);
        assert!(strip.lines.is_empty() && strip.z.is_none() && strip.marked().is_none());
        assert_eq!(strip.marker_text(10.0), None);
    }
}
