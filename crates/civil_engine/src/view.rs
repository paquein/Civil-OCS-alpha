// SPDX-License-Identifier: LGPL-2.1-or-later
//! The editor windows' view models, built once when a window opens. For the
//! alignment window ([`AlignmentView`]): the plan layers it draws, the
//! element table linked to them, and whether the PI tools can edit the
//! alignment. For the profile window ([`ProfileView`]): the design profile
//! and the existing ground, the PVI table and the tangent/curve element
//! table, linked to each other by index, and whether the profile tools can
//! edit it. They depend on no GUI toolkit; the window renders these
//! structures with whatever it uses.
//!
//! Plan geometry is in world coordinates: northing first, easting second
//! ([`crate::Point`]), in metres. Layers are listed bottom to top. Profile
//! geometry and table stations are displayed stations (station equations
//! applied), metres, as the tables show them.
//!
//! The drawing's plain lines come from a read-only JSON file the caller
//! passes when the window opens:
//!
//! ```json
//! {
//!   "lines": [
//!     {"points": [[northing, easting], [northing, easting]], "closed": false, "layer": "PROP"}
//!   ]
//! }
//! ```
//!
//! `closed` and `layer` may be left out. A closed line need not repeat its
//! first point.

use std::path::{Path, PathBuf};

use crate::alignment::{build, Alignment, Element, Rotation, Side};
use crate::format::{format_bearing, format_dms, format_station};
use crate::points::CogoPoint;
use crate::profile::{CurveRow, Element as ProfileElement, Profile, ProfileData, PviRow, Source};
use crate::project::Project;
use crate::surface::{contour_levels, SurfaceData};
use crate::Point;

/// Largest gap between a stroked curve or spiral and its chords, metres.
pub const STROKE_SAGITTA: f64 = 0.001;

/// A polyline in the plan, and one line of the drawing-lines file.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PlanLine {
    /// Northing, easting pairs. A closed line doesn't repeat its first point.
    pub points: Vec<Point>,
    #[serde(default)]
    pub closed: bool,
    /// The drawing layer it came from, when the file says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
}

/// An aerial picture placed in the plan (see [`crate::plan_images`]): the
/// image file and the map rectangle its outer pixel edges cover. The window
/// decodes the file itself, and places it from the upper-left corner
/// (`upper_right.n`, `lower_left.e`) and the pixel size, so a file whose
/// size differs from its record still lands where its world file says.
#[derive(Debug, Clone, PartialEq)]
pub struct ImagePlacement {
    /// The picture's name, as `RD_IMAGERY` stored it.
    pub name: String,
    pub path: PathBuf,
    pub lower_left: Point,
    pub upper_right: Point,
    /// Metres per pixel, east and north; both positive.
    pub pixel_e: f64,
    pub pixel_n: f64,
    /// The turn about the upper-left corner, radians counter-clockwise: a
    /// picture whose position was corrected (`RD_IMAGERYADJUST`). The two
    /// corners above are those of the picture before the turn.
    pub turn: f64,
    /// Why the picture cannot be shown (a skewed world file, a missing
    /// file); the placement's numbers mean nothing then.
    pub problem: Option<String>,
}

/// One of the edited alignment's elements, as a plan polyline.
#[derive(Debug, Clone, PartialEq)]
pub struct ElementStroke {
    /// Index of the element in the alignment, and of its row in
    /// [`AlignmentView::elements`].
    pub element: usize,
    pub points: Vec<Point>,
}

/// What an element-table row is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementKind {
    Line,
    Curve,
    Spiral,
}

impl ElementKind {
    /// Road's element class name, as the tables show it.
    pub fn type_name(self) -> &'static str {
        match self {
            Self::Line => "Line",
            Self::Curve => "Curve",
            Self::Spiral => "Spiral",
        }
    }
}

/// One row of the element table. The same index selects the element's
/// stroke in [`Layer::EditedAlignment`].
#[derive(Debug, Clone, PartialEq)]
pub struct ElementRow {
    pub index: usize,
    pub kind: ElementKind,
    /// Displayed stations (station equations applied), metres.
    pub sta_start: f64,
    pub sta_end: f64,
    /// Length along the element, metres.
    pub length: f64,
    /// Radius at the sharp end for a curve or spiral, metres.
    pub radius: Option<f64>,
    /// Spiral constant A, for a spiral.
    pub spiral_a: Option<f64>,
    /// A curve's central angle or a spiral's turning angle, radians,
    /// positive.
    pub delta: Option<f64>,
}

/// One row per element of `a`, in alignment order, for the element table.
pub fn element_rows(a: &Alignment) -> Vec<ElementRow> {
    a.elements.iter().enumerate().map(|(index, e)| ElementRow::new(index, a, e)).collect()
}

/// One stroke per element of `a`, in alignment order. `element` is the
/// element's index, linking the stroke to its table row.
pub fn element_strokes(a: &Alignment) -> Vec<ElementStroke> {
    a.elements
        .iter()
        .enumerate()
        .map(|(index, e)| ElementStroke { element: index, points: e.stroke(STROKE_SAGITTA) })
        .collect()
}

impl ElementRow {
    fn new(index: usize, a: &Alignment, e: &Element) -> Self {
        let sta = |d: f64| a.internal_to_station(a.station_to_internal(e.sta_start()) + d);
        let (kind, radius, spiral_a, delta) = match e {
            Element::Line(_) => (ElementKind::Line, None, None, None),
            Element::Curve(c) => (ElementKind::Curve, Some(c.radius), None, Some(c.delta)),
            Element::Spiral(s) => {
                let sharp = if s.radius_end.is_finite() { s.radius_end } else { s.radius_start };
                (ElementKind::Spiral, Some(sharp), Some(s.constant), Some(s.theta))
            }
        };
        Self { index, kind, sta_start: sta(0.0), sta_end: sta(e.length()), length: e.length(), radius, spiral_a, delta }
    }
}

/// What a plan label marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanLabelKind {
    /// An interior PI, numbered as the PI table numbers it (1-based, the
    /// alignment's two ends included in the count).
    Pi { number: usize },
    /// An element, by its index (0-based; the element table shows it + 1).
    Element { index: usize },
}

/// A label on the plan: its text, the world point it marks, and the side it
/// sits on. The window draws it at a fixed screen size and leaves out those
/// that would touch, as the profile's grade labels are left out at a fit.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanLabel {
    pub kind: PlanLabelKind,
    /// The world point it marks: a PI's point or an element's midpoint.
    pub at: Point,
    /// The unit world direction the text block sits away from `at`: outside
    /// the turn for a PI, the outside normal for a curve or spiral, and the
    /// left normal for a line.
    pub away: Point,
    /// Its text, top to bottom.
    pub lines: Vec<String>,
}

/// The plan's labels for `a`: an interior PI's block (PI number, station,
/// deflection with its side), then each element's at its midpoint (a line's
/// bearing and length, a curve's radius, length, deflection and tangent, a
/// spiral's length and A). PI labels come first, so the window keeps them
/// when it drops the crowded ones.
pub fn plan_labels(a: &Alignment) -> Vec<PlanLabel> {
    let mut labels = Vec::new();
    if let (Ok(pis), Ok(spans)) = (build::to_pis_with_stations(a), build::pi_spans(a)) {
        for (i, ((pi, station), span)) in pis.iter().zip(&spans).enumerate() {
            if i == 0 || i + 1 >= pis.len() {
                continue;
            }
            let Some((first, last)) = span else { continue };
            let (Some(entry), Some(exit)) = (a.elements.get(*first), a.elements.get(*last)) else { continue };
            let (d_in, d_out) = (build::direction(entry, 0.0), build::direction(exit, exit.length()));
            let turn = build::wrap(d_out - d_in);
            // A right turn (positive here: azimuths grow clockwise) puts the
            // outside of the curve on the left of the heading.
            let (side, away) = if turn > 1e-9 {
                (" R", outside_normal(d_in, Side::Left))
            } else if turn < -1e-9 {
                (" L", outside_normal(d_in, Side::Right))
            } else {
                ("", outside_normal(d_in, Side::Left))
            };
            labels.push(PlanLabel {
                kind: PlanLabelKind::Pi { number: i + 1 },
                at: pi.point,
                away,
                lines: vec![
                    format!("PI {}", i + 1),
                    format!("STA {}", format_station(*station, 2)),
                    format!("Δ {}{side}", format_dms(turn.abs().to_degrees())),
                ],
            });
        }
    }
    for (index, e) in a.elements.iter().enumerate() {
        let mid = e.length() / 2.0;
        let Ok(at) = e.point_at(mid) else { continue };
        let (lines, side) = match e {
            Element::Line(l) => (vec![format!("{}  L {:.2}", format_bearing(l.direction), l.length)], Side::Left),
            Element::Curve(c) => (
                vec![format!(
                    "R {:.2}  L {:.2}  Δ {}  T {:.2}",
                    c.radius,
                    c.length,
                    format_dms(c.delta.to_degrees()),
                    c.tangent
                )],
                outside_side(c.rotation),
            ),
            Element::Spiral(s) => (vec![format!("Ls {:.2}  A {:.2}", s.length, s.constant)], outside_side(s.rotation)),
        };
        let away = e.orthogonal(mid, side).map_or(Point::new(1.0, 0.0), |(_, normal)| normal);
        labels.push(PlanLabel { kind: PlanLabelKind::Element { index }, at, away, lines });
    }
    labels
}

/// The unit normal on `side` of the heading `heading` (radians, azimuth).
fn outside_normal(heading: f64, side: Side) -> Point {
    let angle = match side {
        Side::Left => heading - std::f64::consts::FRAC_PI_2,
        Side::Right => heading + std::f64::consts::FRAC_PI_2,
    };
    Point::new(0.0, 0.0).polar(angle, 1.0)
}

/// The outside of a curve turning `rotation`.
fn outside_side(rotation: Rotation) -> Side {
    if rotation == Rotation::Cw {
        Side::Left
    } else {
        Side::Right
    }
}

/// A project point as the plan draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewPoint {
    pub at: Point,
    pub number: u32,
    pub name: Option<String>,
    pub elevation: Option<f64>,
    pub desc: String,
    /// The layer it was imported on, when it was given.
    pub layer: Option<String>,
}

impl From<&CogoPoint> for ViewPoint {
    fn from(p: &CogoPoint) -> Self {
        Self { at: p.point(), number: p.number, name: p.name.clone(), elevation: p.elevation, desc: p.desc.clone(), layer: p.layer.clone() }
    }
}

/// One contour polyline of a surface.
#[derive(Debug, Clone, PartialEq)]
pub struct ContourLine {
    pub elevation: f64,
    /// A major (index) contour, or a user contour.
    pub major: bool,
    pub line: PlanLine,
}

/// One layer of the plan, in world coordinates. The window draws them in
/// the order [`AlignmentView::layers`] lists them, bottom to top.
#[derive(Debug, Clone, PartialEq)]
pub enum Layer {
    /// The project's aerial pictures, below everything. The window draws
    /// one of them, and only when asked.
    Images { images: Vec<ImagePlacement> },
    /// Plain lines from the drawing, as passed to [`AlignmentView::build`].
    DrawingLines { lines: Vec<PlanLine> },
    /// The contours of one surface.
    Contours { surface: String, lines: Vec<ContourLine> },
    /// The project's COGO points.
    Points { points: Vec<ViewPoint> },
    /// Another alignment, as one polyline.
    OtherAlignment { name: String, line: PlanLine },
    /// The alignment being edited, one stroke per element, on top.
    EditedAlignment { elements: Vec<ElementStroke> },
}

/// What the alignment window shows when it opens.
#[derive(Debug, Clone, PartialEq)]
pub struct AlignmentView {
    /// The alignment's name as it is stored.
    pub name: String,
    /// What to draw, bottom to top.
    pub layers: Vec<Layer>,
    /// One row per element, in alignment order.
    pub elements: Vec<ElementRow>,
    /// The plan's labels, PI blocks first (see [`plan_labels`]).
    pub labels: Vec<PlanLabel>,
    /// Whether the editing tools can change it (it has a PI form).
    pub can_edit: bool,
    /// Why it opens view-only; `Some` exactly when `can_edit` is false.
    pub message: Option<String>,
    /// Background data the plan could not read and drew none of (the
    /// project's points, a damaged file): the window says so, but the
    /// alignment still opens and edits.
    pub warnings: Vec<String>,
}

impl AlignmentView {
    /// Build the window's content from a project folder. `drawing_lines`
    /// is the read-only lines file the caller got when the window opened
    /// (see the module docs for its format); `None` draws none.
    pub fn build(project: &Project, name: &str, drawing_lines: Option<&Path>) -> Result<Self, String> {
        let data = project.alignment(name)?;
        let a = Alignment::new(&data).map_err(|e| format!("'{name}' doesn't build: {e}"))?;
        let stored = data.name.clone().unwrap_or_else(|| name.to_owned());

        let mut layers = vec![Layer::Images { images: crate::plan_images::list(&project.dir) }];
        let lines = match drawing_lines {
            Some(path) => read_drawing_lines(path)?,
            None => Vec::new(),
        };
        layers.push(Layer::DrawingLines { lines });
        for s in project.surfaces() {
            layers.push(contour_layer(&s));
        }
        // The points are a background layer: a damaged store is reported
        // and left out, never a reason the alignment cannot be opened.
        let mut warnings = Vec::new();
        let points = match project.points() {
            Ok(store) => store.points.iter().map(ViewPoint::from).collect(),
            Err(message) => {
                warnings.push(format!("The project's points are not drawn: {message}"));
                Vec::new()
            }
        };
        layers.push(Layer::Points { points });
        for other in project.alignments() {
            let Some(n) = other.name.as_deref() else { continue };
            if n.eq_ignore_ascii_case(&stored) {
                continue;
            }
            if let Ok(al) = Alignment::new(&other) {
                layers.push(Layer::OtherAlignment { name: n.to_owned(), line: alignment_line(&al) });
            }
        }

        layers.push(Layer::EditedAlignment { elements: element_strokes(&a) });
        let rows = element_rows(&a);
        let labels = plan_labels(&a);

        let (can_edit, message) = match build::to_pis(&a) {
            Ok(_) => (true, None),
            Err(e) => (false, Some(format!("'{stored}' has no PI form, so it opens view-only: {e}"))),
        };
        Ok(Self { name: stored, layers, elements: rows, labels, can_edit, message, warnings })
    }

    /// Replace the edited alignment's strokes, table rows and labels with a
    /// session's current geometry, leaving the background layers alone.
    pub fn set_edited(&mut self, strokes: Vec<ElementStroke>, rows: Vec<ElementRow>, labels: Vec<PlanLabel>) {
        if let Some(elements) = self.layers.iter_mut().find_map(|layer| match layer {
            Layer::EditedAlignment { elements } => Some(elements),
            _ => None,
        }) {
            *elements = strokes;
        }
        self.elements = rows;
        self.labels = labels;
    }
}

/// Station increment of a vertical curve's stroke in the profile window,
/// metres.
pub const PROFILE_STROKE_STEP: f64 = 1.0;

/// A profile as the profile window draws it: the name it is stored under
/// and polylines of (displayed station, elevation), metres, one per run
/// between gaps.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileLine {
    pub name: String,
    pub runs: Vec<Vec<(f64, f64)>>,
}

/// What a profile element-table row is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileElementKind {
    Tangent,
    Curve,
}

/// One row of the profile's element table: a tangent or a vertical curve.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileElementRow {
    /// Index of the element in the profile, and of its stroke in
    /// [`ProfileView::strokes`].
    pub index: usize,
    pub kind: ProfileElementKind,
    /// Displayed stations (station equations applied), metres.
    pub sta_start: f64,
    pub sta_end: f64,
    /// Length along the profile, metres.
    pub length: f64,
    /// The PVI whose curve this row is (index into [`ProfileView::pvis`]);
    /// `None` for a tangent.
    pub pvi: Option<usize>,
}

/// One element's geometry, as a polyline of (displayed station,
/// elevation), metres.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileElementStroke {
    /// Index of the element, and of its row in [`ProfileView::elements`].
    pub element: usize,
    pub points: Vec<(f64, f64)>,
}

/// One row of the profile's PVI table, linked to its curve's element row.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfilePviRow {
    /// Index of the PVI in the profile, and of its row.
    pub index: usize,
    /// The PVI with its vertical curve figures, stations displayed.
    pub pvi: PviRow,
    /// The curve element row (index into [`ProfileView::elements`]) its
    /// vertical curve makes; `None` when it has none.
    pub element: Option<usize>,
}

/// What the profile window shows when it opens.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileView {
    /// The profile's name as it is stored.
    pub name: String,
    /// The alignment's name as it is stored.
    pub alignment: String,
    /// The profile being edited, as polylines.
    pub design: ProfileLine,
    /// The alignment's existing ground: its first surface profile, unless
    /// that is the profile shown. `None` when it has none.
    pub existing_ground: Option<ProfileLine>,
    /// One row per PVI, in station order.
    pub pvis: Vec<ProfilePviRow>,
    /// One row per tangent or vertical curve, in station order.
    pub elements: Vec<ProfileElementRow>,
    /// One stroke per element, linked to the rows by index.
    pub strokes: Vec<ProfileElementStroke>,
    /// Whether the editing tools can change it (it is a design profile).
    pub can_edit: bool,
    /// Why it opens view-only; `Some` exactly when `can_edit` is false.
    pub message: Option<String>,
}

impl ProfileView {
    /// Build the window's content from a project folder: the profile `name`
    /// on `alignment`, and the alignment's first surface profile as the
    /// existing ground.
    pub fn build(project: &Project, alignment: &str, name: &str) -> Result<Self, String> {
        let data = project.alignment(alignment)?;
        let stored_alignment = data.name.clone().unwrap_or_else(|| alignment.to_owned());
        let a = Alignment::new(&data).map_err(|e| format!("'{stored_alignment}' doesn't build: {e}"))?;

        let profiles = project.profiles(&stored_alignment);
        let names: Vec<&str> = profiles.iter().map(|q| q.name.as_str()).collect();
        let i = crate::names::find_stored(&names, name)
            .ok_or_else(|| format!("'{stored_alignment}' has no profile '{name}'"))?;
        let pr = &profiles[i];
        let existing_ground = first_ground(&profiles, &a, Some(&pr.name));
        Self::from_data(pr, &stored_alignment, &a, existing_ground)
    }

    /// Build the window's content from profile data as the profile pane
    /// edits it: its PVIs are the ones the window draws, rather than the
    /// file's. `alignment` is the alignment's stored name, `a` its geometry
    /// and `existing_ground` the ground line drawn under the design.
    pub fn from_data(
        data: &ProfileData,
        alignment: &str,
        a: &Alignment,
        existing_ground: Option<ProfileLine>,
    ) -> Result<Self, String> {
        let stored = data.name.clone();
        let prof = data.profile().map_err(|e| format!("'{stored}' doesn't build: {e}"))?;
        let design = profile_line(&stored, &prof, a);

        let rows = crate::profile::pvi_report(&data.pvis).map_err(|e| e.to_string())?;
        let mut pvis: Vec<ProfilePviRow> =
            rows.iter().enumerate().map(|(index, row)| ProfilePviRow { index, pvi: displayed_row(row, a), element: None }).collect();

        let mut elements = Vec::with_capacity(prof.elements.len());
        let mut strokes = Vec::with_capacity(prof.elements.len());
        for (index, e) in prof.elements.iter().enumerate() {
            let (s0, s1) = e.range();
            let (kind, pvi) = match e {
                ProfileElement::Tangent { .. } => (ProfileElementKind::Tangent, None),
                ProfileElement::Parabola { pvi: (s, _), .. } => {
                    (ProfileElementKind::Curve, data.pvis.iter().position(|p| (p.station - s).abs() < 1e-9))
                }
            };
            if let Some(i) = pvi {
                if let Some(row) = pvis.get_mut(i) {
                    row.element = Some(index);
                }
            }
            elements.push(ProfileElementRow {
                index,
                kind,
                sta_start: a.internal_to_station(s0),
                sta_end: a.internal_to_station(s1),
                length: s1 - s0,
                pvi,
            });
            let points = element_points(e).into_iter().map(|(s, z)| (a.internal_to_station(s), z)).collect();
            strokes.push(ProfileElementStroke { element: index, points });
        }

        let (can_edit, message) = match &data.source {
            Source::Layout => (true, None),
            Source::Surface { surface, .. } => (
                false,
                Some(format!(
                    "'{stored}' is a surface profile (sampled from '{surface}'), so it opens view-only: the profile window edits design profiles"
                )),
            ),
        };

        Ok(Self { name: stored, alignment: alignment.to_owned(), design, existing_ground, pvis, elements, strokes, can_edit, message })
    }
}

/// The alignment's design (layout) profile names, sorted by name as the
/// project stores them. These are what the profile window offers when it
/// has several to choose from; an alignment with none has no design line.
pub fn design_profiles(project: &Project, alignment: &str) -> Result<Vec<String>, String> {
    let data = project.alignment(alignment)?;
    let stored = data.name.clone().unwrap_or_else(|| alignment.to_owned());
    Ok(project
        .profiles(&stored)
        .into_iter()
        .filter(|pr| pr.source == Source::Layout)
        .map(|pr| pr.name)
        .collect())
}

/// The alignment's existing ground as the profile window draws it: its first
/// surface profile (profiles sort by name), in displayed stations. `None`
/// when the alignment has no surface profile.
pub fn existing_ground(project: &Project, alignment: &str) -> Result<Option<ProfileLine>, String> {
    let data = project.alignment(alignment)?;
    let stored = data.name.clone().unwrap_or_else(|| alignment.to_owned());
    let a = Alignment::new(&data).map_err(|e| format!("'{stored}' doesn't build: {e}"))?;
    Ok(first_ground(&project.profiles(&stored), &a, None))
}

/// The first surface profile of `profiles` (sorted by name), other than
/// `except`, as a drawable line. A profile that does not build is skipped,
/// as the ground is context rather than the window's subject.
fn first_ground(profiles: &[crate::profile::ProfileData], a: &Alignment, except: Option<&str>) -> Option<ProfileLine> {
    profiles
        .iter()
        .find(|q| {
            matches!(q.source, Source::Surface { .. })
                && !except.is_some_and(|name| q.name.eq_ignore_ascii_case(name))
        })
        .and_then(|q| q.profile().ok().map(|p| profile_line(&q.name, &p, a)))
}

/// A profile's geometry as the window draws it: polylines of displayed
/// station and elevation, one per run between gaps.
fn profile_line(name: &str, prof: &Profile, a: &Alignment) -> ProfileLine {
    let runs = prof
        .polylines(PROFILE_STROKE_STEP)
        .into_iter()
        .map(|run| run.into_iter().map(|(s, z)| (a.internal_to_station(s), z)).collect())
        .collect();
    ProfileLine { name: name.to_owned(), runs }
}

/// One element's stroke: (internal station, elevation), curves in pieces of
/// at most [`PROFILE_STROKE_STEP`].
fn element_points(e: &ProfileElement) -> Vec<(f64, f64)> {
    let (a, b) = e.range();
    let n = match e {
        ProfileElement::Tangent { .. } => 1,
        ProfileElement::Parabola { .. } => ((b - a) / PROFILE_STROKE_STEP).ceil().max(1.0).min(crate::alignment::MAX_STROKE_PIECES) as usize,
    };
    (0..=n)
        .map(|k| {
            let s = a + (b - a) * k as f64 / n as f64;
            (s, e.at(s).0)
        })
        .collect()
}

/// A PVI row with its stations displayed (station equations applied).
fn displayed_row(row: &PviRow, a: &Alignment) -> PviRow {
    let s = |x: f64| a.internal_to_station(x);
    PviRow {
        station: s(row.station),
        elevation: row.elevation,
        grade_in: row.grade_in,
        grade_out: row.grade_out,
        curve: row.curve.as_ref().map(|c| CurveRow {
            kind: c.kind,
            length: c.length,
            lin: c.lin,
            lout: c.lout,
            radius: c.radius,
            k: c.k,
            bvc: (s(c.bvc.0), c.bvc.1),
            evc: (s(c.evc.0), c.evc.1),
            high_low: c.high_low.map(|(x, z)| (s(x), z)),
        }),
    }
}

/// Read the drawing-lines file. Malformed geometry is an error naming the
/// file and the line, so the caller can report which export is wrong.
pub fn read_drawing_lines(path: &Path) -> Result<Vec<PlanLine>, String> {
    #[derive(serde::Deserialize)]
    struct File {
        #[serde(default)]
        lines: Vec<PlanLine>,
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("Cannot read the drawing lines {}: {e}", path.display()))?;
    let file: File = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    file.lines.into_iter().enumerate().map(|(i, l)| checked_line(l, i + 1, path)).collect()
}

fn checked_line(mut line: PlanLine, number: usize, path: &Path) -> Result<PlanLine, String> {
    let at = format!("{}: line {number}", path.display());
    if line.points.iter().any(|p| !p.n.is_finite() || !p.e.is_finite()) {
        return Err(format!("{at}: a point is not a finite number"));
    }
    if line.closed && line.points.len() > 1 && line.points.first() == line.points.last() {
        line.points.pop();
    }
    if line.points.len() < 2 {
        return Err(format!("{at}: needs at least 2 points"));
    }
    if line.closed && line.points.len() < 3 {
        return Err(format!("{at}: a closed line needs at least 3 points"));
    }
    Ok(line)
}

/// A whole alignment as one plan polyline, element ends joined.
fn alignment_line(a: &Alignment) -> PlanLine {
    let mut points: Vec<Point> = Vec::new();
    for e in &a.elements {
        for p in e.stroke(STROKE_SAGITTA) {
            if points.last() != Some(&p) {
                points.push(p);
            }
        }
    }
    PlanLine { points, closed: false, layer: None }
}

/// One surface's contours as a layer. Regular contours follow the style,
/// and a user contour replaces the regular one at its elevation, as the
/// drawing does.
fn contour_layer(s: &SurfaceData) -> Layer {
    let mut lines = Vec::new();
    let is_user = |z: f64| s.style.user_contours.iter().any(|u| (*u - z).abs() <= 1e-6);
    if s.style.contours {
        for (z, major) in contour_levels(&s.tin, &s.style) {
            if is_user(z) {
                continue;
            }
            for line in s.tin.contours_at(z) {
                if let Some(line) = contour_plan_line(&line) {
                    lines.push(ContourLine { elevation: z, major, line });
                }
            }
        }
    }
    for &z in &s.style.user_contours {
        for line in s.tin.contours_at(z) {
            if let Some(line) = contour_plan_line(&line) {
                lines.push(ContourLine { elevation: z, major: true, line });
            }
        }
    }
    Layer::Contours { surface: s.name.clone(), lines }
}

/// A contour as a plan line: closed rings drop the repeated first point,
/// and a single point or segment is dropped.
fn contour_plan_line(points: &[Point]) -> Option<PlanLine> {
    let closed = points.len() > 3 && points.first() == points.last();
    let points = if closed { &points[..points.len() - 1] } else { points };
    (points.len() >= 2).then(|| PlanLine { points: points.to_vec(), closed, layer: None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alignment::build::{self, Pi};
    use crate::alignment::AlignmentData;

    fn curve_pis() -> [Pi; 3] {
        [
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(0.0, 100.0), Some(50.0)),
            Pi::new(Point::new(100.0, 100.0), None),
        ]
    }

    /// A parabola a billion kilometres long asked for 1e12 points.
    #[test]
    fn a_huge_vertical_curve_stroke_is_capped() {
        use crate::profile::{Pvi, VCurve};
        let mut mid = Pvi::new(1e12, 10.0);
        mid.curve = Some(VCurve::Parabola { length: Some(1e12), k: None });
        let p = Profile::new(&[Pvi::new(0.0, 0.0), mid, Pvi::new(2e12, 0.0)]).unwrap();
        let parabola = p.elements.iter().find(|e| matches!(e, ProfileElement::Parabola { .. })).expect("a parabola");
        let pts = element_points(parabola);
        assert!(pts.len() as f64 <= crate::alignment::MAX_STROKE_PIECES + 1.0);
        assert!(pts.len() > 1000);
    }

    #[test]
    fn element_rows_and_strokes_share_the_element_index() {
        let data = AlignmentData { coord_geom: build::from_pis(&curve_pis()).expect("the PIs build"), ..Default::default() };
        let a = Alignment::new(&data).expect("the alignment builds");
        let rows = element_rows(&a);
        let strokes = element_strokes(&a);
        assert_eq!(rows.len(), a.elements.len());
        assert_eq!(strokes.len(), a.elements.len());
        for (i, (row, stroke)) in rows.iter().zip(&strokes).enumerate() {
            assert_eq!(row.index, i);
            assert_eq!(stroke.element, i);
            assert!(stroke.points.len() >= 2);
        }
        let curve = rows.iter().find(|r| r.kind == ElementKind::Curve).expect("a curve row");
        let radius = curve.radius.expect("the curve has a radius");
        assert!((radius - 50.0).abs() < 1e-9, "{radius}");
    }

    #[test]
    fn set_edited_replaces_the_layer_and_the_rows() {
        let mut view = AlignmentView {
            name: "Test".into(),
            layers: vec![Layer::EditedAlignment { elements: Vec::new() }],
            elements: Vec::new(),
            labels: Vec::new(),
            can_edit: true,
            message: None,
            warnings: Vec::new(),
        };
        let stroke = ElementStroke { element: 0, points: vec![Point::new(0.0, 0.0), Point::new(1.0, 0.0)] };
        let row = ElementRow {
            index: 0,
            kind: ElementKind::Line,
            sta_start: 0.0,
            sta_end: 1.0,
            length: 1.0,
            radius: None,
            spiral_a: None,
            delta: None,
        };
        let label = PlanLabel {
            kind: PlanLabelKind::Element { index: 0 },
            at: Point::new(0.5, 0.0),
            away: Point::new(1.0, 0.0),
            lines: vec!["N 0°00'00.0\" E  L 1.00".into()],
        };
        view.set_edited(vec![stroke], vec![row], vec![label]);
        let Layer::EditedAlignment { elements } = &view.layers[0] else { panic!("the edited layer") };
        assert_eq!(elements.len(), 1);
        assert_eq!(elements[0].element, 0);
        assert_eq!(view.elements.len(), 1);
        assert_eq!(view.elements[0].length, 1.0);
        assert_eq!(view.labels.len(), 1);
        assert_eq!(view.labels[0].lines[0], "N 0°00'00.0\" E  L 1.00");
    }

    #[test]
    fn plan_labels_carry_a_pi_block_and_each_element() {
        // The PIs turn from east (0,0 → 0,100) to north (100,100): a 90°
        // left turn with a 50 m curve.
        let data = AlignmentData { coord_geom: build::from_pis(&curve_pis()).expect("the PIs build"), ..Default::default() };
        let a = Alignment::new(&data).expect("the alignment builds");
        let labels = plan_labels(&a);

        let pi: Vec<&PlanLabel> = labels
            .iter()
            .filter(|l| matches!(l.kind, PlanLabelKind::Pi { .. }))
            .collect();
        assert_eq!(pi.len(), 1, "only the interior PI gets a block");
        assert_eq!(pi[0].kind, PlanLabelKind::Pi { number: 2 });
        assert_eq!(pi[0].lines[0], "PI 2");
        assert!(pi[0].lines[1].starts_with("STA "), "{:?}", pi[0].lines);
        // Left turn: the side is L and the block goes to the right of the
        // incoming heading (east), which is south.
        assert_eq!(pi[0].lines[2], "Δ 90°00'00.0\" L");
        assert!(pi[0].away.n < -0.9 && pi[0].away.e.abs() < 0.1, "{:?}", pi[0].away);

        // One label per element: the two lines and the curve between them.
        assert_eq!(labels.len(), 1 + a.elements.len());
        for (index, element) in a.elements.iter().enumerate() {
            let label = labels
                .iter()
                .find(|l| l.kind == PlanLabelKind::Element { index })
                .unwrap_or_else(|| panic!("element {index} has a label"));
            assert_eq!(label.lines.len(), 1);
            match element {
                Element::Line(_) => assert!(label.lines[0].contains(" L "), "{}", label.lines[0]),
                Element::Curve(_) => {
                    assert!(label.lines[0].starts_with("R 50.00"), "{}", label.lines[0]);
                    assert!(label.lines[0].contains(" T "), "{}", label.lines[0]);
                }
                Element::Spiral(_) => panic!("no spiral in this alignment"),
            }
        }
    }
}
