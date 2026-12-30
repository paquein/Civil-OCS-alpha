// SPDX-License-Identifier: GPL-3.0-or-later
//! Profile views drawn the Land Desktop way: a grid with stations along the
//! bottom and elevations on both sides, vertically exaggerated, with the
//! alignment's profiles drawn into it. The view stores its place and
//! scale; its station range and height follow the alignment and profiles
//! each time it is drawn (Civil 3D's automatic height), unless the user
//! set them (`FROM=`/`TO=`, `DATUM=`/`HEIGHT=`).

use civil_engine::alignment::Alignment;
use civil_engine::names::find_stored;
use civil_engine::points::CogoPoint;
use civil_engine::profile::{Profile, ProfileData, Source};
use civil_engine::profile_design::{ProfileCheckFailure, ProfileCheckKind};
use ocs_plugin_api::host::codec::entities::{Circle, Insert, Line, LwPolyline, Text, TextHorizontalAlignment, TextVerticalAlignment};
use ocs_plugin_api::host::codec::types::{Vector2, Vector3};
use ocs_plugin_api::host::EntityType;
use serde::{Deserialize, Serialize};

pub const LAYER_PROF_GRID: &str = "C-PROF-GRID";
pub const LAYER_PROF_TEXT: &str = "C-PROF-TEXT";
pub const LAYER_PROF_EG: &str = "C-PROF-EG";
pub const LAYER_PROF_FG: &str = "C-PROF-FG";
/// Profile design check markers (red).
pub const LAYER_PROF_CHECK: &str = "C-PROF-CHECK";
/// Cut and fill between EG and FG (`HATCH=ON`).
pub const LAYER_PROF_HATCH: &str = "C-PROF-HATCH";
/// COGO points projected onto the view (`RD_PROFILEPROJECT`).
pub const LAYER_PROF_PROJ: &str = "C-PROF-PROJ";
pub const PROFILE_LAYERS: [&str; 30] = [LAYER_PROF_GRID, LAYER_PROF_TEXT, LAYER_PROF_EG, LAYER_PROF_FG, LAYER_PROF_CHECK, crate::plabel::LAYER_PROF_LBL, crate::plabel::LAYER_PROF_BAND, LAYER_PROF_HATCH, LAYER_PROF_PROJ, crate::pissue::LAYER_PROF_ISSUE, crate::pissue::LAYER_PROF_ISSUE_TXT, crate::rivdraw::LAYER_HYDR_WS, crate::rivdraw::LAYER_HYDR_EGL, crate::rivdraw::LAYER_HYDR_CRIT, crate::pipedraw::LAYER_PIPE_VIEW, crate::pipedraw::LAYER_PIPE_HGL, crate::pipedraw::LAYER_PIPE_EGL, crate::pipedraw::VIEW_LAYERS[0], crate::pipedraw::VIEW_LAYERS[1], crate::pipedraw::VIEW_LAYERS[2], crate::pipedraw::VIEW_LAYERS[3], crate::pipedraw::VIEW_LAYERS[4], crate::pipedraw::VIEW_LAYERS[5], crate::pipedraw::VIEW_LAYERS[6], crate::pipedraw::VIEW_LAYERS[7], crate::pipedraw::VIEW_LAYERS[8], crate::pipedraw::VIEW_LAYERS[9], crate::pipedraw::VIEW_LAYERS[10], crate::pipedraw::VIEW_LAYERS[11], crate::confdraw::LAYER_UTIL_CONF];
/// Hatch colours (ACI): cut light red, fill light green.
pub const CUT_COLOR: i16 = 11;
pub const FILL_COLOR: i16 = 91;

/// Profile line and band value colours (ACI), set on each entity so they
/// show whatever the layer's colour is (a drawing made before the layer
/// colours were set keeps its own): surface (EG) red, design (FG) green.
pub const EG_COLOR: i16 = 1;
pub const FG_COLOR: i16 = 3;
/// Minor grid lines (`HMINOR=`/`VMINOR=`): ACI 9, the light grey, so they
/// read fainter than the majors on `C-PROF-GRID`'s ACI 8 (the same colour
/// would make them look like majors) and plot light on paper.
pub const MINOR_GRID_COLOR: i16 = 9;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileView {
    pub name: String,
    pub alignment: String,
    /// Drawing position of the lower-left corner (start station, datum).
    pub origin: [f64; 2],
    #[serde(default = "default_vexag")]
    pub vexag: f64,
    /// Grid spacing along stations and in elevation (metres).
    #[serde(default = "default_hgrid")]
    pub hgrid: f64,
    #[serde(default = "default_vgrid")]
    pub vgrid: f64,
    /// The profile data band under the grid.
    #[serde(default, skip_serializing_if = "Band::is_auto")]
    pub band: Band,
    /// Bands under the grid, top to bottom (`BANDS=`); data only by default.
    #[serde(default = "default_bands", skip_serializing_if = "is_default_bands")]
    pub bands: Vec<BandKind>,
    /// Station range shown, as displayed stations (`FROM=`/`TO=`); the
    /// alignment's ends when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<f64>,
    /// Bottom elevation (`DATUM=`) and height in metres (`HEIGHT=`);
    /// automatic when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub datum: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    /// Cut and fill between EG and FG (`HATCH=ON`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hatch: bool,
    /// Split view (`SPLIT=ON`, needs `HEIGHT=`): column width in metres
    /// (the major station when it was set); the datum steps between
    /// columns to keep the profiles in the grid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split: Option<f64>,
    /// COGO point numbers projected onto the view (`RD_PROFILEPROJECT`),
    /// sorted; placed from the points as they are each time it is drawn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<u32>,
    /// Alignments crossing the view's (`RD_PROFILEPROJECT ALIGN=`); where
    /// they cross is found again each time it is drawn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub crossings: Vec<CrossingRef>,
    /// Handles (hex) of drawing objects projected onto the view
    /// (`RD_PROFILEPROJECT OBJ=`): 3D polylines and blocks, looked up in
    /// the drawing each time it is drawn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<String>,
    /// Feature lines projected onto the view (`RD_PROFILEPROJECT FEAT=`),
    /// read from the project each time it is drawn: their nodes stationed
    /// square to the alignment, as 3D polylines are.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub featurelines: Vec<String>,
    /// The title over the grid (`RD_PROFVIEWSTYLE TITLE=`); the alignment
    /// and vertical scale when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The grid lines' colour as an ACI index (`GRIDCOLOR=`); by layer
    /// when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid_color: Option<i16>,
    /// The text height in drawing units (`TEXT=`); the label set's when
    /// unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_height: Option<f64>,
    /// Station labels every this many metres (`STATICK=`); the label set's
    /// major station when unset. Labels stand on grid lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sta_tick: Option<f64>,
    /// Elevation labels every this many metres (`ELEVTICK=`); every grid
    /// elevation when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elev_tick: Option<f64>,
    /// Station labels that would overlap go on stacked rows (`STAGGER=on`).
    /// Without it they stay on one row, and a label that would strike the one
    /// before it is left out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stagger: bool,
    /// Major and minor grid spacing along stations (`HMAJOR=`/`HMINOR=`,
    /// vertical lines) and in elevation (`VMAJOR=`/`VMINOR=`, horizontal
    /// lines), in metres. Majors default to `hgrid`/`vgrid`; without a minor
    /// there are no minor lines. Lines sit on multiples of each from station
    /// 0 / elevation 0; a minor line is not drawn where a major is. Majors
    /// are labelled, minors not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hmajor: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hminor: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vmajor: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vminor: Option<f64>,
    /// The profiles of the alignment the view shows, by name (`PROFILES=`,
    /// the ticks of the dialogs). Unset: all of them, also those made
    /// later (every view saved before this field). A list is a fixed
    /// choice: a profile made later is not added to it, and a name whose
    /// profile has gone shows nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profiles: Option<Vec<String>>,
}

/// An alignment crossing a view's, and the profile of it whose elevation
/// is marked there (`PROFILE=`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossingRef {
    pub alignment: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

/// A band under a profile view (Civil 3D's band set).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BandKind {
    /// Profile data: EG and FG elevations (its profiles from `band`).
    Data,
    /// Vertical geometry: FG tangents and vertical curves.
    Vert,
    /// Horizontal geometry: the alignment's lines, curves and spirals.
    Horiz,
}

fn default_bands() -> Vec<BandKind> {
    vec![BandKind::Data]
}
fn is_default_bands(b: &[BandKind]) -> bool {
    b == [BandKind::Data]
}

impl BandKind {
    /// Parse a `BANDS=` value: `DATA,VERT,HORIZ` in any order and subset.
    pub fn parse_list(s: &str) -> Result<Vec<BandKind>, String> {
        let mut out = Vec::new();
        for w in s.split(',').filter(|w| !w.is_empty()) {
            let k = match w.to_ascii_uppercase().as_str() {
                "DATA" => BandKind::Data,
                "VERT" | "VERTICAL" => BandKind::Vert,
                "HORIZ" | "HORIZONTAL" => BandKind::Horiz,
                _ => return Err(format!("BANDS={s}: '{w}' isn't DATA, VERT or HORIZ")),
            };
            if !out.contains(&k) {
                out.push(k);
            }
        }
        Ok(out)
    }
}

/// Which profiles a view's data band shows (Civil 3D's Profile Data band).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Band {
    /// The first surface and the first layout profile of the alignment.
    #[default]
    Auto,
    /// No band (`BAND=-`).
    Off,
    /// Named profiles (`BAND=<surface>:<layout>`); an empty name leaves its row empty.
    Pair { surface: String, layout: String },
}

impl Band {
    fn is_auto(&self) -> bool {
        *self == Band::Auto
    }

    /// Parse a `BAND=` value. The names are as typed; the view keeps the
    /// stored spelling (`RD_PROFILEVIEW` resolves them against the
    /// alignment's profiles).
    pub fn parse(s: &str) -> Result<Band, String> {
        if s == "-" {
            return Ok(Band::Off);
        }
        let (a, b) = s.split_once(':').ok_or_else(|| format!("BAND={s}: write <surface profile>:<layout profile>, or -"))?;
        Ok(Band::Pair { surface: a.to_owned(), layout: b.to_owned() })
    }
}

fn default_vexag() -> f64 {
    10.0
}
fn default_hgrid() -> f64 {
    10.0
}
fn default_vgrid() -> f64 {
    1.0
}

impl ProfileView {
    pub fn new(name: &str, alignment: &str, origin: [f64; 2]) -> Self {
        Self { name: name.into(), alignment: alignment.into(), origin, vexag: 10.0, hgrid: 10.0, vgrid: 1.0, band: Band::Auto, bands: default_bands(), from: None, to: None, datum: None, height: None, hatch: false, split: None, points: Vec::new(), crossings: Vec::new(), objects: Vec::new(), featurelines: Vec::new(), title: None, grid_color: None, text_height: None, sta_tick: None, elev_tick: None, stagger: false, hmajor: None, hminor: None, vmajor: None, vminor: None, profiles: None }
    }

    /// Whether the view shows the profile named `name` (see `profiles`).
    pub fn shows(&self, name: &str) -> bool {
        self.profiles.as_ref().is_none_or(|list| list.iter().any(|n| n.eq_ignore_ascii_case(name)))
    }

    /// The ones of `profiles` (the alignment's) the view shows, in their
    /// order. Everything a view draws or measures goes through this:
    /// [`Frame::new`] (so its height follows the shown profiles only) and
    /// the drawing code.
    pub fn shown<'a>(&self, profiles: &'a [ProfileData]) -> std::borrow::Cow<'a, [ProfileData]> {
        if self.profiles.is_none() || profiles.iter().all(|p| self.shows(&p.name)) {
            std::borrow::Cow::Borrowed(profiles)
        } else {
            std::borrow::Cow::Owned(profiles.iter().filter(|p| self.shows(&p.name)).cloned().collect())
        }
    }

    /// The title over the grid: the view's own (`TITLE=`), or the
    /// alignment and its vertical scale.
    pub fn title_text(&self) -> String {
        self.title.clone().unwrap_or_else(|| format!("{} (vertical scale ×{})", self.alignment, self.vexag))
    }

    /// The height the view's text is drawn at: its own (`TEXT=`), or the
    /// label set's.
    pub fn text_height_or(&self, set: f64) -> f64 {
        self.text_height.unwrap_or(set)
    }

    /// Whether the view can be drawn: it has a name, a finite origin, and
    /// a vertical scale and grid steps that are usable numbers. A
    /// hand-edited file (or the version history's own snapshot) can hold
    /// anything; drawing a zero or negative grid step would loop forever,
    /// and one below [`MIN_GRID`] would draw millions of lines.
    pub fn drawable(&self) -> bool {
        !self.name.is_empty()
            && self.origin.iter().all(|x| x.is_finite())
            && self.vexag.is_finite()
            && self.vexag > 0.0
            && [self.hgrid, self.vgrid].iter().all(|x| x.is_finite() && *x >= MIN_GRID)
            && [self.hmajor, self.hminor, self.vmajor, self.vminor].iter().flatten().all(|x| x.is_finite() && *x >= MIN_GRID)
    }

    /// The step of the labelled (major) vertical grid lines: `HMAJOR=`, else `HGRID=`.
    pub fn h_major(&self) -> f64 {
        self.hmajor.filter(|x| x.is_finite() && *x >= MIN_GRID).unwrap_or(self.hgrid)
    }

    /// The step of the labelled (major) horizontal grid lines: `VMAJOR=`, else `VGRID=`.
    pub fn v_major(&self) -> f64 {
        self.vmajor.filter(|x| x.is_finite() && *x >= MIN_GRID).unwrap_or(self.vgrid)
    }

    /// The minor station step, when it is set and below the major one (a
    /// hand-edited view could hold anything; RD_PROFVIEWSTYLE refuses it).
    pub fn h_minor(&self) -> Option<f64> {
        self.hminor.filter(|x| x.is_finite() && *x >= MIN_GRID && *x < self.h_major() - 1e-9)
    }

    /// The minor elevation step, as [`Self::h_minor`].
    pub fn v_minor(&self) -> Option<f64> {
        self.vminor.filter(|x| x.is_finite() && *x >= MIN_GRID && *x < self.v_major() - 1e-9)
    }
}

/// The view's extent in profile terms, from the alignment and profiles.
pub struct Frame {
    pub sta0: f64,
    pub sta1: f64,
    /// Bottom and top elevation of the first column; every column is
    /// `top - datum` tall.
    pub datum: f64,
    pub top: f64,
    /// Station ranges and datums, left to right; one column unless the
    /// view is split, and neighbours always differ in datum.
    pub columns: Vec<Column>,
}

/// A part of a split view drawn at its own datum.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Column {
    pub s0: f64,
    pub s1: f64,
    pub datum: f64,
}

/// Lowest and highest elevation of the profiles from `s0` to `s1`: their
/// PVIs and drawn points there, and where they cross both ends.
fn z_range(profiles: &[ProfileData], s0: f64, s1: f64) -> Option<(f64, f64)> {
    let inside = |s: f64| s >= s0 - 1e-6 && s <= s1 + 1e-6;
    let (mut lo, mut hi) = (f64::MAX, f64::MIN);
    for p in profiles {
        let pts = p.pvis.iter().map(|q| (q.station, q.elevation));
        // The drawn points too: a part view can hold no PVI. They lie
        // within the PVIs' range, so a whole view is unchanged.
        let drawn = p.profile().map(|pr| {
            let mut d = pr.polylines(1.0).concat();
            d.extend([s0, s1].into_iter().filter_map(|s| Some((s, pr.elevation_at(s)?))));
            d
        });
        let drawn = drawn.unwrap_or_default();
        for (s, z) in pts.chain(drawn) {
            if inside(s) {
                lo = lo.min(z);
                hi = hi.max(z);
            }
        }
    }
    (lo <= hi).then_some((lo, hi))
}

/// A grid line of margin under `lo`, on the grid.
fn auto_datum(lo: f64, vgrid: f64) -> f64 {
    ((lo - vgrid) / vgrid).floor() * vgrid
}

/// Civil 3D's split profile view: `sta0..sta1` cut at the multiples of
/// `width`; a column keeps the datum before it while every profile in it
/// fits `[datum, datum + height]`, else it gets its own automatic datum.
/// Neighbouring columns of one datum are merged.
pub fn split_columns(profiles: &[ProfileData], sta0: f64, sta1: f64, width: f64, height: f64, datum: f64, vgrid: f64) -> Vec<Column> {
    // A width this small (a damaged profile view file, or a mistyped
    // EVERY=) would make billions of columns; one unchanging column is
    // better than running out of memory.
    const MAX_COLUMNS: f64 = 10_000.0;
    if !(width.is_finite() && width > 0.0) || (sta1 - sta0) / width > MAX_COLUMNS {
        return vec![Column { s0: sta0, s1: sta1, datum }];
    }
    let mut cuts = vec![sta0];
    let mut s = (sta0 / width).floor() * width + width;
    while s < sta1 - 1e-6 {
        if s > sta0 + 1e-6 {
            cuts.push(s);
        }
        s += width;
    }
    cuts.push(sta1);
    let mut out: Vec<Column> = Vec::new();
    let mut d = datum;
    for w in cuts.windows(2) {
        if let Some((lo, hi)) = z_range(profiles, w[0], w[1]) {
            if lo < d - 1e-9 || hi > d + height + 1e-9 {
                d = auto_datum(lo, vgrid);
            }
        }
        match out.last_mut() {
            Some(c) if (c.datum - d).abs() < 1e-9 => c.s1 = w[1],
            _ => out.push(Column { s0: w[0], s1: w[1], datum: d }),
        }
    }
    out
}

impl Frame {
    pub fn new(a: &Alignment, profiles: &[ProfileData], v: &ProfileView) -> Self {
        // Only the profiles the view shows size it (`PROFILES=`).
        let profiles = &*v.shown(profiles);
        let (a0, a1) = (a.internal_start(), a.internal_start() + a.length);
        let (mut sta0, mut sta1) = (v.from.map_or(a0, |s| a.station_to_internal(s).clamp(a0, a1)), v.to.map_or(a1, |s| a.station_to_internal(s).clamp(a0, a1)));
        if sta1 < sta0 + 1e-6 {
            (sta0, sta1) = (a0, a1);
        }
        let (lo, hi) = z_range(profiles, sta0, sta1).unwrap_or((0.0, 10.0 * v.vgrid));
        // A grid line of margin below and above, at least 5 lines tall;
        // a set datum or height replaces its part of that.
        let datum = v.datum.unwrap_or(auto_datum(lo, v.vgrid));
        let top = match v.height {
            Some(h) => datum + h,
            None => (((hi + v.vgrid) / v.vgrid).ceil() * v.vgrid).max(datum + 5.0 * v.vgrid),
        };
        let columns = match (v.split, v.height) {
            (Some(w), Some(h)) if w > 0.0 => split_columns(profiles, sta0, sta1, w, h, datum, v.vgrid),
            _ => vec![Column { s0: sta0, s1: sta1, datum }],
        };
        let d0 = columns[0].datum;
        Self { sta0, sta1, datum: d0, top: d0 + (top - datum), columns }
    }

    /// The datum of the column holding `sta` (the right one at a step).
    pub fn datum_at(&self, sta: f64) -> f64 {
        self.columns.iter().rev().find(|c| sta >= c.s0 - 1e-9).unwrap_or(&self.columns[0]).datum
    }

    /// (station, elevation) of a drawing point.
    pub fn sta_z(&self, v: &ProfileView, x: f64, y: f64) -> (f64, f64) {
        let s = self.sta0 + (x - v.origin[0]);
        (s, self.datum_at(s) + (y - v.origin[1]) / v.vexag)
    }

    /// Drawing point of (station, elevation).
    pub fn xy(&self, v: &ProfileView, sta: f64, z: f64) -> (f64, f64) {
        self.xy_at(v, sta, z, self.datum_at(sta))
    }

    /// Drawing point of (station, elevation) in a column of datum `datum`.
    pub fn xy_at(&self, v: &ProfileView, sta: f64, z: f64, datum: f64) -> (f64, f64) {
        (v.origin[0] + (sta - self.sta0), v.origin[1] + (z - datum) * v.vexag)
    }
}

fn line(a: (f64, f64), b: (f64, f64), layer: &str) -> EntityType {
    let mut l = Line::from_points(Vector3::new(a.0, a.1, 0.0), Vector3::new(b.0, b.1, 0.0));
    l.common.layer = layer.into();
    EntityType::Line(l)
}

/// A grid line, in the view's own colour when it has one (`GRIDCOLOR=`),
/// else by layer.
fn grid_line(v: &ProfileView, a: (f64, f64), b: (f64, f64)) -> EntityType {
    let mut l = line(a, b, LAYER_PROF_GRID);
    if let (EntityType::Line(l), Some(c)) = (&mut l, v.grid_color) {
        l.common.color = ocs_plugin_api::host::codec::types::Color::from_index(c);
    }
    l
}

/// A minor grid line: on `C-PROF-GRID` in [`MINOR_GRID_COLOR`], whatever
/// the majors' colour.
fn minor_grid_line(a: (f64, f64), b: (f64, f64)) -> EntityType {
    let mut l = line(a, b, LAYER_PROF_GRID);
    if let EntityType::Line(l) = &mut l {
        l.common.color = ocs_plugin_api::host::codec::types::Color::from_index(MINOR_GRID_COLOR);
    }
    l
}

/// The multiples of `step` strictly between `lo` and `hi` that are not
/// multiples of `major`: where minor grid lines go.
pub fn minor_marks(lo: f64, hi: f64, step: f64, major: f64) -> Vec<f64> {
    let mut out = Vec::new();
    let mut k = (lo / step).floor() as i64 + 1;
    loop {
        let x = k as f64 * step;
        if x >= hi - 1e-6 {
            break;
        }
        if x > lo + 1e-6 && !is_multiple(x, major) {
            out.push(x);
        }
        k += 1;
    }
    out
}

fn text(s: String, at: (f64, f64), h: f64, ha: TextHorizontalAlignment, va: TextVerticalAlignment, layer: &str) -> EntityType {
    let p = Vector3::new(at.0, at.1, 0.0);
    let mut t = Text::with_value(s, p).with_height(h);
    t.horizontal_alignment = ha;
    t.vertical_alignment = va;
    t.alignment_point = Some(p);
    t.common.layer = layer.into();
    EntityType::Text(t)
}

/// Push a text unless it would land on one already kept in `space` — a text
/// of this view drawn before it, or one from elsewhere in the drawing.
fn push_text(space: &mut crate::plabel::TextSpace, out: &mut Vec<EntityType>, e: EntityType, gap: f64) {
    if let EntityType::Text(t) = &e {
        if !space.keep(t, gap) {
            return;
        }
    }
    out.push(e);
}

pub fn is_multiple(x: f64, step: f64) -> bool {
    let r = (x / step).round();
    (x - r * step).abs() < 1e-6
}

/// Smallest grid step a section or profile view may draw, in metres. A
/// smaller one (a typed `HGRID=`/`VGRID=` or a hand-edited view file)
/// would draw millions of grid lines; a centimetre is finer than any
/// drafting grid and still bounded.
pub const MIN_GRID: f64 = 0.01;

/// A profile design check marker in a view: a triangle 3 text heights
/// wide centred on the profile at the failure, and its notes under it, or
/// above it at a sag, where the PVI label stack goes down (C-PROF-LBL).
#[derive(Debug, Clone, PartialEq)]
pub struct CheckMarker {
    /// Top, bottom left, bottom right.
    pub triangle: [(f64, f64); 3],
    /// Centre of the first note: its top when below, its bottom when above.
    pub text_at: (f64, f64),
    /// Notes above the triangle, stacking up.
    pub above: bool,
    pub text: String,
}

/// Short note of a failure, as on the marker.
pub fn check_note(f: &ProfileCheckFailure) -> String {
    match f.kind {
        ProfileCheckKind::CrestK | ProfileCheckKind::SagK => format!("K < {:.1}", f.required),
        ProfileCheckKind::CurveLength => format!("L < {:.1}", f.required),
        ProfileCheckKind::NoCurve => "No VC".into(),
        ProfileCheckKind::MaxGrade => format!("G > {}%", f.required),
    }
}

/// Where a failure's marker goes in view `v`; `None` when the profile has
/// no elevation at that station.
pub fn check_marker(v: &ProfileView, frame: &Frame, profile: &Profile, f: &ProfileCheckFailure, above: bool, text_height: f64) -> Option<CheckMarker> {
    let z = profile.elevation_at(f.at)?;
    let (x, y) = frame.xy(v, f.at, z);
    let side = 3.0 * text_height;
    let (up, down) = (side / 3f64.sqrt(), side / (2.0 * 3f64.sqrt()));
    Some(CheckMarker {
        triangle: [(x, y + up), (x - side / 2.0, y - down), (x + side / 2.0, y - down)],
        text_at: if above { (x, y + up + text_height / 2.0) } else { (x, y - down - text_height / 2.0) },
        above,
        text: check_note(f),
    })
}

/// Markers on `C-PROF-CHECK` for the failures of each design profile.
pub fn check_markers(v: &ProfileView, a: &Alignment, profiles: &[ProfileData], failures: &[(String, Vec<ProfileCheckFailure>)], text_height: f64) -> Vec<EntityType> {
    use TextHorizontalAlignment as H;
    use TextVerticalAlignment as V;
    let frame = Frame::new(a, profiles, v);
    let mut out = Vec::new();
    let names: Vec<&str> = profiles.iter().map(|p| p.name.as_str()).collect();
    for (name, list) in failures {
        let Some(i) = find_stored(&names, name) else { continue };
        let pd = &profiles[i];
        let (Ok(prof), Ok(rows)) = (pd.profile(), civil_engine::profile::pvi_report(&pd.pvis)) else { continue };
        // One triangle per spot; several failures there stack their notes.
        let mut spots: Vec<(f64, Vec<&ProfileCheckFailure>)> = Vec::new();
        for f in list {
            match spots.iter_mut().find(|(at, _)| (at - f.at).abs() < 1e-6) {
                Some((_, fs)) => fs.push(f),
                None => spots.push((f.at, vec![f])),
            }
        }
        for (_, fs) in spots {
            // At a sag PVI the label stack goes down, so the notes go up.
            let above = fs[0].kind != ProfileCheckKind::MaxGrade && rows.get(fs[0].pvi).is_some_and(|r| !crate::plabel::stack_up(r));
            let Some(m) = check_marker(v, &frame, &prof, fs[0], above, text_height) else { continue };
            let mut pl = LwPolyline::new();
            for (x, y) in m.triangle {
                pl.add_point(Vector2::new(x, y));
            }
            pl.is_closed = true;
            pl.common.layer = LAYER_PROF_CHECK.into();
            out.push(EntityType::LwPolyline(pl));
            for (k, f) in fs.iter().enumerate() {
                let sign = if m.above { 1.0 } else { -1.0 };
                let at = (m.text_at.0, m.text_at.1 + sign * 1.5 * text_height * k as f64);
                out.push(text(check_note(f), at, text_height, H::Center, if m.above { V::Bottom } else { V::Top }, LAYER_PROF_CHECK));
            }
        }
    }
    out
}

/// Line weight of a split view's datum break (1/100 mm).
pub const BREAK_LINEWEIGHT: i16 = 50;

/// Decimals a step needs below a metre: 0.5 needs one, 0.25 needs two, so
/// a 0.25 m grid's 0.75 is not rounded to "0.8" (a line that is not drawn).
fn step_decimals(step: f64) -> usize {
    (1..=6).find(|&d| is_multiple(step, 10f64.powi(-(d as i32)))).unwrap_or(6)
}

/// Label of a grid line at `x` with step `step`. A step that isn't a whole
/// metre lands on fractions, which a whole-number label would misname
/// (`2.5` printed as `2` or `3`), so those print the decimals the step
/// itself needs; a value off the grid keeps two. Shared by section and
/// profile views.
pub fn grid_label(x: f64, step: f64) -> String {
    if !is_multiple(x, step.min(1.0)) {
        format!("{x:.2}")
    } else if step < 1.0 {
        // Trailing zeros name nothing: 0.50 is 0.5.
        let s = format!("{x:.prec$}", prec = step_decimals(step));
        let t = s.trim_end_matches('0').trim_end_matches('.');
        match t {
            "" | "-" | "-0" => "0".to_owned(),
            _ => t.to_owned(),
        }
    } else {
        format!("{x:.0}")
    }
}

/// Grid, labels, title and profiles of a view. A split view is drawn
/// column by column, each at its datum, with a heavier break line and the
/// new elevations where the datum steps. The drawing code uses the two
/// parts separately (its own entities and each profile's lines); this
/// joined list is for tests and measurements.
#[cfg(test)]
pub fn entities(v: &ProfileView, a: &Alignment, profiles: &[ProfileData], major_station: f64, text_height: f64) -> Vec<EntityType> {
    let profiles = &*v.shown(profiles);
    let f = Frame::new(a, profiles, v);
    let mut out = entities_without_profiles(v, a, profiles, major_station, crate::draw::StationFormat::default(), text_height, &f, &[]);
    // Profiles: surface ones on C-PROF-EG, designs on C-PROF-FG, clipped to
    // the grid, column by column.
    for p in profiles {
        out.extend(profile_entities(&f, v, p));
    }
    out
}

/// The stations of a view's vertical grid lines, both ends included.
fn grid_stations(v: &ProfileView, f: &Frame) -> Vec<f64> {
    let mut stations = vec![f.sta0];
    let step = v.h_major();
    let mut s = (f.sta0 / step).floor() * step + step;
    while s < f.sta1 - 1e-6 {
        stations.push(s);
        s += step;
    }
    stations.push(f.sta1);
    stations
}

/// The station labels, left to right: (text, x, y of the grid's foot).
fn station_labels(v: &ProfileView, a: &Alignment, f: &Frame, major_station: f64, fmt: crate::draw::StationFormat, stations: &[f64]) -> Vec<(String, f64, f64)> {
    // HMAJOR= labels every major line; STATICK= still picks its own.
    let label_every = v.sta_tick.or(v.hmajor.map(|_| v.h_major())).unwrap_or(major_station);
    let mut labels = Vec::new();
    for &s in stations {
        let end = (s - f.sta0).abs() < 1e-6 || (s - f.sta1).abs() < 1e-6;
        if is_multiple(s, label_every) || end {
            let bottom = f.xy_at(v, s, 0.0, 0.0);
            labels.push((fmt.with_decimals(0).format(a.internal_to_station(s)), bottom.0, bottom.1));
        }
    }
    labels
}

/// The row of each label (0 without STAGGER): a label goes on the first row
/// whose last label ends before it starts (width from the label face's
/// advances, [`crate::plabel::width`]).
fn label_rows(v: &ProfileView, h: f64, labels: &[(String, f64, f64)]) -> Vec<usize> {
    let mut row_ends: Vec<f64> = Vec::new();
    labels
        .iter()
        .map(|(label, x, _)| {
            if !v.stagger {
                return 0;
            }
            let half = crate::plabel::width(label, h) / 2.0;
            let r = row_ends.iter().position(|e| *e < x - half).unwrap_or(row_ends.len());
            if r == row_ends.len() {
                row_ends.push(0.0);
            }
            row_ends[r] = x + half + crate::plabel::LABEL_CLEAR * h;
            r
        })
        .collect()
}

/// The station labels of a view that keeps one row (STAGGER=off, the
/// default): a label that would strike the one kept before it is left out,
/// because there is no second row to put it on (#2378). The view's two ends
/// are labelled when they can both fit (HELP), so interior labels go first;
/// when even the ends cannot both fit, the end label stays. Widths come from
/// the label face's advances, like the rows.
fn one_row_labels(labels: Vec<(String, f64, f64)>, h: f64) -> Vec<(String, f64, f64)> {
    if labels.len() < 2 {
        return labels;
    }
    let half = |s: &str| crate::plabel::width(s, h) / 2.0;
    let gap = crate::plabel::LABEL_CLEAR * h;
    let (first, last) = (labels.first().unwrap(), labels.last().unwrap());
    if first.1 + half(&first.0) + gap > last.1 - half(&last.0) {
        // Too short for both ends: the end label marks where the view stops.
        return vec![last.clone()];
    }
    let last_start = last.1 - half(&last.0);
    let mut out = Vec::with_capacity(labels.len());
    out.push(first.clone());
    for label in &labels[1..labels.len() - 1] {
        let start = label.1 - half(&label.0);
        let clears_prev = out.last().map_or(true, |(prev, x, _)| start >= x + half(prev) + gap);
        if clears_prev && label.1 + half(&label.0) + gap <= last_start {
            out.push(label.clone());
        }
    }
    out.push(last.clone());
    out
}

/// How far below the grid's foot the station labels reach beyond the first
/// row: the bands move down by this, so the lowest row clears them. Zero
/// unless STAGGER used a second row.
pub fn label_extra_depth(v: &ProfileView, a: &Alignment, profiles: &[ProfileData], major_station: f64, fmt: crate::draw::StationFormat, h: f64) -> f64 {
    if !v.stagger {
        return 0.0;
    }
    let f = Frame::new(a, profiles, v);
    let labels = station_labels(v, a, &f, major_station, fmt, &grid_stations(v, &f));
    label_rows(v, h, &labels).into_iter().max().unwrap_or(0) as f64 * 1.5 * h
}

/// [`entities`] without the profiles themselves: the grid, its labels and
/// title, and the hatch. The drawing code gives these the view's `PVIEW`
/// tag and each profile's own lines a `PROFILE` tag.
pub fn entities_without_profiles(v: &ProfileView, a: &Alignment, profiles: &[ProfileData], major_station: f64, fmt: crate::draw::StationFormat, text_height: f64, f: &Frame, avoid: &[Text]) -> Vec<EntityType> {
    use TextHorizontalAlignment as H;
    use TextVerticalAlignment as V;
    let gh = f.top - f.datum;
    let h = v.text_height_or(text_height);
    let mut out = Vec::new();
    // Station labels, grid labels and the title keep clear of texts already
    // in the drawing (another profile view's included), like the labels the
    // view draws inside the grid.
    let gap = crate::plabel::LABEL_CLEAR * h;
    let mut space = crate::plabel::TextSpace::with_texts(avoid);
    let breaks: Vec<f64> = f.columns.iter().skip(1).map(|c| c.s0).collect();
    // Vertical lines at every grid station, plus both ends.
    let stations = grid_stations(v, f);
    let labels = station_labels(v, a, f, major_station, fmt, &stations);
    // STAGGER=on stacks overlapping labels; without it one row cannot hold
    // two labels on each other, so the later one is left out.
    let labels = if v.stagger { labels } else { one_row_labels(labels, h) };
    // Minor lines first, so the majors draw over them.
    if let Some(step) = v.h_minor() {
        for s in minor_marks(f.sta0, f.sta1, step, v.h_major()) {
            if !breaks.iter().any(|b| (b - s).abs() < 1e-6) {
                out.push(minor_grid_line(f.xy_at(v, s, 0.0, 0.0), f.xy_at(v, s, gh, 0.0)));
            }
        }
    }
    for &s in &stations {
        let (bottom, top) = (f.xy_at(v, s, 0.0, 0.0), f.xy_at(v, s, gh, 0.0));
        if !breaks.iter().any(|b| (b - s).abs() < 1e-6) {
            out.push(grid_line(v, bottom, top));
        }
    }
    let rows = label_rows(v, h, &labels);
    for ((label, x, y), row) in labels.into_iter().zip(rows) {
        push_text(&mut space, &mut out, text(label, (x, y - h - row as f64 * 1.5 * h), h, H::Center, V::Top, LAYER_PROF_TEXT), gap);
    }
    // Horizontal lines at every grid elevation and both edges (a set datum
    // or height needn't fall on the grid), labelled on both sides and right
    // of each datum break.
    let last = f.columns.len() - 1;
    for (i, c) in f.columns.iter().enumerate() {
        if i > 0 {
            let mut l = grid_line(v, f.xy_at(v, c.s0, 0.0, 0.0), f.xy_at(v, c.s0, gh, 0.0));
            if let EntityType::Line(ln) = &mut l {
                ln.common.line_weight = ocs_plugin_api::host::codec::types::LineWeight::Value(BREAK_LINEWEIGHT);
            }
            out.push(l);
        }
        if let Some(step) = v.v_minor() {
            for z in minor_marks(c.datum, c.datum + gh, step, v.v_major()) {
                out.push(minor_grid_line(f.xy_at(v, c.s0, z, c.datum), f.xy_at(v, c.s1, z, c.datum)));
            }
        }
        for z in grid_elevations(c.datum, c.datum + gh, v.v_major()) {
            let (l, r) = (f.xy_at(v, c.s0, z, c.datum), f.xy_at(v, c.s1, z, c.datum));
            out.push(grid_line(v, l, r));
            let label = grid_label(z, v.v_major());
            if v.elev_tick.is_some_and(|t| !is_multiple(z, t)) {
                continue;
            }
            if i == 0 {
                push_text(&mut space, &mut out, text(label.clone(), (l.0 - h, l.1), h, H::Right, V::Middle, LAYER_PROF_TEXT), gap);
            } else {
                push_text(&mut space, &mut out, text(label.clone(), (l.0 + h / 2.0, l.1), h, H::Left, V::Middle, LAYER_PROF_TEXT), gap);
            }
            if i == last {
                push_text(&mut space, &mut out, text(label, (r.0 + h, r.1), h, H::Left, V::Middle, LAYER_PROF_TEXT), gap);
            }
        }
    }
    let (tx, ty) = f.xy_at(v, (f.sta0 + f.sta1) / 2.0, gh, 0.0);
    push_text(&mut space, &mut out, text(v.title_text(), (tx, ty + 2.0 * h), 1.5 * h, H::Center, V::Bottom, LAYER_PROF_TEXT), gap);
    if v.hatch {
        out.extend(hatch(v, f, profiles));
    }
    out
}

/// The clipped polylines of one profile in a view: a surface profile on
/// `C-PROF-EG` in red, a design on `C-PROF-FG` in green (explicit colours,
/// [`EG_COLOR`], [`FG_COLOR`]), cut to each column's grid. The
/// view's drawing code gives each profile's lines its own tag (the
/// profile's name) so a click on one can show that profile.
pub fn profile_entities(f: &Frame, v: &ProfileView, p: &ProfileData) -> Vec<EntityType> {
    let Ok(prof) = p.profile() else { return Vec::new() };
    let (layer, color) = match p.source {
        Source::Surface { .. } => (LAYER_PROF_EG, EG_COLOR),
        Source::Layout => (LAYER_PROF_FG, FG_COLOR),
    };
    let gh = f.top - f.datum;
    let runs = prof.polylines(1.0);
    let mut out = Vec::new();
    for c in &f.columns {
        for run in runs.iter().flat_map(|r| clip_run(r, (c.s0, c.s1), (c.datum, c.datum + gh))) {
            let mut pl = LwPolyline::new();
            for (s, z) in run {
                let (x, y) = f.xy_at(v, s, z, c.datum);
                pl.add_point(Vector2::new(x, y));
            }
            pl.common.layer = layer.into();
            pl.common.color = ocs_plugin_api::host::codec::types::Color::from_index(color);
            out.push(EntityType::LwPolyline(pl));
        }
    }
    out
}

/// A COGO point projected onto a view: internal station, its elevation and
/// its label (`<number> <description>`).
#[derive(Debug, Clone, PartialEq)]
pub struct Projected {
    pub number: u32,
    pub sta: f64,
    pub z: f64,
    pub label: String,
}

/// Points projected onto a view, and how many were skipped and why.
#[derive(Debug, Default, PartialEq)]
pub struct Projection {
    pub placed: Vec<Projected>,
    /// Not beside the alignment (no perpendicular foot on it).
    pub off: usize,
    /// Beside it, but outside the view's station range.
    pub outside: usize,
    /// Without an elevation.
    pub no_z: usize,
}

/// Civil 3D's Project Objects to Profile View for COGO points: each point
/// stationed perpendicular to the alignment (as the stakeout report does)
/// and placed at its own elevation, if that station is in the view.
pub fn project_points<'a>(a: &Alignment, f: &Frame, points: impl IntoIterator<Item = &'a CogoPoint>, desc: impl Fn(&CogoPoint) -> String) -> Projection {
    let mut out = Projection::default();
    for k in crate::report::stakes(a, points) {
        let Some((sta, _)) = k.at else {
            out.off += 1;
            continue;
        };
        let s = a.station_to_internal(sta);
        if s < f.sta0 - 1e-6 || s > f.sta1 + 1e-6 {
            out.outside += 1;
            continue;
        }
        let Some(z) = k.point.elevation else {
            out.no_z += 1;
            continue;
        };
        let d = desc(k.point);
        let label = if d.is_empty() { k.point.number.to_string() } else { format!("{} {d}", k.point.number) };
        out.placed.push(Projected { number: k.point.number, sta: s, z, label });
    }
    out
}

/// An X marker (one text height across) at each projected point, with its
/// label to the right, on `C-PROF-PROJ`; at its column's datum on a split
/// view.
pub fn projection_entities(v: &ProfileView, f: &Frame, placed: &[Projected], text_height: f64) -> Vec<EntityType> {
    let r = text_height / 2.0;
    let mut out = Vec::new();
    for p in placed {
        let (x, y) = f.xy(v, p.sta, p.z);
        out.push(line((x - r, y - r), (x + r, y + r), LAYER_PROF_PROJ));
        out.push(line((x - r, y + r), (x + r, y - r), LAYER_PROF_PROJ));
        out.push(text(p.label.clone(), (x + r + text_height / 2.0, y), text_height, TextHorizontalAlignment::Left, TextVerticalAlignment::Middle, LAYER_PROF_PROJ));
    }
    out
}

/// Where another alignment crosses a view's: internal station on the
/// view's alignment, `'<alignment> <its station>'`, and the elevation of
/// its marked profile there (when it has one at that station).
#[derive(Debug, Clone, PartialEq)]
pub struct CrossMark {
    pub sta: f64,
    pub label: String,
    pub z: Option<f64>,
}

/// The crossings of `other` (named `name`) with the view's alignment `a`
/// inside the view, and how many fall outside its stations. `profile` is
/// `other`'s profile to mark, evaluated at `other`'s station.
pub fn cross_marks(a: &Alignment, f: &Frame, other: &Alignment, name: &str, fmt: crate::draw::StationFormat, profile: Option<&ProfileData>) -> civil_engine::Result<(Vec<CrossMark>, usize)> {
    let (mut marks, mut outside) = (Vec::new(), 0);
    for (sa, sb, _) in civil_engine::alignment::build::alignment_crossings(a, other)? {
        let s = a.station_to_internal(sa);
        if s < f.sta0 - 1e-6 || s > f.sta1 + 1e-6 {
            outside += 1;
            continue;
        }
        let z = profile.and_then(|p| p.profile().ok()?.elevation_at(other.station_to_internal(sb)));
        marks.push(CrossMark { sta: s, label: format!("{name} {}", fmt.format(sb)), z });
    }
    Ok((marks, outside))
}

/// Each crossing as a vertical line through the view's height with its
/// label up the left of it near the top, and with a marked profile, a
/// circle at its elevation (its column's datum on a split view) and
/// `EL <z>`; on `C-PROF-PROJ`.
pub fn crossing_entities(v: &ProfileView, f: &Frame, marks: &[CrossMark], text_height: f64) -> Vec<EntityType> {
    let h = text_height;
    let (y0, y1) = (v.origin[1], v.origin[1] + (f.top - f.datum) * v.vexag);
    let mut out = Vec::new();
    for m in marks {
        let x = v.origin[0] + (m.sta - f.sta0);
        out.push(line((x, y0), (x, y1), LAYER_PROF_PROJ));
        let mut t = text(m.label.clone(), (x - h / 4.0, y1 - h / 2.0), h, TextHorizontalAlignment::Right, TextVerticalAlignment::Bottom, LAYER_PROF_PROJ);
        if let EntityType::Text(t) = &mut t {
            t.rotation = std::f64::consts::FRAC_PI_2;
        }
        out.push(t);
        if let Some(z) = m.z {
            let (x, y) = f.xy(v, m.sta, z);
            let mut c = Circle::from_center_radius(Vector3::new(x, y, 0.0), h / 2.0);
            c.common.layer = LAYER_PROF_PROJ.into();
            out.push(EntityType::Circle(c));
            out.push(text(format!("EL {z:.3}"), (x + h, y), h, TextHorizontalAlignment::Left, TextVerticalAlignment::Middle, LAYER_PROF_PROJ));
        }
    }
    out
}

/// A drawing object to project onto a view (`RD_PROFILEPROJECT OBJ=`).
#[derive(Debug, Clone, PartialEq)]
pub enum ProjObject {
    /// A 3D polyline's vertices (northing, easting, elevation).
    Polyline(Vec<[f64; 3]>),
    /// A block reference: block name, insertion point (northing, easting,
    /// elevation) and its X/Y scale.
    Block { name: String, at: [f64; 3], scale: (f64, f64) },
}

impl ProjObject {
    /// The object an entity projects as: a 3D polyline (`Polyline3D`, or
    /// a `Polyline` with its vertices' z; closed ones back to the first
    /// vertex) or a block `Insert`; `None` for anything else.
    pub fn from_entity(e: &EntityType) -> Option<Self> {
        let (mut v, closed): (Vec<[f64; 3]>, bool) = match e {
            EntityType::Polyline3D(p) => (p.vertices.iter().map(|v| [v.position.y, v.position.x, v.position.z]).collect(), p.flags.closed),
            EntityType::Polyline(p) => (p.vertices.iter().map(|v| [v.location.y, v.location.x, v.location.z]).collect(), false),
            EntityType::Insert(i) => {
                let p = i.insert_point;
                return Some(Self::Block { name: i.block_name.clone(), at: [p.y, p.x, p.z], scale: (i.x_scale(), i.y_scale()) });
            }
            _ => return None,
        };
        if closed && v.len() > 2 {
            v.push(v[0]);
        }
        (v.len() >= 2).then_some(Self::Polyline(v))
    }
}

/// The feature lines `names` as objects to project (their 3D points, arcs
/// in chords), and how many are no longer in the project.
pub fn featureline_objects(dir: &std::path::Path, names: &[String]) -> (Vec<ProjObject>, usize) {
    let mut out = Vec::new();
    let mut missing = 0;
    for n in names {
        match civil_engine::featureline::find(dir, n) {
            Ok(fl) => out.push(ProjObject::Polyline(fl.points3d(0.05))),
            Err(_) => missing += 1,
        }
    }
    (out, missing)
}

/// A block placed on a view: its name, station (internal), elevation and
/// scale.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedBlock {
    pub name: String,
    pub sta: f64,
    pub z: f64,
    pub scale: (f64, f64),
}

/// Objects projected onto a view: polylines as runs of (station,
/// elevation), blocks, and how many objects placed nothing (none of their
/// vertices, or not their insertion point, beside the alignment and in
/// the view's stations).
#[derive(Debug, Default, PartialEq)]
pub struct ObjProjection {
    pub runs: Vec<Vec<(f64, f64)>>,
    pub blocks: Vec<PlacedBlock>,
    pub skipped: usize,
}

/// Civil 3D's Project Objects to Profile View for 3D polylines and
/// blocks: each vertex (or insertion point) stationed square to the
/// alignment, as points are, at its own elevation. A polyline is broken
/// where a vertex is not beside the alignment or outside the view's
/// stations: only segments between two placed vertices are kept.
pub fn project_objects(a: &Alignment, f: &Frame, objects: &[ProjObject]) -> ObjProjection {
    let at = |p: [f64; 3]| {
        let (sta, _) = crate::report::station_of(a, civil_engine::Point::new(p[0], p[1]))?;
        let s = a.station_to_internal(sta);
        (s >= f.sta0 - 1e-6 && s <= f.sta1 + 1e-6).then_some((s.clamp(f.sta0, f.sta1), p[2]))
    };
    let mut out = ObjProjection::default();
    for o in objects {
        match o {
            ProjObject::Polyline(v) => {
                let before = out.runs.len();
                let mut cur: Vec<(f64, f64)> = Vec::new();
                for p in v {
                    match at(*p) {
                        Some(q) => cur.push(q),
                        None => {
                            if cur.len() >= 2 {
                                out.runs.push(std::mem::take(&mut cur));
                            }
                            cur.clear();
                        }
                    }
                }
                if cur.len() >= 2 {
                    out.runs.push(cur);
                }
                if out.runs.len() == before {
                    out.skipped += 1;
                }
            }
            ProjObject::Block { name, at: p, scale } => match at(*p) {
                Some((sta, z)) => out.blocks.push(PlacedBlock { name: name.clone(), sta, z, scale: *scale }),
                None => out.skipped += 1,
            },
        }
    }
    out
}

/// Projected polylines (cut at a split view's columns, each part at its
/// column's datum), and each block inserted at its station and elevation
/// at its own scale with its name to the right; on `C-PROF-PROJ`.
pub fn object_entities(v: &ProfileView, f: &Frame, placed: &ObjProjection, text_height: f64) -> Vec<EntityType> {
    let mut out = Vec::new();
    for run in &placed.runs {
        for c in &f.columns {
            for part in clip_run(run, (c.s0, c.s1), (-1e9, 1e9)) {
                let mut pl = LwPolyline::new();
                for (s, z) in part {
                    let (x, y) = f.xy_at(v, s, z, c.datum);
                    pl.add_point(Vector2::new(x, y));
                }
                pl.common.layer = LAYER_PROF_PROJ.into();
                out.push(EntityType::LwPolyline(pl));
            }
        }
    }
    for b in &placed.blocks {
        let (x, y) = f.xy(v, b.sta, b.z);
        let mut i = Insert::new(b.name.clone(), Vector3::new(x, y, 0.0)).with_scale(b.scale.0, b.scale.1, 1.0);
        i.common.layer = LAYER_PROF_PROJ.into();
        out.push(EntityType::Insert(i));
        out.push(text(b.name.clone(), (x + text_height, y), text_height, TextHorizontalAlignment::Left, TextVerticalAlignment::Middle, LAYER_PROF_PROJ));
    }
    out
}

/// Civil 3D's Create Multiple Profile Views (`EVERY=`): `s0..s1` (internal
/// stations) cut into pieces of `every` metres, the last one shorter. A
/// remainder under 1 mm adds no view.
pub fn split_range(s0: f64, s1: f64, every: f64) -> Vec<(f64, f64)> {
    let n = ((s1 - s0 - 1e-3) / every).ceil().max(1.0) as usize;
    (0..n).map(|i| (s0 + i as f64 * every, if i + 1 == n { s1 } else { s0 + (i + 1) as f64 * every })).collect()
}

/// The views `EVERY=` makes from `base`: `'<name> 1'..'<name> n'` over
/// `base`'s station range (the whole alignment when unset), each with its
/// own `FROM=`/`TO=` and everything else (datum, height, bands) as `base`.
pub fn multiple_views(base: &ProfileView, a: &Alignment, every: f64) -> Vec<ProfileView> {
    let (a0, a1) = (a.internal_start(), a.internal_start() + a.length);
    let s0 = base.from.map_or(a0, |s| a.station_to_internal(s).clamp(a0, a1));
    let s1 = base.to.map_or(a1, |s| a.station_to_internal(s).clamp(a0, a1));
    split_range(s0, s1, every)
        .into_iter()
        .enumerate()
        .map(|(i, (f, t))| ProfileView {
            name: format!("{} {}", base.name, i + 1),
            from: Some(a.internal_to_station(f)),
            to: Some(a.internal_to_station(t)),
            ..base.clone()
        })
        .collect()
}

/// `k` when `name` is `'<base> <k>'` (case-insensitive), as `EVERY=` names them.
pub fn view_number(name: &str, base: &str) -> Option<usize> {
    let (head, k) = name.rsplit_once(' ')?;
    if !head.eq_ignore_ascii_case(base) || k.is_empty() || !k.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    k.parse().ok().filter(|k| *k > 0)
}

/// The saved view whose style a view named `name` takes over: the one
/// with that exact name (case-insensitive) or, when that is not saved,
/// the first `EVERY=` part (`'<name> k'`, lowest `k`).
pub fn style_source<'a>(views: &'a [ProfileView], name: &str) -> Option<&'a ProfileView> {
    views.iter().find(|o| o.name.eq_ignore_ascii_case(name)).or_else(|| {
        views
            .iter()
            .filter_map(|o| view_number(&o.name, name).map(|k| (k, o)))
            .min_by_key(|(k, _)| *k)
            .map(|(_, o)| o)
    })
}

/// Saved views `'<base> k'` with `k > n`: what a re-run with fewer views leaves behind.
pub fn leftover_views(views: &[ProfileView], base: &str, n: usize) -> Vec<String> {
    views.iter().filter(|v| view_number(&v.name, base).is_some_and(|k| k > n)).map(|v| v.name.clone()).collect()
}

/// Stack views downward: the first keeps its origin, each next one goes
/// `gap` drawing units below the previous one's full extent. `extent`
/// gives a view's (lowest, highest) drawing y, measured with its origin
/// at y = 0.
pub fn stack_views(views: &mut [ProfileView], gap: f64, mut extent: impl FnMut(&ProfileView) -> (f64, f64)) {
    let Some(first) = views.first() else { return };
    let (x, mut bottom) = (first.origin[0], first.origin[1]);
    for (i, v) in views.iter_mut().enumerate() {
        let probe = ProfileView { origin: [x, 0.0], ..v.clone() };
        let (lo, hi) = extent(&probe);
        if i > 0 {
            v.origin = [x, bottom - gap - hi];
        }
        bottom = v.origin[1] + lo;
    }
}

/// (lowest, highest) y of entities, texts measured from their alignment
/// point, height and rotation, with the width the label face's own
/// advances give them ([`crate::plabel::width`]).
pub fn y_extent(entities: &[EntityType]) -> Option<(f64, f64)> {
    use TextHorizontalAlignment as H;
    use TextVerticalAlignment as V;
    let (mut lo, mut hi) = (f64::MAX, f64::MIN);
    for e in entities {
        let ys: Vec<f64> = match e {
            EntityType::Text(t) => {
                let (w, h) = (crate::plabel::width(&t.value, t.height), t.height);
                let x0 = match t.horizontal_alignment {
                    H::Left => 0.0,
                    H::Right => -w,
                    _ => -w / 2.0,
                };
                let y0 = match t.vertical_alignment {
                    V::Baseline | V::Bottom => 0.0,
                    V::Middle => -h / 2.0,
                    V::Top => -h,
                };
                let at = t.alignment_point.unwrap_or(t.insertion_point);
                let (sin, cos) = t.rotation.sin_cos();
                [(x0, y0), (x0 + w, y0), (x0, y0 + h), (x0 + w, y0 + h)].iter().map(|(x, y)| at.y + x * sin + y * cos).collect()
            }
            _ => {
                let b = e.as_entity().bounding_box();
                vec![b.min.y, b.max.y]
            }
        };
        for y in ys.into_iter().filter(|y| y.is_finite()) {
            lo = lo.min(y);
            hi = hi.max(y);
        }
    }
    (lo <= hi).then_some((lo, hi))
}

/// Elevations of a grid's horizontal lines: `datum`, `top` and the
/// multiples of `step` between them.
pub fn grid_elevations(datum: f64, top: f64, step: f64) -> Vec<f64> {
    let mut out = vec![datum];
    let mut z = (datum / step).floor() * step + step;
    while z < top - 1e-6 {
        if z > datum + 1e-6 {
            out.push(z);
        }
        z += step;
    }
    if top > datum + 1e-6 {
        out.push(top);
    }
    out
}

/// The parts of polyline `run` (station, elevation) inside the box
/// `s` × `z`, with points added where it crosses the edges (Liang–Barsky
/// per segment). Parts of fewer than 2 points are dropped.
pub fn clip_run(run: &[(f64, f64)], s: (f64, f64), z: (f64, f64)) -> Vec<Vec<(f64, f64)>> {
    let mut out: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut cur: Vec<(f64, f64)> = Vec::new();
    for w in run.windows(2) {
        let (p, q) = (w[0], w[1]);
        let (dx, dy) = (q.0 - p.0, q.1 - p.1);
        let (mut t0, mut t1) = (0.0f64, 1.0f64);
        let mut keep = true;
        for (num, den) in [(p.0 - s.0, -dx), (s.1 - p.0, dx), (p.1 - z.0, -dy), (z.1 - p.1, dy)] {
            if den.abs() < 1e-15 {
                if num < -1e-9 {
                    keep = false;
                }
                continue;
            }
            // Inside the edge when `num - t·den >= 0`.
            let t = num / den;
            if den < 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
        }
        if !keep || t0 > t1 - 1e-12 {
            if cur.len() >= 2 {
                out.push(std::mem::take(&mut cur));
            }
            cur.clear();
            continue;
        }
        let at = |t: f64| (p.0 + dx * t, p.1 + dy * t);
        let (a, b) = (if t0 > 0.0 { at(t0) } else { p }, if t1 < 1.0 { at(t1) } else { q });
        if cur.last().is_none_or(|l| (l.0 - a.0).abs() > 1e-9 || (l.1 - a.1).abs() > 1e-9) {
            if cur.len() >= 2 {
                out.push(std::mem::take(&mut cur));
            }
            cur = vec![a];
        }
        cur.push(b);
        if t1 < 1.0 {
            out.push(std::mem::take(&mut cur));
        }
    }
    if cur.len() >= 2 {
        out.push(cur);
    }
    out.retain(|r| r.len() >= 2);
    out
}

/// Cut (`true`: EG above FG) and fill areas between `eg` and `fg` from
/// station `s.0` to `s.1`, clipped to elevations `z`, as closed outlines
/// of (station, elevation). Both profiles are taken as the straight
/// pieces they are drawn with; gaps in either break the areas.
pub fn hatch_areas(eg: &Profile, fg: &Profile, s: (f64, f64), z: (f64, f64)) -> Vec<(bool, Vec<(f64, f64)>)> {
    type Run = Option<(bool, Vec<(f64, f64, f64)>)>;
    fn flush(cur: &mut Run, out: &mut Vec<(bool, Vec<(f64, f64)>)>, z: (f64, f64)) {
        let Some((cut, pts)) = cur.take() else { return };
        let mut ring: Vec<(f64, f64)> = pts.iter().map(|q| (q.0, q.1.clamp(z.0, z.1))).collect();
        ring.extend(pts.iter().rev().map(|q| (q.0, q.2.clamp(z.0, z.1))));
        let area: f64 = (0..ring.len()).map(|i| ring[i].0 * ring[(i + 1) % ring.len()].1 - ring[(i + 1) % ring.len()].0 * ring[i].1).sum();
        if area.abs() > 1e-9 {
            out.push((cut, ring));
        }
    }
    let mut ss = vec![s.0, s.1];
    for p in [eg, fg] {
        let gaps = p.gaps.iter().flat_map(|g| [g[0], g[1]]);
        ss.extend(p.polylines(1.0).concat().into_iter().map(|q| q.0).chain(gaps).filter(|x| *x > s.0 && *x < s.1));
    }
    ss.sort_by(f64::total_cmp);
    ss.dedup_by(|b, a| (*b - *a).abs() < 1e-9);
    let at = |x: f64| Some((eg.elevation_at(x)?, fg.elevation_at(x)?));
    let mut out = Vec::new();
    let mut cur: Run = None;
    for w in ss.windows(2) {
        let (a, b) = (w[0], w[1]);
        let (Some((ea, fa)), Some((eb, fb)), Some(_)) = (at(a), at(b), at((a + b) / 2.0)) else {
            flush(&mut cur, &mut out, z);
            continue;
        };
        // Split where EG and FG cross, and where either crosses an edge.
        let mut ts = vec![0.0, 1.0];
        let mut cross = |u0: f64, u1: f64| {
            if (u0 > 0.0) != (u1 > 0.0) && u0 != u1 {
                let t = u0 / (u0 - u1);
                if t > 1e-12 && t < 1.0 - 1e-12 {
                    ts.push(t);
                }
            }
        };
        cross(ea - fa, eb - fb);
        for e in [z.0, z.1] {
            cross(ea - e, eb - e);
            cross(fa - e, fb - e);
        }
        ts.sort_by(f64::total_cmp);
        let pt = |t: f64| (a + (b - a) * t, ea + (eb - ea) * t, fa + (fb - fa) * t);
        for tw in ts.windows(2) {
            let (p, q, m) = (pt(tw[0]), pt(tw[1]), pt((tw[0] + tw[1]) / 2.0));
            let d = m.1 - m.2;
            // No area: EG on FG, or both above or below the view.
            if d.abs() < 1e-9 || m.1.min(m.2) >= z.1 || m.1.max(m.2) <= z.0 {
                flush(&mut cur, &mut out, z);
                continue;
            }
            match &mut cur {
                Some((c, pts)) if *c == (d > 0.0) => pts.push(q),
                _ => {
                    flush(&mut cur, &mut out, z);
                    cur = Some((d > 0.0, vec![p, q]));
                }
            }
        }
    }
    flush(&mut cur, &mut out, z);
    out
}

/// Solid hatches of a view's cut and fill, between the band's surface and
/// layout profiles (the first of each when it has no band).
fn hatch(v: &ProfileView, f: &Frame, profiles: &[ProfileData]) -> Vec<EntityType> {
    let pick = ProfileView { band: if v.band == Band::Off { Band::Auto } else { v.band.clone() }, ..v.clone() };
    let Some((Some(eg), Some(fg))) = crate::plabel::band_profiles(&pick, profiles) else { return Vec::new() };
    let (Ok(eg), Ok(fg)) = (eg.profile(), fg.profile()) else { return Vec::new() };
    let gh = f.top - f.datum;
    f.columns
        .iter()
        .flat_map(|c| hatch_areas(&eg, &fg, (c.s0, c.s1), (c.datum, c.datum + gh)).into_iter().map(move |a| (c.datum, a)))
        .map(|(datum, (cut, ring))| {
            let pts: Vec<Vector2> = ring.iter().map(|&(s, z)| f.xy_at(v, s, z, datum)).map(|(x, y)| Vector2::new(x, y)).collect();
            let color = ocs_plugin_api::host::codec::types::Color::from_index(if cut { CUT_COLOR } else { FILL_COLOR });
            crate::draw::solid_hatch(&pts, color, LAYER_PROF_HATCH)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::AlignmentData;
    use civil_engine::profile::Pvi;
    use civil_engine::Point;

    /// A 400 m alignment from 1+000; EG flat at 100, FG from 98 to 102
    /// (cut first, crossing EG at 1+200, then fill).
    fn setup() -> (Alignment, Vec<ProfileData>) {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 400.0), None)];
        let a = Alignment::new(&AlignmentData { sta_start: Some(1000.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let pd = |name: &str, source: Source, pvis: Vec<Pvi>| ProfileData { name: name.into(), alignment: "A".into(), desc: None, source, pvis, gaps: vec![], offset_of: None, superimposed_of: None };
        let eg = pd("EG", Source::Surface { surface: "S".into(), offset: 0.0 }, vec![Pvi::new(1000.0, 100.0), Pvi::new(1400.0, 100.0)]);
        let fg = pd("FG", Source::Layout, vec![Pvi::new(1000.0, 98.0), Pvi::new(1400.0, 102.0)]);
        (a, vec![eg, fg])
    }

    fn area(r: &[(f64, f64)]) -> f64 {
        (0..r.len()).map(|i| r[i].0 * r[(i + 1) % r.len()].1 - r[(i + 1) % r.len()].0 * r[i].1).sum::<f64>().abs() / 2.0
    }

    #[test]
    fn frame_options() {
        let (a, ps) = setup();
        let mut v = ProfileView::new("V", "A", [0.0, 0.0]);
        let f = Frame::new(&a, &ps, &v);
        assert_eq!((f.sta0, f.sta1, f.datum, f.top), (1000.0, 1400.0, 97.0, 103.0));
        // A part view holds no PVI: its height comes from the drawn points.
        v.from = Some(1100.0);
        v.to = Some(1300.0);
        let f = Frame::new(&a, &ps, &v);
        assert_eq!((f.sta0, f.sta1, f.datum), (1100.0, 1300.0, 98.0));
        assert_eq!(f.top, 103.0, "at least 5 grid lines tall");
        // Off the alignment clamps; reversed falls back to the whole.
        v.to = Some(9000.0);
        assert_eq!(Frame::new(&a, &ps, &v).sta1, 1400.0);
        v.from = Some(1300.0);
        v.to = Some(1200.0);
        assert_eq!((Frame::new(&a, &ps, &v).sta0, Frame::new(&a, &ps, &v).sta1), (1000.0, 1400.0));
        v.from = None;
        v.to = None;
        v.datum = Some(99.5);
        let f = Frame::new(&a, &ps, &v);
        assert_eq!((f.datum, f.top), (99.5, 104.5));
        v.height = Some(2.0);
        assert_eq!(Frame::new(&a, &ps, &v).top, 101.5);
        v.datum = None;
        assert_eq!((Frame::new(&a, &ps, &v).datum, Frame::new(&a, &ps, &v).top), (97.0, 99.0));
        assert_eq!(grid_elevations(99.5, 101.5, 1.0), [99.5, 100.0, 101.0, 101.5]);
        assert_eq!(grid_elevations(97.0, 100.0, 1.0), [97.0, 98.0, 99.0, 100.0]);
        // Defaults stay out of the saved JSON; old files read back.
        let j = serde_json::to_string(&ProfileView::new("V", "A", [0.0, 0.0])).unwrap();
        assert!(!j.contains("from") && !j.contains("datum") && !j.contains("hatch") && !j.contains("split"), "{j}");
        assert!(!j.contains("title") && !j.contains("gridColor") && !j.contains("textHeight"), "{j}");
        assert_eq!(serde_json::from_str::<ProfileView>(&j).unwrap(), ProfileView::new("V", "A", [0.0, 0.0]));
        // A file from before the style existed still loads.
        let old = ProfileView::new("V", "A", [0.0, 0.0]);
        assert_eq!(serde_json::from_str::<ProfileView>(r#"{"name":"V","alignment":"A","origin":[0.0,0.0]}"#).unwrap(), old);
    }

    /// RD_PROFVIEWSTYLE: the title, grid colour and text height are the
    /// view's, and the defaults draw as before.
    #[test]
    fn the_views_own_style_draws_title_colour_and_text_height() {
        use ocs_plugin_api::host::codec::types::Color;
        let (a, ps) = setup();
        let texts = |es: &[EntityType]| -> Vec<(String, f64)> {
            es.iter().filter_map(|e| if let EntityType::Text(t) = e { Some((t.value.clone(), t.height)) } else { None }).collect()
        };
        let grid_colors = |es: &[EntityType]| -> Vec<Color> {
            es.iter()
                .filter_map(|e| match e {
                    EntityType::Line(l) if l.common.layer == LAYER_PROF_GRID => Some(l.common.color),
                    _ => None,
                })
                .collect()
        };
        let mut v = ProfileView::new("V", "A", [0.0, 0.0]);
        let es = entities(&v, &a, &ps, 100.0, 2.0);
        assert!(texts(&es).contains(&("A (vertical scale ×10)".into(), 3.0)), "the default title");
        assert!(grid_colors(&es).iter().all(|c| *c == Color::ByLayer), "grid colour by layer");
        assert!(texts(&es).iter().filter(|(_, h)| *h != 3.0).all(|(_, h)| (*h - 2.0).abs() < 1e-9), "the label set's height");

        v.title = Some("Route Profile".into());
        v.grid_color = Some(3);
        v.text_height = Some(5.0);
        let es = entities(&v, &a, &ps, 100.0, 2.0);
        let ts = texts(&es);
        assert!(ts.contains(&("Route Profile".into(), 7.5)), "the title at 1.5 text heights: {ts:?}");
        assert!(!ts.iter().any(|(s, _)| s.contains("vertical scale")), "the default title is replaced");
        assert!(ts.iter().filter(|(_, h)| *h != 7.5).all(|(_, h)| (*h - 5.0).abs() < 1e-9), "TEXT= is the view's height: {ts:?}");
        assert!(grid_colors(&es).iter().all(|c| *c == Color::Index(3)), "GRIDCOLOR colours the grid");
        // The profiles keep their own colours: EG red, FG green.
        assert!(es.iter().filter_map(|e| if let EntityType::LwPolyline(p) = e { Some(p) } else { None }).all(|p| p.common.color
            == Color::from_index(if p.common.layer == LAYER_PROF_EG { EG_COLOR } else { FG_COLOR })));
        // The style saves with the view and reads back.
        let j = serde_json::to_string(&v).unwrap();
        assert!(j.contains("\"title\":\"Route Profile\"") && j.contains("\"gridColor\":3") && j.contains("\"textHeight\":5"), "{j}");
        assert_eq!(serde_json::from_str::<ProfileView>(&j).unwrap(), v);
    }

    /// EG lines red and FG lines green on the entity, whatever the layer's
    /// colour, in every column of a split view.
    #[test]
    fn profile_lines_are_red_and_green() {
        use ocs_plugin_api::host::codec::types::Color;
        let (a, ps) = setup();
        for split in [None, Some(100.0)] {
            let mut v = ProfileView::new("V", "A", [0.0, 0.0]);
            (v.height, v.split) = (Some(10.0), split);
            let f = Frame::new(&a, &ps, &v);
            let eg = profile_entities(&f, &v, &ps[0]);
            let fg = profile_entities(&f, &v, &ps[1]);
            assert!(!eg.is_empty() && !fg.is_empty());
            let colors = |es: &[EntityType], layer: &str| es.iter().all(|e| matches!(e, EntityType::LwPolyline(p) if p.common.layer == layer));
            assert!(colors(&eg, LAYER_PROF_EG) && colors(&fg, LAYER_PROF_FG));
            let c = |es: &[EntityType]| es.iter().map(|e| if let EntityType::LwPolyline(p) = e { p.common.color } else { unreachable!() }).collect::<Vec<_>>();
            assert!(c(&eg).iter().all(|x| *x == Color::Index(1)), "EG red: {:?}", c(&eg));
            assert!(c(&fg).iter().all(|x| *x == Color::Index(3)), "FG green: {:?}", c(&fg));
        }
    }

    /// HMAJOR/HMINOR/VMAJOR/VMINOR: majors drawn and labelled as the grid
    /// was, minors between them in light grey without labels; without the
    /// options the view draws exactly as before.
    #[test]
    fn major_and_minor_grid() {
        use ocs_plugin_api::host::codec::types::Color;
        let (a, ps) = setup();
        let lines = |es: &[EntityType]| -> Vec<((f64, f64), (f64, f64), Color)> {
            es.iter()
                .filter_map(|e| match e {
                    EntityType::Line(l) if l.common.layer == LAYER_PROF_GRID => Some(((l.start.x, l.start.y), (l.end.x, l.end.y), l.common.color)),
                    _ => None,
                })
                .collect()
        };
        let texts = |es: &[EntityType]| -> Vec<String> { es.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t.value.clone()) } else { None }).collect() };
        let mut v = ProfileView::new("V", "A", [0.0, 0.0]);
        (v.datum, v.height) = (Some(95.0), Some(10.0));
        let base = entities(&v, &a, &ps, 100.0, 1.0);
        // Majors equal to the grid and no minors: the same drawing.
        let mut same = v.clone();
        (same.hmajor, same.vmajor) = (Some(v.hgrid), Some(v.vgrid));
        // Only the station labels may differ (HMAJOR labels every major line).
        assert_eq!(lines(&entities(&same, &a, &ps, 100.0, 1.0)), lines(&base));
        same.hmajor = None;
        assert_eq!(entities(&same, &a, &ps, 100.0, 1.0), base, "VMAJOR=VGRID draws as before");
        // A minor at or above its major is not drawn (a hand edit).
        same.vminor = Some(1.0);
        same.hminor = Some(25.0);
        assert_eq!(entities(&same, &a, &ps, 100.0, 1.0), base, "a minor not below the major draws nothing");

        // HMAJOR=50 HMINOR=10, VMAJOR=5 VMINOR=1 on 1+000..1+400, 95..105.
        (v.hmajor, v.hminor, v.vmajor, v.vminor) = (Some(50.0), Some(10.0), Some(5.0), Some(1.0));
        let es = entities(&v, &a, &ps, 100.0, 1.0);
        let ls = lines(&es);
        let vertical: Vec<_> = ls.iter().filter(|(p, q, _)| (p.0 - q.0).abs() < 1e-9).collect();
        let horizontal: Vec<_> = ls.iter().filter(|(p, q, _)| (p.1 - q.1).abs() < 1e-9).collect();
        let minor = Color::from_index(MINOR_GRID_COLOR);
        // Majors: 1000, 1050 .. 1400 (9); minors: 40 multiples of 10 less those.
        assert_eq!(vertical.iter().filter(|l| l.2 == Color::ByLayer).count(), 9);
        assert_eq!(vertical.iter().filter(|l| l.2 == minor).count(), 39 - 7);
        // Majors 95, 100, 105; minors 96..99, 101..104.
        assert_eq!(horizontal.iter().filter(|l| l.2 == Color::ByLayer).count(), 3);
        assert_eq!(horizontal.iter().filter(|l| l.2 == minor).count(), 8);
        // Minor lines never sit on a major.
        for m in vertical.iter().filter(|l| l.2 == minor) {
            assert!(!vertical.iter().any(|l| l.2 != minor && (l.0 .0 - m.0 .0).abs() < 1e-9));
        }
        // Labels: every major elevation both sides, no minor one; every
        // major station (HMAJOR labels its lines, not the label set's 100).
        let ts = texts(&es);
        for z in ["95", "100", "105"] {
            assert_eq!(ts.iter().filter(|t| *t == z).count(), 2, "{z} both sides: {ts:?}");
        }
        assert!(!ts.iter().any(|t| ["96", "97", "98", "99", "101", "104"].contains(&t.as_str())), "no minor labels: {ts:?}");
        for s in ["1+000", "1+050", "1+100", "1+150", "1+350", "1+400"] {
            assert!(ts.contains(&s.to_owned()), "{s}: {ts:?}");
        }
        assert!(!ts.contains(&"1+010".to_owned()), "no minor station label");
        // STATICK= still picks the labels; ELEVTICK= still filters the majors.
        (v.sta_tick, v.elev_tick) = (Some(100.0), Some(10.0));
        let ts = texts(&entities(&v, &a, &ps, 100.0, 1.0));
        assert!(!ts.contains(&"1+050".to_owned()) && ts.contains(&"1+100".to_owned()), "{ts:?}");
        assert!(ts.iter().filter(|t| *t == "100").count() == 2 && !ts.contains(&"95".to_owned()), "{ts:?}");
        // A major that is not a multiple of the minor: each from 0.
        assert_eq!(minor_marks(0.0, 20.0, 3.0, 5.0), vec![3.0, 6.0, 9.0, 12.0, 18.0]);
        // Saved with the view and read back; an old file reads as unset.
        let j = serde_json::to_string(&v).unwrap();
        assert!(j.contains("\"hmajor\":50.0") && j.contains("\"vminor\":1.0"), "{j}");
        assert_eq!(serde_json::from_str::<ProfileView>(&j).unwrap(), v);
        assert!(!serde_json::to_string(&ProfileView::new("V", "A", [0.0, 0.0])).unwrap().contains("major"));
        // A hand-edited zero minor is not drawable.
        v.hminor = Some(0.0);
        assert!(!v.drawable());
    }

    /// One-row station labels: the ends stay, an interior label that would
    /// strike a kept one is left out, and a view too short for both ends
    /// keeps the end (#2378).
    #[test]
    fn one_row_station_labels_thin_cleanly() {
        let l = |s: &str, x: f64| (s.to_owned(), x, 0.0);
        let four = vec![l("0+000", 0.0), l("0+010", 10.0), l("0+020", 20.0), l("0+030", 30.0)];
        // Text 5: "0+000" is 20.4 wide, so only the two ends fit.
        let kept = one_row_labels(four.clone(), 5.0);
        assert_eq!(kept.iter().map(|(s, _, _)| s.as_str()).collect::<Vec<_>>(), ["0+000", "0+030"]);
        // Text 1: every 10 m fits on one row.
        assert_eq!(one_row_labels(four.clone(), 1.0).len(), 4);
        // A view too short for both ends: the end label stays.
        let short = vec![l("0+000", 0.0), l("0+010", 10.0)];
        let kept = one_row_labels(short, 5.0);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].0, "0+010");
        // Nothing to thin.
        assert!(one_row_labels(Vec::new(), 5.0).is_empty());
        assert_eq!(one_row_labels(vec![l("0+000", 0.0)], 5.0).len(), 1);
    }

    /// STATICK=, ELEVTICK=, STAGGER=: label spacing and stacked rows; the
    /// defaults draw as before.
    #[test]
    fn tick_spacing_and_stagger() {
        let (a, ps) = setup();
        let at = |es: &[EntityType], pred: &dyn Fn(&str) -> bool| -> Vec<(String, f64, f64)> {
            es.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t) } else { None }).filter(|t| pred(&t.value)).map(|t| (t.value.clone(), t.insertion_point.x, t.insertion_point.y)).collect()
        };
        let sta = |s: &str| s.contains('+');
        let mut v = ProfileView::new("V", "A", [0.0, 0.0]);
        let base = entities(&v, &a, &ps, 10.0, 5.0);
        // Defaults, one row: every 10 m at text 5 is too dense for all the
        // labels, so the ones that would strike a kept label are left out;
        // no two kept labels overlap, and both ends stay labelled (#2378).
        let l0 = at(&base, &sta);
        assert!(l0.len() > 10, "some labels kept: {l0:?}");
        assert!(l0.iter().all(|t| (t.2 - l0[0].2).abs() < 1e-9), "one row: {l0:?}");
        let mut widths: Vec<(f64, f64)> = l0.iter().map(|(s, x, _)| (*x, crate::plabel::width(s, 5.0))).collect();
        widths.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        assert!(widths.windows(2).all(|w| w[1].0 - w[0].0 >= (w[0].1 + w[1].1) / 2.0), "no two kept labels overlap: {l0:?}");
        assert_eq!((l0.first().unwrap().0.as_str(), l0.last().unwrap().0.as_str()), ("1+000", "1+400"), "both ends: {l0:?}");
        // Same as before the options existed.
        let mut same = v.clone();
        (same.sta_tick, same.elev_tick, same.stagger) = (None, None, false);
        assert_eq!(entities(&same, &a, &ps, 10.0, 5.0), base);

        // STATICK=100 labels the hundreds and both ends only.
        v.sta_tick = Some(100.0);
        let l1 = at(&entities(&v, &a, &ps, 10.0, 5.0), &sta);
        assert_eq!(l1.len(), 5, "1+000 1+100 1+200 1+300 1+400: {l1:?}");
        v.sta_tick = None;

        // ELEVTICK=2: grid lines stay, labels only at even elevations.
        let elev = |es: &[EntityType]| at(es, &|s| !s.contains('+') && s.parse::<f64>().is_ok());
        let e0 = elev(&base).len();
        v.elev_tick = Some(2.0);
        let es = entities(&v, &a, &ps, 10.0, 5.0);
        let e1 = elev(&es);
        assert!(!e1.is_empty() && e1.len() < e0 && e1.iter().all(|t| (t.0.parse::<f64>().unwrap() / 2.0).fract() == 0.0), "{e1:?}");
        assert_eq!(es.iter().filter(|e| matches!(e, EntityType::Line(_))).count(), base.iter().filter(|e| matches!(e, EntityType::Line(_))).count(), "grid lines unchanged");
        v.elev_tick = None;

        // STAGGER=on: every station label is kept, stacked so none on one
        // row overlaps.
        v.stagger = true;
        let l2 = at(&entities(&v, &a, &ps, 10.0, 5.0), &sta);
        assert_eq!(l2.len(), 41, "no label lost: {l2:?}");
        assert!(l2.len() > l0.len(), "stagger keeps the ones the one row dropped");
        let mut rows: Vec<f64> = l2.iter().map(|t| t.2).collect();
        rows.sort_by(|a, b| a.partial_cmp(b).unwrap());
        rows.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        assert!(rows.len() >= 2, "stacked: {rows:?}");
        for r in &rows {
            let mut xs: Vec<f64> = l2.iter().filter(|t| (t.2 - r).abs() < 1e-9).map(|t| t.1).collect();
            xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
            assert!(xs.windows(2).all(|w| w[1] - w[0] >= crate::plabel::width("0+100", 5.0)), "row {r} overlaps: {xs:?}");
        }
        // Labels that fit stay on one row.
        let roomy = entities(&v, &a, &ps, 10.0, 1.0);
        let l3 = at(&roomy, &sta);
        assert!(l3.iter().all(|t| (t.2 - l3[0].2).abs() < 1e-9));
        // Saved with the view, absent when default.
        v.sta_tick = Some(50.0);
        v.elev_tick = Some(2.0);
        let j = serde_json::to_string(&v).unwrap();
        assert!(j.contains("\"staTick\":50") && j.contains("\"elevTick\":2") && j.contains("\"stagger\":true"), "{j}");
        assert_eq!(serde_json::from_str::<ProfileView>(&j).unwrap(), v);
        let d = serde_json::to_string(&ProfileView::new("V", "A", [0.0, 0.0])).unwrap();
        assert!(!d.contains("Tick") && !d.contains("stagger"), "{d}");
    }

    /// Staggered station labels never run into the bands under the grid, and
    /// a view with no stagger draws its bands where it always did.
    #[test]
    fn stagger_rows_clear_the_bands() {
        let (a, ps) = setup();
        let h = 5.0;
        let mut v = ProfileView::new("V", "A", [0.0, 0.0]);
        let band_top = |v: &ProfileView| {
            let b = crate::plabel::band(v, &a, &ps, 10.0, crate::draw::StationFormat::default(), h, &[]);
            assert!(!b.is_empty());
            y_extent(&b).unwrap().1
        };
        let label_foot = |v: &ProfileView| {
            let es = entities(v, &a, &ps, 10.0, h);
            es.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t) } else { None }).filter(|t| t.value.contains('+')).map(|t| t.insertion_point.y - h).fold(f64::MAX, f64::min)
        };
        let plain_top = band_top(&v);
        assert!(plain_top <= label_foot(&v) + 1e-9);
        v.stagger = true;
        let (top, foot) = (band_top(&v), label_foot(&v));
        assert!(foot < label_foot(&ProfileView::new("V", "A", [0.0, 0.0])), "stagger uses more rows");
        assert!(top < foot, "band top {top} must clear the lowest label {foot}");
        assert!(top < plain_top, "bands moved down");
        // Labels that fit on one row move nothing.
        let mut roomy = ProfileView::new("V", "A", [0.0, 0.0]);
        roomy.stagger = true;
        let before = crate::plabel::band(&ProfileView::new("V", "A", [0.0, 0.0]), &a, &ps, 10.0, crate::draw::StationFormat::default(), 1.0, &[]);
        assert_eq!(crate::plabel::band(&roomy, &a, &ps, 10.0, crate::draw::StationFormat::default(), 1.0, &[]), before);
    }

    /// EVERY=: ranges, names, leftovers and the downward stack.
    #[test]
    fn multiple_views_split_name_stack() {
        assert_eq!(split_range(0.0, 1000.0, 300.0), [(0.0, 300.0), (300.0, 600.0), (600.0, 900.0), (900.0, 1000.0)]);
        assert_eq!(split_range(0.0, 900.0, 300.0).len(), 3, "exact fit: no empty view");
        assert_eq!(split_range(0.0, 900.0005, 300.0).len(), 3, "under 1 mm left: no extra view");
        assert_eq!(split_range(0.0, 900.002, 300.0).len(), 4);
        assert_eq!(split_range(0.0, 100.0, 300.0), [(0.0, 100.0)]);
        // The 400 m alignment from 1+000, whole and from FROM=/TO=, in displayed stations.
        let (a, ps) = setup();
        let mut base = ProfileView::new("Main", "A", [50.0, 20.0]);
        base.datum = Some(90.0);
        let vs = multiple_views(&base, &a, 150.0);
        let got: Vec<_> = vs.iter().map(|v| (v.name.as_str(), v.from.unwrap(), v.to.unwrap())).collect();
        assert_eq!(got, [("Main 1", 1000.0, 1150.0), ("Main 2", 1150.0, 1300.0), ("Main 3", 1300.0, 1400.0)]);
        assert!(vs.iter().all(|v| v.datum == Some(90.0) && v.height.is_none()), "DATUM= carries over");
        base.from = Some(1100.0);
        base.to = Some(9000.0);
        let got: Vec<_> = multiple_views(&base, &a, 150.0).iter().map(|v| (v.from.unwrap(), v.to.unwrap())).collect();
        assert_eq!(got, [(1100.0, 1250.0), (1250.0, 1400.0)]);
        // Each view its own auto height: FG climbs 98 → 102 along the alignment.
        base = ProfileView::new("Main", "A", [0.0, 0.0]);
        let vs = multiple_views(&base, &a, 200.0);
        let (f1, f2) = (Frame::new(&a, &ps, &vs[0]), Frame::new(&a, &ps, &vs[1]));
        assert_eq!((f1.sta0, f1.sta1, f2.sta0, f2.sta1), (1000.0, 1200.0, 1200.0, 1400.0));
        assert!(f1.datum < f2.datum, "{} {}", f1.datum, f2.datum);
        // Leftovers: numbered views of this base beyond the new count only.
        assert_eq!(view_number("Main 3", "main"), Some(3));
        assert_eq!(view_number("Main 3a", "Main"), None);
        assert_eq!(view_number("Main", "Main"), None);
        assert_eq!(view_number("Main Side 2", "Main"), None);
        assert_eq!(view_number("Main 0", "Main"), None);
        let saved: Vec<_> = ["Main", "Main 1", "Main 2", "Main 3", "Main 4", "Other 5", "Main Side 4"].iter().map(|n| ProfileView::new(n, "A", [0.0, 0.0])).collect();
        assert_eq!(leftover_views(&saved, "Main", 2), ["Main 3", "Main 4"]);
        assert!(leftover_views(&saved, "Main", 4).is_empty());
        // Stack: each view 10 below the previous one's full extent.
        let mut vs = multiple_views(&ProfileView::new("Main", "A", [50.0, 20.0]), &a, 150.0);
        stack_views(&mut vs, 10.0, |v| {
            assert_eq!(v.origin, [50.0, 0.0]);
            if v.name == "Main 2" { (-30.0, 80.0) } else { (-25.0, 60.0) }
        });
        // Main 1 bottom: 20 - 25 = -5; Main 2 top at -15 → origin -95, bottom -125; Main 3 top -135 → -195.
        assert_eq!(vs.iter().map(|v| v.origin).collect::<Vec<_>>(), [[50.0, 20.0], [50.0, -95.0], [50.0, -195.0]]);
        // The real extent takes in the bands under the grid and the title above it.
        let v = ProfileView::new("Main", "A", [0.0, 0.0]);
        let mut es = entities(&v, &a, &ps, 100.0, 2.0);
        es.extend(crate::plabel::band(&v, &a, &ps, 100.0, crate::draw::StationFormat::default(), 2.0, &[]));
        let (lo, hi) = y_extent(&es).unwrap();
        let f = Frame::new(&a, &ps, &v);
        assert!(lo <= -crate::plabel::band_height(2.0) + 1e-9, "{lo}");
        assert!(hi > (f.top - f.datum) * v.vexag + 2.0 * 2.0, "{hi}");
        assert!(y_extent(&[]).is_none());
    }

    fn cogo(number: u32, n: f64, e: f64, z: Option<f64>, desc: &str) -> CogoPoint {
        CogoPoint { number, name: None, northing: n, easting: e, elevation: z, desc: desc.into(), layer: None }
    }

    #[test]
    fn project_points_station_and_skip() {
        let (a, ps) = setup();
        let mut v = ProfileView::new("V", "A", [10.0, 20.0]);
        v.to = Some(1300.0);
        let f = Frame::new(&a, &ps, &v);
        let pts = [
            cogo(1, 5.0, 150.0, Some(101.5), "MH"), // left of 1+150
            cogo(2, -3.0, 250.0, None, "X"),        // no elevation
            cogo(3, 0.0, -50.0, Some(100.0), ""),   // before the start: not beside it
            cogo(4, 2.0, 350.0, Some(99.0), ""),    // 1+350, past TO=1+300
            cogo(5, -7.0, 200.0, Some(100.0), ""),  // right of 1+200, no description
        ];
        let pr = project_points(&a, &f, &pts, |q| q.desc.to_lowercase());
        assert_eq!((pr.off, pr.outside, pr.no_z), (1, 1, 1));
        let got: Vec<_> = pr.placed.iter().map(|q| (q.number, q.sta, q.z, q.label.as_str())).collect();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].0, 1);
        assert!((got[0].1 - 1150.0).abs() < 1e-9 && got[0].2 == 101.5 && got[0].3 == "1 mh");
        assert!((got[1].1 - 1200.0).abs() < 1e-9 && got[1].3 == "5");
        // An X centred on the point and its label right of it, on C-PROF-PROJ.
        let es = projection_entities(&v, &f, &pr.placed, 1.0);
        assert_eq!(es.len(), 6);
        assert!(es.iter().all(|e| match e {
            EntityType::Line(l) => l.common.layer == LAYER_PROF_PROJ,
            EntityType::Text(t) => t.common.layer == LAYER_PROF_PROJ,
            _ => false,
        }));
        let (x, y) = f.xy(&v, 1150.0, 101.5);
        let EntityType::Line(l) = &es[0] else { panic!() };
        assert!(((l.start.x + l.end.x) / 2.0 - x).abs() < 1e-9 && ((l.start.y + l.end.y) / 2.0 - y).abs() < 1e-9);
        let EntityType::Text(t) = &es[2] else { panic!() };
        assert!(t.value == "1 mh" && t.insertion_point.x > x && (t.insertion_point.y - y).abs() < 1e-9);
    }

    #[test]
    fn projection_on_split_view_uses_column_datum() {
        let (a, _) = setup();
        let pvis = [(1000.0, 100.0), (1100.0, 104.0), (1200.0, 104.0), (1300.0, 130.0), (1400.0, 131.0)].map(|(s, z)| Pvi::new(s, z)).to_vec();
        let ps = vec![ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis, gaps: vec![], offset_of: None, superimposed_of: None }];
        let mut v = ProfileView::new("V", "A", [10.0, 20.0]);
        (v.height, v.split) = (Some(10.0), Some(100.0));
        let f = Frame::new(&a, &ps, &v);
        // 1+250 is in the column of datum 103: 110 m sits 7 m (×10) up.
        let pr = project_points(&a, &f, &[cogo(9, 1.0, 250.0, Some(110.0), "")], |_| String::new());
        let EntityType::Line(l) = &projection_entities(&v, &f, &pr.placed, 1.0)[0] else { panic!() };
        assert!(((l.start.y + l.end.y) / 2.0 - 90.0).abs() < 1e-9);
        assert!(((l.start.x + l.end.x) / 2.0 - 260.0).abs() < 1e-9);
    }

    #[test]
    fn projected_points_saved_with_the_view() {
        let mut v = ProfileView::new("V", "A", [0.0, 0.0]);
        let old = serde_json::to_string(&v).unwrap();
        assert!(!old.contains("points"), "none: not written");
        assert!(serde_json::from_str::<ProfileView>(&old).unwrap().points.is_empty());
        v.points = vec![3, 7];
        let back: ProfileView = serde_json::from_str(&serde_json::to_string(&v).unwrap()).unwrap();
        assert_eq!(back.points, [3, 7]);
        // Multiple views each keep the list (and draw those in range).
        let (a, _) = setup();
        assert!(multiple_views(&v, &a, 150.0).iter().all(|m| m.points == [3, 7]));
    }

    #[test]
    fn crossing_alignments_marked() {
        let (a, ps) = setup();
        let mut v = ProfileView::new("V", "A", [10.0, 20.0]);
        v.to = Some(1300.0);
        let f = Frame::new(&a, &ps, &v);
        // B crosses A at 1+150 (its 0+050) and 1+350 (its 0+300, past TO=).
        let pis = [(-50.0, 150.0), (50.0, 150.0), (50.0, 350.0), (-50.0, 350.0)].map(|(n, e)| Pi::new(Point::new(n, e), None));
        let b = Alignment::new(&AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let bp = ProfileData { name: "BP".into(), alignment: "B".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 110.0), Pvi::new(100.0, 120.0)], gaps: vec![], offset_of: None, superimposed_of: None };
        let (marks, outside) = cross_marks(&a, &f, &b, "B", crate::draw::StationFormat::default(), Some(&bp)).unwrap();
        assert_eq!((marks.len(), outside), (1, 1));
        assert!((marks[0].sta - 1150.0).abs() < 1e-9 && marks[0].label == "B 0+050.00", "{marks:?}");
        assert!((marks[0].z.unwrap() - 115.0).abs() < 1e-9);
        let es = crossing_entities(&v, &f, &marks, 1.0);
        assert_eq!(es.len(), 4);
        let EntityType::Line(l) = &es[0] else { panic!() };
        let top = 20.0 + (f.top - f.datum) * v.vexag;
        assert!((l.start.x - 160.0).abs() < 1e-9 && (l.end.x - 160.0).abs() < 1e-9 && (l.start.y - 20.0).abs() < 1e-9 && (l.end.y - top).abs() < 1e-9);
        let EntityType::Text(t) = &es[1] else { panic!() };
        assert!(t.value == "B 0+050.00" && (t.rotation - std::f64::consts::FRAC_PI_2).abs() < 1e-12 && t.insertion_point.x < 160.0);
        let EntityType::Circle(c) = &es[2] else { panic!() };
        let (x, y) = f.xy(&v, 1150.0, 115.0);
        assert!((c.center.x - x).abs() < 1e-9 && (c.center.y - y).abs() < 1e-9);
        let EntityType::Text(t) = &es[3] else { panic!() };
        assert_eq!(t.value, "EL 115.000");
        assert!(es.iter().all(|e| e.common().layer == LAYER_PROF_PROJ));
        // Without a profile: the line and label only.
        let (marks, _) = cross_marks(&a, &f, &b, "B", crate::draw::StationFormat::default(), None).unwrap();
        assert!(marks[0].z.is_none() && crossing_entities(&v, &f, &marks, 1.0).len() == 2);
        // On a split view the circle sits at its column's datum: 1+250 is in
        // the column of datum 103, so 110 m is 7 m (×10) up.
        let pvis = [(1000.0, 100.0), (1100.0, 104.0), (1200.0, 104.0), (1300.0, 130.0), (1400.0, 131.0)].map(|(s, z)| Pvi::new(s, z)).to_vec();
        let ps = vec![ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis, gaps: vec![], offset_of: None, superimposed_of: None }];
        let mut v = ProfileView::new("V", "A", [10.0, 20.0]);
        (v.height, v.split) = (Some(10.0), Some(100.0));
        let f = Frame::new(&a, &ps, &v);
        let pis = [(-50.0, 250.0), (50.0, 250.0)].map(|(n, e)| Pi::new(Point::new(n, e), None));
        let c = Alignment::new(&AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let cp = ProfileData { pvis: vec![Pvi::new(0.0, 110.0), Pvi::new(100.0, 110.0)], ..bp };
        let (marks, _) = cross_marks(&a, &f, &c, "C", crate::draw::StationFormat::default(), Some(&cp)).unwrap();
        let EntityType::Circle(k) = &crossing_entities(&v, &f, &marks, 1.0)[2] else { panic!() };
        assert!((k.center.x - 260.0).abs() < 1e-9 && (k.center.y - 90.0).abs() < 1e-9, "{:?}", k.center);
    }

    #[test]
    fn crossings_saved_with_the_view() {
        let mut v = ProfileView::new("V", "A", [0.0, 0.0]);
        let old = serde_json::to_string(&v).unwrap();
        assert!(!old.contains("crossings"), "none: not written");
        assert!(serde_json::from_str::<ProfileView>(&old).unwrap().crossings.is_empty());
        v.crossings = vec![CrossingRef { alignment: "B".into(), profile: Some("BP".into()) }, CrossingRef { alignment: "C".into(), profile: None }];
        let json = serde_json::to_string(&v).unwrap();
        assert!(json.contains(r#"{"alignment":"C"}"#), "{json}");
        let back: ProfileView = serde_json::from_str(&json).unwrap();
        assert_eq!(back.crossings, v.crossings);
        let (a, _) = setup();
        assert!(multiple_views(&v, &a, 150.0).iter().all(|m| m.crossings == v.crossings));
    }

    #[test]
    fn objects_from_entities() {
        use ocs_plugin_api::host::codec::entities::Polyline3D;
        let mut p = Polyline3D::from_points(vec![Vector3::new(100.0, 5.0, 101.0), Vector3::new(150.0, 5.0, 102.0), Vector3::new(150.0, -5.0, 103.0)]);
        p.flags.closed = true;
        let Some(ProjObject::Polyline(v)) = ProjObject::from_entity(&EntityType::Polyline3D(p)) else { panic!() };
        assert_eq!(v, [[5.0, 100.0, 101.0], [5.0, 150.0, 102.0], [-5.0, 150.0, 103.0], [5.0, 100.0, 101.0]], "(n, e, z), closed back to the first");
        let i = Insert::new("MH", Vector3::new(120.0, 4.0, 103.0)).with_scale(2.0, 3.0, 1.0);
        assert_eq!(ProjObject::from_entity(&EntityType::Insert(i)), Some(ProjObject::Block { name: "MH".into(), at: [4.0, 120.0, 103.0], scale: (2.0, 3.0) }));
        assert_eq!(ProjObject::from_entity(&line((0.0, 0.0), (1.0, 1.0), "0")), None);
    }

    #[test]
    fn objects_placed_and_broken() {
        let (a, ps) = setup();
        let mut v = ProfileView::new("V", "A", [10.0, 20.0]);
        v.to = Some(1300.0);
        let f = Frame::new(&a, &ps, &v);
        let objs = [
            // 1+100, 1+150, off (before the start), 1+200, 1+250, past TO=1+300.
            ProjObject::Polyline(vec![[5.0, 100.0, 101.0], [-3.0, 150.0, 102.0], [0.0, -50.0, 100.0], [2.0, 200.0, 99.0], [1.0, 250.0, 100.0], [0.0, 350.0, 98.0]]),
            ProjObject::Block { name: "MH".into(), at: [4.0, 120.0, 103.0], scale: (2.0, 2.0) },
            ProjObject::Block { name: "MH".into(), at: [0.0, 380.0, 1.0], scale: (1.0, 1.0) },
            ProjObject::Polyline(vec![[0.0, -80.0, 1.0], [0.0, -60.0, 1.0]]),
        ];
        let pr = project_objects(&a, &f, &objs);
        assert_eq!(pr.skipped, 2, "the block past TO= and the polyline before the start");
        assert_eq!(pr.runs.len(), 2, "broken at the vertex off the alignment, the one past TO= dropped");
        let near = |p: (f64, f64), q: (f64, f64)| (p.0 - q.0).abs() < 1e-9 && (p.1 - q.1).abs() < 1e-9;
        assert!(near(pr.runs[0][0], (1100.0, 101.0)) && near(pr.runs[0][1], (1150.0, 102.0)) && pr.runs[0].len() == 2);
        assert!(near(pr.runs[1][0], (1200.0, 99.0)) && near(pr.runs[1][1], (1250.0, 100.0)) && pr.runs[1].len() == 2);
        assert_eq!(pr.blocks.len(), 1);
        assert!((pr.blocks[0].sta - 1120.0).abs() < 1e-9 && pr.blocks[0].z == 103.0);
        let es = object_entities(&v, &f, &pr, 1.0);
        assert_eq!(es.len(), 4, "two polylines, the block and its name");
        let EntityType::LwPolyline(pl) = &es[0] else { panic!() };
        let (x, y) = f.xy(&v, 1100.0, 101.0);
        assert!(pl.common.layer == LAYER_PROF_PROJ && (pl.vertices[0].location.x - x).abs() < 1e-9 && (pl.vertices[0].location.y - y).abs() < 1e-9);
        let EntityType::Insert(i) = &es[2] else { panic!() };
        let (x, y) = f.xy(&v, 1120.0, 103.0);
        assert!(i.block_name == "MH" && i.common.layer == LAYER_PROF_PROJ && (i.insert_point.x - x).abs() < 1e-9 && (i.insert_point.y - y).abs() < 1e-9);
        assert!(i.x_scale() == 2.0 && i.y_scale() == 2.0 && i.rotation == 0.0);
        let EntityType::Text(t) = &es[3] else { panic!() };
        assert!(t.value == "MH" && t.insertion_point.x > x && (t.insertion_point.y - y).abs() < 1e-9);
    }

    #[test]
    fn objects_on_split_view_use_column_datums() {
        let (a, _) = setup();
        let pvis = [(1000.0, 100.0), (1100.0, 104.0), (1200.0, 104.0), (1300.0, 130.0), (1400.0, 131.0)].map(|(s, z)| Pvi::new(s, z)).to_vec();
        let ps = vec![ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis, gaps: vec![], offset_of: None, superimposed_of: None }];
        let mut v = ProfileView::new("V", "A", [10.0, 20.0]);
        (v.height, v.split) = (Some(10.0), Some(100.0));
        let f = Frame::new(&a, &ps, &v);
        assert!(f.columns.len() >= 3);
        // A 3D polyline 1+050 to 1+350 at 110 m: cut at every datum step.
        let pr = project_objects(&a, &f, &[ProjObject::Polyline(vec![[0.0, 50.0, 110.0], [0.0, 350.0, 110.0]])]);
        let es = object_entities(&v, &f, &pr, 1.0);
        let parts: Vec<&LwPolyline> = es.iter().map(|e| if let EntityType::LwPolyline(p) = e { p } else { panic!() }).collect();
        let crossed = f.columns.iter().filter(|c| c.s1 > 1050.0 && c.s0 < 1350.0).count();
        assert_eq!(parts.len(), crossed, "one part per column it passes");
        for p in parts {
            let s = f.sta0 + (p.vertices[0].location.x + p.vertices[1].location.x) / 2.0 - v.origin[0];
            let c = f.columns.iter().find(|c| s > c.s0 && s < c.s1).unwrap();
            assert!(p.vertices.iter().all(|q| (q.location.y - (v.origin[1] + (110.0 - c.datum) * v.vexag)).abs() < 1e-9));
        }
        // 1+250 is in the column of datum 103: 110 m sits 7 m (×10) up.
        assert!((f.xy(&v, 1250.0, 110.0).1 - 90.0).abs() < 1e-9);
    }

    #[test]
    fn projected_objects_saved_with_the_view() {
        let mut v = ProfileView::new("V", "A", [0.0, 0.0]);
        let old = serde_json::to_string(&v).unwrap();
        assert!(!old.contains("objects"), "none: not written");
        assert!(serde_json::from_str::<ProfileView>(&old).unwrap().objects.is_empty());
        v.objects = vec!["2A".into(), "B1".into()];
        let back: ProfileView = serde_json::from_str(&serde_json::to_string(&v).unwrap()).unwrap();
        assert_eq!(back.objects, v.objects);
        let (a, _) = setup();
        assert!(multiple_views(&v, &a, 150.0).iter().all(|m| m.objects == v.objects));
    }

    /// SPLIT=ON: datum steps at major stations, and xy/sta_z across a step.
    #[test]
    fn split_view_columns() {
        let (a, _) = setup();
        // FG rises 4 m, stays flat, climbs 26 m, then 1 m: more relief than HEIGHT=10.
        let pvis = [(1000.0, 100.0), (1100.0, 104.0), (1200.0, 104.0), (1300.0, 130.0), (1400.0, 131.0)].map(|(s, z)| Pvi::new(s, z)).to_vec();
        let ps = vec![ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis, gaps: vec![], offset_of: None, superimposed_of: None }];
        let mut v = ProfileView::new("V", "A", [10.0, 20.0]);
        v.height = Some(10.0);
        v.split = Some(100.0);
        let f = Frame::new(&a, &ps, &v);
        // 1+000..1+200 fits 99..109 (merged); 1+200..1+300 runs 104..130, so
        // its own datum 103; 1+300..1+400 (130..131) leaves 103..113: 129.
        let cols: Vec<_> = f.columns.iter().map(|c| (c.s0, c.s1, c.datum)).collect();
        assert_eq!(cols, [(1000.0, 1200.0, 99.0), (1200.0, 1300.0, 103.0), (1300.0, 1400.0, 129.0)]);
        assert_eq!((f.datum, f.top), (99.0, 109.0));
        assert_eq!((f.datum_at(1199.9), f.datum_at(1200.0), f.datum_at(1400.0), f.datum_at(900.0)), (99.0, 103.0, 129.0, 99.0));
        // A set datum is the first column's; it steps only where needed.
        v.datum = Some(95.0);
        let cols: Vec<_> = Frame::new(&a, &ps, &v).columns.iter().map(|c| c.datum).collect();
        assert_eq!(cols, [95.0, 103.0, 129.0]);
        v.datum = None;
        // Round trip, either side of the steps.
        let prof = ps[0].profile().unwrap();
        for s in [1000.0, 1150.0, 1199.9, 1200.0, 1250.0, 1299.99, 1300.0, 1350.0, 1400.0] {
            let z = prof.elevation_at(s).unwrap();
            let (x, y) = f.xy(&v, s, z);
            let (s2, z2) = f.sta_z(&v, x, y);
            assert!((s2 - s).abs() < 1e-9 && (z2 - z).abs() < 1e-9, "{s} {z} -> {s2} {z2}");
        }
        // 104 m drawn 5 m up before the step and 1 m up after it (×10).
        assert!((f.xy(&v, 1199.0, 104.0).1 - 70.0).abs() < 1e-9 && (f.xy(&v, 1201.0, 104.0).1 - 30.0).abs() < 1e-9);
        // Drawing: two heavier break lines; the profile in the grid in every column.
        let es = entities(&v, &a, &ps, 100.0, 1.0);
        let breaks: Vec<f64> = es
            .iter()
            .filter_map(|e| if let EntityType::Line(l) = e { (l.common.line_weight == ocs_plugin_api::host::codec::types::LineWeight::Value(BREAK_LINEWEIGHT)).then_some(l.start.x) } else { None })
            .collect();
        assert_eq!(breaks, [210.0, 310.0]);
        let fg: Vec<_> = es.iter().filter_map(|e| if let EntityType::LwPolyline(p) = e { (p.common.layer == LAYER_PROF_FG).then_some(p) } else { None }).collect();
        assert_eq!(fg.len(), 3, "one run per column");
        assert!(fg.iter().flat_map(|p| &p.vertices).all(|q| q.location.y >= 20.0 - 1e-9 && q.location.y <= 120.0 + 1e-9));
        // The new column's elevations right of its break.
        assert!(es.iter().any(|e| matches!(e, EntityType::Text(t) if t.value == "103" && (t.insertion_point.x - 210.5).abs() < 1e-9)));
        // Not split, or split without HEIGHT=: one column, as before.
        v.split = None;
        assert_eq!(Frame::new(&a, &ps, &v).columns.len(), 1);
        v.split = Some(100.0);
        v.height = None;
        assert_eq!(Frame::new(&a, &ps, &v).columns.len(), 1);
    }

    #[test]
    fn clipping() {
        let run = [(0.0, 0.0), (10.0, 10.0), (20.0, 0.0)];
        assert_eq!(clip_run(&run, (-1.0, 30.0), (-1.0, 20.0)), vec![run.to_vec()]);
        // The peak cut off: two parts, ending on the top edge.
        let parts = clip_run(&run, (0.0, 20.0), (0.0, 5.0));
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0], [(0.0, 0.0), (5.0, 5.0)]);
        assert_eq!(parts[1], [(15.0, 5.0), (20.0, 0.0)]);
        // Station range: cut at both ends.
        assert_eq!(clip_run(&run, (5.0, 12.0), (-1.0, 20.0)), vec![vec![(5.0, 5.0), (10.0, 10.0), (12.0, 8.0)]]);
        assert!(clip_run(&run, (0.0, 20.0), (11.0, 12.0)).is_empty());
    }

    #[test]
    fn hatch_cut_fill() {
        let (_, ps) = setup();
        let (eg, fg) = (ps[0].profile().unwrap(), ps[1].profile().unwrap());
        let areas = hatch_areas(&eg, &fg, (1000.0, 1400.0), (90.0, 110.0));
        assert_eq!(areas.len(), 2);
        // Cut (EG above FG) first: triangle 200 × 2 m; then fill.
        assert!(areas[0].0 && !areas[1].0);
        assert!((area(&areas[0].1) - 200.0).abs() < 1e-6 && (area(&areas[1].1) - 200.0).abs() < 1e-6);
        // Clipped to a part and a datum: the cut from 1+100 to 1+200 above
        // 99.5 is 50 m at 0.5 m and a 50 m triangle; the fill a triangle.
        let areas = hatch_areas(&eg, &fg, (1100.0, 1300.0), (99.5, 110.0));
        assert_eq!(areas.len(), 2);
        assert!(areas[0].0);
        assert!((area(&areas[0].1) - 37.5).abs() < 1e-6, "{:?}", areas[0].1);
        assert!((area(&areas[1].1) - 50.0).abs() < 1e-6);
        assert!(areas[0].1.iter().all(|p| p.1 >= 99.5 && p.0 >= 1100.0));
        // A gap in EG breaks the areas.
        let mut gapped = eg.clone();
        gapped.gaps = vec![[1250.0, 1300.0]];
        let areas = hatch_areas(&gapped, &fg, (1000.0, 1400.0), (90.0, 110.0));
        assert_eq!(areas.len(), 3);
        // Less the fill over the gap: 50 m from 0.5 to 1 m.
        assert!((areas.iter().map(|a| area(&a.1)).sum::<f64>() - (400.0 - 37.5)).abs() < 1e-6);
    }

    #[test]
    fn entities_with_options() {
        let (a, ps) = setup();
        let mut v = ProfileView::new("V", "A", [0.0, 0.0]);
        let hatches = |v: &ProfileView| entities(v, &a, &ps, 100.0, 1.0).into_iter().filter_map(|e| if let EntityType::Hatch(h) = e { Some(h) } else { None }).collect::<Vec<_>>();
        assert!(hatches(&v).is_empty());
        v.hatch = true;
        let hs = hatches(&v);
        assert_eq!(hs.len(), 2);
        assert!(hs.iter().all(|h| h.common.layer == LAYER_PROF_HATCH));
        assert_eq!(hs[0].common.color, ocs_plugin_api::host::codec::types::Color::from_index(CUT_COLOR));
        assert_eq!(hs[1].common.color, ocs_plugin_api::host::codec::types::Color::from_index(FILL_COLOR));
        // Datum above FG's low end: FG is clipped to the grid bottom.
        v.datum = Some(99.0);
        v.height = Some(2.0);
        for e in entities(&v, &a, &ps, 100.0, 1.0) {
            if let EntityType::LwPolyline(pl) = e {
                if pl.common.layer == LAYER_PROF_FG {
                    assert!(pl.vertices.iter().all(|p| p.location.y >= -1e-9 && p.location.y <= 20.0 + 1e-9));
                    assert!((pl.vertices[0].location.x - 100.0).abs() < 1e-9 && (pl.vertices[1].location.x - 300.0).abs() < 1e-9);
                }
            }
        }
    }

    /// A split width small enough to make billions of columns (a damaged
    /// profile view file, or a mistyped EVERY=) gives one column, not a hang.
    #[test]
    fn a_tiny_split_width_gives_one_column() {
        for w in [1e-9, 1e-300, f64::INFINITY, f64::NAN, 0.0, -5.0] {
            let c = split_columns(&[], 0.0, 1000.0, w, 10.0, 0.0, 1.0);
            assert_eq!(c.len(), 1, "width {w}");
            assert_eq!((c[0].s0, c[0].s1, c[0].datum), (0.0, 1000.0, 0.0));
        }
        // A sane width with no profile data still gives the whole range.
        assert_eq!(split_columns(&[], 0.0, 1000.0, 100.0, 10.0, 0.0, 1.0).len(), 1);
    }

    /// #2461: the title, station labels and grid labels keep clear of texts
    /// already in the drawing — here the title's own spot is taken, so it is
    /// left out while the view still draws.
    #[test]
    fn grid_texts_keep_clear_of_drawn_text() {
        let (a, ps) = setup();
        let v = ProfileView::new("V", "A", [0.0, 0.0]);
        let f = Frame::new(&a, &ps, &v);
        let h = 2.0;
        let base = entities_without_profiles(&v, &a, &ps, 100.0, crate::draw::StationFormat::default(), h, &f, &[]);
        let title = |es: &[EntityType]| es.iter().any(|e| matches!(e, EntityType::Text(t) if t.value == v.title_text()));
        assert!(title(&base), "the title is drawn when the spot is free");
        // A text exactly where the title goes: same anchor, alignment and size.
        let (tx, ty) = f.xy_at(&v, (f.sta0 + f.sta1) / 2.0, f.top - f.datum, 0.0);
        let mut block = Text::with_value(v.title_text(), Vector3::new(tx, ty + 2.0 * h, 0.0)).with_height(1.5 * h);
        block.horizontal_alignment = TextHorizontalAlignment::Center;
        block.vertical_alignment = TextVerticalAlignment::Bottom;
        let es = entities_without_profiles(&v, &a, &ps, 100.0, crate::draw::StationFormat::default(), h, &f, std::slice::from_ref(&block));
        assert!(!title(&es), "the title lands on the drawn text and is left out");
        assert!(es.iter().filter(|e| matches!(e, EntityType::Line(_))).count() == base.iter().filter(|e| matches!(e, EntityType::Line(_))).count(), "the grid lines stay");
    }

    /// A 0.25 m grid's lines are labelled with the value they are drawn at:
    /// a one-decimal label rounded 0.25 to "0.2" and 0.75 to "0.8", naming
    /// lines that are not there. Profile views and section views share the
    /// label.
    #[test]
    fn quarter_metre_grid_labels_name_their_lines() {
        assert_eq!(grid_label(0.25, 0.25), "0.25");
        assert_eq!(grid_label(0.75, 0.25), "0.75");
        assert_eq!(grid_label(-0.25, 0.25), "-0.25");
        assert_eq!(grid_label(-0.75, 0.25), "-0.75");
        // Trailing zeros and sign are the number, not the step.
        assert_eq!(grid_label(0.5, 0.25), "0.5");
        assert_eq!(grid_label(0.0, 0.25), "0");
        assert_eq!(grid_label(-0.0, 0.25), "0");
        assert_eq!(grid_label(1200.0, 0.25), "1200");
        // Other steps keep the labels they had.
        assert_eq!(grid_label(-2.5, 2.5), "-2.50");
        assert_eq!(grid_label(5.0, 2.5), "5");
        assert_eq!(grid_label(0.5, 0.5), "0.5");
        assert_eq!(grid_label(10.0, 5.0), "10");
        // A tenth needs one decimal, a twentieth two.
        assert_eq!(grid_label(0.3, 0.1), "0.3");
        assert_eq!(grid_label(0.05, 0.05), "0.05");
    }
}
