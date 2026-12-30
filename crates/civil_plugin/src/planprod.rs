// SPDX-License-Identifier: GPL-3.0-or-later
//! Plan production (Civil 3D's Create View Frames and Create Sheets): the
//! view frame group record (`viewframes.json`) and what it draws. The
//! geometry is `civil_engine::plan_production`; this file turns it into
//! entities: the frames and match lines in model space (`C-VFRM-*`), and a
//! sheet's title block, viewports and match line notes in paper space
//! (`C-SHEET-*`, paper millimetres).

use civil_engine::alignment::Alignment;
use civil_engine::plan_production::{self as pp, Frames, MatchLine, SheetLayout, Template, ViewFrame};
use ocs_plugin_api::host::codec::entities::{LwPolyline, TextHorizontalAlignment as H, TextVerticalAlignment as V, Viewport};
use ocs_plugin_api::host::codec::types::{Vector2, Vector3};
use ocs_plugin_api::host::EntityType;
use serde::{Deserialize, Serialize};

use crate::draw::StationFormat;
use crate::sview::{line, text};

pub const LAYER_VFRM_FRAME: &str = "C-VFRM-FRAME";
pub const LAYER_VFRM_MATCH: &str = "C-VFRM-MATCH";
pub const LAYER_VFRM_TEXT: &str = "C-VFRM-TEXT";
pub const VFRM_LAYERS: [&str; 3] = [LAYER_VFRM_FRAME, LAYER_VFRM_MATCH, LAYER_VFRM_TEXT];
pub const LAYER_SHEET_BORDER: &str = "C-SHEET-BRDR";
pub const LAYER_SHEET_TEXT: &str = "C-SHEET-TEXT";
pub const LAYER_SHEET_VPORT: &str = "C-SHEET-VPRT";
/// The drawing tag's kind for the model-space frames; its name is the group's.
pub const TAG_KIND: &str = "VFRAME";
/// The tag kind of a sheet's paper-space entities; its name is the layout's.
pub const SHEET_TAG_KIND: &str = "SHEET";
/// Text height on paper, mm.
pub const PAPER_TEXT: f64 = 3.5;
pub const PAPER_SMALL: f64 = 2.5;

fn default_snap() -> f64 {
    10.0
}

/// A view frame group's inputs and its sheets (`viewframes.json`, by name).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewFrameGroup {
    pub name: String,
    pub alignment: String,
    /// The profile the profile viewports show; all the alignment's when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// The scale's denominator (500 for 1:500).
    pub scale: f64,
    /// Paper size, mm, landscape.
    pub sheet: [f64; 2],
    #[serde(default)]
    pub template: Template,
    /// Overlap of neighbouring frames, m.
    pub overlap: f64,
    /// Match lines on multiples of this station, m (0: anywhere).
    #[serde(default = "default_snap")]
    pub snap: f64,
    /// Displayed station range; the alignment's ends when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<f64>,
    /// The sheets made from it (`RD_SHEETS`); none until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheets: Option<SheetSet>,
}

/// What `RD_SHEETS` made for a group.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetSet {
    pub prefix: String,
    /// The layouts, sheet 1 first.
    pub layouts: Vec<String>,
    /// The profile view each plan & profile sheet shows, in the same order
    /// (empty for plan-only sheets).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profile_views: Vec<String>,
    /// The alignment's geometry hash ([`pp::alignment_hash`]) when the
    /// sheets were made. Absent in older files: those are never called out
    /// of date until made again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alignment_hash: Option<String>,
}

impl ViewFrameGroup {
    /// Whether its sheets were made from an alignment that has changed
    /// since (or is gone). They stay as they are until `RD_SHEETS … REBUILD`.
    pub fn sheets_out_of_date(&self, p: &crate::project::Project) -> bool {
        let Some(made) = self.sheets.as_ref().and_then(|s| s.alignment_hash.as_ref()) else { return false };
        p.alignment(&self.alignment).map_or(true, |d| pp::alignment_hash(&d) != *made)
    }

    pub fn drawable(&self) -> bool {
        !self.name.is_empty()
            && !self.alignment.is_empty()
            && self.scale.is_finite()
            && self.scale > 0.0
            && self.sheet.iter().all(|v| v.is_finite() && *v > 0.0)
            && self.overlap.is_finite()
            && self.snap.is_finite()
    }

    pub fn layout(&self) -> Result<SheetLayout, String> {
        pp::sheet_layout(self.sheet, self.template)
    }

    /// The frames of the group on `a`, as the project holds it now.
    pub fn frames(&self, a: &Alignment) -> Result<Frames, String> {
        let l = self.layout()?;
        let (width, height) = pp::frame_size(&l.plan, self.scale);
        let spec = pp::FrameSpec {
            width,
            height,
            overlap: self.overlap,
            snap: self.snap,
            from: self.start.map(|s| a.station_to_internal(s)),
            to: self.end.map(|s| a.station_to_internal(s)),
        };
        pp::view_frames(a, &spec)
    }

    /// Model text height, m: [`PAPER_TEXT`] at the scale.
    pub fn text_height(&self) -> f64 {
        PAPER_TEXT * self.scale / 1000.0
    }

    pub fn scale_text(&self) -> String {
        format!("1:{}", num(self.scale))
    }
}

/// A number as typed: `500`, `2.5`.
pub fn num(v: f64) -> String {
    let t = format!("{v:.3}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The match line label: `MATCH LINE STA 0+180.00 — SEE SHEET 2`.
pub fn match_text(fmt: StationFormat, station: f64, sheet: usize) -> String {
    format!("MATCH LINE STA {} \u{2014} SEE SHEET {sheet}", fmt.format(station))
}

fn closed(pts: &[[f64; 2]], layer: &str) -> EntityType {
    let mut pl = LwPolyline::new();
    for p in pts {
        pl.add_point(Vector2::new(p[0], p[1]));
    }
    pl.is_closed = true;
    pl.common.layer = layer.into();
    EntityType::LwPolyline(pl)
}

fn rect(r: &pp::Rect, layer: &str) -> EntityType {
    closed(&[[r.x0, r.y0], [r.x1, r.y0], [r.x1, r.y1], [r.x0, r.y1]], layer)
}

fn rotated(mut e: EntityType, rot: f64) -> EntityType {
    if let EntityType::Text(t) = &mut e {
        t.rotation = rot;
    }
    e
}

/// The group's model-space entities: each frame's outline (`C-VFRM-FRAME`)
/// with its number inside its upper-left corner, and each match line
/// (`C-VFRM-MATCH`) with a label on each side naming the sheet beyond it.
pub fn frame_entities(a: &Alignment, g: &ViewFrameGroup, f: &Frames, fmt: StationFormat) -> Vec<EntityType> {
    let h = g.text_height();
    let mut out = Vec::new();
    for (i, v) in f.frames.iter().enumerate() {
        let c = v.corners();
        out.push(closed(&c, LAYER_VFRM_FRAME));
        // Upper left, read along the frame.
        let (cs, sn) = (v.rotation.cos(), v.rotation.sin());
        let at = [c[3][0] + h * cs + h * sn, c[3][1] + h * sn - h * cs];
        out.push(rotated(text(format!("{} - {}", g.name, i + 1), (at[0], at[1]), h, H::Left, V::Top, LAYER_VFRM_TEXT), v.rotation));
    }
    for m in &f.match_lines {
        out.extend(match_line_entities(a, m, fmt, h));
    }
    out
}

fn match_line_entities(a: &Alignment, m: &MatchLine, fmt: StationFormat, h: f64) -> Vec<EntityType> {
    let mut out = vec![line((m.a[0], m.a[1]), (m.b[0], m.b[1]), LAYER_VFRM_MATCH)];
    // Read from the right end to the left (up the sheet as the frame reads).
    let rot = (m.a[1] - m.b[1]).atan2(m.a[0] - m.b[0]);
    let mid = [(m.a[0] + m.b[0]) / 2.0, (m.a[1] + m.b[1]) / 2.0];
    // Along the alignment: back (sheet before) and ahead (sheet after).
    let t = [rot.sin(), -rot.cos()];
    let station = a.internal_to_station(m.station);
    for (side, sheet) in [(-1.0, m.after), (1.0, m.before)] {
        let p = [mid[0] + side * t[0] * h * 0.9, mid[1] + side * t[1] * h * 0.9];
        out.push(rotated(text(match_text(fmt, station, sheet), (p[0], p[1]), h, H::Center, V::Middle, LAYER_VFRM_TEXT), rot));
    }
    out
}

/// What one sheet shows besides its plan.
pub struct SheetInfo<'a> {
    pub project: &'a str,
    pub title: String,
    pub number: usize,
    pub count: usize,
    pub scale: String,
    pub date: &'a str,
    /// Notes under the plan viewport's left and right ends.
    pub back: Option<String>,
    pub ahead: Option<String>,
}

/// The profile viewport's view: the model point at its centre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProfileTarget {
    pub center: [f64; 2],
}

/// A floating viewport at paper rectangle `r` looking at model `target`,
/// `model_h` metres tall, turned by `twist`.
pub fn viewport(r: &pp::Rect, target: [f64; 2], model_h: f64, twist: f64) -> EntityType {
    let c = r.center();
    let mut vp = Viewport::with_size(Vector3::new(c[0], c[1], 0.0), r.w(), r.h());
    vp.view_target = Vector3::new(target[0], target[1], 0.0);
    vp.view_center = Vector3::new(0.0, 0.0, 0.0);
    vp.view_height = model_h;
    vp.twist_angle = twist;
    vp.custom_scale = r.h() / model_h;
    vp.common.layer = LAYER_SHEET_VPORT.into();
    EntityType::Viewport(Box::new(vp))
}

/// One sheet's paper-space entities (mm): frame, title block and its text,
/// the plan viewport on `frame` (and the profile viewport on `profile`),
/// and the match line notes.
pub fn sheet_entities(l: &SheetLayout, frame: &ViewFrame, scale: f64, profile: Option<ProfileTarget>, info: &SheetInfo) -> Vec<EntityType> {
    let mut out = vec![rect(&l.border, LAYER_SHEET_BORDER), rect(&l.title, LAYER_SHEET_BORDER)];
    let t = &l.title;
    // Columns: project | title | sheet | scale | date.
    let cuts = [0.0, 0.25, 0.65, 0.78, 0.9, 1.0].map(|k| t.x0 + k * t.w());
    for &x in &cuts[1..5] {
        out.push(line((x, t.y0), (x, t.y1), LAYER_SHEET_BORDER));
    }
    let (ym, h, s) = ((t.y0 + t.y1) / 2.0, PAPER_TEXT, PAPER_SMALL);
    let cells: [(&str, String); 5] = [
        ("PROJECT", info.project.to_string()),
        ("TITLE", info.title.clone()),
        ("SHEET", format!("{} of {}", info.number, info.count)),
        ("SCALE", info.scale.clone()),
        ("DATE", info.date.to_string()),
    ];
    for (k, (head, value)) in cells.iter().enumerate() {
        let x = cuts[k] + 2.0;
        out.push(text(head.to_string(), (x, t.y1 - 2.0), s, H::Left, V::Top, LAYER_SHEET_TEXT));
        out.push(text(value.clone(), (x, ym), h, H::Left, V::Middle, LAYER_SHEET_TEXT));
    }
    out.push(viewport(&l.plan, frame.center, frame.height, frame.twist()));
    if let (Some(r), Some(p)) = (l.profile.as_ref(), profile) {
        out.push(viewport(r, p.center, r.h() * scale / 1000.0, 0.0));
    }
    let y = l.plan.y0 - 0.8;
    if let Some(b) = &info.back {
        out.push(text(b.clone(), (l.plan.x0, y), s, H::Left, V::Top, LAYER_SHEET_TEXT));
    }
    if let Some(a) = &info.ahead {
        out.push(text(a.clone(), (l.plan.x1, y), s, H::Right, V::Top, LAYER_SHEET_TEXT));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_text_reads_as_civil_3d() {
        assert_eq!(match_text(StationFormat::default(), 180.0, 2), "MATCH LINE STA 0+180.00 \u{2014} SEE SHEET 2");
    }

    #[test]
    fn viewport_looks_at_the_frame() {
        let r = pp::Rect { x0: 25.0, y0: 100.0, x1: 425.0, y1: 300.0 };
        let EntityType::Viewport(v) = viewport(&r, [1000.0, 2000.0], 100.0, 1.5) else { panic!() };
        assert_eq!((v.center.x, v.center.y, v.width, v.height), (225.0, 200.0, 400.0, 200.0));
        assert_eq!((v.view_target.x, v.view_target.y, v.view_height, v.twist_angle), (1000.0, 2000.0, 100.0, 1.5));
        assert_eq!(v.custom_scale, 2.0, "2 mm a metre: 1:500");
        assert_eq!(v.common.layer, LAYER_SHEET_VPORT);
    }
}
