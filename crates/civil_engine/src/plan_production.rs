// SPDX-License-Identifier: GPL-3.0-or-later
//! Plan production (Civil 3D's Create View Frames and Create Sheets), the
//! headless geometry. Not from Road: Road has no plan production.
//!
//! **Sheets.** A sheet is a landscape paper size in millimetres with a
//! drawing frame (ISO 5457: 20 mm on the binding edge at the left, 10 mm on
//! the others), a title strip along the bottom of the frame and one or two
//! viewport rectangles above it: the plan over the whole area, or for
//! plan & profile the plan in the upper half and the profile in the lower.
//!
//! **View frames** ("along alignment"). The plan viewport at the drawing
//! scale gives a frame `W × H` metres. The alignment is cut into pieces from
//! its start (or `from`) to its end (or `to`); each piece is as long as it
//! can be while it fits its frame:
//! - its plan points, seen along the chord from the piece's start to its
//!   end, span at most `W − overlap` along the chord and at most
//!   `H × (1 − 2 × MARGIN)` across it (a margin above and below for labels),
//! - and its station length is at most `W − overlap`, so the profile
//!   viewport of a plan & profile sheet, at the same horizontal scale and as
//!   wide as the plan, shows the whole piece.
//!
//! A piece ends on a round station when `snap` is set (the station snapped
//! down to a multiple of it, unless that would make the piece shorter than
//! a quarter of the longest). Each frame is rotated to its piece's chord
//! (CAD angle, counter-clockwise from +x, so the alignment runs left to
//! right on the sheet) and centred on the piece's extent, so it reaches at
//! least `overlap / 2` beyond each end of the piece: neighbouring frames
//! overlap. A match line stands at each station where one piece ends and
//! the next begins, square to the alignment there.
//!
//! Points here are CAD (x = easting, y = northing), not the engine's (N, E).

use crate::alignment::{Alignment, AlignmentData};
use serde::{Deserialize, Serialize};

/// A hash of an alignment's geometry (start station and point, station
/// equations, elements), as `datarefs` hashes a file: sheets made from it
/// are out of date when it changes. Its name, description, design speeds
/// and type do not count.
pub fn alignment_hash(d: &AlignmentData) -> String {
    let geometry = serde_json::to_vec(&(&d.sta_start, &d.start, &d.sta_equations, &d.coord_geom)).unwrap_or_default();
    crate::datarefs::file_hash(&geometry)
}

/// Part of a frame's height kept clear above and below the alignment.
pub const MARGIN: f64 = 0.1;
/// The most frames one group may hold (a typo in a scale would make
/// thousands).
pub const MAX_FRAMES: usize = 500;

/// The named sheet sizes, landscape, in millimetres.
pub const SHEETS: &[(&str, [f64; 2])] = &[
    ("A0", [1189.0, 841.0]),
    ("A1", [841.0, 594.0]),
    ("A2", [594.0, 420.0]),
    ("A3", [420.0, 297.0]),
    ("A4", [297.0, 210.0]),
    ("ANSI-B", [431.8, 279.4]),
    ("ANSI-C", [558.8, 431.8]),
    ("ANSI-D", [863.6, 558.8]),
    ("ANSI-E", [1117.6, 863.6]),
];

/// A sheet size: a name of [`SHEETS`] (case, spaces and `-` ignored) or
/// `<width>x<height>` in millimetres. Always landscape.
pub fn sheet_size(s: &str) -> Result<[f64; 2], String> {
    let key: String = s.chars().filter(|c| !c.is_whitespace() && *c != '-' && *c != '_').collect::<String>().to_ascii_uppercase();
    if let Some((_, size)) = SHEETS.iter().find(|(n, _)| n.replace('-', "") == key) {
        return Ok(*size);
    }
    let bad = || format!("SHEET={s}: a sheet name ({}) or <width>x<height> in mm", SHEETS.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", "));
    let (w, h) = key.split_once('X').ok_or_else(bad)?;
    let num = |t: &str| t.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 100.0 && *v <= 5000.0);
    let (w, h) = (num(w).ok_or_else(bad)?, num(h).ok_or_else(bad)?);
    Ok(if w >= h { [w, h] } else { [h, w] })
}

/// The name [`sheet_size`] reads back as `size`: a named size, else `WxH`.
pub fn sheet_name(size: [f64; 2]) -> String {
    match SHEETS.iter().find(|(_, s)| (s[0] - size[0]).abs() < 1e-6 && (s[1] - size[1]).abs() < 1e-6) {
        Some((n, _)) => (*n).to_string(),
        None => format!("{}x{}", crate::alignment::fmt_length(size[0]), crate::alignment::fmt_length(size[1])),
    }
}

/// What a sheet holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Template {
    /// Plan over profile (Civil 3D's plan & profile sheet).
    #[default]
    PlanProfile,
    /// The plan alone.
    PlanOnly,
}

impl Template {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().replace(['_', ' '], "-").as_str() {
            "plan-profile" | "planprofile" | "pp" | "plan&profile" => Ok(Self::PlanProfile),
            "plan-only" | "planonly" | "plan" => Ok(Self::PlanOnly),
            _ => Err(format!("TEMPLATE={s}: plan-profile or plan-only")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::PlanProfile => "plan-profile",
            Self::PlanOnly => "plan-only",
        }
    }
}

/// An axis-aligned rectangle (paper millimetres).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Rect {
    pub fn w(&self) -> f64 {
        self.x1 - self.x0
    }
    pub fn h(&self) -> f64 {
        self.y1 - self.y0
    }
    pub fn center(&self) -> [f64; 2] {
        [(self.x0 + self.x1) / 2.0, (self.y0 + self.y1) / 2.0]
    }
}

/// Where everything goes on a sheet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SheetLayout {
    pub paper: [f64; 2],
    /// The drawing frame.
    pub border: Rect,
    /// The title strip, inside the frame along its bottom.
    pub title: Rect,
    pub plan: Rect,
    /// The profile viewport (plan & profile only).
    pub profile: Option<Rect>,
}

/// Gap between the frame, the title strip and the viewports, mm.
pub const SHEET_GAP: f64 = 5.0;

/// The layout of a `paper` sheet holding `template`.
pub fn sheet_layout(paper: [f64; 2], template: Template) -> Result<SheetLayout, String> {
    let [pw, ph] = paper;
    let border = Rect { x0: 20.0, y0: 10.0, x1: pw - 10.0, y1: ph - 10.0 };
    let th = (ph * 0.1).clamp(25.0, 60.0);
    let title = Rect { x0: border.x0, y0: border.y0, x1: border.x1, y1: border.y0 + th };
    let g = SHEET_GAP;
    let area = Rect { x0: border.x0 + g, y0: title.y1 + g, x1: border.x1 - g, y1: border.y1 - g };
    let (plan, profile) = match template {
        Template::PlanOnly => (area, None),
        Template::PlanProfile => {
            let half = (area.h() - g) / 2.0;
            let profile = Rect { y1: area.y0 + half, ..area };
            let plan = Rect { y0: area.y1 - half, ..area };
            (plan, Some(profile))
        }
    };
    if plan.w() < 50.0 || plan.h() < 30.0 {
        return Err(format!("A {pw} x {ph} mm sheet is too small for a {} sheet.", template.as_str()));
    }
    Ok(SheetLayout { paper, border, title, plan, profile })
}

/// The model size (metres) a viewport `vp` shows at 1:`scale`.
pub fn frame_size(vp: &Rect, scale: f64) -> (f64, f64) {
    (vp.w() * scale / 1000.0, vp.h() * scale / 1000.0)
}

/// How to cut an alignment into frames.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameSpec {
    /// Frame size along and across, metres.
    pub width: f64,
    pub height: f64,
    /// How far neighbouring frames overlap, metres.
    pub overlap: f64,
    /// Match lines on multiples of this displayed station (0: anywhere).
    pub snap: f64,
    /// Internal station range; the alignment's ends when unset.
    pub from: Option<f64>,
    pub to: Option<f64>,
}

/// One view frame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ViewFrame {
    /// Internal stations of its piece of the alignment.
    pub start: f64,
    pub end: f64,
    /// Centre, CAD.
    pub center: [f64; 2],
    /// CAD angle of its long side (counter-clockwise from +x), radians.
    pub rotation: f64,
    pub width: f64,
    pub height: f64,
}

impl ViewFrame {
    /// Corners counter-clockwise from the lower left (as the frame reads).
    pub fn corners(&self) -> [[f64; 2]; 4] {
        let (c, s) = (self.rotation.cos(), self.rotation.sin());
        let (hw, hh) = (self.width / 2.0, self.height / 2.0);
        [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)].map(|(u, v)| [self.center[0] + u * c - v * s, self.center[1] + u * s + v * c])
    }

    /// `p` in the frame's own axes (along, across) from its centre.
    pub fn local(&self, p: [f64; 2]) -> [f64; 2] {
        let (c, s) = (self.rotation.cos(), self.rotation.sin());
        let (dx, dy) = (p[0] - self.center[0], p[1] - self.center[1]);
        [dx * c + dy * s, -dx * s + dy * c]
    }

    /// The viewport twist that shows this frame with its long side
    /// horizontal: the angle that turns world +x onto screen right, so the
    /// frame's direction comes out horizontal (OCS reads it that way, as
    /// AutoCAD's VIEWTWIST). In `[0, 2π)`.
    pub fn twist(&self) -> f64 {
        let t = (-self.rotation).rem_euclid(std::f64::consts::TAU);
        // -0 (and a hair under 2π) is no twist.
        if t > std::f64::consts::TAU - 1e-12 || t.abs() < 1e-15 {
            0.0
        } else {
            t
        }
    }
}

/// A match line between sheet `before` and sheet `after` (1-based).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MatchLine {
    /// Internal station.
    pub station: f64,
    /// Its ends, CAD: `a` on the left of the alignment, `b` on the right.
    pub a: [f64; 2],
    pub b: [f64; 2],
    pub before: usize,
    pub after: usize,
}

/// The frames of an alignment and the match lines between them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Frames {
    pub frames: Vec<ViewFrame>,
    pub match_lines: Vec<MatchLine>,
}

fn cad(p: crate::Point) -> [f64; 2] {
    [p.e, p.n]
}

/// CAD direction angle of the alignment at internal station `s`.
pub fn tangent_angle(a: &Alignment, s: f64) -> Result<f64, String> {
    let (_, az) = a.direction_at_station(a.internal_to_station(s)).map_err(|e| e.to_string())?;
    Ok(std::f64::consts::FRAC_PI_2 - az)
}

/// Cut `a` into view frames (see the module notes).
pub fn view_frames(a: &Alignment, spec: &FrameSpec) -> Result<Frames, String> {
    let FrameSpec { width: w, height: h, overlap, snap, .. } = *spec;
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return Err(format!("A frame of {w} x {h} m can't be laid out."));
    }
    if !(overlap.is_finite() && overlap >= 0.0 && overlap < w / 2.0) {
        return Err(format!("OVERLAP={overlap}: needs 0 or more metres, under half the frame length ({:.1} m)", w / 2.0));
    }
    if !(snap.is_finite() && snap >= 0.0) {
        return Err(format!("SNAP={snap}: needs 0 or more metres"));
    }
    let (a0, a1) = (a.internal_start(), a.internal_start() + a.length);
    let s_from = spec.from.unwrap_or(a0).clamp(a0, a1);
    let s_to = spec.to.unwrap_or(a1).clamp(a0, a1);
    if s_to < s_from + 1e-6 {
        return Err("The station range is empty: START= must come before END=.".into());
    }
    let lim = w - overlap;
    let across = h * (1.0 - 2.0 * MARGIN);
    let step = (w.min(h) / 50.0).max(0.25);
    let samples = a.chords(0.0, step).map_err(|e| e.to_string())?;
    let point = |s: f64| a.point_at_internal(s).map(cad).map_err(|e| e.to_string());
    // The piece's plan points: its ends and every sample between.
    let piece = |s: f64, e: f64| -> Result<Vec<[f64; 2]>, String> {
        let mut out = vec![point(s)?];
        out.extend(samples.iter().filter(|(t, _)| *t > s + 1e-9 && *t < e - 1e-9).map(|(_, p)| cad(*p)));
        out.push(point(e)?);
        Ok(out)
    };
    // The chord direction of a piece, and its points' extent along and
    // across it (from its start).
    let extent = |s: f64, e: f64| -> Result<([f64; 2], [f64; 4]), String> {
        let pts = piece(s, e)?;
        let (p0, p1) = (pts[0], *pts.last().unwrap());
        let (dx, dy) = (p1[0] - p0[0], p1[1] - p0[1]);
        let len = dx.hypot(dy);
        let d = if len > 1e-6 {
            [dx / len, dy / len]
        } else {
            let t = tangent_angle(a, s)?;
            [t.cos(), t.sin()]
        };
        let (mut umin, mut umax, mut vmin, mut vmax) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
        for p in &pts {
            let (x, y) = (p[0] - p0[0], p[1] - p0[1]);
            let (u, v) = (x * d[0] + y * d[1], -x * d[1] + y * d[0]);
            umin = umin.min(u);
            umax = umax.max(u);
            vmin = vmin.min(v);
            vmax = vmax.max(v);
        }
        Ok((d, [umin, umax, vmin, vmax]))
    };
    let fits = |s: f64, e: f64| -> Result<bool, String> {
        if e - s > lim + 1e-9 {
            return Ok(false);
        }
        let (_, [umin, umax, vmin, vmax]) = extent(s, e)?;
        Ok(umax - umin <= lim + 1e-9 && vmax - vmin <= across + 1e-9)
    };
    let mut ends = Vec::new();
    let mut s = s_from;
    while s < s_to - 1e-6 {
        if ends.len() >= MAX_FRAMES {
            return Err(format!("More than {MAX_FRAMES} view frames: use a smaller scale or a bigger sheet."));
        }
        let hi = (s + lim).min(s_to);
        let mut e = if fits(s, hi)? {
            hi
        } else {
            let (mut lo, mut up) = (s, hi);
            for _ in 0..60 {
                let mid = (lo + up) / 2.0;
                if fits(s, mid)? {
                    lo = mid;
                } else {
                    up = mid;
                }
            }
            lo
        };
        if e - s < lim * 0.01 {
            return Err(format!(
                "The alignment turns too sharply near station {} to fit a {:.1} x {:.1} m frame: use a smaller scale or a taller viewport.",
                crate::alignment::fmt_station(a.internal_to_station(s)),
                w,
                h
            ));
        }
        if snap > 0.0 && e < s_to - 1e-6 {
            let shown = a.internal_to_station(e);
            let snapped = a.station_to_internal((shown / snap + 1e-9).floor() * snap);
            if snapped > s + lim * 0.25 && snapped <= e + 1e-9 {
                e = snapped;
            }
        }
        ends.push((s, e));
        s = e;
    }
    let mut out = Frames::default();
    for &(s, e) in &ends {
        let (d, [umin, umax, vmin, vmax]) = extent(s, e)?;
        let p0 = point(s)?;
        let (uc, vc) = ((umin + umax) / 2.0, (vmin + vmax) / 2.0);
        let center = [p0[0] + d[0] * uc - d[1] * vc, p0[1] + d[1] * uc + d[0] * vc];
        out.frames.push(ViewFrame { start: s, end: e, center, rotation: d[1].atan2(d[0]), width: w, height: h });
    }
    for (i, &(_, e)) in ends.iter().enumerate().take(ends.len().saturating_sub(1)) {
        let p = point(e)?;
        let t = tangent_angle(a, e)?;
        // Left normal of the direction of travel.
        let n = [-t.sin(), t.cos()];
        let half = across / 2.0 + h * MARGIN / 2.0;
        out.match_lines.push(MatchLine {
            station: e,
            a: [p[0] + n[0] * half, p[1] + n[1] * half],
            b: [p[0] - n[0] * half, p[1] - n[1] * half],
            before: i + 1,
            after: i + 2,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alignment::build::{from_pis, Pi};
    use crate::alignment::data::AlignmentData;
    use crate::Point;

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} vs {b}");
    }

    /// An alignment through `pis` given as CAD (x, y), radius at each.
    fn align(pis: &[(f64, f64, Option<f64>)]) -> Alignment {
        let pis: Vec<Pi> = pis.iter().map(|&(x, y, r)| Pi::new(Point::new(y, x), r)).collect();
        let d = AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
        Alignment::new(&d).unwrap()
    }

    fn spec(w: f64, h: f64, overlap: f64, snap: f64) -> FrameSpec {
        FrameSpec { width: w, height: h, overlap, snap, from: None, to: None }
    }

    #[test]
    fn sheet_sizes_parse() {
        assert_eq!(sheet_size("A1").unwrap(), [841.0, 594.0]);
        assert_eq!(sheet_size("a3").unwrap(), [420.0, 297.0]);
        assert_eq!(sheet_size("ANSI D").unwrap(), [863.6, 558.8]);
        assert_eq!(sheet_size("ansid").unwrap(), [863.6, 558.8]);
        assert_eq!(sheet_size("400x600").unwrap(), [600.0, 400.0], "turned landscape");
        assert!(sheet_size("A9").is_err());
        assert!(sheet_size("10x10").is_err(), "too small");
        assert_eq!(sheet_name([841.0, 594.0]), "A1");
        assert_eq!(sheet_name([600.0, 400.0]), "600x400");
        assert_eq!(sheet_size(&sheet_name([600.5, 400.0])).unwrap(), [600.5, 400.0]);
        assert_eq!(Template::parse("plan-profile").unwrap(), Template::PlanProfile);
        assert_eq!(Template::parse("Plan_Only").unwrap(), Template::PlanOnly);
        assert!(Template::parse("section").is_err());
    }

    /// A1 plan & profile: frame 20/10/10/10, title strip 59.4 mm, the two
    /// viewports share what is left above it with 5 mm gaps.
    #[test]
    fn a1_plan_profile_layout() {
        let l = sheet_layout([841.0, 594.0], Template::PlanProfile).unwrap();
        assert_eq!(l.border, Rect { x0: 20.0, y0: 10.0, x1: 831.0, y1: 584.0 });
        close(l.title.y1, 69.4);
        let pr = l.profile.unwrap();
        close(pr.x0, 25.0);
        close(pr.x1, 826.0);
        close(pr.y0, 74.4);
        close(pr.y1, 74.4 + (579.0 - 74.4 - 5.0) / 2.0);
        close(l.plan.y1, 579.0);
        close(l.plan.y0 - pr.y1, 5.0);
        close(l.plan.h(), pr.h());
        let (w, h) = frame_size(&l.plan, 500.0);
        close(w, 400.5);
        close(h, l.plan.h() / 2.0);
        // Plan only: the whole area; A4 has a 25 mm strip.
        let l = sheet_layout([297.0, 210.0], Template::PlanOnly).unwrap();
        assert!(l.profile.is_none());
        close(l.title.h(), 25.0);
        assert_eq!(l.plan, Rect { x0: 25.0, y0: 40.0, x1: 282.0, y1: 195.0 });
    }

    /// An east-running 1000 m line, 200 x 100 m frames overlapping 20 m:
    /// pieces of 180 m, frames unrotated, centred on their pieces, 20 m of
    /// overlap, match lines square to the line at the piece ends.
    #[test]
    fn straight_line_frames_and_overlap() {
        let a = align(&[(0.0, 0.0, None), (1000.0, 0.0, None)]);
        let f = view_frames(&a, &spec(200.0, 100.0, 20.0, 0.0)).unwrap();
        assert_eq!(f.frames.len(), 6);
        let starts: Vec<f64> = f.frames.iter().map(|v| v.start).collect();
        for (k, s) in starts.iter().enumerate() {
            close(*s, 180.0 * k as f64);
        }
        close(f.frames[5].end, 1000.0);
        for v in &f.frames {
            close(v.rotation, 0.0);
            close(v.center[1], 0.0);
            close(v.twist(), 0.0);
        }
        close(f.frames[0].center[0], 90.0);
        close(f.frames[5].center[0], 950.0);
        // Frame 1 reaches to 190, frame 2 starts at 170: 20 m overlap.
        let right = f.frames[0].corners()[1][0];
        let left = f.frames[1].corners()[0][0];
        close(right - left, 20.0);
        assert_eq!(f.match_lines.len(), 5);
        let m = f.match_lines[0];
        close(m.station, 180.0);
        assert_eq!((m.before, m.after), (1, 2));
        close(m.a[0], 180.0);
        close(m.b[0], 180.0);
        close(m.a[1], 45.0);
        close(m.b[1], -45.0);
    }

    /// North-running: frames turned a quarter turn; the viewport twist
    /// brings north to screen right.
    #[test]
    fn north_line_is_rotated() {
        let a = align(&[(0.0, 0.0, None), (0.0, 500.0, None)]);
        let f = view_frames(&a, &spec(200.0, 100.0, 0.0, 0.0)).unwrap();
        assert_eq!(f.frames.len(), 3);
        close(f.frames[0].rotation, std::f64::consts::FRAC_PI_2);
        close(f.frames[0].twist(), 1.5 * std::f64::consts::PI);
        close(f.frames[0].center[0], 0.0);
        close(f.frames[0].center[1], 100.0);
        // Corner order reads as the frame does: lower left is east of the line.
        let c = f.frames[0].corners();
        close(c[0][0], 50.0);
        close(c[0][1], 0.0);
        // Match line: left end west.
        let m = f.match_lines[0];
        assert!(m.a[0] < m.b[0]);
    }

    /// SNAP=50 puts the match lines on 150, 300, 450, ...
    #[test]
    fn snapped_match_lines() {
        let a = align(&[(0.0, 0.0, None), (1000.0, 0.0, None)]);
        let f = view_frames(&a, &spec(200.0, 100.0, 20.0, 50.0)).unwrap();
        let st: Vec<f64> = f.match_lines.iter().map(|m| m.station).collect();
        assert_eq!(st, vec![150.0, 300.0, 450.0, 600.0, 750.0, 900.0]);
        // START/END limit the range.
        let f = view_frames(&a, &FrameSpec { from: Some(100.0), to: Some(400.0), ..spec(200.0, 100.0, 20.0, 50.0) }).unwrap();
        close(f.frames[0].start, 100.0);
        close(f.frames.last().unwrap().end, 400.0);
        close(f.match_lines[0].station, 250.0);
    }

    /// Through a 200 m radius curve: every piece's points stay inside its
    /// frame with the margin clear, each frame is turned to its piece's
    /// chord, and each match line is square to the alignment, centred on it.
    #[test]
    fn curve_frames_fit_and_match_lines_are_square() {
        let a = align(&[(0.0, 0.0, None), (600.0, 0.0, Some(200.0)), (600.0, 600.0, None)]);
        let s = spec(250.0, 120.0, 20.0, 0.0);
        let f = view_frames(&a, &s).unwrap();
        assert!(f.frames.len() >= 5, "{}", f.frames.len());
        let samples = a.chords(0.0, 1.0).unwrap();
        for v in &f.frames {
            assert!(v.end - v.start <= 230.0 + 1e-6);
            for (t, p) in samples.iter().filter(|(t, _)| *t >= v.start && *t <= v.end) {
                let l = v.local([p.e, p.n]);
                assert!(l[0].abs() <= 125.0 - 10.0 + 1e-3, "station {t}: along {}", l[0]);
                assert!(l[1].abs() <= 60.0 * 0.8 + 1e-3, "station {t}: across {}", l[1]);
            }
            let p0 = a.point_at_internal(v.start).unwrap();
            let p1 = a.point_at_internal(v.end).unwrap();
            close(v.rotation, (p1.n - p0.n).atan2(p1.e - p0.e));
        }
        // The first piece is on the tangent (unrotated), the last turned north.
        close(f.frames[0].rotation, 0.0);
        close(f.frames.last().unwrap().rotation, std::f64::consts::FRAC_PI_2);
        assert!(f.frames.iter().any(|v| v.rotation > 0.1 && v.rotation < 1.4), "a frame on the curve is turned part way");
        for m in &f.match_lines {
            let p = a.point_at_internal(m.station).unwrap();
            close((m.a[0] + m.b[0]) / 2.0, p.e);
            close((m.a[1] + m.b[1]) / 2.0, p.n);
            let t = tangent_angle(&a, m.station).unwrap();
            let (dx, dy) = (m.a[0] - m.b[0], m.a[1] - m.b[1]);
            close(dx * t.cos() + dy * t.sin(), 0.0);
            close(dx.hypot(dy), 120.0 * 0.9);
        }
        // Pieces join end to start.
        for w in f.frames.windows(2) {
            close(w[0].end, w[1].start);
        }
    }

    #[test]
    fn refusals() {
        let a = align(&[(0.0, 0.0, None), (1000.0, 0.0, None)]);
        assert!(view_frames(&a, &spec(200.0, 100.0, 150.0, 0.0)).unwrap_err().contains("OVERLAP"));
        assert!(view_frames(&a, &spec(0.5, 100.0, 0.0, 0.0)).unwrap_err().contains("More than"));
        assert!(view_frames(&a, &FrameSpec { from: Some(500.0), to: Some(400.0), ..spec(200.0, 100.0, 0.0, 0.0) }).is_err());
        // A tight curve in a very flat frame.
        let b = align(&[(0.0, 0.0, None), (100.0, 0.0, Some(15.0)), (100.0, 100.0, None)]);
        assert!(view_frames(&b, &spec(1000.0, 0.5, 0.0, 0.0)).unwrap_err().contains("too sharply"));
    }
}
