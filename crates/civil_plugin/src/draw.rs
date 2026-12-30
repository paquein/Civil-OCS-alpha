//! Turn engine objects into plain drawing entities, tagged in XDATA app
//! `CIVIL` with the object they came from so they can be found and redrawn.
//!
//! Engine points are (northing, easting); the drawing is x = easting,
//! y = northing.

use civil_engine::alignment::build::Segment;
use civil_engine::alignment::{Alignment, Element, Increments, Rotation, Side};
use civil_engine::superelevation::CurveSuper;
use civil_engine::Point;

pub use civil_engine::surface::contour_levels;
use civil_engine::alignment::design::{CheckFailure, CheckKind};
use ocs_plugin_api::host::codec::entities::{Circle, Line, LwPolyline, LwVertex, Solid, Text, TextHorizontalAlignment, TextVerticalAlignment};
use ocs_plugin_api::host::codec::types::{Color, Vector2, Vector3};
use ocs_plugin_api::host::{Document, EntityType, ExtendedDataRecord, Handle, HostApi, LayerConfig, TableOperation, TextStyleConfig, XDataValue};

pub const XDATA_APP: &str = "CIVIL";

/// Name of the one text style every drawn text uses (see
/// [`ensure_text_style`]).
pub const TEXT_STYLE: &str = "CIVIL";
/// The face [`TEXT_STYLE`] names. OCS draws a TrueType face only when the
/// name is an *installed* family: it matches families through fontdb and
/// never applies fontconfig's aliases (its Arial → Noto alias is the web
/// build only), so "Arial" on Linux — where it is usually not installed —
/// draws the built-in stroke font `standard.lff` instead. Linux therefore
/// names Arial's metric twin, which the distros ship; elsewhere Arial.
#[cfg(target_os = "linux")]
pub const TEXT_FONT: &str = "Liberation Sans";
#[cfg(not(target_os = "linux"))]
pub const TEXT_FONT: &str = "Arial";
/// The face [`TEXT_STYLE`] named before #2411. A style record an older build
/// made still names it; [`ensure_text_style`] moves only that record to
/// [`TEXT_FONT`], never a face the user chose.
pub const TEXT_FONT_LEGACY: &str = "Arial";

pub const LAYER_ALIGN: &str = "C-ALIGN";
pub const LAYER_ALIGN_LBL: &str = "C-ALIGN-LBL";
pub const LAYER_ALIGN_PI: &str = "C-ALIGN-PI";
/// Design check warning markers.
pub const LAYER_ALIGN_CHECK: &str = "C-ALIGN-CHECK";
/// Every layer an alignment is drawn on.
pub const ALIGN_LAYERS: [&str; 4] = [LAYER_ALIGN, LAYER_ALIGN_LBL, LAYER_ALIGN_PI, LAYER_ALIGN_CHECK];
pub const LAYER_POINTS: &str = "C-POINTS";
pub const LAYER_POINTS_LBL: &str = "C-POINTS-LBL";
pub const LAYER_TOPO_MAJOR: &str = "C-TOPO-MAJR";
pub const LAYER_TOPO_MINOR: &str = "C-TOPO-MINR";
pub const LAYER_TOPO_TIN: &str = "C-TOPO-TIN";
/// The surface's points, one point entity per TIN vertex (RD_SURFSTYLE POINTS).
pub const LAYER_TOPO_PNTS: &str = "C-TOPO-PNTS";
/// The most points RD_SURFSTYLE POINTS=on draws for one surface.
pub const SURFACE_POINTS_CAP: usize = 250_000;
pub const LAYER_TOPO_BNDY: &str = "C-TOPO-BNDY";
pub const LAYER_TOPO_LBL: &str = "C-TOPO-LBL";
pub const LAYER_TOPO_ANLS: &str = "C-TOPO-ANLS";
/// Elevation banding hatches (RD_SURFSTYLE BANDS=on).
pub const LAYER_TOPO_BAND: &str = "C-TOPO-BAND";
/// User-defined contours (RD_SURFSTYLE USERCONTOURS).
pub const LAYER_TOPO_USER: &str = "C-TOPO-USER";
/// Slope arrows, one per triangle (RD_SURFSTYLE SLOPEARROWS).
pub const LAYER_TOPO_ARRW: &str = "C-TOPO-ARRW";
/// Watershed divides (RD_SURFSTYLE WATERSHEDS).
pub const LAYER_TOPO_WSHD: &str = "C-TOPO-WSHD";
/// Watershed outlets: where each basin drains (RD_SURFSTYLE WATERSHEDS).
pub const LAYER_TOPO_WOUT: &str = "C-TOPO-WOUT";
/// Spot elevation and slope labels (RD_SURFLABEL).
pub const LAYER_TOPO_SPOT: &str = "C-TOPO-SPOT";
/// Depth labels on a grid over a volume surface (RD_SURFSTYLE DEPTHLABELS).
pub const LAYER_TOPO_DPTH: &str = "C-TOPO-DPTH";
/// Plain entities extracted from surfaces (`RD_SURFEXTRACT`); never erased by a redraw.
pub const LAYER_TOPO_EXTR: &str = "C-TOPO-EXTR";
/// Gradings (RD_PAD): footprint, daylight line, projection lines and
/// warnings for projections that don't reach the ground.
pub const LAYER_GRAD_FEAT: &str = "C-GRAD-FEAT";
pub const LAYER_GRAD_DAYL: &str = "C-GRAD-DAYL";
pub const LAYER_GRAD_PROJ: &str = "C-GRAD-PROJ";
pub const LAYER_GRAD_WARN: &str = "C-GRAD-WARN";
pub const GRADING_LAYERS: [&str; 4] = [LAYER_GRAD_FEAT, LAYER_GRAD_DAYL, LAYER_GRAD_PROJ, LAYER_GRAD_WARN];
/// Feature lines (`RD_FEATLINE`), unless a line names its own layer.
pub const LAYER_FEAT: &str = "C-FEAT";
/// The graded area of a feature-line grading (`RD_FEATGRADE`): a solid fill.
pub const LAYER_GRAD: &str = "C-GRAD";
/// What a feature-line grading draws on.
pub const FEAT_GRADING_LAYERS: [&str; 4] = [LAYER_GRAD, LAYER_GRAD_DAYL, LAYER_GRAD_PROJ, LAYER_GRAD_WARN];

/// Surface analysis legend tables (RD_SURFLEGEND).
pub const LAYER_SURF_LEGD: &str = "C-SURF-LEGD";

/// Assembly sections inserted in the drawing (RD_ASSEMBLYINSERT).
pub const LAYER_ASSEMBLY: &str = "C-ASSEMBLY";

/// Ditch marks from the corridor's cut sides (`RD_DITCHMARKS`).
pub const LAYER_DITCH: &str = "C-DRAIN-DITCH";
/// Aerial imagery pictures and their attribution text (`RD_IMAGERY`).
pub const LAYER_IMAGERY: &str = "C-IMAGERY";

pub const SURFACE_LAYERS: [&str; 15] = [LAYER_TOPO_MAJOR, LAYER_TOPO_MINOR, LAYER_TOPO_USER, LAYER_TOPO_ARRW, LAYER_TOPO_WSHD, LAYER_TOPO_WOUT, LAYER_TOPO_TIN, LAYER_TOPO_PNTS, LAYER_TOPO_BNDY, LAYER_TOPO_LBL, LAYER_TOPO_ANLS, LAYER_TOPO_BAND, LAYER_TOPO_SPOT, LAYER_TOPO_DPTH, LAYER_SURF_LEGD];

/// What an alignment is labelled with, like a Civil 3D alignment label
/// set: major stations (tick and station), minor stations (tick), geometry
/// points, station equations, and the PI tangent lines. Lengths in metres.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LabelSet {
    pub major_station: f64,
    /// 0 for no minor stations.
    pub minor_station: f64,
    pub text_height: f64,
    /// `TEXT=` set `text_height` on purpose. When it is false the height
    /// comes from the project's paper height × drawing scale (see
    /// [`crate::project::TextScale`]); a set saved before this flag existed
    /// counts as explicit, so its own height still wins.
    #[serde(default = "text_height_explicit")]
    pub text_height_set: bool,
    pub major_tick: f64,
    pub minor_tick: f64,
    pub stations: bool,
    pub geometry_points: bool,
    pub station_equations: bool,
    pub pi_lines: bool,
    /// Segment labels (Civil 3D's Multiple Segment labels). A saved label
    /// set from before they existed has none, so its drawings don't change.
    #[serde(default = "segments_missing")]
    pub segments: bool,
    /// Superelevation critical station labels, for an alignment with
    /// superelevation. Off in label sets saved before they existed.
    #[serde(default = "segments_missing")]
    pub superelevation: bool,
    /// PI labels: number, station and deflection at each interior PI.
    /// Off in label sets saved before they existed.
    #[serde(default = "segments_missing")]
    pub pi_labels: bool,
    /// Colour (AutoCAD index 1-255, or 256 = by layer) of the alignment's
    /// tangent, curve and spiral elements: red tangents and green curves and
    /// spirals by default, also in a set saved before they existed (the
    /// user wants every project in these unless it chose its own). A set
    /// that saved `256` keeps by layer.
    pub line_color: i16,
    pub curve_color: i16,
    pub spiral_color: i16,
    /// Direction arrows along the plan alignment, one in the middle of each
    /// major station interval. Off by default.
    #[serde(default = "segments_missing")]
    pub arrows: bool,
    /// How every drawn station of the alignment is written (`STAFORMAT=`):
    /// `0+000.00` by default, and in a set saved before it existed.
    #[serde(default)]
    pub station_format: StationFormat,
    /// The project's label scale (`RD_LABELSIZE`) this set was scaled by
    /// ([`LabelSet::scaled`]); 1.0 in a set read from a file. Never saved:
    /// drawing code that sizes text from another height (a section view's
    /// grid cap, a point style's `LABELSIZE=`) multiplies by it.
    #[serde(skip, default = "unit_scale")]
    pub label_scale: f64,
}

fn unit_scale() -> f64 {
    1.0
}

/// By-layer colour (`256`, `BYLAYER`).
pub const COLOR_BYLAYER: i16 = 256;
/// Default tangent colour: red.
pub const COLOR_LINE_DEFAULT: i16 = 1;
/// Default curve and spiral colour: green.
pub const COLOR_CURVE_DEFAULT: i16 = 3;

/// The named AutoCAD colours a colour option accepts, with their numbers.
pub const COLOR_NAMES: [(&str, i16); 8] = [
    ("red", 1),
    ("yellow", 2),
    ("green", 3),
    ("cyan", 4),
    ("blue", 5),
    ("magenta", 6),
    ("white", 7),
    ("bylayer", COLOR_BYLAYER),
];

/// A colour option's value: a number from 1 to 255, `256`, or a name from
/// [`COLOR_NAMES`] (`by layer` and `by_layer` count as `bylayer`), in any
/// case. `None` for anything else.
pub fn parse_color(text: &str) -> Option<i16> {
    let t: String = text.trim().to_ascii_lowercase().chars().filter(|c| !matches!(c, ' ' | '_' | '-')).collect();
    if let Some((_, n)) = COLOR_NAMES.iter().find(|(name, _)| *name == t) {
        return Some(*n);
    }
    let n: i16 = t.parse().ok()?;
    (1..=COLOR_BYLAYER).contains(&n).then_some(n)
}

/// A colour as the option lists it: its name when it has one, else its
/// number.
pub fn color_text(color: i16) -> String {
    COLOR_NAMES.iter().find(|(_, n)| *n == color).map_or_else(|| color.to_string(), |(name, _)| (*name).to_owned())
}

fn segments_missing() -> bool {
    false
}

/// A label set saved before `textHeightSet` existed had its `textHeight`
/// written by `TEXT=` (or was frozen at the default then), so it counts as
/// explicit: an upgrade never moves an existing project's text.
fn text_height_explicit() -> bool {
    true
}

impl Default for LabelSet {
    fn default() -> Self {
        Self {
            major_station: 100.0,
            minor_station: 10.0,
            text_height: 2.0,
            text_height_set: false,
            major_tick: 4.0,
            minor_tick: 2.0,
            stations: true,
            geometry_points: true,
            station_equations: true,
            pi_lines: true,
            segments: true,
            superelevation: true,
            pi_labels: true,
            line_color: COLOR_LINE_DEFAULT,
            curve_color: COLOR_CURVE_DEFAULT,
            spiral_color: COLOR_CURVE_DEFAULT,
            arrows: false,
            station_format: StationFormat::default(),
            label_scale: 1.0,
        }
    }
}

impl LabelSet {
    /// A station text in this set's format (`STAFORMAT=`).
    pub fn station(&self, s: f64) -> String {
        self.station_format.format(s)
    }

    /// A tick or grid label at a whole station, in this set's layout with
    /// no decimals (`0+100`, `1+00`, `100`).
    pub fn station_whole(&self, s: f64) -> String {
        self.station_format.with_decimals(0).format(s)
    }

    /// This set with the project's label scale `k` applied: the text height
    /// (explicit `TEXT=` or not) and the tick lengths, which the label gaps,
    /// arrows and leader offsets are sized from, so a bigger label keeps its
    /// layout. Every drawing reads its set through here
    /// ([`crate::project::Project::label_set`]); `k` = 1 changes nothing.
    pub fn scaled(mut self, k: f64) -> Self {
        if k != 1.0 {
            self.text_height *= k;
            self.major_tick *= k;
            self.minor_tick *= k;
        }
        self.label_scale *= k;
        self
    }

    /// A height given apart from this set's text (a point style's
    /// `LABELSIZE=`, a view style's `TEXT=`) with the same label scale.
    pub fn label_height(&self, h: f64) -> f64 {
        h * self.label_scale
    }

    /// Gap between the alignment and the start of a label.
    fn gap(&self) -> f64 {
        self.major_tick / 2.0 + self.text_height / 2.0
    }
}

/// A single alignment's own label set (`RD_ALIGNLABELS ALIGN=`): only the
/// options set here differ from the project's, and the rest follow it, so
/// changing the project set moves the alignment's unset options too. Saved
/// as `labels/<alignment>.labels.json`; none: the alignment follows the
/// project set.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LabelOverrides {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub major_station: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minor_station: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_height: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub major_tick: Option<f64>,
    /// Always half the major tick (`TICK=` sets both).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minor_tick: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stations: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub geometry_points: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub station_equations: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pi_lines: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pi_labels: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segments: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub superelevation: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_color: Option<i16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curve_color: Option<i16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spiral_color: Option<i16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arrows: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub station_format: Option<StationFormat>,
}

impl LabelOverrides {
    /// Whether the alignment follows the project set in every option.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// How many of RD_ALIGNLABELS's options the alignment sets for itself:
    /// `TICK` counts once, though it sets both tick lengths.
    pub fn count(&self) -> usize {
        [
            self.major_station.is_some(),
            self.minor_station.is_some(),
            self.text_height.is_some(),
            self.major_tick.is_some(),
            self.stations.is_some(),
            self.geometry_points.is_some(),
            self.station_equations.is_some(),
            self.pi_lines.is_some(),
            self.pi_labels.is_some(),
            self.segments.is_some(),
            self.superelevation.is_some(),
            self.line_color.is_some(),
            self.curve_color.is_some(),
            self.spiral_color.is_some(),
            self.arrows.is_some(),
            self.station_format.is_some(),
        ]
        .iter()
        .filter(|own| **own)
        .count()
    }

    /// `base` with the alignment's own options applied.
    pub fn apply(&self, base: &LabelSet) -> LabelSet {
        LabelSet {
            major_station: self.major_station.unwrap_or(base.major_station),
            minor_station: self.minor_station.unwrap_or(base.minor_station),
            text_height: self.text_height.unwrap_or(base.text_height),
            text_height_set: self.text_height.is_some() || base.text_height_set,
            major_tick: self.major_tick.unwrap_or(base.major_tick),
            minor_tick: self.minor_tick.unwrap_or(base.minor_tick),
            stations: self.stations.unwrap_or(base.stations),
            geometry_points: self.geometry_points.unwrap_or(base.geometry_points),
            station_equations: self.station_equations.unwrap_or(base.station_equations),
            pi_lines: self.pi_lines.unwrap_or(base.pi_lines),
            pi_labels: self.pi_labels.unwrap_or(base.pi_labels),
            segments: self.segments.unwrap_or(base.segments),
            superelevation: self.superelevation.unwrap_or(base.superelevation),
            line_color: self.line_color.unwrap_or(base.line_color),
            curve_color: self.curve_color.unwrap_or(base.curve_color),
            spiral_color: self.spiral_color.unwrap_or(base.spiral_color),
            arrows: self.arrows.unwrap_or(base.arrows),
            station_format: self.station_format.unwrap_or(base.station_format),
            label_scale: base.label_scale,
        }
    }
}

fn cad(p: Point) -> Vector3 {
    Vector3::new(p.e, p.n, 0.0)
}

/// What an entity was drawn from, as stored in its `CIVIL` XDATA.
#[derive(Debug, Clone, PartialEq)]
pub struct Tag {
    pub kind: String,
    pub name: String,
    /// The object a part belongs to, when the tag names a part rather than
    /// the object itself: a `PROFILE` line's view. Several views can draw
    /// the same profile, each drawing its own lines, so the view is part of
    /// the line's tag. `None` for tags that name their own object (and for
    /// every record written before this field existed).
    pub owner: Option<String>,
}

/// What click loops have learned about handles, per tab. Tab ids keep
/// another drawing's handles out of the answer (see [`Tag::picked`]).
static PICKED: std::sync::Mutex<Option<std::collections::HashMap<u64, std::collections::HashMap<u64, Tag>>>> = std::sync::Mutex::new(None);

/// What a click loop knows about a handle: the tag read now, else the tag
/// remembered for this tab and handle.
fn remembered_tag(tab: u64, handle: u64, read: Option<Tag>) -> Option<Tag> {
    let mut guard = PICKED.lock().unwrap_or_else(|e| e.into_inner());
    let seen = guard.get_or_insert_with(std::collections::HashMap::new);
    match read {
        Some(tag) => {
            seen.entry(tab).or_default().insert(handle, tag.clone());
            Some(tag)
        }
        None => seen.get(&tab).and_then(|tags| tags.get(&handle)).cloned(),
    }
}

impl Tag {
    /// The tag of an object that names itself.
    pub(crate) fn bare(kind: &str, name: &str) -> Self {
        Self { kind: kind.into(), name: name.into(), owner: None }
    }

    pub fn alignment(name: &str) -> Self {
        Self::bare("ALIGN", name)
    }

    pub fn profile_view(name: &str) -> Self {
        Self::bare("PVIEW", name)
    }

    /// A profile's own lines in one profile view: `name` is the profile and
    /// `owner` the view that drew them (see [`Tag::owner`]).
    pub fn profile(view: &str, profile: &str) -> Self {
        Self { kind: "PROFILE".into(), name: profile.into(), owner: Some(view.into()) }
    }

    /// Sample lines of a group, keyed "alignment/group".
    pub fn sample_lines(alignment: &str, group: &str) -> Self {
        Self::bare("SAMP", &format!("{alignment}/{group}"))
    }

    pub fn section_views(alignment: &str, group: &str) -> Self {
        Self::bare("SVIEW", &format!("{alignment}/{group}"))
    }

    pub fn corridor(name: &str) -> Self {
        Self::bare("CORR", name)
    }

    pub fn grading(name: &str) -> Self {
        Self::bare("GRAD", name)
    }

    /// A feature line (`RD_FEATLINE`).
    pub fn feature_line(name: &str) -> Self {
        Self::bare("FEAT", name)
    }

    /// A feature-line grading's lines (`RD_FEATGRADE`); its surface is
    /// tagged as a surface.
    pub fn feat_grading(name: &str) -> Self {
        Self::bare("FGRAD", name)
    }

    pub fn surface(name: &str) -> Self {
        Self::bare("SURF", name)
    }

    /// All the project's points share one tag, so they redraw together.
    pub fn points() -> Self {
        Self::bare("POINTS", "*")
    }

    /// The point table drawn by RD_POINTTABLE: one at a time.
    pub fn point_table() -> Self {
        Self::bare("PTABLE", "*")
    }

    /// A quick profile view, keyed by the path's handle: running it again
    /// for the same path replaces it.
    pub fn quick_profile(path: &str) -> Self {
        Self::bare("QPROF", path)
    }

    /// A saved surface section along a drawn path, keyed by the path's
    /// handle: running the command again for that path replaces it.
    pub fn polyline_section(path: &str) -> Self {
        Self::bare("PSECT", path)
    }

    /// Survey figures drawn by RD_FIGURES: one at a time.
    pub fn figures() -> Self {
        Self::bare("FIG", "*")
    }

    /// A project copy's assembly section inserted by RD_ASSEMBLYINSERT:
    /// keyed by the copy's name, so running it again replaces it.
    pub fn assembly_insert(name: &str) -> Self {
        Self::bare("ASMINS", name)
    }

    /// An aerial imagery picture (`RD_IMAGERY`), keyed by its name: a
    /// fetch or a redraw of the same name replaces what it drew.
    pub fn imagery(name: &str) -> Self {
        Self::bare("IMAGERY", name)
    }

    /// The ditch marks RD_DITCHMARKS drew for a corridor: keyed by the
    /// corridor's name, so running it again for that corridor replaces them,
    /// a rename carries them, and a delete takes them away.
    pub fn ditch_marks(corridor: &str) -> Self {
        Self::bare("DITCH", corridor)
    }

    /// The superelevation view RD_SUPERVIEW drew for an alignment: keyed by
    /// the alignment's name, so running it again replaces it.
    pub fn super_view(alignment: &str) -> Self {
        Self::bare("SUPERVIEW", alignment)
    }

    /// The `CIVIL` XDATA record that stores this tag, for a worker thread
    /// that writes records through requests rather than [`HostApi`]. Its
    /// last string is the kind's [`class_mark`].
    pub(crate) fn record(&self) -> ExtendedDataRecord {
        let mut r = ExtendedDataRecord::new(XDATA_APP);
        r.add_value(XDataValue::String(self.kind.clone()));
        r.add_value(XDataValue::String(self.name.clone()));
        if let Some(owner) = &self.owner {
            r.add_value(XDataValue::String(owner.clone()));
        }
        r.add_value(XDataValue::String(class_mark(&self.kind)));
        r
    }

    /// The tag of a picked entity (`#<handle>` on a command line). A click
    /// loop names its object by the one handle on every line, but the first
    /// line's edit redraws the object and the handle is gone: so remember
    /// what each handle was (the plugin process outlives the commands;
    /// handles are not reused within one document). The memory is per tab:
    /// the same handle in another drawing is another entity.
    pub fn picked(host: &dyn HostApi, h: Handle) -> Option<Self> {
        remembered_tag(host.tab_id(), u64::from(h), Self::read(host, h))
    }

    /// Forget what a tab's handles meant. A document opened in the tab (or
    /// the tab closed) replaces its entities, and handles are unique only
    /// within one document, so the old document's tags must not answer for
    /// the new one's handles.
    pub(crate) fn forget_tab(tab_id: u64) {
        let mut guard = PICKED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(seen) = guard.as_mut() {
            seen.remove(&tab_id);
        }
    }

    /// Parse a `CIVIL` record: the tag kind, its name, then the owner when
    /// the record has one.
    pub fn from_record(r: &ExtendedDataRecord) -> Option<Self> {
        let mut it = r.values.iter().filter_map(|v| match v {
            // The class mark repeats the kind for the host; it is no field.
            XDataValue::String(s) if !s.starts_with(CLASS_MARK) => Some(s.clone()),
            _ => None,
        });
        Some(Self { kind: it.next()?, name: it.next()?, owner: it.next() })
    }

    pub fn read(host: &dyn HostApi, h: Handle) -> Option<Self> {
        Self::from_record(host.read_record(h, XDATA_APP)?)
    }

    /// Whether `other` names the same object: the kind and name (ignoring
    /// case) and the same owner. A tag without an owner never matches one
    /// with one, so a `PROFILE` line is erased only by its own view's tag.
    pub fn same_as(&self, other: &Tag) -> bool {
        self.kind == other.kind
            && self.name.eq_ignore_ascii_case(&other.name)
            && match (&self.owner, &other.owner) {
                (None, None) => true,
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                _ => false,
            }
    }
}

/// What starts the last string of a tag's record (see [`class_mark`]).
pub const CLASS_MARK: &str = "CIVIL-CLASS:";

/// The string a tag of `kind` carries for the host's contextual ribbon
/// tabs, and the prefix such a tab's rule asks for: `CIVIL-CLASS:CORR;`.
/// The host shows a contextual tab when ANY string of the record starts
/// with the rule's prefix (`contextual_rule_matches`), so the bare kind
/// word as the prefix also matched a name or an owner that starts with it
/// (an alignment named `CORRIDOR ROAD`, a profile named `SURFACE`). No
/// name starts with the mark, and the `;` keeps one kind from starting
/// another. Entities tagged before the mark (2026-11-30) show no
/// contextual tab until their object is drawn again.
pub fn class_mark(kind: &str) -> String {
    format!("{CLASS_MARK}{kind};")
}

pub fn ensure_layers(host: &mut dyn HostApi) {
    // add_layer returns None when the layer already exists, which is fine.
    for &(name, color) in LAYER_COLORS {
        host.add_layer(LayerConfig {
            name: name.into(),
            color: Some(Color::from_index(color)),
            ..Default::default()
        });
    }
    ensure_text_style(host);
}

/// [`ensure_layers`] for a command that draws on `layers` alone: of the
/// Civil layers only those are asked for, with the same colours, then the
/// text style. Each `add_layer` is a host request, and [`ensure_layers`]
/// makes one for every layer Civil-OCS knows (over a hundred): on a redraw
/// that was nearly half of the requests (`docs/perf-large-corridor.md`).
/// The history watcher's redraw adds only the layers it draws on as well.
pub fn ensure_layers_of(host: &mut dyn HostApi, layers: &[&str]) {
    for &(name, color) in LAYER_COLORS {
        if on_layer(layers, name) {
            host.add_layer(LayerConfig { name: name.into(), color: Some(Color::from_index(color)), ..Default::default() });
        }
    }
    ensure_text_style(host);
}

/// Make sure the drawing has [`TEXT_STYLE`]: one text style naming
/// [`TEXT_FONT`] that every text Civil-OCS draws names. Creating a style
/// that is already there is refused by the host; that refusal is the
/// "already made" answer. A style an older build made still names
/// [`TEXT_FONT_LEGACY`] — a face OCS draws as its stroke font where it is
/// not installed — so a record naming that face (or none) is moved to
/// [`TEXT_FONT`]; any other face stays. Called with the layers at the start
/// of every drawing command.
pub fn ensure_text_style(host: &mut dyn HostApi) {
    if host.table_operation(text_style_operation()).is_ok() {
        // Made with the current face: nothing to upgrade later.
        mark_text_style_checked(host);
        return;
    }
    // The host has no call that reads one style, and `document()` sends the
    // whole drawing, which over about 45 MB kills the plugin (#2531). So the
    // drawing is read once: the record says the style was already looked at.
    if text_style_checked(host) {
        return;
    }
    if TEXT_FONT == TEXT_FONT_LEGACY {
        mark_text_style_checked(host);
        return;
    }
    // Marked BEFORE the read: if the read kills the plugin, the next command
    // must not make the same read (a legacy drawing that never got its mark
    // would die at every drawing command).
    mark_text_style_checked(host);
    match drawing_bytes(host) {
        Some(bytes) if bytes > BIG_DRAWING_BYTES => host.push_output(&format!(
            "  Note: the drawing is large ({} MB); the Civil text style was not checked for the old font.",
            bytes >> 20
        )),
        Some(_) => upgrade_legacy_style(host),
        // No size from the host: read once (the mark is already written).
        None => upgrade_legacy_style(host),
    }
}

/// `Some(bytes)` when the drawing is too big to send whole with
/// `host.document()` ([`BIG_DRAWING_BYTES`]); `None` when it is not, or when
/// the host cannot say.
pub(crate) fn too_big_for_document(host: &mut dyn HostApi) -> Option<u64> {
    drawing_bytes(host).filter(|b| *b > BIG_DRAWING_BYTES)
}

/// Size of the drawing as the host keeps it for the plugin (the file behind
/// its shared document view), without sending the drawing. `None` when the
/// host has no such view.
fn drawing_bytes(host: &mut dyn HostApi) -> Option<u64> {
    let id = host.tab_id();
    let info = host.document_view_v4(id)?;
    let bytes = shared_view_bytes(std::path::Path::new(&info.path));
    // Opening the view makes the host re-serialize the whole drawing after
    // every edit until the tab closes (host_v4.rs `publish_document`), and a
    // grown drawing moves to a new file: so it is closed at once, and the next
    // measure opens a fresh one (#2539).
    host.close_document_view_v4(id);
    bytes
}

/// Bytes the host last published into the shared view at `path`: the
/// `active_len` of its control page (magic `OCSD` at 0, u64 version at 8,
/// u64 active_len at 16; `ocs_plugin_api::shm`, a private layout, so every
/// doubt falls back to the file's own length, which only ever overstates:
/// the host sizes the file in powers of two, two halves).
fn shared_view_bytes(path: &std::path::Path) -> Option<u64> {
    use std::io::Read;
    let file_len = std::fs::metadata(path).ok()?.len();
    let mut head = [0u8; 24];
    let active = std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).ok().and_then(|()| {
        let magic = u32::from_ne_bytes(head[0..4].try_into().ok()?);
        let len = u64::from_ne_bytes(head[16..24].try_into().ok()?);
        (magic == 0x4F43_5344 && len > 0 && len <= file_len).then_some(len)
    });
    Some(active.unwrap_or(file_len))
}

/// A shared-view file as the host writes it, for tests: 4096 control bytes
/// (magic, version, `active_len`), then two halves. Sparse, so a "100 MB
/// drawing" costs nothing.
#[cfg(test)]
pub(crate) fn write_view_file(dir: &std::path::Path, active_len: u64) -> std::path::PathBuf {
    use std::io::Write;
    let path = dir.join("view.bin");
    let mut f = std::fs::File::create(&path).expect("view file"); // not project data: a test fixture
    let mut head = [0u8; 4096];
    head[0..4].copy_from_slice(&0x4F43_5344u32.to_ne_bytes());
    head[8..16].copy_from_slice(&1u64.to_ne_bytes());
    head[16..24].copy_from_slice(&active_len.to_ne_bytes());
    f.write_all(&head).expect("head");
    f.set_len(4096 + 2 * active_len.next_power_of_two()).expect("size");
    path
}

/// Above this many bytes in the shared view `host.document()` is not
/// called: the host's 64 MiB message limit kills the plugin (#2531). Measured
/// on a real host (v2026.44) with polylines of 1500 vertices: the view holds
/// 66 MB at 1000 of them (`document()` works), 86 MB at 1300 (it kills the
/// plugin). The limit sits at the lower mark; a mistake only skips the check.
pub(crate) const BIG_DRAWING_BYTES: u64 = 64 << 20;

fn upgrade_legacy_style(host: &mut dyn HostApi) {
    if names_legacy_font(host.document()) {
        let _ = host.table_operation(TableOperation::TextStyleModify {
            config: TextStyleConfig {
                name: TEXT_STYLE.into(),
                true_type_font: Some(TEXT_FONT.into()),
                ..Default::default()
            },
        });
    }
}

/// The drawing's `CIVIL/TEXTSTYLE` XRecord: [`TEXT_STYLE`] has been made or
/// checked by a build that draws [`TEXT_FONT`].
const STYLE_MARK_DICT: &[&str] = &["CIVIL"];
const STYLE_MARK_NAME: &str = "TEXTSTYLE";

fn text_style_checked(host: &dyn HostApi) -> bool {
    host.read_xrecord(STYLE_MARK_DICT, STYLE_MARK_NAME).is_ok()
}

fn mark_text_style_checked(host: &mut dyn HostApi) {
    if text_style_checked(host) {
        return;
    }
    let entries = vec![ocs_plugin_api::host::XRecordEntry::new(1, ocs_plugin_api::host::XRecordValue::String(TEXT_FONT.into()))];
    let _ = host.create_xrecord(STYLE_MARK_DICT, STYLE_MARK_NAME, entries);
}

/// Whether [`TEXT_STYLE`] names [`TEXT_FONT_LEGACY`] (or no face at all),
/// i.e. a record an older build made rather than a face the user picked.
fn names_legacy_font(doc: &Document) -> bool {
    doc.text_styles.get(TEXT_STYLE).is_some_and(|s| {
        let ttf = s.true_type_font.trim();
        let file = s.font_file.trim();
        (ttf.is_empty() && file.is_empty())
            || ttf.eq_ignore_ascii_case(TEXT_FONT_LEGACY)
            || (ttf.is_empty() && file.eq_ignore_ascii_case(TEXT_FONT_LEGACY))
    })
}

/// The style record every drawing command starts with, and the version
/// history redraw sends through a worker's request sender.
pub(crate) fn text_style_operation() -> TableOperation {
    TableOperation::TextStyleCreate {
        config: TextStyleConfig {
            name: TEXT_STYLE.into(),
            height: Some(0.0),
            width_factor: Some(1.0),
            true_type_font: Some(TEXT_FONT.into()),
            ..Default::default()
        },
    }
}

/// Give every text in `entities` the one Civil text style. Ticks, lines and
/// other entities are untouched.
fn stamp_text_style(entities: &mut [EntityType]) {
    for entity in entities {
        if let EntityType::Text(t) = entity {
            t.style = TEXT_STYLE.into();
        }
    }
}

/// Every layer Civil-OCS creates, with its ACI colour. `history_watch`'s
/// redraw lists must give each layer the same colour.
pub(crate) const LAYER_COLORS: &[(&str, i16)] = &[
    (LAYER_ALIGN, 1),
    (LAYER_ALIGN_LBL, 7),
    (LAYER_ALIGN_PI, 8),
    (LAYER_ALIGN_CHECK, 1),
    (LAYER_POINTS, 3),
    (LAYER_POINTS_LBL, 7),
    (crate::ptable::LAYER_POINT_TABLE, 7),
    (crate::quickprof::LAYER_QUICK_PROFILE, 7),
    (crate::figures::LAYER_FIGURE, 3),
    (crate::waterdrop::LAYER_WATER_DROP, 5),
    (LAYER_DITCH, 3),
    (LAYER_IMAGERY, 8),
    (crate::superview::LAYER_SUPER_GRID, 8),
    (crate::superview::LAYER_SUPER_TEXT, 7),
    (crate::superview::LAYER_SUPER_LEFT, 4),
    (crate::superview::LAYER_SUPER_RIGHT, 1),
    (crate::masshaul::LAYER_MASS_GRID, 8),
    (crate::masshaul::LAYER_MASS_TEXT, 7),
    (crate::masshaul::LAYER_MASS_LINE, 4),
    (crate::masshaul::LAYER_MASS_BAL, 1),
    (crate::masshaul::LAYER_MASS_FREE, 3),
    (crate::planprod::LAYER_VFRM_FRAME, 30),
    (crate::planprod::LAYER_VFRM_MATCH, 1),
    (crate::planprod::LAYER_VFRM_TEXT, 7),
    (crate::planprod::LAYER_SHEET_BORDER, 7),
    (crate::planprod::LAYER_SHEET_TEXT, 7),
    (crate::planprod::LAYER_SHEET_VPORT, 8),
    (LAYER_TOPO_MAJOR, 30),
    (LAYER_TOPO_MINOR, 33),
    (LAYER_TOPO_USER, 1),
    (LAYER_TOPO_ARRW, 5),
    (LAYER_TOPO_WSHD, 4),
    (LAYER_TOPO_WOUT, 1),
    (LAYER_TOPO_TIN, 8),
    (LAYER_TOPO_PNTS, 2),
    (LAYER_TOPO_BNDY, 6),
    (LAYER_TOPO_LBL, 30),
    (crate::stale_cue::LAYER_STALE, crate::stale_cue::STALE_COLOR),
    (LAYER_TOPO_ANLS, 7),
    (LAYER_TOPO_BAND, 7),
    (LAYER_TOPO_SPOT, 7),
    (LAYER_TOPO_DPTH, 7),
    (LAYER_SURF_LEGD, 7),
    (crate::pview::LAYER_PROF_GRID, 8),
    (crate::pview::LAYER_PROF_TEXT, 7),
    (crate::pview::LAYER_PROF_EG, 1),
    (crate::pview::LAYER_PROF_FG, 3),
    (crate::pview::LAYER_PROF_CHECK, 1),
    (crate::pview::LAYER_PROF_HATCH, 8),
    (crate::pview::LAYER_PROF_PROJ, 5),
    (crate::plabel::LAYER_PROF_LBL, 7),
    (crate::plabel::LAYER_PROF_BAND, 7),
    (crate::pissue::LAYER_PROF_ISSUE, crate::pissue::ISSUE_COLOR),
    (crate::pissue::LAYER_PROF_ISSUE_TXT, crate::pissue::ISSUE_COLOR),
    (crate::sview::LAYER_SECT_SAMP, 4),
    (crate::sview::LAYER_SECT_GRID, 8),
    (crate::sview::LAYER_SECT_TEXT, 7),
    (crate::sview::LAYER_SECT_EG, 3),
    (crate::sview::LAYER_SECT_FG, 1),
    (crate::sview::LAYER_SECT_SHAPE, 6),
    (crate::sview::LAYER_SECT_HATCH, 8),
    (crate::sview::LAYER_SECT_PROJ, 5),
    (crate::rivdraw::LAYER_HYDR_WS, 5),
    (crate::rivdraw::LAYER_HYDR_EGL, 3),
    (crate::rivdraw::LAYER_HYDR_CRIT, 1),
    (crate::rivdraw::LAYER_HYDR_FLOOD, 4),
    (crate::pipedraw::LAYER_PIPE, 4),
    (crate::pipedraw::LAYER_PIPE_STRC, 6),
    (crate::pipedraw::LAYER_PIPE_LABL, 7),
    (crate::pipedraw::LAYER_PIPE_HGL, 5),
    (crate::pipedraw::LAYER_PIPE_EGL, 3),
    (crate::pipedraw::LAYER_PIPE_VIEW, 4),
    // Interference check markers (U3).
    (crate::confdraw::LAYER_UTIL_CONF, 1),
    // Utility networks by kind (U1).
    crate::pipedraw::LAYER_COLORS[0],
    crate::pipedraw::LAYER_COLORS[1],
    crate::pipedraw::LAYER_COLORS[2],
    crate::pipedraw::LAYER_COLORS[3],
    crate::pipedraw::LAYER_COLORS[4],
    crate::pipedraw::LAYER_COLORS[5],
    crate::pipedraw::LAYER_COLORS[6],
    crate::pipedraw::LAYER_COLORS[7],
    crate::pipedraw::LAYER_COLORS[8],
    crate::pipedraw::LAYER_COLORS[9],
    crate::pipedraw::LAYER_COLORS[10],
    crate::pipedraw::LAYER_COLORS[11],
    crate::pipedraw::LAYER_COLORS[12],
    crate::pipedraw::LAYER_COLORS[13],
    crate::pipedraw::LAYER_COLORS[14],
    (crate::sview::LAYER_CORR_FEAT, 2),
    (crate::sview::LAYER_CORR_SECT, 9),
    (crate::corrstyle::LAYER_CORR_RGN, 6),
    (crate::corrstyle::LAYER_CORR_RGN_LBL, 7),
    (crate::corrstyle::LAYER_CORR_HATCH, 8),
    (crate::corrstyle::LAYER_CORR_LEGD, 7),
    (crate::sview::LAYER_TABLE, 7),
    (crate::rptout::LAYER_REPORT_TABLE, 7),
    (LAYER_ASSEMBLY, 4),
    (LAYER_GRAD_FEAT, 2),
    (LAYER_GRAD_DAYL, 6),
    (LAYER_GRAD_PROJ, 8),
    (LAYER_GRAD_WARN, 1),
    (LAYER_FEAT, 30),
    (LAYER_GRAD, 254),
    (crate::parceldraw::LAYER_PROP, 7),
    (crate::parceldraw::LAYER_PROP_LABL, 7),
    (crate::parceldraw::LAYER_PROP_LINE, 6),
    (crate::commands::survey_layers::TRAV, 1),
    (crate::commands::survey_layers::SETUP, 7),
];

/// Names of the alignments drawn in this drawing (from their tags on
/// `C-ALIGN`), sorted and without repeats.
pub fn drawn_alignments(host: &dyn HostApi) -> Vec<String> {
    let mut handles = Vec::new();
    host.document_reader().for_each_entity(&mut |e| {
        if e.layer_name == LAYER_ALIGN {
            handles.push(e.handle);
        }
    });
    let mut names: Vec<String> =
        handles.into_iter().filter_map(|h| Tag::read(host, h)).filter(|t| t.kind == "ALIGN").map(|t| t.name).collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

/// `a` is a whole number of `step`s (to 1e-6).
pub fn is_whole_multiple(a: f64, step: f64) -> bool {
    is_multiple(a, step)
}

/// Whether `name` is one of `layers` (layer names ignore case, as in CAD:
/// `LAYER=c-points` is `C-POINTS`).
fn on_layer(layers: &[&str], name: &str) -> bool {
    layers.iter().any(|l| l.eq_ignore_ascii_case(name))
}

/// How many entities on `layers` carry `tag`; nothing is changed.
pub fn count_tagged(host: &dyn HostApi, layers: &[&str], tag: &Tag) -> usize {
    let mut candidates = Vec::new();
    host.document_reader().for_each_entity(&mut |e| {
        if on_layer(layers, e.layer_name) {
            candidates.push(e.handle);
        }
    });
    candidates.into_iter().filter(|&h| Tag::read(host, h).is_some_and(|t| t.same_as(tag))).count()
}

/// Most entities in one page when the tags of a layer are read in bulk.
const TAG_PAGE_MAX: usize = 2000;
/// Entities in the first page, before any entity has been measured.
const TAG_PAGE_FIRST: usize = 128;
/// What one page should weigh. The host's reply is one message and a message
/// over 64 MiB is dropped without an answer (the plugin would wait for ever),
/// so a page is sized for half of that in JSON text, which is more than the
/// host's binary form of the same entities (a smaller page made each page
/// cost more than it saved: the host builds every page from the whole layer).
const TAG_PAGE_BYTES: usize = 64 * 1024 * 1024;

/// How many entities to ask for next, from the biggest entity seen so far
/// (`biggest`, serialised bytes; 0 before the first page), the page just
/// asked for (`last`) and the cap. The next page is sized for twice the
/// biggest entity, grows at most sixteen times per page, and is never under 1,
/// so a later entity up to twice as big as any seen still fits in 64 MiB.
pub(crate) fn next_page_limit(biggest: usize, last: usize) -> usize {
    if biggest == 0 {
        return TAG_PAGE_FIRST;
    }
    (TAG_PAGE_BYTES / (2 * biggest)).clamp(1, TAG_PAGE_MAX).min(last.saturating_mul(16).max(1))
}

/// Every entity on `layers` that carries a `CIVIL` tag, with the tag (#2519).
///
/// One host request per page of the host's own query (layer, and the `CIVIL`
/// record filter), where the plain path is one `ReadRecord` request per entity
/// on those layers: a corridor drawn at 2.5 m asked 4000 times just to find
/// the lines of the corridor it replaces. Hosts that cannot answer the query
/// (a mock, an older host) get the per-entity path, which finds the same
/// entities. Entities with no tag, or a record that is no tag, are left out
/// either way.
pub(crate) fn tagged_on_layers(host: &mut dyn HostApi, layers: &[&str]) -> Vec<(Handle, Tag)> {
    let mut out = Vec::new();
    let mut names: Vec<&str> = Vec::new();
    for l in layers {
        if !names.iter().any(|n| n.eq_ignore_ascii_case(l)) {
            names.push(l);
        }
    }
    for layer in &names {
        let mut offset = 0u64;
        let mut limit = next_page_limit(0, 0);
        let mut biggest = 0usize;
        loop {
            let query = serde_json::json!({"layer": layer, "xdata_app": XDATA_APP, "offset": offset, "limit": limit});
            let Ok(page) = host.query_entities(&query.to_string()) else {
                return tagged_on_layers_slow(host, layers);
            };
            // Measuring every entity costs more than the request it saves (a
            // redraw went from 3.4 s to 5.7 s): every 8th and the last are enough
            // for the factor of two in `next_page_limit`.
            let n = page.entities.len();
            for (i, e) in page.entities.iter().enumerate() {
                if i % 8 == 0 || i + 1 == n {
                    biggest = biggest.max(serde_json::to_vec(e).map_or(0, |b| b.len()));
                }
                let c = e.common();
                if let Some(tag) = c.extended_data.get_record(XDATA_APP).and_then(Tag::from_record) {
                    out.push((c.handle, tag));
                }
            }
            match page.next_offset {
                Some(next) if next > offset && !page.entities.is_empty() => offset = next,
                _ => break,
            }
            limit = next_page_limit(biggest, limit);
        }
    }
    out
}

/// [`tagged_on_layers`] for a layer family: one host query on `pattern` (a
/// layer name prefix ending in `*`, the host's own wildcard: `C-CORR*`) for
/// the `layers` it covers, filtered to them here, then a query for each of
/// the others. The host answers a request per layer otherwise, and a
/// corridor is drawn on six layers or more. Only for a family with no big
/// layer outside `layers`: the pattern reads every tagged entity it matches.
/// A host that cannot answer the query gets the per-entity path, as
/// [`tagged_on_layers`] does.
pub(crate) fn tagged_on_family(host: &mut dyn HostApi, pattern: &str, layers: &[&str]) -> Vec<(Handle, Tag)> {
    let prefix = pattern.trim_end_matches('*').to_ascii_uppercase();
    let (family, others): (Vec<&str>, Vec<&str>) = layers.iter().copied().partition(|l| l.to_ascii_uppercase().starts_with(&prefix));
    if family.len() < 2 {
        return tagged_on_layers(host, layers);
    }
    let mut found: Vec<(usize, Handle, Tag)> = Vec::new();
    let mut offset = 0u64;
    let mut limit = next_page_limit(0, 0);
    let mut biggest = 0usize;
    loop {
        let query = serde_json::json!({"layer": pattern, "xdata_app": XDATA_APP, "offset": offset, "limit": limit});
        let Ok(page) = host.query_entities(&query.to_string()) else {
            return tagged_on_layers_slow(host, layers);
        };
        let n = page.entities.len();
        for (i, e) in page.entities.iter().enumerate() {
            if i % 8 == 0 || i + 1 == n {
                biggest = biggest.max(serde_json::to_vec(e).map_or(0, |b| b.len()));
            }
            let c = e.common();
            let Some(at) = family.iter().position(|l| l.eq_ignore_ascii_case(&c.layer)) else { continue };
            if let Some(tag) = c.extended_data.get_record(XDATA_APP).and_then(Tag::from_record) {
                found.push((at, c.handle, tag));
            }
        }
        match page.next_offset {
            Some(next) if next > offset && !page.entities.is_empty() => offset = next,
            _ => break,
        }
        limit = next_page_limit(biggest, limit);
    }
    // Layer by layer, as the per-layer queries hand them over.
    found.sort_by_key(|f| f.0);
    let mut out: Vec<(Handle, Tag)> = found.into_iter().map(|(_, h, t)| (h, t)).collect();
    if !others.is_empty() {
        out.extend(tagged_on_layers(host, &others));
    }
    out
}

/// [`erase_tagged`] reading the layers with [`tagged_on_family`].
pub(crate) fn erase_tagged_family(host: &mut dyn HostApi, pattern: &str, layers: &[&str], tag: &Tag) -> usize {
    let doomed: Vec<Handle> = tagged_on_family(host, pattern, layers).into_iter().filter(|(_, t)| t.same_as(tag)).map(|(h, _)| h).collect();
    for &h in &doomed {
        host.remove_entity(h);
    }
    doomed.len()
}

/// [`tagged_on_layers`] one `ReadRecord` request per entity.
fn tagged_on_layers_slow(host: &dyn HostApi, layers: &[&str]) -> Vec<(Handle, Tag)> {
    let mut candidates = Vec::new();
    host.document_reader().for_each_entity(&mut |e| {
        if on_layer(layers, e.layer_name) {
            candidates.push(e.handle);
        }
    });
    candidates.into_iter().filter_map(|h| Tag::read(host, h).map(|t| (h, t))).collect()
}

/// Names of the objects of `kind` that have entities on `layers` in this
/// drawing (owner-less tags only), sorted and without repeats (case
/// ignored). `drawn_alignments` is this for `C-ALIGN` and `ALIGN`.
pub fn drawn_names(host: &mut dyn HostApi, layers: &[&str], kind: &str) -> Vec<String> {
    let mut names: Vec<String> =
        tagged_on_layers(host, layers).into_iter().filter(|(_, t)| t.kind == kind && t.owner.is_none()).map(|(_, t)| t.name).collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

/// The handles on `layers` carrying `tag`.
pub fn tagged_handles(host: &mut dyn HostApi, layers: &[&str], tag: &Tag) -> Vec<Handle> {
    tagged_on_layers(host, layers).into_iter().filter(|(_, t)| t.same_as(tag)).map(|(h, _)| h).collect()
}

/// Remove every entity on `layers` carrying `tag`. Returns how many.
pub fn erase_tagged(host: &mut dyn HostApi, layers: &[&str], tag: &Tag) -> usize {
    let doomed: Vec<Handle> = tagged_on_layers(host, layers).into_iter().filter(|(_, t)| t.same_as(tag)).map(|(h, _)| h).collect();
    for &h in &doomed {
        host.remove_entity(h);
    }
    doomed.len()
}

/// Remove every entity on `layers` whose tag has `kind` and is drawn for
/// `owner`, whatever its name: a profile view's lines, even ones tagged
/// with a profile the project no longer holds. Returns how many.
pub fn erase_owned(host: &mut dyn HostApi, layers: &[&str], kind: &str, owner: &str) -> usize {
    let doomed: Vec<Handle> = tagged_on_layers(host, layers)
        .into_iter()
        .filter(|(_, t)| t.kind == kind && t.owner.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(owner)))
        .map(|(h, _)| h)
        .collect();
    for &h in &doomed {
        host.remove_entity(h);
    }
    doomed.len()
}

/// Give every entity on `layers` carrying tag `from` the tag `to` instead,
/// leaving the entities as they are. Returns how many.
pub fn retag(host: &mut dyn HostApi, layers: &[&str], from: &Tag, to: &Tag) -> usize {
    let found: Vec<Handle> = tagged_on_layers(host, layers)
        .into_iter()
        .filter(|(_, t)| t.kind == from.kind && t.name.eq_ignore_ascii_case(&from.name))
        .map(|(h, _)| h)
        .collect();
    for &h in &found {
        host.write_record(h, to.record());
    }
    found.len()
}

/// A draw of at least this many entities is added in one batch with the tag
/// already on each entity. A single entity is added and tagged on its own.
///
/// Each `WriteRecord` is a host request, and a corridor of 60 entities made
/// 60 of them at every rebuild and every settled grip drag
/// (`docs/perf-large-corridor.md`), so every draw of two or more goes in a
/// batch. The unit tests run with the same limit: their fake hosts keep the
/// XDATA an entity is added with, as the real host does
/// (`crate::fake_xdata`).
pub(crate) const BATCH_TAG_SMALL: usize = 2;

/// Add entities and tag each one.
///
/// `entities` without those that have a NaN or infinite coordinate. When any
/// is left out, one message gives the count and `what` (the object drawn).
pub fn drop_non_finite(host: &mut dyn HostApi, mut entities: Vec<EntityType>, what: &str) -> Vec<EntityType> {
    let before = entities.len();
    entities.retain(|e| civil_engine::finite::first_non_finite(e).is_none());
    let dropped = before - entities.len();
    if dropped > 0 {
        host.push_info(&format!("Civil-OCS: {} of {what} left out: a coordinate is not a finite number.", civil_engine::format::plural(dropped, "entity")));
    }
    entities
}

/// [`HostApi::add_entities`] for untagged entities, leaving out any with a
/// non-finite coordinate (the host would refuse the whole batch). Returns
/// how many were added.
/// The shape of a line, circle or 3D polyline, to tell a redrawn one from
/// a new one: its kind and its coordinates.
fn plain_shape(e: &EntityType) -> Option<(u8, Vec<f64>)> {
    let v = |p: &Vector3| [p.x, p.y, p.z];
    match e {
        EntityType::Polyline3D(p) => Some((u8::from(p.flags.closed), p.vertices.iter().flat_map(|x| v(&x.position)).collect())),
        EntityType::Line(l) => Some((2, [v(&l.start), v(&l.end)].concat())),
        EntityType::Circle(c) => Some((3, [v(&c.center).as_slice(), &[c.radius]].concat())),
        _ => None,
    }
}

/// Remove the lines, circles and 3D polylines on `layer` that are the
/// same drawing as one of `new` (same kind, same coordinates within a
/// micrometre): what a command run again with the same input drew the
/// first time. Anything else on the layer stays. Entities this plugin
/// tagged are left alone. Call inside the undo group that adds `new`.
/// Returns how many were removed.
pub fn erase_same(host: &mut dyn HostApi, layer: &str, new: &[EntityType]) -> usize {
    let shapes: Vec<(u8, Vec<f64>)> = new.iter().filter_map(plain_shape).collect();
    if shapes.is_empty() {
        return 0;
    }
    let same = |e: &EntityType| {
        plain_shape(e).is_some_and(|(k, c)| shapes.iter().any(|(k2, c2)| k == *k2 && c.len() == c2.len() && c.iter().zip(c2).all(|(a, b)| (a - b).abs() <= 1e-6)))
    };
    // A page at a time (see `plabel::texts_on_layers`); a host that cannot
    // answer the query is read through its document.
    const PAGE: u64 = 2000;
    let mut doomed: Vec<Handle> = Vec::new();
    let mut offset = 0u64;
    let mut paged = true;
    loop {
        let query = serde_json::json!({"layer": layer, "offset": offset, "limit": PAGE});
        let Ok(page) = host.query_entities(&query.to_string()) else {
            paged = false;
            break;
        };
        doomed.extend(page.entities.iter().filter(|e| e.common().layer.eq_ignore_ascii_case(layer) && same(e)).map(|e| e.common().handle));
        match page.next_offset {
            Some(next) if next > offset && !page.entities.is_empty() => offset = next,
            _ => break,
        }
    }
    if !paged {
        doomed = host.document().entities().filter(|e| e.common().layer.eq_ignore_ascii_case(layer) && same(e)).map(|e| e.common().handle).collect();
    }
    doomed.retain(|&h| Tag::read(host, h).is_none());
    for &h in &doomed {
        host.remove_entity(h);
    }
    doomed.len()
}

pub fn add_finite(host: &mut dyn HostApi, entities: Vec<EntityType>, what: &str) -> usize {
    let entities = drop_non_finite(host, entities, what);
    host.add_entities(entities).len()
}

/// An entity with a NaN or infinite coordinate is left out (Hunt 49): the
/// host reads one as `null` and refuses the request it is in, so a single bad
/// vertex would lose the whole batch, and the drawing was erased first.
pub fn add_tagged(host: &mut dyn HostApi, entities: Vec<EntityType>, tag: &Tag) -> usize {
    let mut entities = drop_non_finite(host, entities, &format!("{} '{}'", tag.kind, tag.name));
    stamp_text_style(&mut entities);
    if entities.len() < BATCH_TAG_SMALL {
        let handles = host.add_entities(entities);
        for &h in &handles {
            host.write_record(h, tag.record());
        }
        return handles.len();
    }
    // One `WriteRecord` request per entity is a host round trip each, which
    // dominates a large surface (#2327). The first entity is tagged the old
    // way, so the host registers the `CIVIL` app id; the rest carry the tag
    // already on them in a single `AddEntities`.
    let mut entities = entities.into_iter();
    let Some(first) = entities.next() else { return 0 };
    let h = host.add_entity(first);
    let mut n = 0;
    if h != Handle::default() {
        host.write_record(h, tag.record());
        n += 1;
    }
    let record = tag.record();
    let rest: Vec<EntityType> = entities
        .map(|mut e| {
            e.common_mut().extended_data.upsert_record(record.clone());
            e
        })
        .collect();
    // Read the first tag back, so the host has taken the write before the batch.
    let _ = Tag::read(host, h);
    n + host.add_entities(rest).len()
}

/// A point as Civil 3D's Standard style draws it: an X marker on
/// `C-POINTS` and, on `C-POINTS-LBL`, the number (or name) above right,
/// the elevation and the description below it. The point group style, if
/// any, sets the marker, its size, the label text height and which labels
/// show; a matching description key sets the marker, its size and the layer
/// of both over it (Civil 3D's default), and the full description.
///
/// The style's colour (U3) is the marker's and the labels' of every point
/// the style draws, on whatever layer: a point on a layer of its own (a
/// description key's `LAYER=`, or the point's) keeps that layer and takes
/// the group's colour too (user, 2026-12-01: the group colour wins).
///
/// `text_height` is the label set's height before the label scale: the
/// marker size when nothing sets one. `label_scale` (`RD_LABELSIZE`)
/// multiplies the label height, a style's `LABELSIZE=` included; the
/// marker keeps its size.
pub fn cogo_point(p: &civil_engine::points::CogoPoint, text_height: f64, label_scale: f64, keys: &[civil_engine::points::DescKey], style: Option<&civil_engine::points::PointStyle>) -> Vec<EntityType> {
    let key = civil_engine::points::match_key(keys, &p.desc);
    let c = cad(p.point());
    let size = key.and_then(|k| k.size).or(style.and_then(|s| s.size)).filter(|s| *s > 0.0).unwrap_or(text_height);
    let label_size = style
        .and_then(|s| s.label_size)
        .filter(|z| *z > 0.0 && z.is_finite())
        .unwrap_or(civil_engine::points::DEFAULT_LABEL_SIZE)
        * label_scale;
    let (marker_layer, label_layer) = match key.and_then(|k| k.layer.as_deref()).or(p.layer.as_deref()) {
        Some(l) => (l, l),
        None => (LAYER_POINTS, LAYER_POINTS_LBL),
    };
    let mut out = point_marker(key.and_then(|k| k.marker).or(style.and_then(|s| s.marker)).unwrap_or_default(), (c.x, c.y), size, marker_layer);
    let labels = style.map(|s| s.labels).unwrap_or_default();
    let pos = style.map(|s| s.label_pos).unwrap_or_default();
    let k = size / 2.0;
    let id = p.name.clone().unwrap_or_else(|| p.number.to_string());
    let elev = p.elevation.map(|z| format!("{z:.3}")).unwrap_or_default();
    let desc = civil_engine::points::shown_description(keys, &p.desc);
    // Rows turned off by the style close up; an empty row (no elevation,
    // no description) keeps its place. North: the first baseline half the
    // marker above the point, rows going down (as before positions existed);
    // south: the first row's top half the marker below. West right-aligns
    // the rows at the marker's mirror of the east x.
    let x = if pos.west() { c.x - k * 1.5 } else { c.x + k * 1.5 };
    let y0 = if pos.south() { c.y - k * 0.5 - label_size } else { c.y + k * 0.5 };
    let shown = [labels.number, labels.elevation, labels.desc];
    let rows = [id, elev, desc].into_iter().zip(shown).filter(|r| r.1).map(|r| r.0);
    for (slot, text) in rows.enumerate() {
        if text.is_empty() {
            continue;
        }
        let at = Vector3::new(x, y0 - slot as f64 * label_size * 1.4, 0.0);
        let mut t = Text::with_value(text, at).with_height(label_size);
        if pos.west() {
            t.horizontal_alignment = TextHorizontalAlignment::Right;
            t.alignment_point = Some(at);
        }
        t.common.layer = label_layer.into();
        out.push(EntityType::Text(t));
    }
    if let Some(color) = style.and_then(|s| s.color) {
        let color = point_color(color);
        out.iter_mut().for_each(|e| e.common_mut().color = color);
    }
    out
}

/// A point style's colour as the drawing has it.
pub fn point_color(color: civil_engine::points::PointColor) -> Color {
    match color {
        civil_engine::points::PointColor::Aci(n) => Color::Index(n),
        civil_engine::points::PointColor::Rgb(r, g, b) => Color::Rgb { r, g, b },
    }
}

/// The colour a picker shows for a point style's colour: the true colour
/// itself, or the index's nearest (`None` when the host has none for it).
pub fn point_color_rgb(color: civil_engine::points::PointColor) -> Option<[u8; 3]> {
    point_color(color).rgb().map(|(r, g, b)| [r, g, b])
}

/// A point marker `size` across, centred on `c` (drawing x, y): X and Plus
/// are two lines, Circle a circle, Dot a filled square a quarter of the
/// size across.
pub fn point_marker(m: civil_engine::points::Marker, c: (f64, f64), size: f64, layer: &str) -> Vec<EntityType> {
    use civil_engine::points::Marker;
    let k = size / 2.0;
    let v = |dx: f64, dy: f64| Vector3::new(c.0 + dx, c.1 + dy, 0.0);
    let mut out = Vec::new();
    match m {
        Marker::X | Marker::Plus => {
            let ends = if m == Marker::X { [((-k, -k), (k, k)), ((-k, k), (k, -k))] } else { [((-k, 0.0), (k, 0.0)), ((0.0, -k), (0.0, k))] };
            for ((x0, y0), (x1, y1)) in ends {
                out.push(EntityType::Line(Line::from_points(v(x0, y0), v(x1, y1))));
            }
        }
        Marker::Circle => out.push(EntityType::Circle(Circle::from_center_radius(v(0.0, 0.0), k))),
        Marker::Dot => {
            let d = size / 8.0;
            // Solid corners go 1, 2, then 4, 3 (Z order).
            out.push(EntityType::Solid(Solid::new(v(-d, -d), v(d, -d), v(-d, d), v(d, d))));
        }
    }
    for e in &mut out {
        e.common_mut().layer = layer.into();
    }
    out
}

/// Every layer a project's points can have been drawn on: the standard two,
/// the description keys' layers and the points' own (`LAYER=` at import).
pub fn point_layers(keys: &[civil_engine::points::DescKey], points: &[civil_engine::points::CogoPoint]) -> Vec<String> {
    let mut out = vec![LAYER_POINTS.to_owned(), LAYER_POINTS_LBL.to_owned()];
    add_layers(&mut out, keys.iter().filter_map(|k| k.layer.clone()));
    add_layers(&mut out, points.iter().filter_map(|p| p.layer.clone()));
    out
}

/// Add layer names to `layers`, skipping the ones already there (names
/// ignore case).
fn add_layers(layers: &mut Vec<String>, names: impl IntoIterator<Item = String>) {
    for l in names {
        if !layers.iter().any(|x| x.eq_ignore_ascii_case(&l)) {
            layers.push(l);
        }
    }
}

/// The layers a redraw must erase: the current points' ([`point_layers`])
/// and the `old` ones' too. A point deleted since is gone from the store,
/// so its own `LAYER=` would drop out of the list, leaving its drawing
/// behind.
pub fn point_layers_changed(keys: &[civil_engine::points::DescKey], points: &[civil_engine::points::CogoPoint], old: &[civil_engine::points::CogoPoint]) -> Vec<String> {
    let mut out = point_layers(keys, points);
    add_layers(&mut out, point_layers(keys, old));
    out
}

/// Create a layer if it's missing (Civil-OCS's standard ones come from [`ensure_layers`]).
pub fn ensure_layer(host: &mut dyn HostApi, name: &str, color: i16) {
    host.add_layer(LayerConfig { name: name.into(), color: Some(Color::from_index(color)), ..Default::default() });
}

fn polyline(points: &[Point], z: f64, layer: &str) -> EntityType {
    let mut pl = LwPolyline::new();
    let closed = points.len() > 3 && points.first() == points.last();
    let pts = if closed { &points[..points.len() - 1] } else { points };
    for p in pts {
        pl.add_point(Vector2::new(p.e, p.n));
    }
    pl.is_closed = closed;
    pl.elevation = z;
    pl.common.layer = layer.into();
    EntityType::LwPolyline(pl)
}

/// Colour of range `k` of analysis `a` with range `bounds`: the diverging
/// cut/fill scheme ([`cut_fill_color`]) for a cut/fill analysis, plain
/// red and green ([`two_tone_color`]) for a two-colour one, the hue ramp
/// ([`analysis_color`]) for the others.
pub fn range_color(a: &civil_engine::surface::Analysis, bounds: &[(f64, f64)], k: usize) -> (u8, u8, u8) {
    match a.kind {
        civil_engine::surface::AnalysisKind::CutFill if a.two_tone() => two_tone_color(bounds, k),
        civil_engine::surface::AnalysisKind::CutFill => cut_fill_color(bounds, k),
        kind => analysis_color(kind, k, bounds.len()),
    }
}

/// The plain cut colour (red) of the two-colour cut/fill map and of the
/// depth labels in cut: true colour, readable on dark and light
/// backgrounds.
pub const CUT_COLOR: (u8, u8, u8) = (230, 30, 30);
/// The plain fill colour (green) of the two-colour map and of the depth
/// labels in fill.
pub const FILL_COLOR: (u8, u8, u8) = (30, 170, 30);

/// Colour of range `k` of a two-colour cut/fill analysis: [`CUT_COLOR`]
/// for a cut range (at or below zero), [`FILL_COLOR`] for a fill range; a
/// range that somehow holds both, or none, is grey.
pub fn two_tone_color(bounds: &[(f64, f64)], k: usize) -> (u8, u8, u8) {
    match bounds.get(k) {
        Some(&(_, hi)) if hi <= 0.0 => CUT_COLOR,
        Some(&(lo, _)) if lo >= 0.0 => FILL_COLOR,
        _ => (160, 160, 160),
    }
}

/// The depth labels of volume surface `tin` on a grid of `step` (Civil
/// 3D's spot elevation grid on a volume surface): `C0.35` / `F0.20` text
/// `h` high, centred on each grid point the surface covers, on
/// `C-TOPO-DPTH`, red ([`CUT_COLOR`]) in cut and green ([`FILL_COLOR`])
/// in fill. None off the surface, in holes, or within 0.005 m of zero.
pub fn depth_label_entities(tin: &civil_engine::surface::Tin, step: f64, h: f64) -> Vec<EntityType> {
    use crate::sview::text;
    tin.depth_labels(step)
        .iter()
        .map(|l| {
            let mut e = text(l.text(), (l.at.e, l.at.n), h, TextHorizontalAlignment::Center, TextVerticalAlignment::Middle, LAYER_TOPO_DPTH);
            let (r, g, b) = if l.is_cut() { CUT_COLOR } else { FILL_COLOR };
            e.common_mut().color = Color::Rgb { r, g, b };
            e
        })
        .collect()
}

/// The depth label grid step a style draws with: `DEPTHGRID=` as set, or
/// the automatic one for the surface's extent.
pub fn depth_grid_step(tin: &civil_engine::surface::Tin, style: &civil_engine::surface::SurfaceStyle) -> f64 {
    style.depth_grid.unwrap_or_else(|| tin.plan_extent().map_or(1.0, civil_engine::surface::depth_label_auto_step))
}

/// Colour of cut/fill range `k` of `bounds` (depths, ascending, never
/// straddling zero): cut ranges (at or below zero) in reds, fill ranges in
/// blues, deeper darker on each side; a range that somehow holds both is
/// grey. True colour, mid-range tones that read on dark and light
/// backgrounds alike (the darkest is well above black, the lightest well
/// below white).
pub fn cut_fill_color(bounds: &[(f64, f64)], k: usize) -> (u8, u8, u8) {
    let cut = bounds.iter().filter(|&&(_, hi)| hi <= 0.0).count();
    let fill = bounds.iter().filter(|&&(lo, _)| lo >= 0.0).count();
    let Some(&(lo, hi)) = bounds.get(k) else { return (160, 160, 160) };
    // How deep this range is on its side, 0 (shallowest) to 1 (deepest),
    // with one range taking the middle tone.
    let (depth, light, dark) = if hi <= 0.0 {
        ((cut - k) as f64 / (cut + 1) as f64, (250.0, 170.0, 150.0), (150.0, 15.0, 15.0))
    } else if lo >= 0.0 {
        ((k + 1 - cut) as f64 / (fill + 1) as f64, (160.0, 200.0, 255.0), (15.0, 60.0, 170.0))
    } else {
        return (160, 160, 160);
    };
    let mix = |a: f64, b: f64| (a + (b - a) * depth).round() as u8;
    (mix(light.0, dark.0), mix(light.1, dark.1), mix(light.2, dark.2))
}

/// Colour of analysis range `k` of `n`: blue (low) to red (high) for
/// elevation and slope, round the colour wheel for direction (from north).
pub fn analysis_color(kind: civil_engine::surface::AnalysisKind, k: usize, n: usize) -> (u8, u8, u8) {
    let t = if n > 1 { k as f64 / (n - 1) as f64 } else { 0.0 };
    let hue = match kind {
        civil_engine::surface::AnalysisKind::Direction => k as f64 / n.max(1) as f64 * 360.0,
        _ => (1.0 - t) * 240.0,
    };
    // HSV with full saturation and value.
    let h = hue / 60.0;
    let x = 1.0 - (h % 2.0 - 1.0).abs();
    let (r, g, b) = match h as u32 {
        0 => (1.0, x, 0.0),
        1 => (x, 1.0, 0.0),
        2 => (0.0, 1.0, x),
        3 => (0.0, x, 1.0),
        4 => (x, 0.0, 1.0),
        _ => (1.0, 0.0, x),
    };
    ((r * 255.0).round() as u8, (g * 255.0).round() as u8, (b * 255.0).round() as u8)
}

/// A solid (filled) hatch around `ring` (drawing x, y) on `layer`, in
/// `color`; the profile view's cut and fill fills use the same entity.
pub fn solid_hatch(ring: &[Vector2], color: Color, layer: &str) -> EntityType {
    use ocs_plugin_api::host::codec::entities::{BoundaryEdge, BoundaryPath, Hatch, PolylineEdge};
    let mut h = Hatch::solid();
    let mut path = BoundaryPath::external();
    path.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(ring.to_vec(), true)));
    h.add_path(path);
    h.common.layer = layer.into();
    h.common.color = color;
    EntityType::Hatch(Box::new(h))
}

/// A surface as its style says: contours (polylines at their elevation,
/// major ones labelled), triangle edges (3D lines), the boundary.
pub fn surface_entities(s: &civil_engine::surface::SurfaceData, text_height: f64) -> Vec<EntityType> {
    let (tin, style) = (&s.tin, &s.style);
    let mut out = Vec::new();
    if let Some(a) = &style.analysis {
        if style.bands && a.kind.by_elevation() {
            // Banding fills each range's clipped pieces instead of colouring
            // whole triangles: the same clipping as the analysis areas.
            let bounds = tin.analysis(a).1;
            for (k, pieces) in tin.analysis_pieces(a).iter().enumerate() {
                let (r, g, b) = range_color(a, &bounds, k);
                for poly in pieces {
                    let ring: Vec<Vector2> = poly.iter().map(|p| Vector2::new(p[1], p[0])).collect();
                    out.push(solid_hatch(&ring, Color::Rgb { r, g, b }, LAYER_TOPO_BAND));
                }
            }
        } else {
            let (idx, bounds) = tin.analysis(a);
            for (t, k) in tin.triangles.iter().zip(idx) {
                let [p0, p1, p2] = t.map(|i| tin.vertices[i as usize]).map(|v| Vector3::new(v[1], v[0], v[2]));
                let mut so = Solid::new(p0, p1, p2, p2);
                so.common.layer = LAYER_TOPO_ANLS.into();
                so.common.color = match k {
                    Some(k) => {
                        let (r, g, b) = range_color(a, &bounds, k);
                        Color::Rgb { r, g, b }
                    }
                    None => Color::Index(8),
                };
                out.push(EntityType::Solid(so));
            }
        }
    }
    if let (Some(a), Some([n, e])) = (&style.analysis, style.legend) {
        out.extend(legend_entities(&s.name, tin, a, Point::new(n, e), text_height));
    }
    // A label at the contour's middle vertex, along it, reading upright.
    let label = |line: &[Point], z: f64| {
        let m = line.len() / 2;
        let (a, b) = (line[m.saturating_sub(1)], line[m.min(line.len() - 1)]);
        let mut ang = (b.n - a.n).atan2(b.e - a.e);
        if ang.abs() > std::f64::consts::FRAC_PI_2 {
            ang += std::f64::consts::PI;
        }
        let mid = Point::new((a.n + b.n) / 2.0, (a.e + b.e) / 2.0);
        let at = Vector3::new(mid.e + ang.sin() * text_height / 2.0, mid.n - ang.cos() * text_height / 2.0, z);
        let mut t = Text::with_value(format!("{z:.2}"), at).with_height(text_height).with_rotation(ang);
        t.common.layer = LAYER_TOPO_LBL.into();
        EntityType::Text(t)
    };
    // A user contour at the same elevation replaces the regular one, so the line isn't doubled.
    let is_user = |z: f64| style.user_contours.iter().any(|u| (u - z).abs() <= 1e-6);
    if style.contours {
        // CONTOURCOLOR=range: each contour takes the colour of the elevation
        // range holding its z (the upper range on a bound). The command keeps
        // that option in step with the analysis; a file saying otherwise is
        // drawn as it says, without colours.
        let bounds = match (&style.analysis, style.contour_color) {
            (Some(a), civil_engine::surface::ContourColor::Range) if a.kind.by_elevation() => Some((a, tin.analysis(a).1)),
            _ => None,
        };
        for (z, major) in contour_levels(tin, style) {
            if is_user(z) {
                continue;
            }
            for line in tin.contours_at(z) {
                if line.len() < 2 {
                    continue;
                }
                let mut e = polyline(&line, z, if major { LAYER_TOPO_MAJOR } else { LAYER_TOPO_MINOR });
                if let Some((a, bounds)) = &bounds {
                    if let Some(k) = civil_engine::surface::range_index(bounds, z) {
                        let (r, g, b) = range_color(a, bounds, k);
                        e.common_mut().color = Color::Rgb { r, g, b };
                    }
                }
                out.push(e);
                if major && style.labels {
                    out.push(label(&line, z));
                }
            }
        }
    }
    // User contours: whether regular contours are shown or not, in the
    // layer's colour, labelled like major contours. Off the surface, none.
    for &z in &style.user_contours {
        for line in tin.contours_at(z) {
            if line.len() < 2 {
                continue;
            }
            out.push(polyline(&line, z, LAYER_TOPO_USER));
            if style.labels {
                out.push(label(&line, z));
            }
        }
    }
    if style.triangles {
        let mut seen = std::collections::HashSet::new();
        for t in &tin.triangles {
            for k in 0..3 {
                let (i, j) = (t[k], t[(k + 1) % 3]);
                if seen.insert((i.min(j), i.max(j))) {
                    let (a, b) = (tin.vertices[i as usize], tin.vertices[j as usize]);
                    let mut l = Line::from_points(Vector3::new(a[1], a[0], a[2]), Vector3::new(b[1], b[0], b[2]));
                    l.common.layer = LAYER_TOPO_TIN.into();
                    out.push(EntityType::Line(l));
                }
            }
        }
    }
    if style.points {
        // The cheapest entity there is, one per vertex. RD_SURFSTYLE refuses
        // POINTS=on over the cap; a surface that grew past it since draws none.
        let pts = surface_points(tin);
        if pts.len() <= SURFACE_POINTS_CAP {
            use ocs_plugin_api::host::codec::entities::Point as DxfPoint;
            out.reserve(pts.len());
            out.extend(pts.into_iter().map(|v| {
                let mut p = DxfPoint::from_coords(v[1], v[0], v[2]);
                p.common.layer = LAYER_TOPO_PNTS.into();
                EntityType::Point(p)
            }));
        }
    }
    if style.boundary {
        for b in tin.boundary() {
            out.push(polyline(&b, 0.0, LAYER_TOPO_BNDY));
        }
    }
    if style.slope_arrows {
        // Civil 3D's slope arrows: one per triangle, centred on its
        // centroid, pointing downhill, at the centroid's elevation.
        let len = style.arrow_length;
        for t in &tin.triangles {
            let [a, b, c] = t.map(|i| tin.vertices[i as usize]);
            let (z, _, az) = civil_engine::surface::triangle_values(a, b, c);
            let Some(az) = az else { continue };
            let az = az.to_radians();
            let (dx, dy) = (az.sin(), az.cos());
            let (x, y) = ((a[1] + b[1] + c[1]) / 3.0, (a[0] + b[0] + c[0]) / 3.0);
            for (p, q) in arrow_strokes((x - dx * len / 2.0, y - dy * len / 2.0), (dx, dy), len) {
                let mut l = Line::from_points(Vector3::new(p.0, p.1, z), Vector3::new(q.0, q.1, z));
                l.common.layer = LAYER_TOPO_ARRW.into();
                out.push(EntityType::Line(l));
            }
        }
    }
    if style.depth_labels && s.definition.is_volume() {
        // Only a volume surface's elevations are depths: the command keeps
        // the flag off elsewhere, and a file saying otherwise draws none.
        out.extend(depth_label_entities(tin, depth_grid_step(tin, style), text_height));
    }
    out
}

/// A surface's points (northing, easting, elevation): only the vertices
/// some triangle uses (a boundary may leave others out).
pub fn surface_points(tin: &civil_engine::surface::Tin) -> Vec<[f64; 3]> {
    let mut used = vec![false; tin.vertices.len()];
    for t in &tin.triangles {
        for &i in t {
            used[i as usize] = true;
        }
    }
    tin.vertices.iter().zip(used).filter(|(_, u)| *u).map(|(v, _)| *v).collect()
}

/// Civil 3D's watershed display: the divides between basins as 3D
/// polylines on `C-TOPO-WSHD`; on `C-TOPO-WOUT` each basin's outlet, a 3D
/// polyline along the border for a boundary segment, a 1 m circle at the
/// point for a boundary point or depression (one per low vertex of a level
/// low run), the outline of its flat triangles for a flat area.
pub fn watershed_entities(tin: &civil_engine::surface::Tin, w: &civil_engine::surface::Watersheds) -> Vec<EntityType> {
    use civil_engine::surface::WatershedKind as K;
    use ocs_plugin_api::host::codec::entities::Polyline3D;
    let v = |p: [f64; 3]| Vector3::new(p[1], p[0], p[2]);
    let poly = |pts: &[[f64; 3]], layer: &str| {
        let closed = pts.len() > 3 && pts.first() == pts.last();
        let mut pl = Polyline3D::new();
        for &p in if closed { &pts[..pts.len() - 1] } else { pts } {
            pl.add_vertex(v(p));
        }
        pl.flags.closed = closed;
        pl.common.layer = layer.into();
        EntityType::Polyline3D(pl)
    };
    let mut out: Vec<EntityType> = w.divides(tin).iter().map(|l| poly(l, LAYER_TOPO_WSHD)).collect();
    for (k, b) in w.basins.iter().enumerate() {
        match b.kind {
            K::BoundarySegment if b.outlet.len() >= 2 => out.push(poly(&b.outlet, LAYER_TOPO_WOUT)),
            K::BoundarySegment => {}
            K::BoundaryPoint | K::Depression => {
                for &p in &b.outlet {
                    let mut c = Circle::from_center_radius(v(p), 1.0);
                    c.common.layer = LAYER_TOPO_WOUT.into();
                    out.push(EntityType::Circle(c));
                }
            }
            K::FlatArea => out.extend(w.flat_outline(tin, k).iter().map(|l| poly(l, LAYER_TOPO_WOUT))),
        }
    }
    out
}

/// The basins counted by kind, e.g. "3 basins: 2 boundary segment, 1 depression".
pub fn watershed_summary(w: &civil_engine::surface::Watersheds) -> String {
    use civil_engine::surface::WatershedKind as K;
    let kinds = [K::BoundarySegment, K::BoundaryPoint, K::Depression, K::FlatArea];
    let parts: Vec<String> = kinds
        .iter()
        .filter_map(|&k| {
            let n = w.basins.iter().filter(|b| b.kind == k).count();
            (n > 0).then(|| format!("{n} {}", k.to_string().to_lowercase()))
        })
        .collect();
    let n = w.basins.len();
    if parts.is_empty() {
        "none".into()
    } else {
        format!("{n} basin{}: {}", if n == 1 { "" } else { "s" }, parts.join(", "))
    }
}

/// An arrow `len` long from `tail` along the unit direction `(dx, dy)`
/// (drawing x, y): the shaft, then two head strokes len/5 long, 25° off
/// the shaft, back from the tip.
fn arrow_strokes(tail: (f64, f64), (dx, dy): (f64, f64), len: f64) -> [((f64, f64), (f64, f64)); 3] {
    let tip = (tail.0 + dx * len, tail.1 + dy * len);
    let head = |turn: f64| {
        let (c, s) = (turn.cos(), turn.sin());
        let (bx, by) = (-dx * c + dy * s, -dx * s - dy * c);
        (tip, (tip.0 + bx * len / 5.0, tip.1 + by * len / 5.0))
    };
    [(tail, tip), head(0.436), head(-0.436)]
}

/// Civil 3D's analysis legend table, upper-left corner at `at`, on
/// `C-SURF-LEGD`: the title above, then per range a colour swatch, its
/// minimum and maximum, plan area and share of the surface (and a grey row
/// for flat triangles, which have no direction).
pub fn legend_entities(name: &str, tin: &civil_engine::surface::Tin, a: &civil_engine::surface::Analysis, at: Point, h: f64) -> Vec<EntityType> {
    use crate::sview::{line, text};
    use civil_engine::surface::AnalysisKind as K;
    use TextHorizontalAlignment as H;
    use TextVerticalAlignment as Va;
    let areas = tin.analysis_areas(a);
    let (what, unit) = match a.kind {
        K::Elevation => ("Elevation", ""),
        K::Slope => ("Slope", "%"),
        K::Direction => ("Direction", "°"),
        K::CutFill => ("Cut/Fill", " m"),
    };
    let pct = |x: f64| if areas.total > 0.0 { format!("{:.2}", 100.0 * x / areas.total) } else { "-".into() };
    let bounds: Vec<(f64, f64)> = areas.ranges.iter().map(|&(lo, hi, _)| (lo, hi)).collect();
    // A cut/fill range is one cell ("Cut 0.50–1.00 m"); the others two
    // (minimum, maximum). A two-colour map has a Cut row and a Fill row,
    // each with its volume as well.
    let cut_fill = a.kind == K::CutFill;
    let two = a.two_tone();
    let (cut_vol, fill_vol, _) = if two { tin.cut_fill_volume() } else { (0.0, 0.0, 0.0) };
    let volume = |lo: f64, hi: f64| -> Vec<String> {
        if !two {
            vec![]
        } else if hi <= 0.0 {
            vec![format!("{cut_vol:.2}")]
        } else if lo >= 0.0 {
            vec![format!("{fill_vol:.2}")]
        } else {
            vec![String::new()]
        }
    };
    let mut rows: Vec<(Color, Vec<String>)> = areas
        .ranges
        .iter()
        .enumerate()
        .map(|(k, &(lo, hi, ar))| {
            let (r, g, b) = range_color(a, &bounds, k);
            let span = if two {
                vec![civil_engine::surface::two_tone_label(lo, hi)]
            } else if cut_fill {
                vec![civil_engine::surface::cut_fill_label(lo, hi)]
            } else {
                vec![format!("{lo:.2}{unit}"), format!("{hi:.2}{unit}")]
            };
            (Color::Rgb { r, g, b }, [vec![String::new()], span, vec![format!("{ar:.2}"), pct(ar)], volume(lo, hi)].concat())
        })
        .collect();
    if areas.unclassified > 0.0 {
        // A flat triangle has no direction; for the other kinds a triangle
        // without a value is one with no plan area (a vertical sliver).
        let what = if a.kind == K::Direction { "flat" } else { "no value" };
        let span = if cut_fill { vec![what.to_string()] } else { vec![what.into(), String::new()] };
        let tail = if two { vec![String::new()] } else { vec![] };
        rows.push((Color::Index(8), [vec![String::new()], span, vec![format!("{:.2}", areas.unclassified), pct(areas.unclassified)], tail].concat()));
    }
    let heads: &[&str] = if two {
        &["Colour", "Range", "Area (m²)", "% of Surface", "Volume (m³)"]
    } else if cut_fill {
        &["Colour", "Range", "Area (m²)", "% of Surface"]
    } else {
        &["Colour", "Minimum", "Maximum", "Area (m²)", "% of Surface"]
    };
    let cells: Vec<Vec<String>> = rows.iter().map(|r| r.1.clone()).collect();
    let widths = crate::geotable::column_widths(heads, &cells, h);
    let width: f64 = widths.iter().sum();
    let rh = 2.0 * h;
    let (x0, y0) = (at.e, at.n);
    let lines = rows.len() + 1;
    let mut out = vec![text(format!("{what} Analysis — {name}"), (x0 + width / 2.0, y0 + h / 2.0), 1.2 * h, H::Center, Va::Bottom, LAYER_SURF_LEGD)];
    for k in 0..=lines {
        let y = y0 - k as f64 * rh;
        out.push(line((x0, y), (x0 + width, y), LAYER_SURF_LEGD));
    }
    let mut x = x0;
    for k in 0..=widths.len() {
        out.push(line((x, y0), (x, y0 - lines as f64 * rh), LAYER_SURF_LEGD));
        if k < widths.len() {
            x += widths[k];
        }
    }
    let all = std::iter::once((None, heads.iter().map(|s| s.to_string()).collect::<Vec<_>>())).chain(rows.into_iter().map(|(c, r)| (Some(c), r)));
    for (i, (color, row)) in all.enumerate() {
        let (top, bottom) = (y0 - i as f64 * rh, y0 - (i + 1) as f64 * rh);
        if let Some(color) = color {
            // The swatch, inset in the colour cell (Solid corners zig-zag).
            let m = 0.4 * h;
            let (l, r, t, b) = (x0 + m, x0 + widths[0] - m, top - m, bottom + m);
            let mut so = Solid::new(Vector3::new(l, b, 0.0), Vector3::new(r, b, 0.0), Vector3::new(l, t, 0.0), Vector3::new(r, t, 0.0));
            so.common.layer = LAYER_SURF_LEGD.into();
            so.common.color = color;
            out.push(EntityType::Solid(so));
        }
        let mut x = x0;
        for (j, c) in row.into_iter().enumerate() {
            if !c.is_empty() {
                out.push(text(c, (x + widths[j] / 2.0, (top + bottom) / 2.0), h, H::Center, Va::Middle, LAYER_SURF_LEGD));
            }
            x += widths[j];
        }
    }
    out
}

/// What `RD_SURFEXTRACT` takes from a surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extract {
    Contours,
    Triangles,
    Points,
    Border,
}

/// Plain entities copied out of a surface (Civil 3D's Extract Objects),
/// all on `layer`: contours (major and minor) as polylines at their
/// elevation, triangles as 3D faces, vertices as points, and the border
/// rings (outer and holes) as closed 3D polylines.
pub fn extract_entities(tin: &civil_engine::surface::Tin, style: &civil_engine::surface::SurfaceStyle, what: Extract, layer: &str) -> Vec<EntityType> {
    use ocs_plugin_api::host::codec::entities::{Face3D, Point as DxfPoint, Polyline3D};
    let v3 = |v: [f64; 3]| Vector3::new(v[1], v[0], v[2]);
    let mut out: Vec<EntityType> = match what {
        Extract::Contours => contour_levels(tin, style).into_iter().flat_map(|(z, _)| tin.contours_at(z).into_iter().filter(|l| l.len() >= 2).map(move |l| polyline(&l, z, layer))).collect(),
        Extract::Triangles => tin.triangles.iter().map(|t| EntityType::Face3D(Face3D::triangle(v3(tin.vertices[t[0] as usize]), v3(tin.vertices[t[1] as usize]), v3(tin.vertices[t[2] as usize])))).collect(),
        Extract::Points => {
            surface_points(tin).into_iter().map(|v| EntityType::Point(DxfPoint::from_coords(v[1], v[0], v[2]))).collect()
        }
        Extract::Border => tin
            .boundary()
            .into_iter()
            .map(|mut ring| {
                if ring.len() > 2 && ring.first() == ring.last() {
                    ring.pop();
                }
                let mut pl = Polyline3D::from_points(ring.iter().map(|p| Vector3::new(p.e, p.n, tin.elevation_at(*p).unwrap_or(0.0))).collect());
                pl.close();
                EntityType::Polyline3D(pl)
            })
            .collect(),
    };
    for e in &mut out {
        e.common_mut().layer = layer.into();
    }
    out
}

/// The alignment as one polyline (arcs as bulges) on `C-ALIGN`.
pub fn alignment_polyline(a: &Alignment) -> EntityType {
    let all: Vec<&Element> = a.elements.iter().collect();
    run_polyline(&all, &plan_box(a))
}

/// The alignment's plan box, (min, max) in (N, E), from its element ends
/// and the stroked points of its curves and spirals. The degenerate box of
/// an alignment with no elements is the origin.
pub fn plan_box(a: &Alignment) -> (Point, Point) {
    let mut min = Point::new(f64::INFINITY, f64::INFINITY);
    let mut max = Point::new(f64::NEG_INFINITY, f64::NEG_INFINITY);
    let mut fold = |p: Point| {
        min = Point::new(min.n.min(p.n), min.e.min(p.e));
        max = Point::new(max.n.max(p.n), max.e.max(p.e));
    };
    for e in &a.elements {
        fold(e.start());
        fold(e.end());
        match e {
            Element::Line(_) => {}
            Element::Curve(c) => {
                for s in c.stroke_stations(FLAT_CURVE_BOX_SAGITTA) {
                    if let Ok(p) = c.point_at(s) {
                        fold(p);
                    }
                }
            }
            Element::Spiral(sp) => {
                for s in sp.stroke_stations(FLAT_CURVE_BOX_SAGITTA) {
                    if let Ok(p) = sp.point_at(s) {
                        fold(p);
                    }
                }
            }
        }
    }
    if min.n.is_finite() && max.n.is_finite() {
        (min, max)
    } else {
        (Point::new(0.0, 0.0), Point::new(0.0, 0.0))
    }
}

/// Sagitta for the points [`plan_box`] takes from curves and spirals: the
/// box only sizes the margin of [`flat_curve`], so 0.1 m is plenty.
const FLAT_CURVE_BOX_SAGITTA: f64 = 0.1;

/// Margin around the alignment's plan box that a curve's circle may reach,
/// as a fraction of the box's diagonal (see [`flat_curve`]).
pub const FLAT_CURVE_MARGIN: f64 = 0.5;

/// A flat curve: one whose full circle (centre ± radius) reaches outside
/// `plan_box` grown by [`FLAT_CURVE_MARGIN`] of its diagonal on every side.
///
/// Such a curve is drawn as chords, not as a bulge arc. OCS's ZOOM EXTENTS
/// folds a polyline arc's centre and quadrant snap points into the drawing
/// extents (`rendered_wire_bounds_memo` in the host's `camera_ops.rs`), so a
/// road curve of R = 5000 m on an 850 m site made the fit 10 x too wide, the
/// drawing a speck, and every frame of the zoom back in slow
/// (docs/lag-check.md, part 3). A curb return or a crest curve of a normal
/// radius keeps its true arc.
pub fn flat_curve(c: &civil_engine::alignment::Curve, plan_box: (Point, Point)) -> bool {
    let (min, max) = plan_box;
    let margin = FLAT_CURVE_MARGIN * (max.n - min.n).hypot(max.e - min.e);
    let r = c.radius.abs();
    c.center.n - r < min.n - margin || c.center.n + r > max.n + margin || c.center.e - r < min.e - margin || c.center.e + r > max.e + margin
}

/// The consecutive `elements` as one polyline on `C-ALIGN`. A curve is a
/// bulge arc, unless it is a [`flat_curve`] of the alignment whose box
/// `plan_box` is: that one is chords within [`SPIRAL_SAGITTA`] of the arc,
/// like a spiral.
fn run_polyline(elements: &[&Element], plan_box: &(Point, Point)) -> EntityType {
    let mut pl = LwPolyline::new();
    for e in elements {
        let p = cad(e.start());
        let flat = matches!(e, Element::Curve(c) if flat_curve(c, *plan_box));
        let bulge = match e {
            Element::Line(_) | Element::Spiral(_) => 0.0,
            Element::Curve(_) if flat => 0.0,
            // The drawing frame is the real world, so ccw is a positive bulge.
            Element::Curve(c) => match c.rotation {
                Rotation::Ccw => (c.delta / 4.0).tan(),
                Rotation::Cw => -(c.delta / 4.0).tan(),
            },
        };
        pl.add_vertex(LwVertex::with_bulge(Vector2::new(p.x, p.y), bulge));
        let stroke: Vec<Point> = match e {
            Element::Spiral(sp) => sp.stroke_stations(SPIRAL_SAGITTA).into_iter().skip(1).filter_map(|s| sp.point_at(s).ok()).collect(),
            Element::Curve(c) if flat => c.stroke_stations(SPIRAL_SAGITTA).into_iter().skip(1).filter_map(|s| c.point_at(s).ok()).collect(),
            _ => Vec::new(),
        };
        for q in stroke {
            let q = cad(q);
            pl.add_point(Vector2::new(q.x, q.y));
        }
    }
    if let Some(last) = elements.last() {
        let end = cad(last.end());
        pl.add_point(Vector2::new(end.x, end.y));
    }
    pl.common.layer = LAYER_ALIGN.into();
    EntityType::LwPolyline(pl)
}

/// The alignment's colour for an element, per the set.
fn element_color(e: &Element, set: &LabelSet) -> i16 {
    match e {
        Element::Line(_) => set.line_color,
        Element::Curve(_) => set.curve_color,
        Element::Spiral(_) => set.spiral_color,
    }
}

/// The alignment on `C-ALIGN`, coloured by element type per the set: one
/// polyline when no element has a colour of its own (as always), else one
/// polyline per run of consecutive elements with the same colour. Direction
/// arrows (when the set has them) follow.
pub fn alignment_plan(a: &Alignment, set: &LabelSet) -> Vec<EntityType> {
    let colors: Vec<i16> = a.elements.iter().map(|e| element_color(e, set)).collect();
    let mut out = Vec::new();
    if colors.iter().all(|&c| c == COLOR_BYLAYER) {
        out.push(alignment_polyline(a));
    } else {
        let plan_box = plan_box(a);
        let mut i = 0;
        while i < colors.len() {
            let j = (i..colors.len()).find(|&j| colors[j] != colors[i]).unwrap_or(colors.len());
            let run: Vec<&Element> = a.elements[i..j].iter().collect();
            let mut pl = run_polyline(&run, &plan_box);
            if colors[i] != COLOR_BYLAYER {
                pl.common_mut().color = Color::from_index(colors[i]);
            }
            out.push(pl);
            i = j;
        }
    }
    if set.arrows {
        out.extend(alignment_arrows(a, set));
    }
    out
}

/// Refuses arrows spaced so closely that they would make over a million
/// polylines; call before [`alignment_plan`].
pub fn check_arrows(a: &Alignment, set: &LabelSet) -> Result<(), String> {
    const MAX_ARROWS: f64 = 1e6;
    let step = if set.major_station > 0.0 { set.major_station } else { LabelSet::default().major_station };
    if set.arrows && a.length / step > MAX_ARROWS {
        return Err(format!("Increment for the arrows ({step} m) is too small: more than {MAX_ARROWS} arrows"));
    }
    Ok(())
}

/// Direction arrows on `C-ALIGN-LBL`: a closed triangle (length 1.5 x the
/// text height) pointing along the alignment in the middle of each major
/// station interval, the last, partial interval included.
pub fn alignment_arrows(a: &Alignment, set: &LabelSet) -> Vec<EntityType> {
    let step = if set.major_station > 0.0 { set.major_station } else { LabelSet::default().major_station };
    let s0 = a.station_to_internal(a.sta_start);
    let s1 = s0 + a.length;
    let len = set.text_height * 1.5;
    let mut out = Vec::new();
    // Intervals of `step` along the length from the start; stationing may
    // begin mid-interval, but the arrows sit along the length.
    let mut from = s0;
    while from < s1 - 1e-9 {
        let to = (from + step).min(s1);
        let mid = (from + to) / 2.0;
        // Direction from the points either side of the middle.
        let d = (to - from).min(0.01) / 2.0;
        if let (Ok(p), Ok(q)) = (a.point_at_internal(mid), a.point_at_internal(mid + d)) {
            let back = a.point_at_internal(mid - d).unwrap_or(p);
            let (de, dn) = (q.e - back.e, q.n - back.n);
            let norm = de.hypot(dn);
            if norm > 1e-12 {
                let (ue, un) = (de / norm, dn / norm);
                let tip = (p.e + ue * len / 2.0, p.n + un * len / 2.0);
                let (be, bn) = (p.e - ue * len / 2.0, p.n - un * len / 2.0);
                let l = (be - un * len / 4.0, bn + ue * len / 4.0);
                let r = (be + un * len / 4.0, bn - ue * len / 4.0);
                let mut pl = LwPolyline::new();
                for (x, y) in [tip, l, r] {
                    pl.add_point(Vector2::new(x, y));
                }
                pl.is_closed = true;
                pl.common.layer = LAYER_ALIGN_LBL.into();
                out.push(EntityType::LwPolyline(pl));
            }
        }
        from = to;
    }
    out
}

/// Largest gap between a spiral and its polyline, in drawing units (m).
const SPIRAL_SAGITTA: f64 = 0.001;

/// The tangent lines through the PIs (Road draws them too), or `None` when
/// the alignment has no PI form (curves of 180° or more, compound spirals).
pub fn alignment_pi_lines(a: &Alignment, set: &LabelSet) -> Option<EntityType> {
    if !set.pi_lines {
        return None;
    }
    let pis = civil_engine::alignment::build::to_pis(a).ok()?;
    let mut pl = LwPolyline::new();
    for p in pis {
        let q = cad(p.point);
        pl.add_point(Vector2::new(q.x, q.y));
    }
    pl.common.layer = LAYER_ALIGN_PI.into();
    Some(EntityType::LwPolyline(pl))
}

/// A drawing polyline's segments in engine coordinates. Bulges keep their
/// meaning: both use the real-world counter-clockwise sense.
pub fn polyline_segments(pl: &LwPolyline) -> Vec<Segment> {
    let pts: Vec<(Point, f64)> = pl.vertices.iter().map(|v| (Point::new(v.location.y, v.location.x), v.bulge)).collect();
    let mut out: Vec<Segment> =
        pts.windows(2).map(|w| Segment { start: w[0].0, end: w[1].0, bulge: w[0].1 }).collect();
    // Two vertices close only through an arc (a circle drawn as two bulges).
    if pl.is_closed && (pts.len() > 2 || (pts.len() == 2 && pts[1].1.abs() > 1e-12)) {
        let (last, first) = (pts[pts.len() - 1], pts[0]);
        out.push(Segment { start: last.0, end: first.0, bulge: last.1 });
    }
    out
}

/// An arc in drawing coordinates as a segment. `flip` is a negative
/// extrusion (normal z < 0): the arc is stored mirrored in x.
pub fn arc_segment(center: (f64, f64), radius: f64, start_angle: f64, end_angle: f64, flip: bool) -> Segment {
    let sweep = (end_angle - start_angle).rem_euclid(std::f64::consts::TAU);
    let sx = if flip { -1.0 } else { 1.0 };
    let at = |a: f64| Point::new(center.1 + radius * a.sin(), sx * (center.0 + radius * a.cos()));
    Segment { start: at(start_angle), end: at(end_angle), bulge: sx * (sweep / 4.0).tan() }
}

/// The path of a line, arc or polyline (lightweight, heavy 2D with bulges,
/// or 3D flattened to XY), as segments; `None` for any other entity.
pub fn entity_segments(e: &EntityType) -> Option<Vec<Segment>> {
    let pt = |v: &Vector3| Point::new(v.y, v.x);
    let straight = |pts: Vec<(Point, f64)>, closed: bool| {
        let mut out: Vec<Segment> = pts.windows(2).map(|w| Segment { start: w[0].0, end: w[1].0, bulge: w[0].1 }).collect();
        if closed && (pts.len() > 2 || (pts.len() == 2 && pts[1].1.abs() > 1e-12)) {
            out.push(Segment { start: pts[pts.len() - 1].0, end: pts[0].0, bulge: pts[pts.len() - 1].1 });
        }
        out
    };
    Some(match e {
        EntityType::LwPolyline(pl) => polyline_segments(pl),
        EntityType::Polyline2D(pl) => straight(pl.vertices.iter().map(|v| (pt(&v.location), v.bulge)).collect(), pl.is_closed()),
        EntityType::Polyline(pl) => straight(pl.vertices.iter().map(|v| (pt(&v.location), 0.0)).collect(), pl.is_closed()),
        EntityType::Polyline3D(pl) => straight(pl.vertices.iter().map(|v| (pt(&v.position), 0.0)).collect(), pl.flags.closed),
        EntityType::Line(l) => vec![Segment { start: pt(&l.start), end: pt(&l.end), bulge: 0.0 }],
        EntityType::Arc(a) => vec![arc_segment((a.center.x, a.center.y), a.radius, a.start_angle, a.end_angle, a.normal.z < 0.0)],
        _ => return None,
    })
}

/// What an entity is, for a refusal that names it: `"a Text"`, `"a Circle"`,
/// `"a block reference"`, and so on.
pub fn entity_kind(e: &EntityType) -> &'static str {
    match e {
        EntityType::Point(_) => "a Point",
        EntityType::Line(_) => "a Line",
        EntityType::Circle(_) => "a Circle",
        EntityType::Arc(_) => "an Arc",
        EntityType::Ellipse(_) => "an Ellipse",
        EntityType::Polyline(_) | EntityType::Polyline3D(_) => "a 3D polyline",
        EntityType::Polyline2D(_) => "a 2D polyline",
        EntityType::LwPolyline(_) => "a polyline",
        EntityType::Text(_) => "a Text",
        EntityType::MText(_) => "an MText",
        EntityType::Spline(_) => "a Spline",
        EntityType::Insert(_) => "a block reference",
        EntityType::Dimension(_) => "a Dimension",
        EntityType::Hatch(_) => "a Hatch",
        EntityType::Table(_) => "a Table",
        EntityType::Viewport(_) => "a Viewport",
        EntityType::Leader(_) => "a Leader",
        EntityType::MLine(_) => "an MLine",
        EntityType::Ray(_) => "a Ray",
        EntityType::XLine(_) => "an XLine",
        EntityType::Solid(_) => "a Solid",
        EntityType::Face3D(_) => "a 3D Face",
        EntityType::Mesh(_) => "a Mesh",
        EntityType::RasterImage(_) => "an image",
        _ => "an object",
    }
}

/// The vertices of a closed path (its ends within 1 mm), arcs replaced by
/// chords no more than `max_dev` from the arc; `None` when it isn't closed.
/// The closing vertex isn't repeated.
pub fn closed_outline(segs: &[Segment], max_dev: f64) -> Option<Vec<Point>> {
    let (first, last) = (segs.first()?.start, segs.last()?.end);
    if first.distance(last) > 1e-3 {
        return None;
    }
    let mut out = Vec::new();
    for s in segs {
        out.push(s.start);
        bulge_points(s, max_dev, &mut out);
    }
    Some(out)
}

/// Append the interior points of the arc `s` (chords no more than `max_dev`
/// from it), not its end. A straight segment adds nothing. Coordinates are
/// the drawing frame (x = e, y = n), where a positive bulge turns
/// counter-clockwise.
pub fn bulge_points(s: &Segment, max_dev: f64, out: &mut Vec<Point>) {
    let chord = s.start.distance(s.end);
    if s.bulge.abs() < 1e-12 || chord < 1e-9 {
        return;
    }
    let (x0, y0, x1, y1) = (s.start.e, s.start.n, s.end.e, s.end.n);
    let sweep = 4.0 * s.bulge.atan();
    let r = chord / (2.0 * (sweep / 2.0).sin().abs());
    let d = chord * (1.0 - s.bulge * s.bulge) / (4.0 * s.bulge);
    let (cx, cy) = ((x0 + x1) / 2.0 - d * (y1 - y0) / chord, (y0 + y1) / 2.0 + d * (x1 - x0) / chord);
    let step = if max_dev < r { 2.0 * (1.0 - max_dev / r).acos() } else { std::f64::consts::PI / 2.0 };
    let n = (sweep.abs() / step).ceil().max(1.0) as usize;
    let a0 = (y0 - cy).atan2(x0 - cx);
    for k in 1..n {
        let a = a0 + sweep * k as f64 / n as f64;
        out.push(Point::new(cy + r * a.sin(), cx + r * a.cos()));
    }
}

fn is_multiple(s: f64, step: f64) -> bool {
    ((s / step).round() * step - s).abs() < 1e-6
}

/// A text's footprint in drawing units: an oriented rectangle around its
/// centre, `half_u` along its baseline and `half_v` up it, already padded.
/// The rectangle itself is what overlaps are tested on: a rotated label's
/// axis-aligned bounds can touch another's while its ink is clear, and with
/// the face's exact advances those false clashes would thin labels that fit.
#[derive(Debug, Clone, Copy, PartialEq)]
struct LabelBox {
    centre: (f64, f64),
    /// Unit vector along the baseline.
    u: (f64, f64),
    /// Unit vector up the text.
    v: (f64, f64),
    half_u: f64,
    half_v: f64,
}

impl LabelBox {
    /// The rectangle's four corners (tests check the bounds they give).
    #[cfg(test)]
    fn corners(&self) -> [(f64, f64); 4] {
        let (cx, cy) = self.centre;
        [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(a, b)| {
            (
                cx + self.u.0 * a * self.half_u + self.v.0 * b * self.half_v,
                cy + self.u.1 * a * self.half_u + self.v.1 * b * self.half_v,
            )
        })
    }

    /// The rectangle's axis-aligned bounds: x0, y0, x1, y1.
    #[cfg(test)]
    fn bounds(&self) -> (f64, f64, f64, f64) {
        let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for (x, y) in self.corners() {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        (x0, y0, x1, y1)
    }

    /// How far the rectangle reaches from its centre along a unit axis.
    fn reach(&self, axis: (f64, f64)) -> f64 {
        self.half_u * (self.u.0 * axis.0 + self.u.1 * axis.1).abs()
            + self.half_v * (self.v.0 * axis.0 + self.v.1 * axis.1).abs()
    }

    /// The separating axis test: two oriented rectangles are apart when one
    /// of their four axes leaves a gap. Touching counts as clear.
    fn overlaps(&self, other: &Self) -> bool {
        let apart = |axis: (f64, f64)| {
            let a = self.centre.0 * axis.0 + self.centre.1 * axis.1;
            let b = other.centre.0 * axis.0 + other.centre.1 * axis.1;
            a + self.reach(axis) <= b - other.reach(axis) || b + other.reach(axis) <= a - self.reach(axis)
        };
        !(apart(self.u) || apart(self.v) || apart(other.u) || apart(other.v))
    }

    /// Whether the segment `a`–`b` crosses the rectangle (Liang–Barsky in
    /// the rectangle's own axes). Touching the edge at a point only counts
    /// as clear, so a tick ending exactly on the box does not cut it.
    fn crosses(&self, a: (f64, f64), b: (f64, f64)) -> bool {
        let (u, v) = (self.u, self.v);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let (px, py) = (a.0 - self.centre.0, a.1 - self.centre.1);
        let (mut t0, mut t1) = (0.0f64, 1.0f64);
        for (pos, d, half) in [
            (px * u.0 + py * u.1, dx * u.0 + dy * u.1, self.half_u),
            (px * v.0 + py * v.1, dx * v.0 + dy * v.1, self.half_v),
        ] {
            if d.abs() < 1e-12 {
                if pos < -half || pos > half {
                    return false;
                }
            } else {
                let (mut e0, mut e1) = ((-half - pos) / d, (half - pos) / d);
                if e0 > e1 {
                    std::mem::swap(&mut e0, &mut e1);
                }
                t0 = t0.max(e0);
                t1 = t1.min(e1);
                if t0 > t1 {
                    return false;
                }
            }
        }
        // Only a point's worth inside the box is a touch, not a cut.
        t1 - t0 > 1e-9
    }
}

/// The room a text takes in the drawing, from its anchor, alignment, height
/// and rotation. Widths come from the label face's own advances
/// ([`crate::plabel::width`]), as the profile view's stagger and the label
/// boxes do.
fn text_box(t: &Text) -> LabelBox {
    let w = crate::plabel::width(&t.value, t.height);
    let h = t.height;
    let (sin, cos) = t.rotation.sin_cos();
    // Where the box centre stands, from the insertion point.
    // Left: the insertion is the start of the baseline, so the centre is
    // half a width along the text; Right: half a width back. Vertically the
    // host puts the alignment point on the baseline (Baseline), a height
    // above it (Top — the ink hangs one height below the point) or half a
    // height either side (Middle); see OCS's `justification_offset`.
    let mut fx = 0.0;
    match t.horizontal_alignment {
        TextHorizontalAlignment::Left => fx = w / 2.0,
        TextHorizontalAlignment::Right => fx = -w / 2.0,
        _ => {}
    }
    let mut fy = 0.0;
    match t.vertical_alignment {
        TextVerticalAlignment::Baseline | TextVerticalAlignment::Bottom => fy = h / 2.0,
        TextVerticalAlignment::Top => fy = -h / 2.0,
        _ => {}
    }
    // Along the text (u) and up it (v), then rotated to drawing axes.
    let (ux, uy) = (cos, sin);
    let (vx, vy) = (-sin, cos);
    let (cx, cy) = (t.insertion_point.x + ux * fx + vx * fy, t.insertion_point.y + uy * fx + vy * fy);
    // A little air between labels.
    let pad = 0.15 * h;
    LabelBox { centre: (cx, cy), u: (ux, uy), v: (vx, vy), half_u: w / 2.0 + pad, half_v: h / 2.0 + pad }
}

/// A straight piece of drawn linework a label stands clear of where it can.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Obstacle {
    a: (f64, f64),
    b: (f64, f64),
    /// A station or point tick (a short line across the alignment), as
    /// opposed to a PI tangent line (a polyline). A label that cannot clear
    /// both is moved to clear the ticks first: they cross its ink, while a
    /// tangent line near the PI can only be escaped past the PI.
    tick: bool,
}

/// Plan labels kept so far, so the ones that would overlap are thinned out.
/// Labels are offered in priority order (stationing first, then geometry
/// points, equations, PI labels, …): the first label at a spot wins. The
/// ticks and PI tangent lines of every alignment drawn are kept too, so
/// curve data and PI blocks can stand clear of them where a shift can do it.
#[derive(Debug, Default)]
pub struct LabelSpace {
    kept: Vec<LabelBox>,
    obstacles: Vec<Obstacle>,
}

impl LabelSpace {
    /// Keep `t` unless it overlaps a label already kept; returns whether it
    /// was kept.
    pub fn keep(&mut self, t: &Text) -> bool {
        let b = text_box(t);
        if self.kept.iter().any(|k| k.overlaps(&b)) {
            return false;
        }
        self.kept.push(b);
        true
    }

    /// Keep `wanted` as [`LabelSpace::keep`] does, unless a tick or tangent
    /// line crosses it while `other` (the same label on the other side)
    /// stands clear of every kept label and of the linework: then keep
    /// `other`. `Some(false)` kept `wanted`, `Some(true)` kept `other`,
    /// `None` kept neither (`wanted` overlaps a kept label, as before).
    pub fn keep_clear_side(&mut self, wanted: &Text, other: &Text) -> Option<bool> {
        let b = text_box(wanted);
        if !self.clear_of_labels(&b) {
            return None;
        }
        let crossed = |s: &Self, b: &LabelBox| s.crossed_by(b, true) || s.crossed_by(b, false);
        if crossed(self, &b) {
            let o = text_box(other);
            if self.clear_of_labels(&o) && !crossed(self, &o) {
                self.kept.push(o);
                return Some(true);
            }
        }
        self.kept.push(b);
        Some(false)
    }

    /// Keep a block of texts (a PI label's three lines) as one unit: all of
    /// it when every line is clear, none of it otherwise.
    #[cfg(test)]
    pub fn keep_block(&mut self, texts: &[Text]) -> bool {
        let boxes: Vec<LabelBox> = texts.iter().map(text_box).collect();
        if boxes.iter().any(|b| self.kept.iter().any(|k| k.overlaps(b))) {
            return false;
        }
        self.kept.extend(boxes);
        true
    }

    /// Keep the first block in `candidates` (most wanted first) that stands
    /// clear of every kept label and of the tick and tangent linework. When
    /// none clears both, the first block that at least stands clear of the
    /// ticks is kept; when none does, the first that stands clear of the
    /// kept labels — labels are thinned against each other, the linework is
    /// avoided where a shift can do it. `None` when no candidate can be
    /// kept.
    pub fn keep_best(&mut self, candidates: Vec<Vec<Text>>) -> Option<Vec<Text>> {
        let mut tick_clear: Option<Vec<Text>> = None;
        let mut text_clear: Option<Vec<Text>> = None;
        for texts in candidates {
            let boxes: Vec<LabelBox> = texts.iter().map(text_box).collect();
            if !boxes.iter().all(|b| self.clear_of_labels(b)) {
                continue;
            }
            let clear_ticks = boxes.iter().all(|b| !self.crossed_by(b, true));
            let clear_tangents = boxes.iter().all(|b| !self.crossed_by(b, false));
            if clear_ticks && clear_tangents {
                self.kept.extend(boxes);
                return Some(texts);
            }
            if clear_ticks && tick_clear.is_none() {
                tick_clear = Some(texts);
            } else if text_clear.is_none() {
                text_clear = Some(texts);
            }
        }
        let chosen = tick_clear.or(text_clear);
        if let Some(texts) = &chosen {
            self.kept.extend(texts.iter().map(text_box));
        }
        chosen
    }

    /// Whether the box stands clear of every label kept.
    fn clear_of_labels(&self, b: &LabelBox) -> bool {
        !self.kept.iter().any(|k| k.overlaps(b))
    }

    /// Whether a tick (`tick` true) or a PI tangent line crosses the box.
    fn crossed_by(&self, b: &LabelBox, tick: bool) -> bool {
        self.obstacles.iter().any(|o| o.tick == tick && b.crosses(o.a, o.b))
    }

    /// Take `ents` as something already drawn: every text keeps its box,
    /// every line and polyline becomes an obstacle. Used to seed a drawing
    /// with the plan labels of the alignments already in it.
    pub fn seed(&mut self, ents: &[EntityType]) {
        for e in ents {
            match e {
                EntityType::Text(t) => self.kept.push(text_box(t)),
                _ => self.add_linework(std::slice::from_ref(e)),
            }
        }
    }

    /// Take the linework in `ents` as obstacles: a line is a tick across
    /// the alignment (station, geometry point, equation, superelevation),
    /// a polyline is a PI tangent line.
    pub fn add_linework(&mut self, ents: &[EntityType]) {
        for e in ents {
            match e {
                EntityType::Line(l) => {
                    let a = (l.start.x, l.start.y);
                    let b = (l.end.x, l.end.y);
                    if a.0.is_finite() && a.1.is_finite() && b.0.is_finite() && b.1.is_finite() {
                        self.obstacles.push(Obstacle { a, b, tick: true });
                    }
                }
                // A PI tangent line is a polyline of straight segments.
                EntityType::LwPolyline(pl) => {
                    for w in pl.vertices.windows(2) {
                        self.obstacles.push(Obstacle {
                            a: (w[0].location.x, w[0].location.y),
                            b: (w[1].location.x, w[1].location.y),
                            tick: false,
                        });
                    }
                }
                _ => {}
            }
        }
    }
}

/// The plan labels and tick/tangent linework of every alignment drawn in
/// this drawing except the names in `exclude` (any case), as a space the
/// drawing being made must clear: what is already drawn wins where it
/// clashes. Empty when the host cannot answer the query.
pub(crate) fn plan_label_seed(host: &mut dyn HostApi, exclude: &[String]) -> LabelSpace {
    let mut space = LabelSpace::default();
    for layer in [LAYER_ALIGN_LBL, LAYER_ALIGN_PI] {
        let mut offset = 0u64;
        loop {
            let query = serde_json::json!({
                "xdata_app": XDATA_APP,
                "layer": layer,
                "offset": offset,
                "limit": 10000,
            })
            .to_string();
            let Ok(page) = host.query_entities(&query) else { return space };
            for e in &page.entities {
                let Some(record) = e.common().extended_data.get_record(XDATA_APP) else { continue };
                let Some(tag) = Tag::from_record(record) else { continue };
                if tag.kind != "ALIGN" || exclude.iter().any(|n| n.eq_ignore_ascii_case(&tag.name)) {
                    continue;
                }
                space.seed(std::slice::from_ref(e));
            }
            match page.next_offset {
                Some(next) if next > offset => offset = next,
                _ => break,
            }
        }
    }
    space
}

/// The indexes of `items` (an alignment's name and the parent it follows,
/// if any) ordered so a parent comes before the offsets that follow it, and
/// by name within one depth: given one label space, the parent's labels are
/// thinned in first, so they win over an offset's where the two clash. A
/// chain past 8 is a loop; it keeps the order it has.
pub fn roots_first(items: &[(String, Option<String>)]) -> Vec<usize> {
    let depth = |i: usize| {
        let (mut cur, mut depth) = (i, 0);
        while depth < 8 {
            let Some(parent) = items[cur].1.as_ref() else { break };
            let Some(next) = items.iter().position(|(n, _)| n.eq_ignore_ascii_case(parent)) else { break };
            if next == cur {
                break;
            }
            cur = next;
            depth += 1;
        }
        depth
    };
    let mut out: Vec<usize> = (0..items.len()).collect();
    out.sort_by(|&a, &b| depth(a).cmp(&depth(b)).then_with(|| items[a].0.to_lowercase().cmp(&items[b].0.to_lowercase())));
    out
}

/// [`roots_first`] for alignment data.
pub fn parents_first(list: &[civil_engine::alignment::data::AlignmentData]) -> Vec<usize> {
    let items: Vec<(String, Option<String>)> = list
        .iter()
        .map(|d| (d.name.clone().unwrap_or_default(), d.offset_of.as_ref().map(|l| l.parent.clone())))
        .collect();
    roots_first(&items)
}

/// Pairs of texts in `ents` whose boxes overlap — the same boxes the
/// thinning keeps apart, from the host's alignment geometry. Tests use it
/// to prove that what was drawn is legible: any clash left after drawing was
/// never offered to a [`LabelSpace`], so its placement, not the thinning,
/// put it there.
#[cfg(test)]
pub(crate) fn overlapping_texts(ents: &[EntityType]) -> Vec<(String, String)> {
    let boxes: Vec<(String, LabelBox)> = ents
        .iter()
        .filter_map(|e| match e {
            EntityType::Text(t) => Some((t.value.clone(), text_box(t))),
            _ => None,
        })
        .collect();
    let mut out = Vec::new();
    for (i, (a, ba)) in boxes.iter().enumerate() {
        for (b, bb) in &boxes[i + 1..] {
            if ba.overlaps(bb) {
                out.push((a.clone(), b.clone()));
            }
        }
    }
    out
}

/// Pairs of a plan text on `C-ALIGN-LBL` and a tick (a LINE on the label
/// layer) or PI tangent line (a polyline on the PI layer) that crosses its
/// box, as (text value, "tick" | "tangent"). Tests use it to prove a label
/// stands clear of the linework of every alignment drawn, not only its own
/// (#2469); the live checker counts the same crossings from the drawing.
#[cfg(test)]
pub(crate) fn cut_plan_texts(ents: &[EntityType]) -> Vec<(String, &'static str)> {
    let mut linework: Vec<((f64, f64), (f64, f64), &'static str)> = Vec::new();
    for e in ents {
        match e {
            EntityType::Line(l) if l.common.layer == LAYER_ALIGN_LBL => {
                linework.push(((l.start.x, l.start.y), (l.end.x, l.end.y), "tick"));
            }
            EntityType::LwPolyline(pl) if pl.common.layer == LAYER_ALIGN_PI => {
                for w in pl.vertices.windows(2) {
                    linework.push(((w[0].location.x, w[0].location.y), (w[1].location.x, w[1].location.y), "tangent"));
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for e in ents {
        let EntityType::Text(t) = e else { continue };
        if t.common.layer != LAYER_ALIGN_LBL {
            continue;
        }
        let b = text_box(t);
        if let Some((_, _, kind)) = linework.iter().find(|(a, c, _)| b.crosses(*a, *c)) {
            out.push((t.value.clone(), *kind));
        }
    }
    out
}

/// One plan label on `C-ALIGN-LBL`: `value` reads outward along `dir` (a
/// unit normal) from `gap` past `p`, centre-aligned so it always reads
/// upright. A label whose outward normal points leftwards is turned half a
/// turn (its centre does not move), so nothing on the plan is upside down.
fn label_text(value: String, p: Point, dir: Point, gap: f64, height: f64) -> Text {
    let (vx, vy) = (dir.e, dir.n);
    let width = crate::plabel::width(&value, height);
    let base = cad(p.polar_vec(dir, gap));
    let at = Vector3::new(base.x + vx * width / 2.0, base.y + vy * width / 2.0, 0.0);
    let mut rotation = vy.atan2(vx);
    if rotation > std::f64::consts::FRAC_PI_2 {
        rotation -= std::f64::consts::PI;
    } else if rotation <= -std::f64::consts::FRAC_PI_2 {
        rotation += std::f64::consts::PI;
    }
    let mut t = Text::with_value(value, at).with_height(height).with_rotation(rotation);
    t.horizontal_alignment = TextHorizontalAlignment::Center;
    t.vertical_alignment = TextVerticalAlignment::Middle;
    t.alignment_point = Some(at);
    t.common.layer = LAYER_ALIGN_LBL.into();
    t
}

/// Station ticks and major station labels on `C-ALIGN-LBL`, labels on the left.
pub fn alignment_stationing(a: &Alignment, set: &LabelSet, labels: &mut LabelSpace) -> Result<Vec<EntityType>, String> {
    if !set.stations || set.major_station <= 0.0 {
        return Ok(Vec::new());
    }
    let step = if set.minor_station > 0.0 { set.minor_station } else { set.major_station };
    let stations = a.generate_stations(None, None, Increments::all(step), false).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    // A displayed station in a station equation's gap does not exist on the
    // alignment (it maps to the equation point), so it gets no tick or
    // label; the equation's own tick and "back = ahead" text stand there.
    for s in stations.into_iter().filter(|&s| is_multiple(s, step) && !a.in_equation_gap(s)) {
        let Ok((p, left)) = a.orthogonal_at_station(s, Side::Left) else { continue };
        let major = is_multiple(s, set.major_station);
        let half = if major { set.major_tick } else { set.minor_tick } / 2.0;
        let mut tick = Line::from_points(cad(p.polar_vec(left, -half)), cad(p.polar_vec(left, half)));
        tick.common.layer = LAYER_ALIGN_LBL.into();
        out.push(EntityType::Line(tick));
        if major {
            // Text reads outward along the left normal, upright and centred
            // on it. A label that would overlap one already kept is thinned
            // out, keeping its tick.
            let t = label_text(set.station_whole(s), p, left, set.gap(), set.text_height);
            if labels.keep(&t) {
                out.push(EntityType::Text(t));
            }
        }
    }
    Ok(out)
}

/// A tick across the alignment at each station equation, labelled
/// "back = ahead" on the left.
pub fn alignment_equations(a: &Alignment, set: &LabelSet, labels: &mut LabelSpace) -> Vec<EntityType> {
    if !set.station_equations {
        return Vec::new();
    }
    let mut out = Vec::new();
    let s0 = a.station_to_internal(a.sta_start);
    for e in &a.station_equations {
        // Just after the equation, on the ahead stationing.
        let Ok((p, left)) = a.orthogonal_at_station(a.internal_to_station(e.sta_internal.max(s0)), Side::Left) else { continue };
        let half = set.major_tick / 2.0;
        let mut tick = Line::from_points(cad(p.polar_vec(left, -half)), cad(p.polar_vec(left, half)));
        tick.common.layer = LAYER_ALIGN_LBL.into();
        out.push(EntityType::Line(tick));
        let text = format!("{} = {}", set.station(e.sta_back), set.station(e.sta_ahead));
        let t = label_text(text, p, left, set.gap(), set.text_height);
        if labels.keep(&t) {
            out.push(EntityType::Text(t));
        }
    }
    out
}

/// Code of the point where element `prev` ends and `next` starts.
pub(crate) fn key_point_code(prev: &Element, next: &Element) -> &'static str {
    use Element::{Curve as C, Line as L, Spiral as S};
    match (prev, next) {
        (L(_), S(_)) => "TS",
        (S(_), C(_)) => "SC",
        (C(_), S(_)) => "CS",
        (S(_), L(_)) => "ST",
        (L(_), C(_)) => "PC",
        (C(_), L(_)) => "PT",
        (C(a), C(b)) if a.rotation == b.rotation => "PCC",
        (C(_), C(_)) => "PRC",
        (S(_), S(_)) => "SS",
        (L(_), L(_)) => "PI",
    }
}

/// A tick and "<code> <station>" at each point where one element ends and
/// the next starts, on the right side (station labels are on the left).
pub fn alignment_key_points(a: &Alignment, set: &LabelSet, labels: &mut LabelSpace) -> Vec<EntityType> {
    let mut out = Vec::new();
    if !set.geometry_points {
        return out;
    }
    for w in a.elements.windows(2) {
        let s = w[1].sta_start();
        let Ok((p, right)) = a.orthogonal_at_station(s, Side::Right) else { continue };
        // Text reads outward along the right normal, upright and centred on it.
        let text = format!("{} {}", key_point_code(&w[0], &w[1]), set.station(s));
        let t = label_text(text.clone(), p, right, set.gap(), set.text_height);
        // A right-hand label that another alignment's tick or tangent line
        // runs through (a parallel edge or a crossing street) goes to the
        // left, tick and all, when the left is clear of labels and lines.
        let left = Point::new(-right.n, -right.e);
        let flipped = label_text(text, p, left, set.gap(), set.text_height);
        let (t, dir) = match labels.keep_clear_side(&t, &flipped) {
            Some(false) => (Some(t), right),
            Some(true) => (Some(flipped), left),
            None => (None, right),
        };
        let mut tick = Line::from_points(cad(p), cad(p.polar_vec(dir, set.major_tick / 2.0)));
        tick.common.layer = LAYER_ALIGN_LBL.into();
        out.push(EntityType::Line(tick));
        if let Some(t) = t {
            out.push(EntityType::Text(t));
        }
    }
    out
}

/// Codes of the 8 critical stations, in `CurveSuper::stations` order.
pub const SUPER_CODES: [&str; 8] = ["BNC", "LC", "RC", "BFS", "EFS", "RC", "LC", "ENC"];

/// Superelevation critical station labels (Civil 3D's): a tick across the
/// alignment and "<code> <station>" at each critical station, a hand
/// override marked '*' as in the report. On the left, reading outward like
/// the station labels: the geometry point labels on the right fall on the
/// same stations where curves have spirals (TS = LC, SC = BFS).
pub fn alignment_super_labels(a: &Alignment, curves: &[CurveSuper], set: &LabelSet, labels: &mut LabelSpace) -> Vec<EntityType> {
    let mut out = Vec::new();
    if !set.superelevation {
        return out;
    }
    for c in curves {
        for (k, x) in c.stations().into_iter().enumerate() {
            let s = a.internal_to_station(x);
            let Ok((p, left)) = a.orthogonal_at_station(s, Side::Left) else { continue };
            out.push(super_tick(p, left, set));
            let mark = if c.overridden[k] { "*" } else { "" };
            let t = label_text(format!("{} {}{mark}", SUPER_CODES[k], set.station(s)), p, left, set.gap(), set.text_height);
            if labels.keep(&t) {
                out.push(EntityType::Text(t));
            }
        }
    }
    out
}

/// The tick across the alignment at `p`, on the left: the linework
/// [`alignment_super_labels`] draws at each critical station.
fn super_tick(p: Point, left: Point, set: &LabelSet) -> EntityType {
    let half = set.major_tick / 2.0;
    let mut tick = Line::from_points(cad(p.polar_vec(left, -half)), cad(p.polar_vec(left, half)));
    tick.common.layer = LAYER_ALIGN_LBL.into();
    EntityType::Line(tick)
}

/// The superelevation critical-station ticks on their own, without the
/// texts: drawn before the curve data (which comes later on the label
/// layer) so it can stand clear of them.
pub fn alignment_super_ticks(a: &Alignment, curves: &[CurveSuper], set: &LabelSet) -> Vec<EntityType> {
    if !set.superelevation {
        return Vec::new();
    }
    curves
        .iter()
        .flat_map(|c| c.stations().into_iter())
        .filter_map(|x| a.orthogonal_at_station(a.internal_to_station(x), Side::Left).ok())
        .map(|(p, left)| super_tick(p, left, set))
        .collect()
}

/// The plan linework `a` draws — station, geometry point, equation and
/// superelevation ticks, and its PI tangent line — with the labels left out.
/// A drawing of several alignments collects every one of these before it
/// places any label, so each label stands clear of the linework of the other
/// alignments too: in a tight pair one alignment's ticks run through the
/// other's labels (#2469). `curves` are the alignment's superelevation
/// curves, when it has a super file.
pub fn alignment_plan_linework(a: &Alignment, set: &LabelSet, curves: Option<&[CurveSuper]>) -> Vec<EntityType> {
    // The label functions draw their labels into a space as they go; give
    // them one to draw into and keep only the linework they return. A
    // stationing error is not reported here: the drawing that places the
    // labels reports it.
    let mut ignored = LabelSpace::default();
    let mut out = Vec::new();
    let parts = [
        alignment_stationing(a, set, &mut ignored).unwrap_or_default(),
        alignment_key_points(a, set, &mut ignored),
        alignment_equations(a, set, &mut ignored),
    ];
    for part in parts {
        out.extend(part.into_iter().filter(|e| !matches!(e, EntityType::Text(_))));
    }
    out.extend(alignment_pi_lines(a, set));
    if let Some(curves) = curves {
        out.extend(alignment_super_ticks(a, curves, set));
    }
    out
}

/// Where a design check's warning marker goes, in drawing coordinates: an
/// equilateral triangle with sides 3 × the text height, its centroid on the
/// element's midpoint (by length), and the check's text centred under it.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckMarker {
    /// Top, bottom left, bottom right.
    pub triangle: [(f64, f64); 3],
    /// Top centre of the text.
    pub text_at: (f64, f64),
    pub text: String,
    pub height: f64,
}

pub fn check_marker(a: &Alignment, f: &CheckFailure, text_height: f64) -> Option<CheckMarker> {
    let e = a.elements.get(f.element)?;
    let mid = cad(e.point_at(e.length() / 2.0).ok()?);
    let side = 3.0 * text_height;
    let (up, down) = (side / 3f64.sqrt(), side / (2.0 * 3f64.sqrt()));
    let triangle = [(mid.x, mid.y + up), (mid.x - side / 2.0, mid.y - down), (mid.x + side / 2.0, mid.y - down)];
    let text = match f.kind {
        CheckKind::CurveRadius => format!("R < {:.2}", f.required),
        CheckKind::SpiralLength => format!("Ls < {:.2}", f.required),
        CheckKind::BrokenBackTangent => format!("T < {:.2}", f.required),
    };
    Some(CheckMarker { triangle, text_at: (mid.x, mid.y - down - text_height / 2.0), text, height: text_height })
}

/// A warning marker on `C-ALIGN-CHECK` for each failed design check
/// (Civil 3D's design check warning symbol).
pub fn check_markers(a: &Alignment, failures: &[CheckFailure], text_height: f64) -> Vec<EntityType> {
    let mut out = Vec::new();
    for m in failures.iter().filter_map(|f| check_marker(a, f, text_height)) {
        let mut pl = LwPolyline::new();
        for (x, y) in m.triangle {
            pl.add_point(Vector2::new(x, y));
        }
        pl.is_closed = true;
        pl.common.layer = LAYER_ALIGN_CHECK.into();
        out.push(EntityType::LwPolyline(pl));
        let p = Vector3::new(m.text_at.0, m.text_at.1, 0.0);
        let mut t = Text::with_value(m.text, p).with_height(m.height);
        t.horizontal_alignment = TextHorizontalAlignment::Center;
        t.vertical_alignment = TextVerticalAlignment::Top;
        t.alignment_point = Some(p);
        t.common.layer = LAYER_ALIGN_CHECK.into();
        out.push(EntityType::Text(t));
    }
    out
}

/// One line of a segment label: centred on `at` (drawing coordinates),
/// rotated by `rotation` radians from the x axis.
#[derive(Debug, Clone, PartialEq)]
pub struct LabelLine {
    pub text: String,
    pub at: (f64, f64),
    pub rotation: f64,
}

/// The text of an element's segment label, after Civil 3D's default metric
/// styles: a line's bearing and length; a curve's radius, length, delta
/// and tangent; a spiral's length and A = √(R·L).
pub fn segment_texts(e: &Element) -> Vec<String> {
    use crate::report::{bearing, dms};
    match e {
        Element::Line(l) => vec![format!("{}  {:.3}", bearing(l.direction), l.length)],
        Element::Curve(c) => vec![
            format!("R {:.3}  L {:.3}", c.radius, c.length),
            format!("Δ {}  T {:.3}", dms(c.delta.to_degrees()), c.tangent),
        ],
        Element::Spiral(sp) => {
            let r = sp.radius_start.min(sp.radius_end);
            vec![format!("Ls {:.3}  A {:.3}", sp.length, (r * sp.length).sqrt())]
        }
    }
}

/// A text angle (radians from the drawing x axis) turned by 180° when it
/// would read upside down, so it is in (−90°, 90°].
pub fn readable(angle: f64) -> f64 {
    use std::f64::consts::{PI, TAU};
    let a = (angle + PI).rem_euclid(TAU) - PI; // (−180°, 180°]
    if a > PI / 2.0 + 1e-12 {
        a - PI
    } else if a <= -PI / 2.0 + 1e-12 {
        a + PI
    } else {
        a
    }
}

/// Where a segment label's block sits: its midpoint on the element, the
/// outward normal to the usual label side, the readable rotation, and the
/// lines in reading order.
struct SegmentPlacement {
    mid: Point,
    out: Point,
    rotation: f64,
    /// The text's own "up" direction in drawing coordinates, to stack the
    /// lines in reading order.
    up: (f64, f64),
    texts: Vec<String>,
}

impl SegmentPlacement {
    /// The block's lines `extra` metres further out from the element, on
    /// the usual side (`preferred`) or the other.
    fn lines(&self, h: f64, extra: f64, preferred: bool) -> Vec<LabelLine> {
        let sign = if preferred { 1.0 } else { -1.0 };
        let out = Point::new(self.out.n * sign, self.out.e * sign);
        // Whether the block stacks outward in reading order.
        let outward_is_up = out.e * self.up.0 + out.n * self.up.1 > 0.0;
        let n = self.texts.len();
        self.texts
            .iter()
            .enumerate()
            .map(|(i, text)| {
                // Line k from the element (0 nearest), 1.5 heights apart.
                let k = if outward_is_up { n - 1 - i } else { i };
                let p = self.mid.polar_vec(out, h * (1.0 + 1.5 * k as f64) + extra);
                LabelLine { text: text.clone(), at: (p.e, p.n), rotation: self.rotation }
            })
            .collect()
    }
}

/// Where an element's segment label goes: at its midpoint (by length),
/// along the tangent there and readable, half a text height off the
/// element: on the left of travel for a line, on the outside for a curve
/// or spiral (the left for a clockwise one, the right otherwise). Our
/// choice: nothing for an element shorter than 4 text heights, which would
/// be buried in its own label.
fn segment_placement(e: &Element, h: f64) -> Option<SegmentPlacement> {
    if e.length() < 4.0 * h {
        return None;
    }
    let half = e.length() / 2.0;
    let mid = e.point_at(half).ok()?;
    let (az, left_side) = match e {
        Element::Line(l) => (l.direction, true),
        Element::Curve(c) => {
            let turn = if c.rotation == Rotation::Cw { 1.0 } else { -1.0 };
            (c.dir_start + turn * c.delta / 2.0, c.rotation == Rotation::Cw)
        }
        Element::Spiral(sp) => (sp.direction_at(half), sp.rotation == Rotation::Cw),
    };
    // Engine frame (N, E): travel direction and the normal to the label side.
    let dir = Point::new(az.cos(), az.sin());
    let left = Point::new(dir.e, -dir.n);
    let out = if left_side { left } else { Point::new(-left.n, -left.e) };
    let rotation = readable(dir.n.atan2(dir.e));
    // The text's own "up" in drawing coordinates, to stack lines in reading order.
    let up = (-rotation.sin(), rotation.cos());
    Some(SegmentPlacement { mid, out, rotation, up, texts: segment_texts(e) })
}

/// The default place of an element's segment label (see [`segment_placement`]).
#[cfg(test)]
pub fn segment_label(e: &Element, h: f64) -> Option<Vec<LabelLine>> {
    Some(segment_placement(e, h)?.lines(h, 0.0, true))
}

/// How many half text heights a segment label or PI block may be shifted
/// away from its default spot to stand clear of ticks and tangent lines.
const LABEL_SHIFT_STEPS: usize = 8;

/// Where an element's segment label may go, most wanted first: the default
/// spot, then the block pushed further out from the element by half a text
/// height at a time, then the same on the other side of the element. On a
/// curve the usual (outside) side is also the PI's side, where a long label
/// near the PI cannot clear the tangent lines by moving outward; the other
/// side, inside the curve, is often free. Station ticks reach half the
/// major tick either side of the alignment, so on the default spot a
/// curve's data can run through them; a shift stands it clear where the
/// room is.
pub fn segment_label_candidates(e: &Element, h: f64) -> Vec<Vec<LabelLine>> {
    let Some(p) = segment_placement(e, h) else { return Vec::new() };
    let mut out = Vec::new();
    for preferred in [true, false] {
        out.extend((0..=LABEL_SHIFT_STEPS).map(|k| p.lines(h, k as f64 * h / 2.0, preferred)));
    }
    out
}

/// Segment labels of every element on `C-ALIGN-LBL`. An element listed in
/// one of `tables` gets only its tag ("C1"), where its label's line
/// nearest the element would be (Civil 3D's tag mode). Tags are drawn even
/// with segment labels off, since the table refers to them. An element's
/// lines are thinned as a block when they would overlap a label kept, and
/// pushed out from the element to stand clear of ticks and PI tangent lines
/// where a shift can do it.
pub fn alignment_segment_labels(a: &Alignment, set: &LabelSet, tables: &[crate::geotable::TableKind], labels: &mut LabelSpace) -> Vec<EntityType> {
    let tags = crate::geotable::tags(a);
    let mut out = Vec::new();
    for (e, tag) in a.elements.iter().zip(tags) {
        let tagged = tables.iter().any(|k| k.covers(e));
        if !tagged && !set.segments {
            continue;
        }
        let mut candidates = segment_label_candidates(e, set.text_height);
        if tagged {
            // The tag replaces the block on the line nearest the element.
            let Ok(mid) = e.point_at(e.length() / 2.0) else { continue };
            let d = |l: &LabelLine| (l.at.0 - mid.e).hypot(l.at.1 - mid.n);
            candidates = candidates
                .into_iter()
                .filter_map(|ls| ls.into_iter().min_by(|x, y| d(x).total_cmp(&d(y))))
                .map(|near| vec![LabelLine { text: tag.clone(), ..near }])
                .collect();
        }
        let candidates: Vec<Vec<Text>> = candidates
            .into_iter()
            .map(|ls| {
                ls.into_iter()
                    .map(|l| {
                        let p = Vector3::new(l.at.0, l.at.1, 0.0);
                        let mut t = Text::with_value(l.text, p).with_height(set.text_height).with_rotation(l.rotation);
                        t.horizontal_alignment = TextHorizontalAlignment::Center;
                        t.vertical_alignment = TextVerticalAlignment::Middle;
                        t.alignment_point = Some(p);
                        t.common.layer = LAYER_ALIGN_LBL.into();
                        t
                    })
                    .collect()
            })
            .collect();
        if let Some(block) = labels.keep_best(candidates) {
            out.extend(block.into_iter().map(EntityType::Text));
        }
    }
    out
}

/// The two lines of a station/offset label: "STA 1+150.00", "OFF 5.00 R"
/// (L for left); `None` when the point isn't beside the alignment.
pub fn staoff_text(a: &Alignment, fmt: StationFormat, at: [f64; 2]) -> Option<[String; 2]> {
    let (sta, off) = a.station_offset(Point::new(at[0], at[1]))?;
    let side = if off > 5e-3 { " R" } else if off < -5e-3 { " L" } else { "" };
    Some([format!("STA {}", fmt.format(sta)), format!("OFF {:.2}{side}", off.abs())])
}

/// Station/offset labels (plan points [n, e]) of an alignment on
/// `C-ALIGN-LBL`: a cross h across at the point and the two lines to its
/// right; values from the alignment as it is. A point no longer beside it
/// shows "?" and gives a warning.
pub fn staoff_label_entities(a: &Alignment, fmt: StationFormat, labels: &[[f64; 2]], h: f64) -> (Vec<EntityType>, Vec<String>) {
    let (mut out, mut warnings) = (Vec::new(), Vec::new());
    for (k, at) in labels.iter().enumerate() {
        let (x, y) = (at[1], at[0]);
        for (dx, dy) in [(1.0, 0.0), (0.0, 1.0)] {
            let mut l = Line::from_points(Vector3::new(x - dx * h / 2.0, y - dy * h / 2.0, 0.0), Vector3::new(x + dx * h / 2.0, y + dy * h / 2.0, 0.0));
            l.common.layer = LAYER_ALIGN_LBL.into();
            out.push(EntityType::Line(l));
        }
        let lines = match staoff_text(a, fmt, *at) {
            Some(t) => t.to_vec(),
            None => {
                warnings.push(format!("station/offset label {} is not beside the alignment; shown as ?", k + 1));
                vec!["?".to_owned()]
            }
        };
        for (row, text) in lines.into_iter().enumerate() {
            let mut t = Text::with_value(text, Vector3::new(x + h, y + h * 0.25 - row as f64 * h * 1.5, 0.0)).with_height(h);
            t.common.layer = LAYER_ALIGN_LBL.into();
            out.push(EntityType::Text(t));
        }
    }
    (out, warnings)
}

/// Text of a surface label, recomputed from `tin`: "102.35", "2.35%" or
/// "-1.80%"; `None` where the label's point is off the surface.
pub fn surface_label_value(tin: &civil_engine::surface::Tin, l: &civil_engine::surface::SurfaceLabel) -> Option<String> {
    use civil_engine::surface::SurfaceLabel as L;
    let pt = |p: [f64; 2]| Point::new(p[0], p[1]);
    Some(match l {
        L::Spot { at } => format!("{:.2}", tin.elevation_at(pt(*at))?),
        L::Slope { at } => format!("{:.2}%", tin.slope_at(pt(*at))?.0),
        L::Slope2 { from, to } => format!("{:.2}%", tin.grade_between(pt(*from), pt(*to))?),
    })
}

/// Surface labels on `C-TOPO-SPOT`, `h` the text height: a spot is a cross
/// and its elevation above right; a one-point slope an arrow 3h long
/// downhill with its slope beside it; a two-point slope the line with its
/// grade along it. A label off the surface shows "?" (and a warning).
pub fn surface_label_entities(tin: &civil_engine::surface::Tin, labels: &[civil_engine::surface::SurfaceLabel], h: f64) -> (Vec<EntityType>, Vec<String>) {
    use civil_engine::surface::SurfaceLabel as L;
    let mut out = Vec::new();
    let mut warnings = Vec::new();
    let line = |a: (f64, f64), b: (f64, f64)| {
        let mut l = Line::from_points(Vector3::new(a.0, a.1, 0.0), Vector3::new(b.0, b.1, 0.0));
        l.common.layer = LAYER_TOPO_SPOT.into();
        EntityType::Line(l)
    };
    // Text centred on `at` (x, y), rotated `rot`, kept reading left to right.
    let text = |value: String, at: (f64, f64), rot: f64| {
        let rot = if rot.cos() < -1e-9 { rot + std::f64::consts::PI } else { rot };
        let p = Vector3::new(at.0, at.1, 0.0);
        let mut t = Text::with_value(value, p).with_height(h).with_rotation(rot);
        t.horizontal_alignment = TextHorizontalAlignment::Center;
        t.vertical_alignment = TextVerticalAlignment::Middle;
        t.alignment_point = Some(p);
        t.common.layer = LAYER_TOPO_SPOT.into();
        EntityType::Text(t)
    };
    for (k, l) in labels.iter().enumerate() {
        let value = surface_label_value(tin, l);
        if value.is_none() {
            warnings.push(format!("label {} is off the surface; shown as ?", k + 1));
        }
        let value = value.unwrap_or_else(|| "?".into());
        match l {
            L::Spot { at } => {
                let (x, y) = (at[1], at[0]);
                out.push(line((x - h / 2.0, y), (x + h / 2.0, y)));
                out.push(line((x, y - h / 2.0), (x, y + h / 2.0)));
                let w = crate::plabel::width(&value, h);
                out.push(text(value, (x + h / 2.0 + w / 2.0, y + h), 0.0));
            }
            L::Slope { at } => {
                let (x, y) = (at[1], at[0]);
                // Downhill azimuth (clockwise from north) → drawing angle.
                match tin.slope_at(Point::new(at[0], at[1])).and_then(|s| s.1) {
                    Some(az) => {
                        let (dx, dy) = (az.sin(), az.cos());
                        let len = 3.0 * h;
                        for (p, q) in arrow_strokes((x, y), (dx, dy), len) {
                            out.push(line(p, q));
                        }
                        let rot = dy.atan2(dx);
                        // Beside the arrow's middle, on its left.
                        let mid = (x + dx * len / 2.0 - dy * h * 0.8, y + dy * len / 2.0 + dx * h * 0.8);
                        out.push(text(value, mid, rot));
                    }
                    None => out.push(text(value, (x, y), 0.0)),
                }
            }
            L::Slope2 { from, to } => {
                let (a, b) = ((from[1], from[0]), (to[1], to[0]));
                out.push(line(a, b));
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let len = dx.hypot(dy).max(1e-12);
                let mid = ((a.0 + b.0) / 2.0 - dy / len * h * 0.8, (a.1 + b.1) / 2.0 + dx / len * h * 0.8);
                out.push(text(value, mid, dy.atan2(dx)));
            }
        }
    }
    (out, warnings)
}

/// Metric station text: 1234.5 → "1+234.50" with 2 decimals.
pub use civil_engine::format::format_station;
pub use civil_engine::format::StationFormat;

trait PolarVec {
    fn polar_vec(self, unit: Point, dist: f64) -> Point;
}

impl PolarVec for Point {
    /// `self + dist * unit`, with `unit` a direction in the (N, E) frame.
    fn polar_vec(self, unit: Point, dist: f64) -> Point {
        Point::new(self.n + dist * unit.n, self.e + dist * unit.e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::{AlignmentData, DesignSpeed};

    fn close(a: (f64, f64), b: (f64, f64)) {
        assert!((a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9, "{a:?} != {b:?}");
    }

    #[test]
    fn tag_reads_back_from_its_record() {
        let tag = Tag::alignment("Main Road");
        assert_eq!(Tag::from_record(&tag.record()), Some(tag));
        // A profile line's tag keeps the view that drew it beside the
        // profile's own name.
        let line = Tag::profile("Road view", "FG");
        assert_eq!(line.owner.as_deref(), Some("Road view"));
        assert_eq!(Tag::from_record(&line.record()), Some(line.clone()));
        assert!(!line.same_as(&Tag::profile("Other view", "FG")), "another view's line is another tag");
        assert!(!line.same_as(&Tag::profile_view("Road view")), "the view's own entities stay apart");
        assert!(line.same_as(&Tag::profile("road VIEW", "fg")), "names ignore case");
        let mut odd = ExtendedDataRecord::new(XDATA_APP);
        odd.add_value(XDataValue::Integer16(7));
        odd.add_value(XDataValue::String("ALIGN".into()));
        assert_eq!(Tag::from_record(&odd), None, "a name is required");
        // A record written before the owner field still reads.
        let mut old = ExtendedDataRecord::new(XDATA_APP);
        old.add_value(XDataValue::String("PVIEW".into()));
        old.add_value(XDataValue::String("Road view".into()));
        assert_eq!(Tag::from_record(&old), Some(Tag::profile_view("Road view")));
        // The class mark closes the record and is no field of the tag.
        let strings = |t: &Tag| t.record().values.iter().filter_map(|v| if let XDataValue::String(s) = v { Some(s.clone()) } else { None }).collect::<Vec<_>>();
        assert_eq!(strings(&Tag::corridor("Main")), ["CORR", "Main", "CIVIL-CLASS:CORR;"]);
        assert_eq!(strings(&line), ["PROFILE", "FG", "Road view", "CIVIL-CLASS:PROFILE;"]);
    }

    /// A click loop's memory of a handle belongs to its tab: another tab has
    /// other entities, and a document opened in the tab replaces them all.
    #[test]
    fn picked_tags_are_per_tab_and_forgotten_when_a_document_opens() {
        // Tab ids no fake host in the tests reports, so parallel tests that
        // pick handles cannot see these entries.
        let tab = 0x0C1C_0000_0001_u64;
        let handle = 0x5F;
        let tag = Tag::alignment("Main");
        assert_eq!(remembered_tag(tab, handle, Some(tag.clone())), Some(tag.clone()));
        // The handle of an entity the first click already redrew away.
        assert_eq!(remembered_tag(tab, handle, None), Some(tag));
        // Another drawing's handle is not this tag.
        assert_eq!(remembered_tag(tab + 1, handle, None), None);
        // The drawing was saved over: the old document's tags must not
        // answer for the new document's handles.
        Tag::forget_tab(tab);
        assert_eq!(remembered_tag(tab, handle, None), None);
    }

    fn line_el(az_deg: f64, len: f64) -> Element {
        let end = Point::new(0.0, 0.0).polar(az_deg.to_radians(), len);
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(end, None)];
        Alignment::new(&AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap().elements.remove(0)
    }

    /// Line, R 200 curve turning 40° (`right` or left), line.
    fn curve_el(right: bool) -> Alignment {
        let dir = if right { 1.0 } else { -1.0 };
        let p2 = Point::new(500.0, 0.0).polar((dir * 40f64).to_radians(), 500.0);
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), Some(200.0)), Pi::new(p2, None)];
        Alignment::new(&AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
    }

    #[test]
    fn staoff_labels() {
        // Points 5 m left and 2.5 m right of the first line, 10 m along.
        let a = curve_el(true);
        let s0 = a.elements[0].sta_start();
        let p = a.elements[0].point_at(10.0).unwrap();
        let Element::Line(l) = &a.elements[0] else { panic!("a line first") };
        let half = std::f64::consts::FRAC_PI_2;
        let (lp, rp) = (p.polar(l.direction - half, 5.0), p.polar(l.direction + half, 2.5));
        let (left, right) = ([lp.n, lp.e], [rp.n, rp.e]);
        let fmt = StationFormat::default();
        assert_eq!(staoff_text(&a, fmt, left).unwrap(), [format!("STA {}", format_station(s0 + 10.0, 2)), "OFF 5.00 L".to_owned()]);
        assert_eq!(staoff_text(&a, fmt, right).unwrap()[1], "OFF 2.50 R");
        assert_eq!(staoff_text(&a, fmt, [p.n, p.e]).unwrap()[1], "OFF 0.00");
        // The alignment's station format reaches the label.
        let imperial = StationFormat::parse("00+00.00").unwrap();
        assert_eq!(staoff_text(&a, imperial, left).unwrap()[0], format!("STA {}", imperial.format(s0 + 10.0)));
        let back = p.polar(l.direction + std::f64::consts::PI, 1000.0);
        let far = [back.n, back.e];
        let (ents, warnings) = staoff_label_entities(&a, fmt, &[left, far], 2.0);
        let texts: Vec<String> = ents.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t.value.clone()) } else { None }).collect();
        assert_eq!(texts.len(), 3);
        assert_eq!(texts[2], "?");
        assert_eq!(warnings, ["station/offset label 2 is not beside the alignment; shown as ?"]);
        // Text to the right of the cross.
        let EntityType::Text(t) = &ents[2] else { panic!() };
        assert!(t.insertion_point.x > lp.e);
        assert!(ents.iter().all(|e| e.common().layer == LAYER_ALIGN_LBL));
    }

    #[test]
    fn legend_table_of_a_plane() {
        use civil_engine::surface::{Analysis, AnalysisKind, Tin};
        // 100 × 100 m, z = E / 10, split at 2 m and 7 m: 20 %, 50 %, 30 %.
        let tin = Tin { vertices: vec![[0.0, 0.0, 0.0], [0.0, 100.0, 10.0], [100.0, 100.0, 10.0], [100.0, 0.0, 0.0]], triangles: vec![[0, 1, 2], [0, 2, 3]] };
        let mut a = Analysis::equal(AnalysisKind::Elevation, 5);
        a.breaks = Some(vec![2.0, 7.0]);
        let ents = legend_entities("EG", &tin, &a, Point::new(500.0, 200.0), 2.0);
        assert!(ents.iter().all(|e| e.common().layer == LAYER_SURF_LEGD));
        let texts: Vec<String> = ents.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t.value.clone()) } else { None }).collect();
        assert_eq!(texts[0], "Elevation Analysis — EG");
        assert_eq!(texts[1..6], ["Colour", "Minimum", "Maximum", "Area (m²)", "% of Surface"]);
        assert_eq!(texts[6..], ["0.00", "2.00", "2000.00", "20.00", "2.00", "7.00", "5000.00", "50.00", "7.00", "10.00", "3000.00", "30.00"]);
        // One swatch per range, in the range colours, inside the first column.
        let swatches: Vec<&Solid> = ents.iter().filter_map(|e| if let EntityType::Solid(s) = e { Some(s) } else { None }).collect();
        assert_eq!(swatches.len(), 3);
        let (r, g, b) = analysis_color(AnalysisKind::Elevation, 2, 3);
        assert_eq!(swatches[2].common.color, Color::Rgb { r, g, b });
        // Frame: 5 horizontal lines (title row + 3 ranges) and 6 vertical; top-left at the corner.
        let lines: Vec<&Line> = ents.iter().filter_map(|e| if let EntityType::Line(l) = e { Some(l) } else { None }).collect();
        assert_eq!(lines.len(), 5 + 6);
        assert_eq!((lines[0].start.x, lines[0].start.y), (200.0, 500.0));
    }

    #[test]
    fn bands_fill_the_clipped_pieces() {
        use civil_engine::surface::{Analysis, AnalysisKind, Definition, SurfaceData, SurfaceStyle, Tin};
        use ocs_plugin_api::host::codec::entities::BoundaryEdge;
        // 100 × 100 m, z = E / 10, split at 2 m and 7 m: 2000 / 5000 / 3000 m².
        let tin = Tin {
            vertices: vec![[0.0, 0.0, 0.0], [0.0, 100.0, 10.0], [100.0, 100.0, 10.0], [100.0, 0.0, 0.0]],
            triangles: vec![[0, 1, 2], [0, 2, 3]],
        };
        let mut a = Analysis::equal(AnalysisKind::Elevation, 5);
        a.breaks = Some(vec![2.0, 7.0]);
        let surface = |bands: bool| SurfaceData {
            name: "EG".into(),
            desc: None,
            definition: Definition::Tin,
            style: SurfaceStyle { bands, contours: false, boundary: false, labels: false, analysis: Some(a.clone()), ..Default::default() },
            edits: vec![],
            boundaries: vec![],
            base: None,
            tin: tin.clone(),
        };
        // Banding: one solid hatch per clipped piece, on C-TOPO-BAND, in the
        // range colours; no whole-triangle solids.
        let ents = surface_entities(&surface(true), 2.0);
        assert!(ents.iter().all(|e| !matches!(e, EntityType::Solid(_))));
        let hatches: Vec<&ocs_plugin_api::host::codec::entities::Hatch> = ents.iter().filter_map(|e| if let EntityType::Hatch(h) = e { Some(h.as_ref()) } else { None }).collect();
        assert_eq!(hatches.len(), 6, "two triangles, three ranges each");
        for (i, h) in hatches.iter().enumerate() {
            let (k, n) = (i / 2, 3);
            let (r, g, b) = analysis_color(AnalysisKind::Elevation, k, n);
            assert_eq!(h.common.layer, LAYER_TOPO_BAND);
            assert_eq!(h.common.color, Color::Rgb { r, g, b });
            assert!(h.is_solid && h.paths.len() == 1);
            let BoundaryEdge::Polyline(pe) = &h.paths[0].edges[0] else { panic!("a closed polyline edge") };
            assert!(pe.is_closed);
            // The pieces are the clipped polygons themselves: the middle
            // strip is a quad from both triangles, the outer ones a triangle
            // or a quad depending on which corners lie inside.
            assert_eq!(pe.vertices.len(), [3, 4, 4, 4, 4, 3][i], "piece {i}");
        }
        // The pieces' plan areas are the analysis areas.
        let mut areas = [0.0; 3];
        for (i, h) in hatches.iter().enumerate() {
            let BoundaryEdge::Polyline(pe) = &h.paths[0].edges[0] else { panic!() };
            let v = &pe.vertices;
            let area: f64 = (0..v.len()).map(|j| v[j].x * v[(j + 1) % v.len()].y - v[(j + 1) % v.len()].x * v[j].y).sum::<f64>().abs() / 2.0;
            areas[i / 2] += area;
        }
        for (got, want) in areas.iter().zip([2000.0, 5000.0, 3000.0]) {
            assert!((got - want).abs() < 1e-6, "{areas:?}");
        }
        // Bands off: the whole-triangle solids come back.
        let ents = surface_entities(&surface(false), 2.0);
        assert!(ents.iter().all(|e| !matches!(e, EntityType::Hatch(_))));
        let solids: Vec<_> = ents.iter().filter(|e| matches!(e, EntityType::Solid(_))).collect();
        assert_eq!(solids.len(), 2);
    }

    #[test]
    fn contours_take_the_range_color() {
        use civil_engine::surface::{Analysis, AnalysisKind, ContourColor, Definition, SurfaceData, SurfaceStyle, Tin};
        // 100 × 100 m, z = E / 10 (0–10 m), contours every 2 m; breaks at
        // 2 m and 7 m give ranges 0–2, 2–7, 7–10 m.
        let tin = Tin {
            vertices: vec![[0.0, 0.0, 0.0], [0.0, 100.0, 10.0], [100.0, 100.0, 10.0], [100.0, 0.0, 0.0]],
            triangles: vec![[0, 1, 2], [0, 2, 3]],
        };
        let mut a = Analysis::equal(AnalysisKind::Elevation, 5);
        a.breaks = Some(vec![2.0, 7.0]);
        let bounds = [(0.0, 2.0), (2.0, 7.0), (7.0, 10.0)];
        let surface = |contour_color| SurfaceData {
            name: "EG".into(),
            desc: None,
            definition: Definition::Tin,
            style: SurfaceStyle {
                minor_interval: 2.0,
                major_interval: 10.0,
                contours: true,
                triangles: false,
                boundary: false,
                labels: true,
                contour_color,
                analysis: Some(a.clone()),
                ..Default::default()
            },
            edits: vec![],
            boundaries: vec![],
            base: None,
            tin: tin.clone(),
        };
        let lines = |contour_color| -> Vec<(f64, String, Color)> {
            surface_entities(&surface(contour_color), 2.0)
                .into_iter()
                .filter_map(|e| if let EntityType::LwPolyline(pl) = e { Some((pl.elevation, pl.common.layer, pl.common.color)) } else { None })
                .collect()
        };
        // Range colours: z = 2 is the upper range on the 2 m bound (2–7 m),
        // 4 and 6 are in 2–7, 8 and the top line 10 are in 7–10. Layers
        // stay the contour layers.
        let got = lines(ContourColor::Range);
        let zs: Vec<f64> = got.iter().map(|l| l.0).collect();
        assert!(zs.contains(&2.0) && zs.contains(&4.0) && zs.contains(&6.0) && zs.contains(&8.0), "{zs:?}");
        assert!(zs.iter().all(|z| [0.0, 2.0, 4.0, 6.0, 8.0, 10.0].contains(z)), "{zs:?}");
        for (z, layer, color) in &got {
            let k = civil_engine::surface::range_index(&bounds, *z).unwrap();
            let (r, g, b) = analysis_color(AnalysisKind::Elevation, k, bounds.len());
            assert_eq!(*color, Color::Rgb { r, g, b }, "z {z}");
            assert_eq!(*layer, if is_multiple(*z, 10.0) { LAYER_TOPO_MAJOR } else { LAYER_TOPO_MINOR }, "z {z}");
        }
        let (r, g, b) = analysis_color(AnalysisKind::Elevation, 1, 3);
        assert_eq!(got.iter().find(|l| l.0 == 2.0).unwrap().2, Color::Rgb { r, g, b });
        // Labels are still texts on C-TOPO-LBL, in the default colour.
        let ents = surface_entities(&surface(ContourColor::Range), 2.0);
        let texts: Vec<_> = ents.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t) } else { None }).collect();
        assert!(!texts.is_empty() && texts.iter().all(|t| t.common.layer == LAYER_TOPO_LBL && !matches!(t.common.color, Color::Rgb { .. })));
        // CONTOURCOLOR=layer (the default): no range colours.
        assert!(lines(ContourColor::Layer).iter().all(|l| !matches!(l.2, Color::Rgb { .. })));
    }

    #[test]
    fn user_contours_on_their_own_layer() {
        use civil_engine::surface::{Definition, SurfaceData, SurfaceStyle, Tin};
        // 100 × 100 m, z = E / 10 (0–10 m), contours every 2 m, major every 10 m.
        let tin = Tin {
            vertices: vec![[0.0, 0.0, 0.0], [0.0, 100.0, 10.0], [100.0, 100.0, 10.0], [100.0, 0.0, 0.0]],
            triangles: vec![[0, 1, 2], [0, 2, 3]],
        };
        let surface = |contours, labels, user_contours: Vec<f64>| SurfaceData {
            name: "EG".into(),
            desc: None,
            definition: Definition::Tin,
            style: SurfaceStyle { minor_interval: 2.0, major_interval: 10.0, contours, triangles: false, boundary: false, labels, user_contours, ..Default::default() },
            edits: vec![],
            boundaries: vec![],
            base: None,
            tin: tin.clone(),
        };
        let lines = |ents: &[EntityType]| -> Vec<(f64, String, Color)> {
            ents.iter().filter_map(|e| if let EntityType::LwPolyline(pl) = e { Some((pl.elevation, pl.common.layer.clone(), pl.common.color)) } else { None }).collect()
        };
        let labels = |ents: &[EntityType]| -> Vec<String> { ents.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t.value.clone()) } else { None }).collect() };
        let user = |l: &[(f64, String, Color)]| -> Vec<f64> { l.iter().filter(|l| l.1 == LAYER_TOPO_USER).map(|l| l.0).collect() };
        // 3.5 lies between regular levels, 4 coincides with one (within 1e-6),
        // 50 is above the surface (nothing, no error).
        let ents = surface_entities(&surface(true, true, vec![3.5, 4.0 + 1e-7, 50.0]), 2.0);
        let got = lines(&ents);
        assert_eq!(user(&got), vec![3.5, 4.0 + 1e-7]);
        // The regular 4 m contour isn't drawn under the user one; the others are.
        let regular: Vec<f64> = got.iter().filter(|l| l.1 != LAYER_TOPO_USER).map(|l| l.0).collect();
        assert!(!regular.iter().any(|z| (z - 4.0).abs() < 1e-3), "{regular:?}");
        assert!(regular.contains(&2.0) && regular.contains(&6.0) && regular.contains(&8.0), "{regular:?}");
        // Layer colour: CONTOURCOLOR doesn't apply.
        assert!(got.iter().filter(|l| l.1 == LAYER_TOPO_USER).all(|l| !matches!(l.2, Color::Rgb { .. })));
        // Labelled like major contours: the major 0/10 m ones plus both user ones.
        let lb = labels(&ents);
        assert!(lb.contains(&"3.50".to_string()) && lb.contains(&"4.00".to_string()), "{lb:?}");
        // CONTOURS=off: only the user contours, still labelled.
        let ents = surface_entities(&surface(false, true, vec![3.5, 50.0]), 2.0);
        let got = lines(&ents);
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].0, got[0].1.as_str()), (3.5, LAYER_TOPO_USER));
        assert_eq!(labels(&ents), vec!["3.50".to_string()]);
        // LABELS=off: no labels on them.
        assert!(labels(&surface_entities(&surface(false, false, vec![3.5]), 2.0)).is_empty());
        // None (old files): nothing on the user layer.
        assert!(user(&lines(&surface_entities(&surface(true, true, vec![]), 2.0))).is_empty());
    }

    #[test]
    fn watersheds_draw_divides_and_outlets() {
        use civil_engine::surface::Tin;
        // Vertices are [N, E, z]: a grid of 1 m cells from (0, -4).
        let grid = |n: usize, f: &dyn Fn(f64, f64) -> f64| {
            let mut vertices = Vec::new();
            for j in 0..=n {
                for i in 0..=n {
                    let (e, nn) = (i as f64 - 4.0, j as f64);
                    vertices.push([nn, e, f(e, nn)]);
                }
            }
            let id = |i: usize, j: usize| (j * (n + 1) + i) as u32;
            let mut triangles = Vec::new();
            for j in 0..n {
                for i in 0..n {
                    triangles.push([id(i, j), id(i + 1, j), id(i + 1, j + 1)]);
                    triangles.push([id(i, j), id(i + 1, j + 1), id(i, j + 1)]);
                }
            }
            Tin { vertices, triangles }
        };
        let on = |ents: &[EntityType], layer: &str| ents.iter().filter(|e| e.common().layer == layer).cloned().collect::<Vec<_>>();
        // A roof with its ridge along E = 0: one divide, two border outlets.
        let roof = grid(8, &|e, _| -e.abs());
        let w = roof.watersheds();
        let ents = watershed_entities(&roof, &w);
        let div = on(&ents, LAYER_TOPO_WSHD);
        assert_eq!(div.len(), 1);
        let EntityType::Polyline3D(d) = &div[0] else { panic!("a 3D polyline") };
        assert!(d.vertices.iter().all(|v| v.position.x == 0.0 && v.position.z == 0.0) && !d.flags.closed);
        let out = on(&ents, LAYER_TOPO_WOUT);
        assert_eq!(out.len(), 2);
        for o in &out {
            let EntityType::Polyline3D(o) = o else { panic!("a 3D polyline") };
            let x = o.vertices[0].position.x;
            assert!(x.abs() == 4.0 && o.vertices.iter().all(|v| v.position.x == x));
        }
        assert_eq!(watershed_summary(&w), "2 basins: 2 boundary segment");
        // A pit: no divide, a 1 m circle at the low point.
        let pit = grid(8, &|e, n| e.hypot(n - 4.0));
        let w = pit.watersheds();
        let ents = watershed_entities(&pit, &w);
        assert!(on(&ents, LAYER_TOPO_WSHD).is_empty());
        let out = on(&ents, LAYER_TOPO_WOUT);
        assert_eq!(out.len(), 1);
        let EntityType::Circle(c) = &out[0] else { panic!("a circle") };
        assert_eq!((c.center.x, c.center.y, c.center.z, c.radius), (0.0, 4.0, 0.0, 1.0));
        assert_eq!(watershed_summary(&w), "1 basin: 1 depression");
        // A round bowl with a flat bottom: the bottom's outline, closed.
        let flat = grid(8, &|e, n| (e.hypot(n - 4.0) - 2.0).max(0.0));
        let w = flat.watersheds();
        let out = on(&watershed_entities(&flat, &w), LAYER_TOPO_WOUT);
        assert_eq!(out.len(), 1, "{}", watershed_summary(&w));
        let EntityType::Polyline3D(o) = &out[0] else { panic!("a 3D polyline") };
        assert!(o.flags.closed && o.vertices.len() >= 8, "{:?}", o.vertices);
        // On the bottom's rim: level, within 2 m of the centre, the outer ones at 2 m.
        assert!(o.vertices.iter().all(|v| v.position.z == 0.0 && v.position.x.hypot(v.position.y - 4.0) <= 2.0));
        assert!(o.vertices.iter().any(|v| v.position.x.hypot(v.position.y - 4.0) == 2.0));
        assert_eq!(watershed_summary(&w), "1 basin: 1 flat area");
    }

    #[test]
    fn slope_arrows_point_downhill_from_the_centroid() {
        use civil_engine::surface::{Definition, SurfaceData, SurfaceStyle, Tin};
        // Plane z = (N + E) / 10 (downhill to the south-west), plus a flat triangle at z 50.
        let tin = Tin {
            vertices: vec![
                [0.0, 0.0, 0.0],
                [0.0, 100.0, 10.0],
                [100.0, 100.0, 20.0],
                [100.0, 0.0, 10.0],
                [0.0, 200.0, 50.0],
                [100.0, 200.0, 50.0],
                [0.0, 300.0, 50.0],
            ],
            triangles: vec![[0, 1, 2], [0, 2, 3], [4, 6, 5]],
        };
        let surface = |slope_arrows, arrow_length| SurfaceData {
            name: "EG".into(),
            desc: None,
            definition: Definition::Tin,
            style: SurfaceStyle { contours: false, boundary: false, slope_arrows, arrow_length, ..Default::default() },
            edits: vec![],
            boundaries: vec![],
            base: None,
            tin: tin.clone(),
        };
        let arrows = |ents: &[EntityType]| -> Vec<Line> {
            ents.iter().filter_map(|e| if let EntityType::Line(l) = e { (l.common.layer == LAYER_TOPO_ARRW).then(|| l.clone()) } else { None }).collect()
        };
        for len in [5.0, 8.0] {
            let got = arrows(&surface_entities(&surface(true, len), 2.0));
            // Two sloped triangles, three strokes each; none on the flat one.
            assert_eq!(got.len(), 6, "{len}");
            for (k, centroid) in [(0, (200.0 / 3.0, 100.0 / 3.0, 10.0)), (3, (100.0 / 3.0, 200.0 / 3.0, 10.0))] {
                let (shaft, heads) = (&got[k], &got[k + 1..k + 3]);
                let (p, q) = (shaft.start, shaft.end);
                // Centred on the centroid, at its z, `len` long, pointing south-west.
                assert!(((p.x + q.x) / 2.0 - centroid.0).abs() < 1e-9 && ((p.y + q.y) / 2.0 - centroid.1).abs() < 1e-9);
                assert!(p.z == centroid.2 && q.z == centroid.2);
                let (dx, dy) = (q.x - p.x, q.y - p.y);
                assert!((dx.hypot(dy) - len).abs() < 1e-9);
                let r = std::f64::consts::FRAC_1_SQRT_2 * len;
                assert!((dx + r).abs() < 1e-9 && (dy + r).abs() < 1e-9, "{dx} {dy}");
                for h in heads {
                    assert_eq!(h.start, q);
                    assert!(((h.end.x - q.x).hypot(h.end.y - q.y) - len / 5.0).abs() < 1e-9);
                    // Back from the tip, uphill of it.
                    assert!(h.end.x > q.x - 1e-9 || h.end.y > q.y - 1e-9);
                }
            }
        }
        // SLOPEARROWS=off: none.
        assert!(arrows(&surface_entities(&surface(false, 5.0), 2.0)).is_empty());
    }

    #[test]
    fn extract_from_a_plane() {
        use civil_engine::surface::{SurfaceStyle, Tin};
        // An 11 × 6 grid, 10 m apart (100 × 50 m), z = 0.1·E: 100 triangles.
        let mut vertices = Vec::new();
        for i in 0..6 {
            for j in 0..11 {
                let (n, e) = (i as f64 * 10.0, j as f64 * 10.0);
                vertices.push([n, e, 0.1 * e]);
            }
        }
        let mut triangles = Vec::new();
        for i in 0..5u32 {
            for j in 0..10u32 {
                let a = i * 11 + j;
                triangles.push([a, a + 1, a + 12]);
                triangles.push([a, a + 12, a + 11]);
            }
        }
        let tin = Tin { vertices, triangles };
        let style = SurfaceStyle { minor_interval: 1.0, major_interval: 5.0, ..Default::default() };
        let get = |w| extract_entities(&tin, &style, w, "X");
        let tri = get(Extract::Triangles);
        assert_eq!(tri.len(), 100);
        let EntityType::Face3D(f) = &tri[0] else { panic!("3D faces") };
        assert_eq!((f.first_corner.x, f.first_corner.y, f.first_corner.z), (0.0, 0.0, 0.0));
        assert_eq!((f.second_corner.x, f.second_corner.z), (10.0, 1.0));
        assert_eq!(get(Extract::Points).len(), 66);
        let border = get(Extract::Border);
        assert_eq!(border.len(), 1);
        let EntityType::Polyline3D(b) = &border[0] else { panic!("a 3D polyline") };
        assert!(b.is_closed());
        let xs: Vec<f64> = b.vertices.iter().map(|v| v.position.x).collect();
        let ys: Vec<f64> = b.vertices.iter().map(|v| v.position.y).collect();
        let ext = |v: &[f64]| (v.iter().cloned().fold(f64::MAX, f64::min), v.iter().cloned().fold(f64::MIN, f64::max));
        assert_eq!((ext(&xs), ext(&ys)), ((0.0, 100.0), (0.0, 50.0)));
        assert_eq!(b.vertices.len(), 30); // 10 + 5 + 10 + 5 edges round
        assert!(b.vertices.iter().all(|v| (v.position.z - 0.1 * v.position.x).abs() < 1e-9), "border at the surface's elevations");
        // Contours at 1 m on z 0..10: levels 0 to 10 are 11, but a level
        // through the lowest vertices only touches the surface (vertices
        // on a level count as just above it), so 1 to 10 give lines.
        let ctr = get(Extract::Contours);
        let zs: Vec<f64> = ctr.iter().map(|e| if let EntityType::LwPolyline(p) = e { p.elevation } else { panic!("polylines") }).collect();
        assert_eq!(zs, (1..=10).map(|z| z as f64).collect::<Vec<_>>());
        assert!(tri.iter().chain(&ctr).all(|e| e.common().layer == "X"));
        assert_eq!(contour_levels(&tin, &style).iter().filter(|l| l.1).count(), 3); // 0, 5, 10
    }

    #[test]
    fn point_markers_and_keys() {
        use civil_engine::points::{CogoPoint, DescKey, Marker};
        let lines = |ents: &[EntityType]| -> Vec<((f64, f64), (f64, f64))> {
            ents.iter().filter_map(|e| if let EntityType::Line(l) = e { Some(((l.start.x, l.start.y), (l.end.x, l.end.y))) } else { None }).collect()
        };
        let x = point_marker(Marker::X, (10.0, 20.0), 2.0, "L");
        assert_eq!(lines(&x), [((9.0, 19.0), (11.0, 21.0)), ((9.0, 21.0), (11.0, 19.0))]);
        let plus = point_marker(Marker::Plus, (10.0, 20.0), 2.0, "L");
        assert_eq!(lines(&plus), [((9.0, 20.0), (11.0, 20.0)), ((10.0, 19.0), (10.0, 21.0))]);
        let EntityType::Circle(c) = &point_marker(Marker::Circle, (10.0, 20.0), 2.0, "L")[0] else { panic!("a circle") };
        assert_eq!((c.center.x, c.center.y, c.radius), (10.0, 20.0, 1.0));
        let dot = point_marker(Marker::Dot, (10.0, 20.0), 2.0, "L");
        assert!(matches!(dot[..], [EntityType::Solid(_)]));
        assert!(x.iter().chain(&plus).chain(&dot).all(|e| e.common().layer == "L"));

        let keys = [DescKey { code: "EP*".into(), layer: Some("V-EP".into()), full: Some("Edge $1".into()), marker: Some(Marker::Circle), size: Some(0.5), group: None }];
        let pt = |desc: &str| CogoPoint { number: 1, name: None, northing: 0.0, easting: 0.0, elevation: Some(98.5), desc: desc.into(), layer: None };
        let texts = |ents: &[EntityType]| -> Vec<(String, String)> {
            ents.iter().filter_map(|e| if let EntityType::Text(t) = e { Some((t.value.clone(), t.common.layer.clone())) } else { None }).collect()
        };
        let ep = cogo_point(&pt("EP 1"), 1.0, 1.0, &keys, None);
        let EntityType::Circle(c) = &ep[0] else { panic!("the key's marker") };
        assert_eq!((c.radius, c.common.layer.as_str()), (0.25, "V-EP"));
        assert_eq!(texts(&ep), [("1".into(), "V-EP".into()), ("98.500".into(), "V-EP".into()), ("Edge 1".into(), "V-EP".into())]);
        // No key: the X marker on the standard layers, raw description.
        let cl = cogo_point(&pt("CL"), 1.0, 1.0, &keys, None);
        assert_eq!(lines(&cl).len(), 2);
        assert_eq!(cl[0].common().layer, LAYER_POINTS);
        assert_eq!(texts(&cl)[2], ("CL".into(), LAYER_POINTS_LBL.into()));
        assert_eq!(point_layers(&keys, &[]), [LAYER_POINTS, LAYER_POINTS_LBL, "V-EP"]);
        // A point's own import layer joins them, and the key's layer wins
        // over it on the drawing.
        let own = CogoPoint { layer: Some("V-IMPORT".into()), ..pt("EP 1") };
        assert_eq!(point_layers(&keys, &[own.clone()]), [LAYER_POINTS, LAYER_POINTS_LBL, "V-EP", "V-IMPORT"]);
        assert_eq!(cogo_point(&own, 1.0, 1.0, &keys, None)[0].common().layer, "V-EP");
        let only = CogoPoint { layer: Some("V-IMPORT".into()), ..pt("CL") };
        assert_eq!(cogo_point(&only, 1.0, 1.0, &keys, None)[0].common().layer, "V-IMPORT");

        // A group style: its marker, size and labels; the key's marker and
        // size win over it, its labels still apply.
        use civil_engine::points::{Labels, PointStyle};
        let style = PointStyle { marker: Some(Marker::Plus), size: Some(4.0), label_size: None, labels: Labels { number: false, elevation: true, desc: false }, label_pos: Default::default(), draw: true, color: None };
        let cl = cogo_point(&pt("CL"), 1.0, 1.0, &keys, Some(&style));
        assert_eq!(lines(&cl), [((-2.0, 0.0), (2.0, 0.0)), ((0.0, -2.0), (0.0, 2.0))]);
        assert_eq!(texts(&cl), [("98.500".into(), LAYER_POINTS_LBL.into())]);
        let EntityType::Text(t) = &cl[2] else { panic!("text") };
        assert_eq!(t.insertion_point.y, 2.0 * 0.5); // the number row is off: closes up
        let ep = cogo_point(&pt("EP 1"), 1.0, 1.0, &keys, Some(&style));
        let EntityType::Circle(c) = &ep[0] else { panic!("the key's marker") };
        assert_eq!((c.radius, c.common.layer.as_str()), (0.25, "V-EP"));
        assert_eq!(texts(&ep), [("98.500".into(), "V-EP".into())]);
        let none = PointStyle { labels: Labels::NONE, ..Default::default() };
        let bare = cogo_point(&pt("CL"), 1.0, 1.0, &keys, Some(&none));
        assert_eq!((lines(&bare).len(), texts(&bare).len()), (2, 0));
    }

    /// A redraw erases the old points' layers as well as the current ones':
    /// deleting the last point on a `LAYER=` layer must remove its drawing.
    /// Layer names are compared ignoring case, as the drawing does.
    #[test]
    fn redrawn_points_erase_the_old_layers() {
        use civil_engine::points::CogoPoint;
        let pt = |layer: &str| CogoPoint { number: 1, name: None, northing: 0.0, easting: 0.0, elevation: Some(1.0), desc: "CL".into(), layer: Some(layer.into()) };
        let old = [pt("V-OLD"), pt("v-ep")];
        // The points are all gone: their layers must stay in the erase list.
        let layers = point_layers_changed(&[], &[], &old);
        assert_eq!(layers, [LAYER_POINTS, LAYER_POINTS_LBL, "V-OLD", "v-ep"]);
        let listed = |layers: &[String], name: &str| on_layer(&layers.iter().map(String::as_str).collect::<Vec<_>>(), name);
        assert!(listed(&layers, "V-OLD") && listed(&layers, "V-EP"), "layers are compared ignoring case");
        // A current point's layer is there once, whatever its case.
        let layers = point_layers_changed(&[], &[pt("v-old")], &old);
        assert_eq!(layers, [LAYER_POINTS, LAYER_POINTS_LBL, "v-old", "v-ep"]);
        assert!(!on_layer(&["V-EP"], "V-EP "));
    }

    #[test]
    fn point_label_positions() {
        use civil_engine::points::{CogoPoint, LabelPos, Labels, PointStyle};
        let pt = |z: Option<f64>| CogoPoint { number: 7, name: None, northing: 20.0, easting: 10.0, elevation: z, desc: "CL".into(), layer: None };
        // (value, x, y, right-aligned)
        let rows = |ents: &[EntityType]| -> Vec<(String, f64, f64, bool)> {
            ents.iter()
                .filter_map(|e| if let EntityType::Text(t) = e { Some(t) } else { None })
                .map(|t| {
                    let right = t.horizontal_alignment == TextHorizontalAlignment::Right;
                    if right {
                        assert_eq!(t.alignment_point, Some(t.insertion_point));
                    }
                    let round = |v: f64| (v * 1e9).round() / 1e9;
                    (t.value.clone(), round(t.insertion_point.x), round(t.insertion_point.y), right)
                })
                .collect()
        };
        let r = |v: &str, x: f64, y: f64, right: bool| (v.to_string(), x, y, right);
        // Marker size 2 (k = 1), label size 0.5: rows 0.7 apart.
        let at = |pos, labels| cogo_point(&pt(Some(98.5)), 1.0, 1.0, &[], Some(&PointStyle { size: Some(2.0), label_size: Some(0.5), labels, label_pos: pos, ..Default::default() }));
        let all = Labels::default();
        // No style and NE are today's layout, left-aligned (marker size =
        // text height, k = 0.5; labels at their default 0.5).
        let today = cogo_point(&pt(Some(98.5)), 1.0, 1.0, &[], None);
        assert_eq!(rows(&today), [r("7", 10.75, 20.25, false), r("98.500", 10.75, 19.55, false), r("CL", 10.75, 18.85, false)]);
        let ne = cogo_point(&pt(Some(98.5)), 1.0, 1.0, &[], Some(&PointStyle { label_pos: LabelPos::NE, ..Default::default() }));
        assert_eq!(rows(&ne), rows(&today));
        assert_eq!(rows(&at(LabelPos::NE, all)), [r("7", 11.5, 20.5, false), r("98.500", 11.5, 19.8, false), r("CL", 11.5, 19.1, false)]);
        assert_eq!(rows(&at(LabelPos::NW, all)), [r("7", 8.5, 20.5, true), r("98.500", 8.5, 19.8, true), r("CL", 8.5, 19.1, true)]);
        // South: the first row's top half the marker below the point.
        assert_eq!(rows(&at(LabelPos::SE, all)), [r("7", 11.5, 19.0, false), r("98.500", 11.5, 18.3, false), r("CL", 11.5, 17.6, false)]);
        assert_eq!(rows(&at(LabelPos::SW, all)), [r("7", 8.5, 19.0, true), r("98.500", 8.5, 18.3, true), r("CL", 8.5, 17.6, true)]);
        // Rows turned off close up...
        let num_desc = Labels { number: true, elevation: false, desc: true };
        assert_eq!(rows(&at(LabelPos::NE, num_desc)), [r("7", 11.5, 20.5, false), r("CL", 11.5, 19.8, false)]);
        let desc = Labels { number: false, elevation: false, desc: true };
        assert_eq!(rows(&at(LabelPos::SW, desc)), [r("CL", 8.5, 19.0, true)]);
        // ...an empty one (no elevation) keeps its place.
        let no_z = cogo_point(&pt(None), 1.0, 1.0, &[], Some(&PointStyle { size: Some(2.0), ..Default::default() }));
        assert_eq!(rows(&no_z), [r("7", 11.5, 20.5, false), r("CL", 11.5, 19.1, false)]);
    }

    /// The point label's text height and the marker's size are set apart:
    /// changing one leaves the other as it was, and neither movement moves
    /// the marker or the label height of the other.
    #[test]
    fn point_label_size_apart_from_marker_size() {
        use civil_engine::points::{CogoPoint, PointStyle};
        let pt = CogoPoint { number: 7, name: None, northing: 20.0, easting: 10.0, elevation: Some(98.5), desc: "CL".into(), layer: None };
        let lines = |ents: &[EntityType]| -> Vec<((f64, f64), (f64, f64))> {
            ents.iter().filter_map(|e| if let EntityType::Line(l) = e { Some(((l.start.x, l.start.y), (l.end.x, l.end.y))) } else { None }).collect()
        };
        let heights = |ents: &[EntityType]| -> Vec<f64> { ents.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t.height) } else { None }).collect() };
        let style = |size, label_size| PointStyle { size: Some(size), label_size: Some(label_size), ..Default::default() };
        let a = cogo_point(&pt, 2.0, 1.0, &[], Some(&style(3.0, 0.6)));
        let b = cogo_point(&pt, 2.0, 1.0, &[], Some(&style(3.0, 1.2)));
        // A bigger label leaves the marker where it was...
        assert_eq!(lines(&a), lines(&b));
        assert_eq!((heights(&a), heights(&b)), (vec![0.6; 3], vec![1.2; 3]));
        // ...and a bigger marker leaves the label height alone.
        let c = cogo_point(&pt, 2.0, 1.0, &[], Some(&style(6.0, 0.6)));
        assert_ne!(lines(&a), lines(&c));
        assert_eq!(heights(&c), vec![0.6; 3]);
        // No label size: the point default, not the marker's size.
        let d = cogo_point(&pt, 2.0, 1.0, &[], Some(&PointStyle { size: Some(6.0), ..Default::default() }));
        assert_eq!(heights(&d), vec![civil_engine::points::DEFAULT_LABEL_SIZE; 3]);
        // No style either: the same label default, the marker at the text height.
        let e = cogo_point(&pt, 2.0, 1.0, &[], None);
        assert_eq!(heights(&e), vec![civil_engine::points::DEFAULT_LABEL_SIZE; 3]);
        assert_eq!(lines(&e), lines(&point_marker(Default::default(), (10.0, 20.0), 2.0, LAYER_POINTS)));
    }

    #[test]
    fn surface_labels_drawn() {
        use civil_engine::surface::{SurfaceLabel as L, Tin};
        // 10% down to the east: z = 50 − 0.1·e over 100 × 100.
        let v = |n: f64, e: f64| [n, e, 50.0 - 0.1 * e];
        let tin = Tin { vertices: vec![v(0.0, 0.0), v(0.0, 100.0), v(100.0, 100.0), v(100.0, 0.0)], triangles: vec![[0, 1, 2], [0, 2, 3]] };
        let labels = [L::Spot { at: [30.0, 40.0] }, L::Slope { at: [50.0, 50.0] }, L::Slope2 { from: [10.0, 10.0], to: [10.0, 60.0] }, L::Spot { at: [150.0, 10.0] }];
        let (ents, warnings) = surface_label_entities(&tin, &labels, 2.0);
        let texts: Vec<&Text> = ents.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t) } else { None }).collect();
        assert_eq!(texts.iter().map(|t| t.value.as_str()).collect::<Vec<_>>(), ["46.00", "10.00%", "-10.00%", "?"]);
        assert_eq!(warnings, ["label 4 is off the surface; shown as ?"]);
        assert!(ents.iter().all(|e| e.common().layer == LAYER_TOPO_SPOT));
        // The slope arrow: from (x 50, y 50) 6 m (3 × 2) east, downhill.
        let lines: Vec<&Line> = ents.iter().filter_map(|e| if let EntityType::Line(l) = e { Some(l) } else { None }).collect();
        let shaft = lines[2];
        close((shaft.start.x, shaft.start.y), (50.0, 50.0));
        close((shaft.end.x, shaft.end.y), (56.0, 50.0));
        // Its head strokes go back (west) from the tip.
        assert!(lines[3].end.x < 56.0 && lines[4].end.x < 56.0 && lines[3].start == shaft.end);
        // The two-point slope is the line between its points.
        close((lines[5].start.x, lines[5].start.y), (10.0, 10.0));
        close((lines[5].end.x, lines[5].end.y), (60.0, 10.0));
    }

    #[test]
    fn super_critical_station_labels() {
        use civil_engine::superelevation::{calculate, SuperelevationSettings};
        let a = curve_el(true);
        let (mut curves, _) = calculate(&a, &SuperelevationSettings { design_speed_kmh: 60.0, ..Default::default() });
        let c = curves[0].clone();
        // 1 m text keeps the eight critical-station labels clear of each
        // other on this curve, so every one is drawn.
        let set = LabelSet { text_height: 1.0, ..LabelSet::default() };
        let ents = alignment_super_labels(&a, &curves, &set, &mut Default::default());
        // 8 ticks and 8 texts.
        let texts: Vec<&Text> = ents.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t) } else { None }).collect();
        assert_eq!((ents.len(), texts.len()), (16, 8));
        let want: Vec<String> = SUPER_CODES.iter().zip(c.stations()).map(|(k, x)| format!("{k} {}", format_station(x, 2))).collect();
        assert_eq!(texts.iter().map(|t| t.value.clone()).collect::<Vec<_>>(), want);
        // BNC is on the north tangent: the text reads west (left, perpendicular)
        // and upright (rotation 0), its centre the gap plus half its width out.
        let bnc = texts[0];
        assert!(c.begin_normal_crown < c.start);
        assert!(bnc.rotation.abs() < 1e-9, "{}", bnc.rotation);
        let width = crate::plabel::width(&bnc.value, set.text_height);
        close((bnc.insertion_point.x, bnc.insertion_point.y), (-set.gap() - width / 2.0, c.begin_normal_crown));
        let EntityType::Line(tick) = &ents[0] else { panic!() };
        close((tick.start.x, tick.start.y), (set.major_tick / 2.0, c.begin_normal_crown));
        close((tick.end.x, tick.end.y), (-set.major_tick / 2.0, c.begin_normal_crown));
        // An override is marked '*'.
        curves[0].overridden[3] = true;
        let ents = alignment_super_labels(&a, &curves, &set, &mut Default::default());
        let t: Vec<String> = ents.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t.value.clone()) } else { None }).collect();
        assert_eq!(t[3], format!("BFS {}*", format_station(c.begin_full_super, 2)));
        assert!(!t[2].ends_with('*'));
        // SUPER off, or a label set saved before the option: none.
        assert!(alignment_super_labels(&a, &curves, &LabelSet { superelevation: false, ..set.clone() }, &mut Default::default()).is_empty());
        let old: LabelSet = serde_json::from_str(r#"{"majorStation": 100.0}"#).unwrap();
        assert!(alignment_super_labels(&a, &curves, &old, &mut Default::default()).is_empty());
    }

    #[test]
    fn segment_label_texts() {
        // 45° line of 103.923 m.
        assert_eq!(segment_texts(&line_el(45.0, 103.923)), ["N 45°00'00.0\" E  103.923"]);
        let a = curve_el(true);
        assert_eq!(segment_texts(&a.elements[1]), ["R 200.000  L 139.626", "Δ 40°00'00.0\"  T 72.794"]);
        // Clothoid R 300, L 60: A = √18000 = 134.164.
        let mut pi = Pi::new(Point::new(500.0, 0.0), Some(300.0));
        (pi.spiral_in, pi.spiral_out) = (60.0, 60.0);
        let pis = [Pi::new(Point::new(0.0, 0.0), None), pi, Pi::new(Point::new(1000.0, 500.0), None)];
        let s = Alignment::new(&AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        assert_eq!(segment_texts(&s.elements[1]), ["Ls 60.000  A 134.164"]);
        assert_eq!(segment_texts(&s.elements[3]), ["Ls 60.000  A 134.164"]);
    }

    #[test]
    fn segment_label_placement() {
        use std::f64::consts::{FRAC_PI_2, PI};
        // Readable: in (−90°, 90°].
        assert!((readable(0.3) - 0.3).abs() < 1e-12);
        assert!((readable(FRAC_PI_2) - FRAC_PI_2).abs() < 1e-12);
        assert!((readable(FRAC_PI_2 + 0.01) - (0.01 - FRAC_PI_2)).abs() < 1e-12);
        assert!((readable(-FRAC_PI_2) - FRAC_PI_2).abs() < 1e-12);
        assert!((readable(PI) - 0.0).abs() < 1e-12);
        // A line heading east (bearing 90°) reads along +x and sits on its left (north).
        let east = segment_label(&line_el(90.0, 100.0), 2.0).unwrap();
        assert!(east[0].rotation.abs() < 1e-9);
        assert!((east[0].at.0 - 50.0).abs() < 1e-9 && (east[0].at.1 - 2.0).abs() < 1e-9, "{:?}", east[0].at);
        // Heading west (270°): flipped to read along +x, and still on its left (now south).
        let west = segment_label(&line_el(270.0, 100.0), 2.0).unwrap();
        assert!(west[0].rotation.abs() < 1e-9, "{}", west[0].rotation);
        assert!((west[0].at.0 + 50.0).abs() < 1e-9 && (west[0].at.1 + 2.0).abs() < 1e-9, "{:?}", west[0].at);
        // Just past north (bearing 1°): the text runs up the page, readable.
        // Bearing 1° is 89° from the x axis; bearing 181° (−91°) flips to the same 89°.
        let n = segment_label(&line_el(1.0, 100.0), 2.0).unwrap();
        assert!((n[0].rotation - 89f64.to_radians()).abs() < 1e-9, "{}", n[0].rotation);
        let s = segment_label(&line_el(181.0, 100.0), 2.0).unwrap();
        assert!((s[0].rotation - 89f64.to_radians()).abs() < 1e-9, "{}", s[0].rotation);
        // Bearing 179° (−89°) is readable as it is.
        let s = segment_label(&line_el(179.0, 100.0), 2.0).unwrap();
        assert!((s[0].rotation + 89f64.to_radians()).abs() < 1e-9, "{}", s[0].rotation);
        // Curves: outside is away from the centre, for right and left curves.
        for right in [true, false] {
            let a = curve_el(right);
            let Element::Curve(c) = &a.elements[1] else { panic!() };
            let mid = a.elements[1].point_at(a.elements[1].length() / 2.0).unwrap();
            let lines = segment_label(&a.elements[1], 2.0).unwrap();
            assert_eq!(lines.len(), 2);
            let r = |p: (f64, f64)| ((p.0 - c.center.e).powi(2) + (p.1 - c.center.n).powi(2)).sqrt();
            let dist: Vec<f64> = lines.iter().map(|l| r(l.at) - 200.0).collect();
            // Both outside, 1 and 2.5 heights off the arc (in some order).
            let mut d = dist.clone();
            d.sort_by(f64::total_cmp);
            assert!((d[0] - 2.0).abs() < 1e-9 && (d[1] - 5.0).abs() < 1e-9, "{dist:?}");
            // The first line (R, L) reads above the second.
            let up = (-lines[0].rotation.sin(), lines[0].rotation.cos());
            let dot = |p: (f64, f64)| (p.0 - mid.e) * up.0 + (p.1 - mid.n) * up.1;
            assert!(dot(lines[0].at) > dot(lines[1].at), "right={right}");
        }
        // Short elements are skipped: 4 text heights.
        assert!(segment_label(&line_el(0.0, 7.99), 2.0).is_none());
        assert!(segment_label(&line_el(0.0, 8.0), 2.0).is_some());
        // No segment labels when the set says so.
        let set = LabelSet { segments: false, ..LabelSet::default() };
        assert!(alignment_segment_labels(&curve_el(true), &set, &[], &mut Default::default()).is_empty());
        assert_eq!(alignment_segment_labels(&curve_el(true), &LabelSet::default(), &[], &mut Default::default()).len(), 4);
        // Tag mode: with a curve table the curve's label is just "C1", at
        // its label line nearest the curve; the lines keep their labels.
        use crate::geotable::TableKind;
        let texts = |ents: Vec<EntityType>| -> Vec<(String, f64, f64)> {
            ents.into_iter().filter_map(|e| if let EntityType::Text(t) = e { Some((t.value, t.insertion_point.x, t.insertion_point.y)) } else { None }).collect()
        };
        let a = curve_el(true);
        let full = texts(alignment_segment_labels(&a, &LabelSet::default(), &[], &mut Default::default()));
        let tagged = texts(alignment_segment_labels(&a, &LabelSet::default(), &[TableKind::Curve], &mut Default::default()));
        assert_eq!(tagged.len(), 3);
        assert_eq!(tagged.iter().filter(|t| t.0 == "C1").count(), 1);
        let c1 = tagged.iter().find(|t| t.0 == "C1").unwrap();
        let mid = a.elements[1].point_at(a.elements[1].length() / 2.0).unwrap();
        let dist = |t: &(String, f64, f64)| (t.1 - mid.e).hypot(t.2 - mid.n);
        let curve_lines: Vec<_> = full.iter().filter(|t| !t.0.starts_with('N') && !t.0.starts_with('S')).collect();
        let nearest = curve_lines.iter().map(|t| dist(t)).fold(f64::MAX, f64::min);
        assert!((dist(c1) - nearest).abs() < 1e-9, "C1 sits where the nearest curve label line was");
        // A segment table tags everything, even with segment labels off.
        let all = texts(alignment_segment_labels(&a, &set, &[TableKind::Segment], &mut Default::default()));
        assert_eq!(all.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), ["L1", "C1", "L2"]);
    }

    #[test]
    fn segments_of_objects() {
        use ocs_plugin_api::host::codec::entities::{Arc, Polyline2D, Polyline3D, Vertex2D};
        use std::f64::consts::FRAC_PI_2;
        let b = (FRAC_PI_2 / 4.0).tan();
        // ARC centre (100, 100) R 100 from 270° to 0° (ccw): (100, 0) → (200, 100).
        let mut arc = Arc::new();
        (arc.center, arc.radius, arc.start_angle, arc.end_angle) = (Vector3::new(100.0, 100.0, 0.0), 100.0, 3.0 * FRAC_PI_2, 0.0);
        let s = entity_segments(&EntityType::Arc(arc.clone())).unwrap();
        assert!(s[0].start.distance(Point::new(0.0, 100.0)) < 1e-9 && s[0].end.distance(Point::new(100.0, 200.0)) < 1e-9, "{s:?}");
        assert!((s[0].bulge - b).abs() < 1e-12);
        // The same arc with a negative extrusion is mirrored in x and runs cw.
        arc.normal = Vector3::new(0.0, 0.0, -1.0);
        let s = entity_segments(&EntityType::Arc(arc)).unwrap();
        assert!(s[0].start.distance(Point::new(0.0, -100.0)) < 1e-9 && s[0].end.distance(Point::new(100.0, -200.0)) < 1e-9, "{s:?}");
        assert!((s[0].bulge + b).abs() < 1e-12);
        // LINE.
        let l = Line::from_coords(1.0, 2.0, 5.0, 3.0, 4.0, 6.0);
        assert_eq!(entity_segments(&EntityType::Line(l)).unwrap(), [Segment { start: Point::new(2.0, 1.0), end: Point::new(4.0, 3.0), bulge: 0.0 }]);
        // Heavy 2D polyline keeps its bulges; 3D polyline is flattened.
        let mut pl = Polyline2D::new();
        pl.add_vertex(Vertex2D::new(Vector3::new(0.0, 0.0, 0.0)).with_bulge(b));
        pl.add_vertex(Vertex2D::new(Vector3::new(100.0, 100.0, 0.0)));
        let s = entity_segments(&EntityType::Polyline2D(pl)).unwrap();
        assert_eq!(s.len(), 1);
        assert!((s[0].bulge - b).abs() < 1e-12);
        let p3 = Polyline3D::from_points(vec![Vector3::new(0.0, 0.0, 10.0), Vector3::new(30.0, 40.0, 20.0), Vector3::new(30.0, 80.0, 0.0)]);
        let s = entity_segments(&EntityType::Polyline3D(p3)).unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!((s[0].start, s[1].end, s[0].bulge), (Point::new(0.0, 0.0), Point::new(80.0, 30.0), 0.0));
        assert!(entity_segments(&EntityType::Text(Text::with_value("x", Vector3::new(0.0, 0.0, 0.0)))).is_none());
    }

    #[test]
    fn object_kinds_are_named() {
        use ocs_plugin_api::host::codec::entities::{Circle as CadCircle, Point as CadPoint};
        let text = EntityType::Text(Text::with_value("0+000", Vector3::new(0.0, 0.0, 0.0)));
        assert_eq!(entity_kind(&text), "a Text");
        assert_eq!(entity_kind(&EntityType::Circle(CadCircle::new())), "a Circle");
        assert_eq!(entity_kind(&EntityType::Point(CadPoint::new())), "a Point");
        assert_eq!(entity_kind(&EntityType::Line(Line::from_coords(0.0, 0.0, 0.0, 1.0, 1.0, 0.0))), "a Line");
    }

    #[test]
    fn closed_outlines() {
        use std::f64::consts::FRAC_PI_2;
        let p = |x: f64, y: f64| Point::new(y, x);
        let seg = |a, b, bulge| Segment { start: a, end: b, bulge };
        // A square, closed by its last segment: 4 vertices.
        let sq = [seg(p(0.0, 0.0), p(10.0, 0.0), 0.0), seg(p(10.0, 0.0), p(10.0, 10.0), 0.0), seg(p(10.0, 10.0), p(0.0, 10.0), 0.0), seg(p(0.0, 10.0), p(0.0, 0.0), 0.0)];
        assert_eq!(closed_outline(&sq, 0.1).unwrap().len(), 4);
        // Open: None (ends 1 m apart); 0.5 mm apart is closed.
        assert!(closed_outline(&sq[..3], 0.1).is_none());
        let mut nearly = sq;
        nearly[3].end = p(0.0, 0.0005);
        assert!(closed_outline(&nearly, 0.1).is_some());
        // A ccw quarter arc R 100 from (100, 0) to (200, 100), centre (100, 100), closed by two lines.
        let b = (FRAC_PI_2 / 4.0).tan();
        let shape = [seg(p(100.0, 0.0), p(200.0, 100.0), b), seg(p(200.0, 100.0), p(100.0, 100.0), 0.0), seg(p(100.0, 100.0), p(100.0, 0.0), 0.0)];
        let pts = closed_outline(&shape, 0.1).unwrap();
        let arc: Vec<Point> = pts[..pts.len() - 2].to_vec();
        assert!(arc.len() > 10);
        for q in &arc {
            assert!((q.distance(p(100.0, 100.0)) - 100.0).abs() < 1e-9, "on the arc");
        }
        // Chords no more than 0.1 m off the arc, and close to that.
        let mut worst = 0.0f64;
        for w in arc.windows(2).chain(std::iter::once(&[arc[arc.len() - 1], p(200.0, 100.0)][..])) {
            let mid = Point::new((w[0].n + w[1].n) / 2.0, (w[0].e + w[1].e) / 2.0);
            worst = worst.max(100.0 - mid.distance(p(100.0, 100.0)));
        }
        assert!(worst <= 0.1 + 1e-12 && worst > 0.07, "{worst}");
        // The arc bulges away from the centre (towards (170.7, 29.3)).
        assert!(arc.iter().any(|q| q.distance(p(170.71, 29.29)) < 1.0));
    }

    #[test]
    fn check_marker_geometry() {
        // North 500 m, 45° right on R 200, then 500 m on: at 80 km/h the
        // curve fails; a 100 m tangent between two right curves fails too.
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), Some(200.0)), Pi::new(Point::new(1000.0, 500.0), None)];
        let speeds = vec![DesignSpeed { station: 0.0, speed_kmh: 80.0 }];
        let a = Alignment::new(&AlignmentData { coord_geom: from_pis(&pis).unwrap(), design_speeds: speeds, ..Default::default() }).unwrap();
        let f = civil_engine::alignment::design::check(&a, 6.0);
        assert_eq!(f.len(), 1);
        let m = check_marker(&a, &f[0], 2.0).unwrap();
        // Curve midpoint: on the bisector of the 45° turn, R from the centre.
        let Element::Curve(c) = &a.elements[1] else { panic!() };
        let mid_dir = c.dir_start + std::f64::consts::FRAC_PI_8;
        let mid = c.center.polar(mid_dir - std::f64::consts::FRAC_PI_2, 200.0);
        let (x, y) = (mid.e, mid.n);
        let side = 6.0;
        close(m.triangle[0], (x, y + side / 3f64.sqrt()));
        close(m.triangle[1], (x - 3.0, y - side / (2.0 * 3f64.sqrt())));
        close(m.triangle[2], (x + 3.0, y - side / (2.0 * 3f64.sqrt())));
        // Centroid on the midpoint, text under it.
        let cx = m.triangle.iter().map(|p| p.0).sum::<f64>() / 3.0;
        let cy = m.triangle.iter().map(|p| p.1).sum::<f64>() / 3.0;
        close((cx, cy), (x, y));
        close(m.text_at, (x, y - side / (2.0 * 3f64.sqrt()) - 1.0));
        assert_eq!(m.text, "R < 251.97");
        // On a straight element the midpoint is halfway along it.
        let line = CheckFailure { element: 0, kind: CheckKind::BrokenBackTangent, station: 0.0, value: 1.0, required: 333.333, speed: 80.0 };
        let m = check_marker(&a, &line, 2.0).unwrap();
        let half = a.elements[0].length() / 2.0;
        let cx = m.triangle.iter().map(|p| p.0).sum::<f64>() / 3.0;
        let cy = m.triangle.iter().map(|p| p.1).sum::<f64>() / 3.0;
        close((cx, cy), (0.0, half));
        assert_eq!(m.text, "T < 333.33");
        assert_eq!(check_markers(&a, &f, 2.0).len(), 2);
        assert!(check_marker(&a, &CheckFailure { element: 9, ..line }, 2.0).is_none());
    }

    #[test]
    fn stations() {
        assert_eq!(format_station(1234.5, 2), "1+234.50");
        assert_eq!(format_station(1200.0, 0), "1+200");
        assert_eq!(format_station(999.9996, 3), "1+000.000");
        assert_eq!(format_station(-50.0, 0), "-0+050");
        assert_eq!(format_station(-0.0001, 2), "0+000.00");
    }

    /// Plan labels always read upright: a normal pointing leftwards turns the
    /// text half a turn (the centre does not move), so no label is inverted.
    #[test]
    fn plan_labels_always_read_upright() {
        use std::f64::consts::FRAC_PI_2;
        let p = Point::new(0.0, 0.0);
        let d = |n: f64, e: f64| Point::new(n, e);
        // East and west normals read horizontally; north and south vertically
        // from the bottom, never upside down (a rotation within a right angle).
        for dir in [d(0.0, 1.0), d(0.0, -1.0), d(1.0, 0.0), d(-1.0, 0.0)] {
            let t = label_text("0+100".to_owned(), p, dir, 3.0, 2.0);
            assert!(t.rotation > -FRAC_PI_2 - 1e-12 && t.rotation <= FRAC_PI_2 + 1e-12, "{dir:?} gives {:.3} rad", t.rotation);
        }
        // A west-running normal is the same footprint as an east one: the
        // centre is half a text width out from the gap.
        let w = crate::plabel::width("0+100", 2.0);
        let east = label_text("0+100".to_owned(), p, d(0.0, 1.0), 3.0, 2.0);
        let west = label_text("0+100".to_owned(), p, d(0.0, -1.0), 3.0, 2.0);
        close((east.insertion_point.x, east.insertion_point.y), (3.0 + w / 2.0, 0.0));
        close((west.insertion_point.x, west.insertion_point.y), (-3.0 - w / 2.0, 0.0));
        assert!(east.rotation.abs() < 1e-12);
        assert!(west.rotation.abs() < 1e-12);
        // A north normal stays vertical, reading bottom to top.
        let north = label_text("0+100".to_owned(), p, d(1.0, 0.0), 3.0, 2.0);
        assert!((north.rotation - FRAC_PI_2).abs() < 1e-12);
    }

    /// A label whose box touches one already kept is thinned out; a PI block
    /// (its three centred lines) is kept or dropped as one.
    #[test]
    fn labels_that_would_overlap_are_thinned() {
        let p = Point::new(0.0, 0.0);
        let east = Point::new(0.0, 1.0);
        let mut space = LabelSpace::default();
        let first = label_text("0+100".to_owned(), p, east, 3.0, 2.0);
        assert!(space.keep(&first));
        assert!(!space.keep(&first), "the same spot is thinned out");
        // A label far along the alignment is clear of it.
        let far = label_text("0+200".to_owned(), Point::new(0.0, 100.0), east, 3.0, 2.0);
        assert!(space.keep(&far));
        // PI blocks: three centred lines over each other, kept whole.
        let block = |y: f64| {
            let at = Vector3::new(200.0, y, 0.0);
            let mut t = Text::with_value("PI 1", at).with_height(2.0);
            t.horizontal_alignment = TextHorizontalAlignment::Center;
            t.vertical_alignment = TextVerticalAlignment::Middle;
            t.alignment_point = Some(at);
            t
        };
        let pi = [block(330.0), block(327.0), block(324.0)];
        assert!(space.keep_block(&pi));
        assert!(!space.keep_block(&pi), "the whole colliding block goes");
    }

    /// Rotated labels are thinned on their own rectangles, not their
    /// axis-aligned bounds: two parallel diagonal labels whose bounds touch
    /// but whose ink is clear both stay, and one whose ink does touch still
    /// goes.
    #[test]
    fn rotated_labels_touch_only_on_their_own_rectangles() {
        let dir = Point::new(std::f64::consts::FRAC_1_SQRT_2, std::f64::consts::FRAC_1_SQRT_2);
        let perp = Point::new(-dir.e, dir.n);
        let at = |d: f64| Point::new(perp.n * d, perp.e * d);
        let a = label_text("PC 5+037.15".to_owned(), at(0.0), dir, 0.5, 1.0);
        let b = label_text("PT 7+130.19".to_owned(), at(1.5), dir, 0.5, 1.0);
        // The bounds touch...
        let (ax0, ay0, ax1, ay1) = text_box(&a).bounds();
        let (bx0, by0, bx1, by1) = text_box(&b).bounds();
        assert!(ax0 < bx1 && bx0 < ax1 && ay0 < by1 && by0 < ay1, "the bounds overlap");
        // ... but the labels' own rectangles do not, so both stay.
        assert!(!text_box(&a).overlaps(&text_box(&b)));
        let mut space = LabelSpace::default();
        assert!(space.keep(&a) && space.keep(&b));
        // A third label on the first one's ink is still thinned out.
        let c = label_text("PT 7+130.19".to_owned(), at(0.5), dir, 0.5, 1.0);
        assert!(text_box(&a).overlaps(&text_box(&c)));
        assert!(!space.keep(&c));
    }

    /// Stationing thins its labels on a tight curve: every tick stays, no
    /// two labels that survive overlap, and the first station is kept.
    #[test]
    fn stationing_thins_labels_that_would_overlap() {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(50.0, 0.0), Some(15.0)), Pi::new(Point::new(50.0, 50.0), None)];
        let a = Alignment::new(&AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let set = LabelSet { major_station: 2.0, minor_station: 2.0, text_height: 2.0, ..LabelSet::default() };
        let ents = alignment_stationing(&a, &set, &mut LabelSpace::default()).unwrap();
        let ticks = ents.iter().filter(|e| matches!(e, EntityType::Line(_))).count();
        let texts: Vec<&Text> = ents.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t) } else { None }).collect();
        assert!(ticks > texts.len(), "some labels are thinned: {ticks} ticks, {} labels", texts.len());
        assert!(texts.iter().any(|t| t.value == "0+000"), "the first label stays");
        for (i, a) in texts.iter().enumerate() {
            for b in &texts[i + 1..] {
                assert!(!text_box(a).overlaps(&text_box(b)), "'{}' overlaps '{}'", a.value, b.value);
            }
        }
    }

    /// A PI block stands beside its PI, not on it: on a nearly straight
    /// north-south alignment the block's widest line runs east-west, and a
    /// fixed half-block gap let it cross the PI into the point label on the
    /// far side (Hamilton and McIntyre in Cad_Test did). The stations here
    /// are theirs, so the lines are as wide as the real ones.
    #[test]
    fn pi_blocks_clear_the_pi_and_its_point_label() {
        // Southbound, then a 0.2° turn to the west: a right turn, so the
        // block stands east of the PI and the point label west of it.
        let pis = [
            Pi::new(Point::new(1000.0, 0.0), None),
            Pi::new(Point::new(1000.0 - 73.987, 0.0), None),
            Pi::new(Point::new(1000.0 - 73.987 - 100.0, -0.35), None),
        ];
        let a = Alignment::new(&AlignmentData { sta_start: Some(50000.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let set = LabelSet { text_height: 1.0, major_tick: 2.0, minor_tick: 1.0, ..LabelSet::default() };
        let mut labels = LabelSpace::default();
        let mut ents = alignment_key_points(&a, &set, &mut labels);
        assert!(ents.iter().any(|e| matches!(e, EntityType::Text(t) if t.value == "PI 50+073.99")), "the point label is the real one");
        let block = alignment_pi_labels(&a, &set, &mut labels);
        assert_eq!(block.len(), 3, "the block is kept whole");
        ents.extend(block);
        let bad = overlapping_texts(&ents);
        assert!(bad.is_empty(), "{bad:?}");
        // The point label's east edge and the block's west edge each stand
        // the gap from the PI's easting, less their air.
        let pad = 0.15 * set.text_height;
        let bounds = |prefix: &str| {
            let b: Vec<(f64, f64, f64, f64)> = ents
                .iter()
                .filter_map(|e| match e {
                    EntityType::Text(t) if t.value.starts_with(prefix) => Some(text_box(t).bounds()),
                    _ => None,
                })
                .collect();
            (b.iter().map(|b| b.0).fold(f64::INFINITY, f64::min), b.iter().map(|b| b.2).fold(f64::NEG_INFINITY, f64::max))
        };
        let (point_x0, point_x1) = bounds("PI 50+");
        let (block_x0, _) = bounds("STA ");
        assert!(point_x1 <= -set.gap() + pad + 1e-9, "point label reaches {point_x1}");
        assert!(block_x0 >= set.gap() - pad - 1e-9, "PI block starts at {block_x0}");
        assert!(point_x0 < point_x1, "the point label is west of the PI");
    }

    /// A geometry-point label that another alignment's line runs through
    /// goes to the left side, tick and all, when the left is clear; one
    /// sitting on a kept label is still dropped, as before.
    #[test]
    fn a_crossed_key_point_label_moves_to_the_clear_side() {
        let pis = [
            Pi::new(Point::new(1000.0, 0.0), None),
            Pi::new(Point::new(1000.0 - 73.987, 0.0), None),
            Pi::new(Point::new(1000.0 - 73.987 - 100.0, -0.35), None),
        ];
        let a = Alignment::new(&AlignmentData { sta_start: Some(50000.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let set = LabelSet { text_height: 1.0, major_tick: 2.0, minor_tick: 1.0, ..LabelSet::default() };
        let label = |ents: &[EntityType]| {
            ents.iter()
                .find_map(|e| match e {
                    EntityType::Text(t) if t.value.starts_with("PI 50+") => Some(text_box(t).bounds()),
                    _ => None,
                })
                .expect("the PI label")
        };
        let ticks_east = |ents: &[EntityType]| -> Vec<f64> {
            ents.iter().filter_map(|e| if let EntityType::Line(l) = e { Some(l.end.x - l.start.x) } else { None }).collect()
        };
        let free = alignment_key_points(&a, &set, &mut LabelSpace::default());
        let (x0, y0, x1, y1) = label(&free);
        assert!(x1 < 0.0, "drawn alone it sits west, on the right side");
        assert!(ticks_east(&free).iter().all(|dx| *dx < 0.0));
        // A short tick of another alignment through the label's middle.
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let mut other = Line::from_points(Vector3::new(cx, cy - 2.0, 0.0), Vector3::new(cx, cy + 2.0, 0.0));
        other.common.layer = LAYER_ALIGN_LBL.into();
        let mut space = LabelSpace::default();
        space.add_linework(&[EntityType::Line(other)]);
        let moved = alignment_key_points(&a, &set, &mut space);
        let (mx0, _, _, _) = label(&moved);
        assert!(mx0 > 0.0, "crossed, it moves east to the left side: {mx0}");
        assert!(ticks_east(&moved).iter().any(|dx| *dx > 0.0), "its tick follows");
        // A kept label at the right-hand spot: dropped, no move.
        let mut busy = LabelSpace::default();
        busy.seed(&free);
        let dropped = alignment_key_points(&a, &set, &mut busy);
        assert!(!dropped.iter().any(|e| matches!(e, EntityType::Text(_))));
    }

    /// A label seeded from what another alignment has drawn is thinned at
    /// its spot, and a seeded line (a tick) pushes a candidate block clear.
    #[test]
    fn a_seeded_space_keeps_the_labels_already_drawn() {
        let east = Point::new(0.0, 1.0);
        let mut space = LabelSpace::default();
        let drawn = label_text("0+100".to_owned(), Point::new(0.0, 0.0), east, 3.0, 2.0);
        space.seed(&[EntityType::Text(drawn.clone())]);
        assert!(!space.keep(&drawn), "a label on a drawn one is thinned out");
        // A line is a tick: a one-line block shifts until it clears it.
        let mut tick = Line::from_points(Vector3::new(-1.0, 0.0, 0.0), Vector3::new(1.0, 0.0, 0.0));
        tick.common.layer = LAYER_ALIGN_LBL.into();
        space.seed(&[EntityType::Line(tick)]);
        let at = |extra: f64| {
            let p = Vector3::new(0.0, 0.5 + extra, 0.0);
            let mut t = Text::with_value("far label", p).with_height(2.0);
            t.horizontal_alignment = TextHorizontalAlignment::Center;
            t.vertical_alignment = TextVerticalAlignment::Middle;
            t.alignment_point = Some(p);
            t
        };
        let block = |extra: f64| vec![at(extra)];
        let kept = space.keep_best(vec![block(0.0), block(2.0), block(4.0)]).expect("a candidate clears");
        // y = 0.5 is on the tick; 2.5 still touches the seeded label's air,
        // so the first clear block is the one shifted 4 m.
        assert!((kept[0].insertion_point.y - 4.5).abs() < 1e-12, "the first clear shift is kept: {:?}", kept[0].insertion_point);
    }

    /// The lines of a segment label block stay one and a half text heights
    /// apart along the block's normal, on either side of the element: the
    /// two lines are one label, not two labels placed independently.
    #[test]
    fn a_segment_label_block_keeps_its_lines_on_one_normal() {
        let a = curve_el(true);
        let h = 2.0;
        for (i, block) in segment_label_candidates(&a.elements[1], h).into_iter().enumerate() {
            assert_eq!(block.len(), 2, "candidate {i}");
            let (p, q) = (block[0].at, block[1].at);
            let d = ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt();
            assert!((d - 1.5 * h).abs() < 1e-9, "candidate {i}: lines {d} apart");
            // The offset runs across the baseline, not along it.
            let (sin, cos) = block[0].rotation.sin_cos();
            assert!(((p.0 - q.0) * cos + (p.1 - q.1) * sin).abs() < 1e-9, "candidate {i}: lines offset along the text");
        }
    }

    /// Curve data and PI blocks stand clear of every tick and PI tangent
    /// line where a shift can do it: drawn on a bend, none of their boxes is
    /// crossed by either.
    #[test]
    fn curve_data_and_pi_blocks_stand_clear_of_linework() {
        let a = curve_el(true);
        let set = LabelSet { text_height: 2.0, ..LabelSet::default() };
        let mut labels = LabelSpace::default();
        let mut ents = Vec::new();
        let mut add = |es: Vec<EntityType>, labels: &mut LabelSpace| {
            labels.add_linework(&es);
            ents.extend(es);
        };
        let stationing = alignment_stationing(&a, &set, &mut labels).unwrap();
        add(stationing, &mut labels);
        let points = alignment_key_points(&a, &set, &mut labels);
        add(points, &mut labels);
        let equations = alignment_equations(&a, &set, &mut labels);
        add(equations, &mut labels);
        let pi = alignment_pi_lines(&a, &set);
        if let Some(line) = &pi {
            labels.add_linework(std::slice::from_ref(line));
        }
        let pi_texts = alignment_pi_labels(&a, &set, &mut labels);
        let pi_values: Vec<String> = pi_texts.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t.value.clone()) } else { None }).collect();
        assert_eq!(pi_values.len(), 3, "the block is kept whole: {pi_values:?}");
        ents.extend(pi_texts);
        let segments = alignment_segment_labels(&a, &set, &[], &mut labels);
        let segment_values: Vec<String> = a.elements.iter().flat_map(segment_texts).collect();
        ents.extend(segments);
        // The linework a label must clear: ticks (lines) and PI tangents.
        let mut linework: Vec<((f64, f64), (f64, f64))> = Vec::new();
        for e in &ents {
            match e {
                EntityType::Line(l) => linework.push(((l.start.x, l.start.y), (l.end.x, l.end.y))),
                EntityType::LwPolyline(pl) => {
                    for w in pl.vertices.windows(2) {
                        linework.push(((w[0].location.x, w[0].location.y), (w[1].location.x, w[1].location.y)));
                    }
                }
                _ => {}
            }
        }
        let wanted = |v: &str| segment_values.iter().any(|s| s == v) || pi_values.iter().any(|s| s == v);
        let mut cuts = Vec::new();
        for e in &ents {
            let EntityType::Text(t) = e else { continue };
            if !wanted(&t.value) {
                continue;
            }
            for (a, b) in &linework {
                if text_box(t).crosses(*a, *b) {
                    cuts.push((t.value.clone(), *a, *b));
                }
            }
        }
        assert!(cuts.is_empty(), "{cuts:?}");
    }

    /// The linework collector a multi-alignment draw fills the space with
    /// holds every tick and the PI tangent line, and no labels: the drawing
    /// places the labels itself.
    #[test]
    fn plan_linework_is_ticks_and_tangents_without_labels() {
        let a = curve_el(true);
        let set = LabelSet { text_height: 2.0, ..LabelSet::default() };
        let linework = alignment_plan_linework(&a, &set, None);
        let lines: Vec<&Line> = linework.iter().filter_map(|e| if let EntityType::Line(l) = e { Some(l) } else { None }).collect();
        assert!(!lines.is_empty(), "station and point ticks are linework");
        assert!(linework.iter().any(|e| matches!(e, EntityType::LwPolyline(_))), "the PI tangent line is linework");
        assert!(!linework.iter().any(|e| matches!(e, EntityType::Text(_))), "no labels");
        // The same ticks the label functions draw, plus the PI line: the
        // collector leaves out only the texts.
        let mut with_labels = LabelSpace::default();
        let mut drawn = alignment_stationing(&a, &set, &mut with_labels).unwrap();
        drawn.extend(alignment_key_points(&a, &set, &mut with_labels));
        drawn.extend(alignment_equations(&a, &set, &mut with_labels));
        let ticks = drawn.iter().filter(|e| matches!(e, EntityType::Line(_))).count();
        assert_eq!(lines.len(), ticks, "the same tick count, {}", lines.len());
    }

    /// A plan label within reach of another alignment's tick is cut by it:
    /// the drawing must hand every alignment's linework to one space before
    /// it places a label (#2469).
    #[test]
    fn cuts_are_reported_for_a_text_a_tick_crosses() {
        let mut tick = Line::from_points(Vector3::new(-1.0, 0.0, 0.0), Vector3::new(1.0, 0.0, 0.0));
        tick.common.layer = LAYER_ALIGN_LBL.into();
        let mut t = Text::with_value("label", Vector3::new(0.0, 0.5, 0.0)).with_height(2.0);
        t.horizontal_alignment = TextHorizontalAlignment::Center;
        t.vertical_alignment = TextVerticalAlignment::Middle;
        t.alignment_point = Some(t.insertion_point);
        t.common.layer = LAYER_ALIGN_LBL.into();
        let ents = vec![EntityType::Line(tick), EntityType::Text(t)];
        assert_eq!(cut_plan_texts(&ents), vec![("label".to_owned(), "tick")]);
    }

    /// A segment label seeded with another alignment's tick shifts off it:
    /// the space's obstacles are not only the alignment's own linework.
    #[test]
    fn a_segment_label_stands_clear_of_another_alignments_tick() {
        let a = curve_el(true);
        let h = 2.0;
        let e = &a.elements[0];
        // A tick across the label's default spot, as the other alignment in
        // a tight pair draws.
        let Some(place) = segment_placement(e, h) else { panic!("a long element has a label") };
        let mut space = LabelSpace::default();
        let mid = cad(place.mid);
        let out = cad(Point::new(place.out.n, place.out.e));
        let (cx, cy) = (mid.x + out.x * h, mid.y + out.y * h);
        // A tick across the alignment, 6 m long, through the default spot.
        let tick = Line::from_points(Vector3::new(cx - out.x * 3.0, cy - out.y * 3.0, 0.0), Vector3::new(cx + out.x * 3.0, cy + out.y * 3.0, 0.0));
        space.seed(&[EntityType::Line(tick)]);
        let candidates: Vec<Vec<Text>> = segment_label_candidates(e, h)
            .into_iter()
            .map(|ls| {
                ls.into_iter()
                    .map(|l| {
                        let p = Vector3::new(l.at.0, l.at.1, 0.0);
                        let mut t = Text::with_value(l.text, p).with_height(h).with_rotation(l.rotation);
                        t.horizontal_alignment = TextHorizontalAlignment::Center;
                        t.vertical_alignment = TextVerticalAlignment::Middle;
                        t.alignment_point = Some(p);
                        t.common.layer = LAYER_ALIGN_LBL.into();
                        t
                    })
                    .collect()
            })
            .collect();
        let default = candidates[0][0].insertion_point;
        let kept = space.keep_best(candidates).expect("a shifted candidate clears");
        let moved = (kept[0].insertion_point.x - default.x).hypot(kept[0].insertion_point.y - default.y);
        assert!(moved > 1e-9, "the default spot is cut, so a shift is kept: {:?}", kept[0].insertion_point);
    }

    /// Parents come before the offsets that follow them, whatever order the
    /// list is in, and a depth is ordered by name: one shared label space
    /// then gives the parent's labels priority.
    #[test]
    fn parents_come_before_their_offsets() {
        let items = vec![
            ("Child".to_owned(), Some("Parent".to_owned())),
            ("Parent".to_owned(), None),
            ("Zulu".to_owned(), None),
            ("Grandchild".to_owned(), Some("Child".to_owned())),
            ("Alpha".to_owned(), None),
        ];
        let names: Vec<&str> = roots_first(&items).iter().map(|&i| items[i].0.as_str()).collect();
        let pos = |n: &str| names.iter().position(|x| *x == n).unwrap();
        assert!(pos("Parent") < pos("Child") && pos("Child") < pos("Grandchild"), "{names:?}");
        assert_eq!(names[..2], ["Alpha", "Parent"], "a depth is ordered by name: {names:?}");
    }
}

#[cfg(test)]
mod label_set_tests {
    use super::{alignment_arrows, alignment_plan, LabelOverrides, LabelSet, StationFormat, COLOR_BYLAYER, LAYER_ALIGN, LAYER_ALIGN_LBL};
    use civil_engine::alignment::{build, build::Pi, Alignment, AlignmentData};
    use civil_engine::Point;
    use ocs_plugin_api::host::{codec::entities::LwPolyline, EntityType};
    use ocs_plugin_api::host::codec::types::Color;

    fn alignment(pis: &[Pi]) -> Alignment {
        Alignment::new(&AlignmentData { name: Some("A".into()), coord_geom: build::from_pis(pis).unwrap(), ..Default::default() }).unwrap()
    }

    fn polylines(es: &[EntityType]) -> Vec<&LwPolyline> {
        es.iter().filter_map(|e| if let EntityType::LwPolyline(p) = e { Some(p) } else { None }).collect()
    }

    /// An R = 5000 m curve on an 800 m alignment (the shape of a real road
    /// file's flat curves): its circle reaches 5 km off the site, so the
    /// plan polyline strokes it as chords, with no bulge and no vertex off
    /// the arc, and chords within 1 mm of it. The host's ZOOM EXTENTS then
    /// fits the alignment, not the circle (docs/lag-check.md, part 3).
    #[test]
    fn a_flat_curve_is_chords_so_no_arc_centre_reaches_the_drawing() {
        let a = alignment(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(400.0, 5.0), Some(5000.0)), Pi::new(Point::new(800.0, 0.0), None)]);
        let c = match &a.elements[1] {
            civil_engine::alignment::Element::Curve(c) => c.clone(),
            e => panic!("{}", e.type_name()),
        };
        assert!((c.radius - 5000.0).abs() < 1e-6);
        assert!(super::flat_curve(&c, super::plan_box(&a)));
        let es = alignment_plan(&a, &LabelSet { line_color: 256, curve_color: 256, spiral_color: 256, ..LabelSet::default() });
        let pl = polylines(&es)[0];
        assert!(pl.vertices.len() > 3, "{} vertices", pl.vertices.len());
        assert!(pl.vertices.iter().all(|v| v.bulge == 0.0));
        // Every stroked vertex sits on the arc, and the chords are short
        // enough for a 1 mm sagitta (2·sqrt(2·R·s) = 6.3 m at R = 5000).
        let on_arc: Vec<_> = pl.vertices.iter().filter(|v| (v.location.x - c.start.e).abs() > 1e-9 && (v.location.x - c.end.e).abs() > 1e-9 && v.location.x > c.start.e.min(c.end.e)).collect();
        assert!(on_arc.len() >= 10, "{} interior vertices", on_arc.len());
        for v in &on_arc {
            let d = (v.location.y - c.center.n).hypot(v.location.x - c.center.e);
            assert!((d - c.radius).abs() < 1e-6, "{d}");
        }
        for w in pl.vertices.windows(2) {
            let chord = (w[1].location.x - w[0].location.x).hypot(w[1].location.y - w[0].location.y);
            assert!(chord <= 2.0 * (2.0 * 5000.0 * 0.001f64).sqrt() + 1e-6 || chord > 100.0, "{chord}");
        }
        // Coloured by element (the default red/green), the curve's own run
        // is stroked the same way.
        let coloured = alignment_plan(&a, &LabelSet::default());
        let runs = polylines(&coloured);
        assert_eq!(runs.len(), 3, "line, curve, line");
        assert!(runs[1].vertices.len() > 3 && runs[1].vertices.iter().all(|v| v.bulge == 0.0));
        // The polyline's own points stay inside the alignment's box.
        let (min, max) = super::plan_box(&a);
        for v in &pl.vertices {
            assert!(v.location.y >= min.n - 1e-6 && v.location.y <= max.n + 1e-6 && v.location.x >= min.e - 1e-6 && v.location.x <= max.e + 1e-6);
        }
    }

    /// A curb return (R = 15 m, 90°) and a crest-sized curve (R = 100 m on a
    /// 400 m alignment) keep their true bulge arcs: their circles stay
    /// within the alignment's box grown by half its diagonal.
    #[test]
    fn curves_of_a_normal_radius_keep_their_bulge() {
        for (pis, bulge) in [
            (vec![Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 100.0), Some(15.0)), Pi::new(Point::new(200.0, 0.0), None)], (std::f64::consts::FRAC_PI_2 / 4.0).tan()),
            (vec![Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(200.0, 40.0), Some(100.0)), Pi::new(Point::new(400.0, 0.0), None)], 0.0),
        ] {
            let a = alignment(&pis);
            let c = match &a.elements[1] {
                civil_engine::alignment::Element::Curve(c) => c.clone(),
                e => panic!("{}", e.type_name()),
            };
            assert!(!super::flat_curve(&c, super::plan_box(&a)), "R = {}", c.radius);
            let es = alignment_plan(&a, &LabelSet { line_color: 256, curve_color: 256, spiral_color: 256, ..LabelSet::default() });
            let pl = polylines(&es)[0];
            assert_eq!(pl.vertices.len(), 4, "line, curve, line, end");
            let b = pl.vertices[1].bulge.abs();
            if bulge > 0.0 {
                assert!((b - bulge).abs() < 1e-9, "{b}");
            } else {
                assert!(b > 0.0 && b < 1.0, "{b}");
            }
        }
    }

    /// The box: a straight alignment's ends; a curve's bulge counts too.
    #[test]
    fn plan_box_covers_the_elements() {
        let a = alignment(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(300.0, 400.0), None)]);
        assert_eq!(super::plan_box(&a), (Point::new(0.0, 0.0), Point::new(300.0, 400.0)));
        let a = alignment(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 100.0), Some(50.0)), Pi::new(Point::new(200.0, 0.0), None)]);
        let (min, max) = super::plan_box(&a);
        // The curve's outside reaches beyond the chord of its ends, not the PI.
        assert!(max.e > 50.0 && max.e < 100.0, "{max:?}");
        assert_eq!((min.n, min.e, max.n), (0.0, 0.0, 200.0));
    }

    /// The defaults: red tangents, green curves and spirals, no arrows, and
    /// stations as `0+000.00`. A set saved before the colours existed takes
    /// them too (every project draws in them unless it chose its own); one
    /// that saved `256` stays by layer, and by-layer everywhere is still the
    /// one polyline the alignment always was.
    #[test]
    fn default_styles_are_red_tangents_and_green_curves() {
        let a = alignment(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), None)]);
        let set = LabelSet::default();
        assert_eq!((set.line_color, set.curve_color, set.spiral_color, set.arrows), (1, 3, 3, false));
        assert_eq!(set.station_format, StationFormat::default());
        let es = alignment_plan(&a, &set);
        assert_eq!(es.len(), 1);
        assert_eq!(es[0].common().color, Color::from_index(1));
        let old: LabelSet = serde_json::from_str(r#"{"majorStation": 50.0}"#).unwrap();
        assert_eq!((old.line_color, old.curve_color, old.spiral_color, old.arrows), (1, 3, 3, false));
        assert_eq!(old.station_format.pattern(), "0+000.00");
        let kept: LabelSet = serde_json::from_str(r#"{"lineColor": 256, "curveColor": 256, "spiralColor": 256}"#).unwrap();
        assert_eq!((kept.line_color, kept.curve_color, kept.spiral_color), (COLOR_BYLAYER, COLOR_BYLAYER, COLOR_BYLAYER));
        let es = alignment_plan(&a, &kept);
        assert_eq!(es.len(), 1);
        assert_eq!(es[0], super::alignment_polyline(&a));
        // The station format round-trips as its pattern.
        let imperial = LabelSet { station_format: StationFormat::parse("00+00.00").unwrap(), ..LabelSet::default() };
        let text = serde_json::to_string(&imperial).unwrap();
        assert!(text.contains(r#""stationFormat":"00+00.00""#), "{text}");
        assert_eq!(serde_json::from_str::<LabelSet>(&text).unwrap().station(1234.5), "12+34.50");
        assert_eq!(imperial.station_whole(100.0), "1+00");
    }

    /// Colour names and numbers, both ways.
    #[test]
    fn colour_names_and_numbers() {
        use super::{color_text, parse_color};
        assert_eq!(parse_color("red"), Some(1));
        assert_eq!(parse_color("GREEN"), Some(3));
        assert_eq!(parse_color(" Magenta "), Some(6));
        assert_eq!(parse_color("bylayer"), Some(COLOR_BYLAYER));
        assert_eq!(parse_color("By layer"), Some(COLOR_BYLAYER));
        assert_eq!(parse_color("BY_LAYER"), Some(COLOR_BYLAYER));
        assert_eq!(parse_color("256"), Some(COLOR_BYLAYER));
        assert_eq!(parse_color("12"), Some(12));
        for bad in ["0", "257", "2.5", "x", "", "pink"] {
            assert_eq!(parse_color(bad), None, "{bad}");
        }
        assert_eq!(color_text(1), "red");
        assert_eq!(color_text(COLOR_BYLAYER), "bylayer");
        assert_eq!(color_text(12), "12");
    }

    /// Line, spiral, curve, spiral, line: five runs, each in its type's
    /// colour; two types sharing a colour merge only when consecutive.
    #[test]
    fn element_colors_split_the_polyline_by_type() {
        let mut mid = Pi::new(Point::new(500.0, 0.0), Some(100.0));
        mid.spiral_in = 50.0;
        mid.spiral_out = 50.0;
        let a = alignment(&[Pi::new(Point::new(0.0, 0.0), None), mid, Pi::new(Point::new(500.0, 500.0), None)]);
        let kinds: Vec<&str> = a.elements.iter().map(|e| e.type_name()).collect();
        assert_eq!(kinds, ["Line", "Spiral", "Curve", "Spiral", "Line"]);
        let set = LabelSet { line_color: 3, curve_color: 1, spiral_color: 5, ..LabelSet::default() };
        let es = alignment_plan(&a, &set);
        let pls = polylines(&es);
        let colors: Vec<Color> = pls.iter().map(|p| p.common.color).collect();
        let c = Color::from_index;
        assert_eq!(colors, [c(3), c(5), c(1), c(5), c(3)]);
        assert!(pls.iter().all(|p| p.common.layer == LAYER_ALIGN));
        // The runs join end to end: each starts where the last ended.
        for w in pls.windows(2) {
            let (end, start) = (w[0].vertices.last().unwrap().location, w[1].vertices[0].location);
            assert!((end.x - start.x).abs() < 1e-9 && (end.y - start.y).abs() < 1e-9);
        }
        // Spirals and lines the same colour, curve by layer: three runs.
        let set = LabelSet { line_color: 2, curve_color: COLOR_BYLAYER, spiral_color: 2, ..LabelSet::default() };
        let es = alignment_plan(&a, &set);
        let colors: Vec<Color> = polylines(&es).iter().map(|p| p.common.color).collect();
        assert_eq!(colors, [c(2), Color::ByLayer, c(2)]);
    }

    /// A 2000 m line, 100 m intervals: 20 arrows, the first centred 50 m
    /// from the start, pointing along it; a partial last interval gets one.
    #[test]
    fn arrows_sit_mid_interval_and_point_along() {
        let a = alignment(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(2000.0, 0.0), None)]);
        let set = LabelSet { arrows: true, text_height: 2.0, ..LabelSet::default() };
        let es = alignment_arrows(&a, &set);
        assert_eq!(es.len(), 20);
        let first = polylines(&es)[0];
        assert!(first.is_closed && first.common.layer == LAYER_ALIGN_LBL);
        let v: Vec<(f64, f64)> = first.vertices.iter().map(|v| (v.location.x, v.location.y)).collect();
        let start = a.elements[0].start();
        let dist = |q: (f64, f64)| ((q.0 - start.e).powi(2) + (q.1 - start.n).powi(2)).sqrt();
        // Length 3 (1.5 x text height): tip 1.5 ahead of the 50 m mark.
        assert!((dist(v[0]) - 51.5).abs() < 1e-6, "{v:?}");
        let base = (48.5f64.powi(2) + 0.75f64.powi(2)).sqrt();
        assert!((dist(v[1]) - base).abs() < 1e-6 && (dist(v[2]) - base).abs() < 1e-6, "{v:?}");
        // 250 m: arrows at 50, 150 and 225 m.
        let short = alignment(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(250.0, 0.0), None)]);
        assert_eq!(alignment_arrows(&short, &set).len(), 3);
        let last = polylines(&alignment_arrows(&short, &set))[2].vertices[0];
        let s = short.elements[0].start();
        assert!((((last.location.x - s.e).powi(2) + (last.location.y - s.n).powi(2)).sqrt() - 226.5).abs() < 1e-6);
        // Off: none; on, they come after the polyline in the plan.
        assert_eq!(alignment_plan(&a, &LabelSet::default()).len(), 1);
        assert_eq!(alignment_plan(&a, &set).len(), 21);
    }

    #[test]
    fn style_overrides_follow_the_project_set() {
        let base = LabelSet { line_color: 3, spiral_color: COLOR_BYLAYER, ..LabelSet::default() };
        let own = LabelOverrides { curve_color: Some(1), arrows: Some(true), ..Default::default() };
        let set = own.apply(&base);
        assert_eq!((set.line_color, set.curve_color, set.spiral_color, set.arrows), (3, 1, COLOR_BYLAYER, true));
        assert_eq!(own.count(), 2);
        // The station format follows the project set unless the alignment sets its own.
        assert_eq!(set.station_format, base.station_format);
        let imperial = StationFormat::parse("00+00.00").unwrap();
        let own = LabelOverrides { station_format: Some(imperial), ..own };
        assert_eq!(own.apply(&base).station_format, imperial);
        assert_eq!(own.count(), 3);
        let text = serde_json::to_string(&own).unwrap();
        assert!(text.contains(r#""stationFormat":"00+00.00""#), "{text}");
        assert_eq!(serde_json::from_str::<LabelOverrides>(&text).unwrap(), own);
    }

    #[test]
    fn missing_fields_take_the_defaults() {
        let set: LabelSet = serde_json::from_str(r#"{"majorStation": 50.0, "piLines": false}"#).unwrap();
        // A saved set from before segment labels has them off. One saved
        // before textHeightSet existed counts its height as explicit, so the
        // project's text scale never moves an old project's text.
        assert_eq!(set, LabelSet { major_station: 50.0, pi_lines: false, segments: false, superelevation: false, pi_labels: false, text_height_set: true, ..LabelSet::default() });
        assert!(LabelSet::default().superelevation);
        assert!(LabelSet::default().segments);
        let back: LabelSet = serde_json::from_str(&serde_json::to_string(&LabelSet::default()).unwrap()).unwrap();
        assert!(back.segments);
        assert!(!back.text_height_set, "a new set follows the project's text scale");
        // The old fixed layout: label 3 m out (2 m half tick + half the text).
        assert_eq!(LabelSet::default().gap(), 3.0);
    }

    /// Only the options set are the alignment's; the rest follow the
    /// project set, including later changes to it. A file written before an
    /// option existed leaves it unset.
    #[test]
    fn overrides_apply_on_top_of_the_project_set() {
        let base = LabelSet { major_station: 50.0, text_height: 3.0, ..LabelSet::default() };
        let own: LabelOverrides = serde_json::from_str(r#"{"majorStation": 25.0, "stations": false}"#).unwrap();
        let set = own.apply(&base);
        assert_eq!((set.major_station, set.minor_station, set.text_height, set.stations), (25.0, 10.0, 3.0, false));
        // An unset option follows the project set as it changes later.
        let moved = LabelSet { major_station: 50.0, text_height: 4.5, ..base.clone() };
        assert_eq!(own.apply(&moved).text_height, 4.5);
        assert_eq!(own.count(), 2);
        assert!(!own.is_empty());
        assert!(LabelOverrides::default().is_empty());
        assert_eq!(LabelOverrides::default().apply(&base), base);
        // A round trip keeps only what was set.
        let text = serde_json::to_string(&own).unwrap();
        assert!(!text.contains("textHeight"), "{text}");
        assert_eq!(serde_json::from_str::<LabelOverrides>(&text).unwrap(), own);
    }
}

/// A grading's lines: the footprint (closed 3D polyline) on `C-GRAD-FEAT`,
/// the daylight line on `C-GRAD-DAYL`, each projection as a 3D line on
/// `C-GRAD-PROJ`, and for each projection that didn't reach the ground a
/// circle and a note on `C-GRAD-WARN`.
pub fn grading_entities(footprint: &[[f64; 3]], g: &civil_engine::grading::Grading, text_height: f64) -> Vec<EntityType> {
    use ocs_plugin_api::host::codec::entities::Polyline3D;
    let v = |p: [f64; 3]| Vector3::new(p[1], p[0], p[2]);
    let poly = |pts: &[[f64; 3]], layer: &str| {
        let mut pl = Polyline3D::new();
        for &p in pts {
            pl.add_vertex(v(p));
        }
        pl.flags.closed = true;
        pl.common.layer = layer.into();
        EntityType::Polyline3D(pl)
    };
    let mut out = vec![poly(footprint, LAYER_GRAD_FEAT), poly(&g.daylight, LAYER_GRAD_DAYL)];
    for p in g.projections.iter().filter(|p| p.length > 0.0) {
        let mut l = Line::from_points(v(p.ray.start), v(p.end));
        l.common.layer = LAYER_GRAD_PROJ.into();
        out.push(EntityType::Line(l));
    }
    for w in &g.warnings {
        let mut c = Circle::from_center_radius(v(w.at), text_height);
        c.common.layer = LAYER_GRAD_WARN.into();
        out.push(EntityType::Circle(c));
        let at = Vector3::new(w.at[1] + text_height * 1.5, w.at[0], w.at[2]);
        let mut t = Text::with_value(w.text.clone(), at).with_height(text_height * 0.6);
        t.common.layer = LAYER_GRAD_WARN.into();
        out.push(EntityType::Text(t));
    }
    out
}

/// A feature line as one 3D polyline through its PIs and elevation points
/// (arcs in chords within 1 cm) on its layer ([`LAYER_FEAT`] unless it
/// names one); a closed line is a closed polyline.
pub fn feature_line_entity(fl: &civil_engine::featureline::FeatureLine) -> EntityType {
    use ocs_plugin_api::host::codec::entities::Polyline3D;
    let mut pts = fl.points3d(0.01);
    if fl.closed && pts.len() > 1 {
        pts.pop();
    }
    let mut pl = Polyline3D::new();
    for p in pts {
        pl.add_vertex(Vector3::new(p[1], p[0], p[2]));
    }
    pl.flags.closed = fl.closed;
    pl.common.layer = fl.layer_name().into();
    EntityType::Polyline3D(pl)
}

/// A feature-line grading's drawing: the graded area as a solid fill on
/// `C-GRAD`, the daylight line on `C-GRAD-DAYL`, each projection as a 3D
/// line on `C-GRAD-PROJ`, and a circle and note on `C-GRAD-WARN` for each
/// projection that didn't reach its target.
pub fn feat_grading_entities(g: &civil_engine::featgrade::Graded, text_height: f64) -> Vec<EntityType> {
    use ocs_plugin_api::host::codec::entities::{BoundaryEdge, BoundaryPath, Hatch, Polyline3D, PolylineEdge};
    let v = |p: [f64; 3]| Vector3::new(p[1], p[0], p[2]);
    let mut out = Vec::new();
    if g.outline.len() >= 3 {
        let pts: Vec<Vector2> = g.outline.iter().map(|p| Vector2::new(p[1], p[0])).collect();
        let mut hatch = Hatch::solid();
        let mut path = BoundaryPath::external();
        path.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(pts, true)));
        hatch.add_path(path);
        hatch.common.layer = LAYER_GRAD.into();
        out.push(EntityType::Hatch(Box::new(hatch)));
    }
    let mut day = Polyline3D::new();
    for &p in &g.daylight {
        day.add_vertex(v(p));
    }
    day.flags.closed = g.closed;
    day.common.layer = LAYER_GRAD_DAYL.into();
    out.push(EntityType::Polyline3D(day));
    for p in g.projections.iter().filter(|p| p.length > 0.0) {
        let mut l = Line::from_points(v(p.ray.start), v(p.end));
        l.common.layer = LAYER_GRAD_PROJ.into();
        out.push(EntityType::Line(l));
    }
    for w in &g.warnings {
        let mut c = Circle::from_center_radius(v(w.at), text_height);
        c.common.layer = LAYER_GRAD_WARN.into();
        out.push(EntityType::Circle(c));
        let at = Vector3::new(w.at[1] + text_height * 1.5, w.at[0], w.at[2]);
        let mut t = Text::with_value(w.text.clone(), at).with_height(text_height * 0.6);
        t.common.layer = LAYER_GRAD_WARN.into();
        out.push(EntityType::Text(t));
    }
    out
}

/// Degrees as `D°MM'SS"`, to the whole second.
pub fn dms_whole(deg: f64) -> String {
    let secs = (deg.abs() * 3600.0).round() as u64;
    format!("{}{}°{:02}'{:02}\"", if deg < 0.0 { "-" } else { "" }, secs / 3600, secs / 60 % 60, secs % 60)
}

/// One PI label: where it goes (drawing x, y: the centre of its middle
/// line), the unit direction away from the PI (the outside bisector), and
/// its three lines.
#[derive(Debug, Clone, PartialEq)]
pub struct PiLabel {
    pub at: (f64, f64),
    /// Unit direction from the PI to the block, along which a shift stands
    /// the block clear of ticks and tangent lines.
    pub out: (f64, f64),
    pub lines: [String; 3],
}

/// Labels for the interior PIs (Civil 3D's tangent intersection labels):
/// "PI n" (numbered from 1 as in the PI table), its station (the PC/TS
/// station plus the tangent length, as Civil 3D shows it) and the
/// deflection Δ with R or L. Centred beyond the PI on the outside of the
/// turn, away from the curve. Alignments that have no PI form get none.
pub fn pi_labels(a: &Alignment, fmt: StationFormat, h: f64, gap: f64) -> Vec<PiLabel> {
    let Ok(pis) = civil_engine::alignment::build::to_pis_with_stations(a) else { return Vec::new() };
    let mut out = Vec::new();
    for k in 1..pis.len().saturating_sub(1) {
        let (prev, (pi, sta), next) = (pis[k - 1].0.point, &pis[k], pis[k + 1].0.point);
        let p = pi.point;
        let unit = |a: Point, b: Point| {
            let (dn, de) = (b.n - a.n, b.e - a.e);
            let l = dn.hypot(de);
            (dn / l, de / l)
        };
        let (ui, uo) = (unit(prev, p), unit(p, next));
        // Azimuths clockwise from north; a positive change turns right.
        let delta = (uo.1.atan2(uo.0) - ui.1.atan2(ui.0) + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
        let (on, oe) = (ui.0 - uo.0, ui.1 - uo.1);
        let ol = on.hypot(oe);
        if delta.abs() < 1e-9 || ol < 1e-12 {
            continue;
        }
        // The three centred lines, upright. "STA" is usually the widest.
        let lines = [
            format!("PI {}", k + 1),
            format!("STA {}", fmt.format(*sta)),
            format!("\u{394} {} {}", dms_whole(delta.to_degrees().abs()), if delta > 0.0 { "R" } else { "L" }),
        ];
        // Beyond the PI on the outside of the turn, far enough that the
        // block's near edge stands `gap` from the PI. The block is upright,
        // so along a bisector running mostly east-west its widest line
        // bounds it, and along one running mostly north-south its height
        // does; take whichever gives the smaller centre distance, so one
        // face stands exactly `gap` from the PI and the block cannot reach
        // it.
        let half_w = lines.iter().map(|s| crate::plabel::width(s, h)).fold(0.0, f64::max) / 2.0;
        // Three rows 1.5 heights apart, each box one height tall.
        let half_h = 2.0 * h;
        let (ux, uy) = (oe / ol, on / ol);
        let reach = |half: f64, u: f64| if u.abs() > 1e-12 { (gap + half) / u.abs() } else { f64::INFINITY };
        let d = reach(half_w, ux).min(reach(half_h, uy));
        out.push(PiLabel { at: (p.e + ux * d, p.n + uy * d), out: (ux, uy), lines });
    }
    out
}

/// PI labels on `C-ALIGN-LBL`: three centred lines, 1.5 text heights apart,
/// always upright. A block that would overlap a label already kept is
/// thinned out as a whole, so a PI never shows half a label. Where it can,
/// the block is shifted further out along the outside bisector to stand
/// clear of ticks and PI tangent lines.
pub fn alignment_pi_labels(a: &Alignment, set: &LabelSet, labels: &mut LabelSpace) -> Vec<EntityType> {
    let mut out = Vec::new();
    if !set.pi_labels {
        return out;
    }
    let h = set.text_height;
    let block = |l: &PiLabel, extra: f64| -> Vec<Text> {
        let (ox, oy) = l.out;
        l.lines
            .iter()
            .enumerate()
            .map(|(row, text)| {
                let at = (l.at.0 + ox * extra, l.at.1 + oy * extra + (1.0 - row as f64) * 1.5 * h);
                let p = Vector3::new(at.0, at.1, 0.0);
                let mut t = Text::with_value(text.clone(), p).with_height(h);
                t.horizontal_alignment = TextHorizontalAlignment::Center;
                t.vertical_alignment = TextVerticalAlignment::Middle;
                t.alignment_point = Some(p);
                t.common.layer = LAYER_ALIGN_LBL.into();
                t
            })
            .collect()
    };
    for l in pi_labels(a, set.station_format, h, set.gap()) {
        let candidates = (0..=LABEL_SHIFT_STEPS).map(|k| block(&l, k as f64 * h / 2.0)).collect();
        if let Some(block) = labels.keep_best(candidates) {
            out.extend(block.into_iter().map(EntityType::Text));
        }
    }
    out
}
