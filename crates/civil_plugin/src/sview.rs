// SPDX-License-Identifier: GPL-3.0-or-later
//! Sample lines and section views. Section views follow Civil 3D's Create
//! Multiple Section Views: one grid per sample line, offsets across and
//! elevations up, laid out in rows from the picked corner of the first
//! view downwards. Each view's height follows the surfaces it shows.

use civil_engine::section::{SampleLine, SampleLines};
use ocs_plugin_api::host::codec::entities::{Line, LwPolyline, Text, TextHorizontalAlignment, TextVerticalAlignment};
use ocs_plugin_api::host::codec::types::{Vector2, Vector3};
use ocs_plugin_api::host::EntityType;
use serde::{Deserialize, Serialize};

pub const LAYER_SECT_SAMP: &str = "C-SECT-SAMP";
pub const LAYER_SECT_GRID: &str = "C-SECT-GRID";
pub const LAYER_SECT_TEXT: &str = "C-SECT-TEXT";
pub const LAYER_SECT_EG: &str = "C-SECT-EG";
pub const LAYER_SECT_FG: &str = "C-SECT-FG";
/// Corridor shapes in section views (Civil 3D's shapes; Road's ComponentShape faces).
pub const LAYER_SECT_SHAPE: &str = "C-SECT-SHAPE";
/// Solid fills of the shapes, coloured by material (Civil 3D's shape styles
/// per code); a layer of their own so they can be frozen.
pub const LAYER_SECT_HATCH: &str = "C-SECT-HATCH";
/// Objects projected onto the section views (`RD_SECTIONPROJECT`).
pub const LAYER_SECT_PROJ: &str = "C-SECT-PROJ";
pub const SECTION_LAYERS: [&str; 24] = [LAYER_SECT_SAMP, LAYER_SECT_GRID, LAYER_SECT_TEXT, LAYER_SECT_EG, LAYER_SECT_FG, LAYER_SECT_SHAPE, LAYER_SECT_HATCH, LAYER_SECT_PROJ, crate::rivdraw::LAYER_HYDR_WS, crate::pipedraw::LAYER_PIPE_VIEW, crate::pipedraw::LAYER_PIPE_HGL, crate::pipedraw::VIEW_LAYERS[0], crate::pipedraw::VIEW_LAYERS[1], crate::pipedraw::VIEW_LAYERS[2], crate::pipedraw::VIEW_LAYERS[3], crate::pipedraw::VIEW_LAYERS[4], crate::pipedraw::VIEW_LAYERS[5], crate::pipedraw::VIEW_LAYERS[6], crate::pipedraw::VIEW_LAYERS[7], crate::pipedraw::VIEW_LAYERS[8], crate::pipedraw::VIEW_LAYERS[9], crate::pipedraw::VIEW_LAYERS[10], crate::pipedraw::VIEW_LAYERS[11], crate::confdraw::LAYER_UTIL_CONF];

/// Shape outlines of one section: (material, the subassembly's look if it
/// set one, closed outline).
pub type Shapes = Vec<(String, Option<civil_engine::corridor::ShapeLook>, Vec<(f64, f64)>)>;

/// A shape's fill colour: its subassembly's when set, else the material
/// palette.
pub fn shape_color(material: &str, look: Option<&civil_engine::corridor::ShapeLook>) -> i16 {
    look.map(|l| l.color).filter(|c| (1..=255).contains(c)).unwrap_or_else(|| material_color(material))
}

/// A solid hatch, or the look's pattern (scaled by `scale`).
pub fn shape_hatch(look: Option<&civil_engine::corridor::ShapeLook>, scale: f64) -> ocs_plugin_api::host::codec::entities::Hatch {
    use ocs_plugin_api::host::codec::entities::Hatch;
    match look.and_then(|l| l.pattern.as_deref()) {
        Some(name) => {
            let mut h = Hatch::new();
            h.is_solid = false;
            h.pattern.name = name.to_owned();
            h.pattern_scale = scale;
            h
        }
        None => Hatch::solid(),
    }
}

/// A fill colour (AutoCAD colour index) for a material, the same for the
/// same name everywhere.
pub fn material_color(material: &str) -> i16 {
    const PALETTE: [i16; 8] = [8, 30, 51, 141, 211, 92, 171, 21];
    let h = material.to_ascii_lowercase().bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    PALETTE[h as usize % PALETTE.len()]
}
pub const LAYER_CORR_FEAT: &str = "C-CORR-FEAT";
pub const LAYER_CORR_SECT: &str = "C-CORR-SECT";
pub const LAYER_TABLE: &str = "C-ANNO-TABL";
/// The layers a corridor drawing is always on. A code given its own layer
/// (RD_CORRSTYLE) adds it: [`crate::corrstyle::project_layers`] is the
/// full list for a project.
pub const CORRIDOR_LAYERS: [&str; 6] = crate::corrstyle::FIXED_LAYERS;

/// Where and how a sample line group's section views are drawn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SectionViews {
    pub alignment: String,
    pub group: String,
    /// Lower-left corner of the first view.
    pub origin: [f64; 2],
    pub columns: usize,
    pub vexag: f64,
    pub hgrid: f64,
    pub vgrid: f64,
    /// COGO point numbers projected onto the views (`RD_SECTIONPROJECT`),
    /// sorted; placed from the points as they are each time they are drawn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<u32>,
    /// Alignments crossing the sample lines (`RD_SECTIONPROJECT ALIGN=`),
    /// with the profile giving their elevation; found again on each draw.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub crossings: Vec<crate::pview::CrossingRef>,
    /// Handles (hex) of drawing objects projected onto the views
    /// (`RD_SECTIONPROJECT OBJ=`), looked up in the drawing on each draw.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<String>,
    /// Feature lines projected onto the views (`RD_SECTIONPROJECT FEAT=`),
    /// read from the project on each draw: a mark where each crosses a
    /// sample line, at its elevation there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub featurelines: Vec<String>,
    /// The swath width (`SWATH=`): a strip this wide about each sample line
    /// (half before, half after) projects onto it; [`civil_engine::section_project::DEFAULT_SWATH`] unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swath: Option<f64>,
    /// The elevation 2D lines and polylines project at (`ELEV=`); they
    /// are skipped when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elev: Option<f64>,
}

impl SectionViews {
    /// Civil 3D's defaults are by sheet; these fit a 40 m wide section.
    pub fn new(alignment: &str, group: &str, origin: [f64; 2]) -> Self {
        Self {
            alignment: alignment.into(),
            group: group.into(),
            origin,
            columns: 5,
            vexag: 1.0,
            hgrid: 5.0,
            vgrid: 1.0,
            points: Vec::new(),
            crossings: Vec::new(),
            objects: Vec::new(),
            featurelines: Vec::new(),
            swath: None,
            elev: None,
        }
    }

    /// Whether anything is projected onto the views.
    pub fn projects(&self) -> bool {
        !self.points.is_empty() || !self.crossings.is_empty() || !self.objects.is_empty() || !self.featurelines.is_empty()
    }

    /// Whether this layout can be drawn at all: a hand-edited or damaged
    /// `sectionviews.json` can hold a zero or negative grid or exaggeration
    /// (`view_entities`' vertical loop would then never end) or a row of no
    /// columns, and a grid below [`crate::pview::MIN_GRID`] would draw
    /// millions of lines. The same guard profile views have
    /// ([`crate::pview::ProfileView::drawable`]).
    pub fn drawable(&self) -> bool {
        !self.alignment.is_empty()
            && !self.group.is_empty()
            && self.origin.iter().all(|x| x.is_finite())
            && self.columns > 0
            && self.vexag.is_finite()
            && self.vexag > 0.0
            && [self.hgrid, self.vgrid].iter().all(|x| x.is_finite() && *x >= crate::pview::MIN_GRID)
    }
}

type Runs = Vec<Vec<(f64, f64)>>;

pub(crate) fn line(a: (f64, f64), b: (f64, f64), layer: &str) -> EntityType {
    let mut l = Line::from_points(Vector3::new(a.0, a.1, 0.0), Vector3::new(b.0, b.1, 0.0));
    l.common.layer = layer.into();
    EntityType::Line(l)
}

pub(crate) fn text(s: String, at: (f64, f64), h: f64, ha: TextHorizontalAlignment, va: TextVerticalAlignment, layer: &str) -> EntityType {
    let p = Vector3::new(at.0, at.1, 0.0);
    let mut t = Text::with_value(s, p).with_height(h);
    t.horizontal_alignment = ha;
    t.vertical_alignment = va;
    t.alignment_point = Some(p);
    t.common.layer = layer.into();
    EntityType::Text(t)
}

/// The sample lines in plan, each labelled with its station at the left end.
/// The label's baseline stands half a text height off the line, as a grade
/// label above a tangent, so the pen box does not straddle the line (#2501).
/// Above is the usual side; where another sample line stands that close, the
/// label goes below it instead, and only when neither side is clear does it
/// take the above spot and cross the line (a label is not dropped for
/// linework). A station label that would land on one already in the drawing
/// (an alignment label, another view's text) or on a sample line's label kept
/// before it is left out; the sample line itself is always drawn (#2461).
pub fn plan_entities(lines: &[SampleLine], fmt: crate::draw::StationFormat, text_height: f64, avoid: &[Text]) -> Vec<EntityType> {
    let mut out = Vec::new();
    let mut space = crate::plabel::TextSpace::with_texts(avoid);
    let gap = crate::plabel::LABEL_CLEAR * text_height;
    // Every sample line's drawn segments, for the side choice: a close
    // neighbour line would run through a label standing above it.
    let segments: Vec<((f64, f64), (f64, f64))> = lines
        .iter()
        .flat_map(|l| [
            ((l.left.e, l.left.n), (l.center.e, l.center.n)),
            ((l.center.e, l.center.n), (l.right.e, l.right.n)),
        ])
        .collect();
    for l in lines {
        let mut pl = LwPolyline::new();
        for p in [l.left, l.center, l.right] {
            pl.add_point(Vector2::new(p.e, p.n));
        }
        pl.common.layer = LAYER_SECT_SAMP.into();
        out.push(EntityType::LwPolyline(pl));
        // Along the line, reading from left to right: the baseline takes the
        // direction with a positive x component, so a sample line whose
        // stored left end is the western one starts at its other end and is
        // never upside down (#2378). The codec's rotation is in radians.
        let (mut de, mut dn) = (l.right.e - l.left.e, l.right.n - l.left.n);
        let start = if de < 0.0 {
            (de, dn) = (-de, -dn);
            (l.right.e, l.right.n)
        } else {
            (l.left.e, l.left.n)
        };
        let place = |side: f64| {
            let (at, rot) = crate::plabel::grade_place_at(start, (start.0 + de, start.1 + dn), text_height, 0.0, side);
            let mut t = Text::with_value(fmt.format(l.station), Vector3::new(at.0, at.1, 0.0)).with_height(text_height);
            t.rotation = rot;
            t.common.layer = LAYER_SECT_TEXT.into();
            t
        };
        // Two passes: a side clear of the lines and the labels first, then
        // only clear of the labels, so a crowded label still gets drawn.
        let mut chosen = None;
        'search: for line_free in [true, false] {
            for side in [1.0, -1.0] {
                let t = place(side);
                if !space.is_clear(&t, gap) {
                    continue;
                }
                if line_free && segments.iter().any(|&(a, b)| crate::plabel::crosses_line(&crate::plabel::LabelRect::from_text(&t), a, b)) {
                    continue;
                }
                chosen = Some(t);
                break 'search;
            }
        }
        if let Some(t) = chosen {
            // Checked clear above; keep it so later labels avoid it too.
            if space.keep(&t, gap) {
                out.push(EntityType::Text(t));
            }
        }
    }
    out
}

/// Height of a section view's grid labels and station title.
///
/// Unlike plan labels, section labels are sized to the grid: a label fills
/// at most 40% of its cell, so it cannot dwarf the view (#2378). The
/// project's text height still caps it, and an explicit `TEXT=` wins
/// outright (a set that names its own height keeps it).
pub fn label_height(v: &SectionViews, set: &crate::draw::LabelSet) -> f64 {
    if set.text_height_set {
        return set.text_height;
    }
    let cell = (v.vgrid * v.vexag).min(v.hgrid);
    // The label scale (`RD_LABELSIZE`) grows the capped height too, so the
    // one control sizes section labels as it does every other label.
    set.text_height.min(set.label_height(0.4 * cell))
}

/// Push a label unless it would overlap one already kept in `space`.
fn keep_label(
    space: &mut crate::draw::LabelSpace,
    out: &mut Vec<EntityType>,
    s: String,
    at: (f64, f64),
    h: f64,
    ha: TextHorizontalAlignment,
    va: TextVerticalAlignment,
    layer: &str,
) {
    let EntityType::Text(t) = text(s, at, h, ha, va, layer) else { return };
    if space.keep(&t) {
        out.push(EntityType::Text(t));
    }
}

fn snap_down(x: f64, step: f64) -> f64 {
    (x / step).floor() * step
}

/// (datum, top) of a view: a grid line of margin, at least 5 lines tall.
fn elevation_range(sections: &[(&str, Runs)], designs: &[Vec<(f64, f64)>], v: &SectionViews) -> (f64, f64) {
    let (mut lo, mut hi) = (f64::MAX, f64::MIN);
    for runs in sections.iter().map(|s| &s.1).chain(std::iter::once(&designs.to_vec())) {
        for &(_, z) in runs.iter().flatten() {
            lo = lo.min(z);
            hi = hi.max(z);
        }
    }
    if lo > hi {
        (lo, hi) = (0.0, 5.0 * v.vgrid);
    }
    let datum = snap_down(lo - v.vgrid, v.vgrid);
    let top = ((hi + v.vgrid) / v.vgrid).ceil() * v.vgrid;
    (datum, top.max(datum + 5.0 * v.vgrid))
}

/// The widest elevation label drawn width between `datum` and `top`:
/// how much room a view's own labels need on each side.
fn widest_grid_label(datum: f64, top: f64, vgrid: f64, h: f64) -> f64 {
    let mut widest: f64 = 0.0;
    let mut z = datum;
    while z <= top + 1e-6 {
        widest = widest.max(crate::plabel::width(&crate::pview::grid_label(z, vgrid), h));
        z += vgrid;
    }
    widest
}

/// All the views of a group: grids, labels, the surface lines and, per
/// line, the corridor tops (`designs`) and shape outlines (`shapes`, closed),
/// in absolute elevations.
#[cfg(test)]
pub fn view_entities(v: &SectionViews, g: &SampleLines, lines: &[SampleLine], sections: &[Vec<(&str, Runs)>], designs: &[Runs], shapes: &[Shapes], set: &crate::draw::LabelSet) -> Vec<EntityType> {
    view_entities_with(v, g, lines, sections, designs, shapes, &[], set).0
}

/// [`view_entities`] with each line's projected objects (`marks`, one list
/// per line; Civil 3D's Project Objects to Section View): an X at each
/// mark's offset and elevation with its label to the right, on
/// `C-SECT-PROJ`. A mark outside its view's width or not between its datum
/// and top is left out; the second value counts those.
#[allow(clippy::too_many_arguments)]
#[cfg(test)]
pub fn view_entities_with(
    v: &SectionViews,
    g: &SampleLines,
    lines: &[SampleLine],
    sections: &[Vec<(&str, Runs)>],
    designs: &[Runs],
    shapes: &[Shapes],
    marks: &[Vec<civil_engine::section_project::ProjMark>],
    set: &crate::draw::LabelSet,
) -> (Vec<EntityType>, usize) {
    view_entities_full(v, g, lines, sections, designs, shapes, marks, &[], &[], &[], set)
}

/// [`view_entities_with`] with each line's computed water surfaces
/// (`waters`, one list per line; RD_RIVERRUN): a line between the wet
/// edges at the WS elevation with its label at the right edge, on
/// `C-HYDR-WS`, clipped to the view's width.
#[allow(clippy::too_many_arguments)]
pub fn view_entities_full(
    v: &SectionViews,
    g: &SampleLines,
    lines: &[SampleLine],
    sections: &[Vec<(&str, Runs)>],
    designs: &[Runs],
    shapes: &[Shapes],
    marks: &[Vec<civil_engine::section_project::ProjMark>],
    waters: &[Vec<crate::rivdraw::Water>],
    pipes: &[Vec<crate::pipedraw::PipeCut>],
    conflicts: &[Vec<crate::confdraw::SectionMark>],
    set: &crate::draw::LabelSet,
) -> (Vec<EntityType>, usize) {
    let mut outside = 0;
    use TextHorizontalAlignment as H;
    use TextVerticalAlignment as Va;
    let h = label_height(v, set);
    let (l, r) = (g.left, g.right);
    let width = l + r;
    let none = Vec::new();
    let design = |k: usize| designs.get(k).unwrap_or(&none);
    let no_shapes = Vec::new();
    let shape = |k: usize| shapes.get(k).unwrap_or(&no_shapes);
    // Shapes reach below the top (pavement bottoms), so the views make room.
    let ranges: Vec<_> = sections
        .iter()
        .enumerate()
        .map(|(k, s)| {
            // Pipes crossing the line (RD_PIPENET) lie below the ground:
            // the view reaches down to them.
            let pipe_runs: Runs = pipes
                .get(k)
                .into_iter()
                .flatten()
                .filter(|c| c.offset >= -g.left && c.offset <= g.right)
                .map(|c| vec![(c.offset, c.bottom()), (c.offset, c.top())])
                .collect();
            elevation_range(s, &[design(k).clone(), shape(k).iter().map(|x| x.2.clone()).collect(), pipe_runs].concat(), v)
        })
        .collect();
    let cols = v.columns.max(1);
    // Room for labels on both sides and the station title underneath. The
    // gap between views fits the widest elevation label, so a long
    // elevation (or a big TEXT=) never runs into its neighbour's labels.
    let widest = ranges.iter().map(|&(datum, top)| widest_grid_label(datum, top, v.vgrid, h)).fold(0.0, f64::max);
    let gap_x = (8.0 * h).max(2.0 * widest + 2.0 * h);
    let gap_y = 6.0 * h;
    let mut out = Vec::new();
    let mut space = crate::draw::LabelSpace::default();
    let mut row_y = v.origin[1];
    for (row, chunk) in lines.chunks(cols).enumerate() {
        let k0 = row * cols;
        let row_h = (k0..k0 + chunk.len()).map(|k| (ranges[k].1 - ranges[k].0) * v.vexag).fold(0.0, f64::max);
        if row > 0 {
            row_y -= row_h + gap_y;
        }
        for (c, line_) in chunk.iter().enumerate() {
            let k = k0 + c;
            let (datum, top) = ranges[k];
            let x0 = v.origin[0] + c as f64 * (width + gap_x);
            let xy = |o: f64, z: f64| (x0 + (o + l), row_y + (z - datum) * v.vexag);
            // Vertical grid at multiples of hgrid, plus both edges.
            let mut offs = vec![-l];
            let mut o = snap_down(-l, v.hgrid) + v.hgrid;
            while o < r - 1e-6 {
                offs.push(o);
                o += v.hgrid;
            }
            offs.push(r);
            for &o in &offs {
                out.push(line(xy(o, datum), xy(o, top), LAYER_SECT_GRID));
                let (x, y) = xy(o, datum);
                // One full height below the line: a Top label's ink starts
                // at its point, and the corner elevation label's ink ends
                // half a height below the bottom line — half a height left
                // the two touching (#2411).
                keep_label(&mut space, &mut out, crate::pview::grid_label(o, v.hgrid), (x, y - h), h, H::Center, Va::Top, LAYER_SECT_TEXT);
            }
            let mut z = datum;
            while z <= top + 1e-6 {
                let (a, b) = (xy(-l, z), xy(r, z));
                out.push(line(a, b, LAYER_SECT_GRID));
                let label = crate::pview::grid_label(z, v.vgrid);
                keep_label(&mut space, &mut out, label.clone(), (a.0 - h / 2.0, a.1), h, H::Right, Va::Middle, LAYER_SECT_TEXT);
                keep_label(&mut space, &mut out, label, (b.0 + h / 2.0, b.1), h, H::Left, Va::Middle, LAYER_SECT_TEXT);
                z += v.vgrid;
            }
            let (tx, ty) = xy(0.0, datum);
            keep_label(&mut space, &mut out, set.station(line_.station), (tx, ty - 2.5 * h), h, H::Center, Va::Top, LAYER_SECT_TEXT);
            let runs = sections[k].iter().flat_map(|(_, r)| r.iter().map(|run| (run, LAYER_SECT_EG)));
            for (run, layer) in runs.chain(design(k).iter().map(|run| (run, LAYER_SECT_FG))) {
                let mut pl = LwPolyline::new();
                // Clipped to the view's width.
                for &(o, z) in run.iter().filter(|(o, _)| *o >= -l - 1e-9 && *o <= r + 1e-9) {
                    let (x, y) = xy(o, z);
                    pl.add_point(Vector2::new(x, y));
                }
                if pl.vertices.len() >= 2 {
                    pl.common.layer = layer.into();
                    out.push(EntityType::LwPolyline(pl));
                }
            }
            // A shape is drawn only when it lies wholly inside the view.
            for (material, look, outline) in shape(k).iter().filter(|s| s.2.len() >= 3 && s.2.iter().all(|(o, _)| *o >= -l - 1e-9 && *o <= r + 1e-9)) {
                use ocs_plugin_api::host::codec::entities::{BoundaryEdge, BoundaryPath, PolylineEdge};
                let pts: Vec<Vector2> = outline.iter().map(|&(o, z)| xy(o, z)).map(|(x, y)| Vector2::new(x, y)).collect();
                let mut hatch = shape_hatch(look.as_ref(), 0.1);
                let mut path = BoundaryPath::external();
                path.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(pts.clone(), true)));
                hatch.add_path(path);
                hatch.common.layer = LAYER_SECT_HATCH.into();
                hatch.common.color = ocs_plugin_api::host::codec::types::Color::from_index(shape_color(material, look.as_ref()));
                out.push(EntityType::Hatch(Box::new(hatch)));
                let mut pl = LwPolyline::new();
                for p in pts {
                    pl.add_point(p);
                }
                pl.is_closed = true;
                pl.common.layer = LAYER_SECT_SHAPE.into();
                out.push(EntityType::LwPolyline(pl));
            }
            for m in marks.get(k).into_iter().flatten() {
                if m.offset < -l - 1e-9 || m.offset > r + 1e-9 || m.z < datum - 1e-9 || m.z > top + 1e-9 {
                    outside += 1;
                    continue;
                }
                let (x, y) = xy(m.offset, m.z);
                let s = h / 2.0;
                out.push(line((x - s, y - s), (x + s, y + s), LAYER_SECT_PROJ));
                out.push(line((x - s, y + s), (x + s, y - s), LAYER_SECT_PROJ));
                if !m.label.is_empty() {
                    out.push(text(m.label.clone(), (x + h, y), h, H::Left, Va::Middle, LAYER_SECT_PROJ));
                }
            }
            for (i, w) in waters.get(k).into_iter().flatten().enumerate() {
                let (a, b) = (w.edges[0].max(-l), w.edges[1].min(r));
                if b - a <= 1e-9 || w.ws < datum - 1e-9 || w.ws > top + 1e-9 {
                    continue;
                }
                let mut wl = line(xy(a, w.ws), xy(b, w.ws), crate::rivdraw::LAYER_HYDR_WS);
                if let EntityType::Line(l) = &mut wl {
                    l.common.color = ocs_plugin_api::host::codec::types::Color::from_index(w.color);
                }
                out.push(wl);
                // Labels stack upward when several profiles share a section.
                let (x, y) = xy(b, w.ws);
                out.push(text(w.label.clone(), (x + h / 2.0, y + i as f64 * 1.2 * h), h, H::Left, Va::Bottom, crate::rivdraw::LAYER_HYDR_WS));
            }
            // RD_PIPENET's pipes crossing this sample line.
            if let Some(cuts) = pipes.get(k).filter(|c| !c.is_empty()) {
                out.extend(crate::pipedraw::section_cut_entities(cuts, &xy, h, (-l, r), (datum, top)));
            }
            // RD_CONFLICTS's markers near this sample line (U3).
            if let Some(marks) = conflicts.get(k).filter(|c| !c.is_empty()) {
                out.extend(crate::confdraw::section_mark_entities(marks, &xy, h, (-l, r), (datum, top)));
            }
        }
    }
    (out, outside)
}

/// A drawn volume table's inputs (`volumetables.json`), one per corridor and
/// sample line group, as its drawing tag names them: what RD_VOLUMETABLE
/// was given, with the names it resolved, so a corridor rebuild or a label
/// size change redraws it where it is drawn (B4). A drawing whose table has
/// no record (drawn before this file existed) keeps its table as drawn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VolumeTable {
    pub alignment: String,
    pub group: String,
    pub corridor: String,
    pub surface: String,
    /// Upper-left corner of the table.
    pub at: [f64; 2],
}

impl VolumeTable {
    /// The drawing tag's name: "corridor/group".
    pub fn key(&self) -> String {
        format!("{}/{}", self.corridor, self.group)
    }

    /// Whether this record can be drawn: names filled in and a finite corner.
    pub fn drawable(&self) -> bool {
        ![&self.alignment, &self.group, &self.corridor, &self.surface].iter().any(|s| s.is_empty()) && self.at.iter().all(|x| x.is_finite())
    }
}

/// An earthwork table with its upper-left corner at `origin`. Columns are
/// at least 10·h wide; one whose widest cell needs more grows to fit it
/// with h of margin on each side, measured in the label face's advances
/// ([`crate::plabel::width`]), so a long volume is never cut by the frame.
pub fn volume_table(title: &str, rows: &[civil_engine::section::VolumeRow], origin: [f64; 2], h: f64, fmt: crate::draw::StationFormat) -> Vec<EntityType> {
    use TextHorizontalAlignment as H;
    use TextVerticalAlignment as Va;
    let heads = ["Station", "Cut Area", "Fill Area", "Cut Vol", "Fill Vol", "Cum Cut", "Cum Fill", "Cum Net (fill positive)"];
    let rh = 2.0 * h;
    let [x0, y0] = origin;
    let mut cells: Vec<Vec<String>> = vec![heads.iter().map(|s| s.to_string()).collect()];
    for r in rows {
        cells.push(vec![
            fmt.format(r.station),
            format!("{:.2}", r.cut_area),
            format!("{:.2}", r.fill_area),
            format!("{:.2}", r.cut),
            format!("{:.2}", r.fill),
            format!("{:.2}", r.cum_cut),
            format!("{:.2}", r.cum_fill),
            format!("{:.2}", civil_engine::section::net(r.cum_cut, r.cum_fill)),
        ]);
    }
    let widths: Vec<f64> = (0..heads.len())
        .map(|j| {
            let widest = cells.iter().map(|r| crate::plabel::width(&r[j], h)).fold(0.0, f64::max);
            (10.0 * h).max(widest + 2.0 * h)
        })
        .collect();
    let width: f64 = widths.iter().sum();
    let mut out = vec![text(title.to_owned(), (x0 + width / 2.0, y0 + h / 2.0), 1.2 * h, H::Center, Va::Bottom, LAYER_TABLE)];
    let n = cells.len() as f64;
    for k in 0..=cells.len() {
        let y = y0 - k as f64 * rh;
        out.push(line((x0, y), (x0 + width, y), LAYER_TABLE));
    }
    let mut x = x0;
    for &w in &widths {
        out.push(line((x, y0), (x, y0 - n * rh), LAYER_TABLE));
        x += w;
    }
    out.push(line((x, y0), (x, y0 - n * rh), LAYER_TABLE));
    for (i, row) in cells.into_iter().enumerate() {
        let mut x = x0;
        for (j, c) in row.into_iter().enumerate() {
            out.push(text(c, (x + widths[j] / 2.0, y0 - (i as f64 + 0.5) * rh), h, H::Center, Va::Middle, LAYER_TABLE));
            x += widths[j];
        }
    }
    out
}

/// CSV: one row per section point (Civil 3D's section report, simplified).
pub fn report(lines: &[SampleLine], sections: &[Vec<(&str, Runs)>]) -> String {
    let mut s = String::from("Station,Surface,Offset,Elevation\n");
    for (l, secs) in lines.iter().zip(sections) {
        for (name, runs) in secs {
            for &(o, z) in runs.iter().flatten() {
                s.push_str(&format!("{},{},{},{}\n", crate::draw::format_station(l.station, 2), csv_field(name), crate::report::f3(o), crate::report::f3(z)));
            }
        }
    }
    s
}

pub(crate) fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::Point;

    /// [`super::plan_entities`] in the default station format.
    fn plan_entities(lines: &[SampleLine], text_height: f64, avoid: &[Text]) -> Vec<EntityType> {
        super::plan_entities(lines, crate::draw::StationFormat::default(), text_height, avoid)
    }

    /// [`super::volume_table`] in the default station format.
    fn volume_table(title: &str, rows: &[civil_engine::section::VolumeRow], origin: [f64; 2], h: f64) -> Vec<EntityType> {
        super::volume_table(title, rows, origin, h, crate::draw::StationFormat::default())
    }

    fn set(h: f64, explicit: bool) -> crate::draw::LabelSet {
        crate::draw::LabelSet { text_height: h, text_height_set: explicit, ..Default::default() }
    }

    fn sample(sections: usize) -> (SampleLines, Vec<SampleLine>, Vec<Vec<(&'static str, Runs)>>) {
        let g = SampleLines::new("G", "A");
        let line = |s: f64| SampleLine { station: s, left: Point::new(s, -20.0), center: Point::new(s, 0.0), right: Point::new(s, 20.0) };
        let lines: Vec<_> = (0..sections).map(|i| line(i as f64 * 10.0)).collect();
        let sec = |z: f64| vec![("EG", vec![vec![(-20.0, z), (0.0, z + 1.0), (20.0, z)]])];
        let sections: Vec<_> = (0..sections).map(|i| sec(100.0 + i as f64)).collect();
        (g, lines, sections)
    }

    fn texts(ents: &[EntityType]) -> Vec<&Text> {
        ents.iter().filter_map(|e| match e { EntityType::Text(t) => Some(t), _ => None }).collect()
    }

    /// Sample-line labels read along the line from left to right: the angle
    /// is radians (the codec's unit), and a line whose stored left end is
    /// the western one is labelled from its right end, never upside down
    /// (#2378). The label sits on `C-SECT-TEXT` at the line's start, its
    /// baseline half a text height above the line (#2501).
    #[test]
    fn sample_line_labels_read_left_to_right() {
        let line = |left: (f64, f64), right: (f64, f64)| SampleLine {
            station: 100.0,
            left: Point::new(left.0, left.1),
            center: Point::new((left.0 + right.0) / 2.0, (left.1 + right.1) / 2.0),
            right: Point::new(right.0, right.1),
        };
        // West to east: anchored on the west (left) end, no rotation, above
        // the line by half the 2 m text height.
        let ents = plan_entities(&[line((0.0, -20.0), (0.0, 20.0))], 2.0, &[]);
        let t = texts(&ents)[0];
        assert_eq!((t.insertion_point.x, t.insertion_point.y), (-20.0, 1.0));
        assert!(t.rotation.abs() < 1e-12, "{}", t.rotation);
        assert_eq!(t.common.layer, LAYER_SECT_TEXT);
        // East to west: the label starts at the western (right) end and reads
        // east, so it is not upside down.
        let ents = plan_entities(&[line((0.0, 20.0), (0.0, -20.0))], 2.0, &[]);
        let t = texts(&ents)[0];
        assert_eq!((t.insertion_point.x, t.insertion_point.y), (-20.0, 1.0));
        assert!(t.rotation.abs() < 1e-12, "{}", t.rotation);
        // A north-east line: 45° in radians, not degrees.
        let ents = plan_entities(&[line((0.0, 0.0), (10.0, 10.0))], 2.0, &[]);
        let t = texts(&ents)[0];
        assert!((t.rotation - std::f64::consts::FRAC_PI_4).abs() < 1e-12, "{}", t.rotation);
        // A vertical line keeps its left end; its baseline is not upside down.
        let ents = plan_entities(&[line((0.0, 0.0), (10.0, 0.0))], 2.0, &[]);
        let t = texts(&ents)[0];
        assert!((t.rotation - std::f64::consts::FRAC_PI_2).abs() < 1e-12, "{}", t.rotation);
        assert!(t.rotation.cos() >= 0.0);
    }

    /// #2501: two sample lines 1.2 m apart, labelled at 1 m: the first
    /// line's label above would run through the second line, so it stands
    /// below its own line instead, and the second keeps its label above.
    /// Both lines' labels are drawn, clear of every line.
    #[test]
    fn a_sample_line_label_takes_the_side_clear_of_a_close_line() {
        let line = |north: f64, station: f64| SampleLine {
            station,
            left: Point::new(north, -20.0),
            center: Point::new(north, 0.0),
            right: Point::new(north, 20.0),
        };
        let lines = [line(0.0, 0.0), line(1.2, 10.0)];
        let ents = plan_entities(&lines, 1.0, &[]);
        let kept = texts(&ents);
        assert_eq!(kept.len(), 2, "{:?}", kept.iter().map(|t| &t.value).collect::<Vec<_>>());
        let segments = [((-20.0, 0.0), (0.0, 0.0)), ((0.0, 0.0), (20.0, 0.0)), ((-20.0, 1.2), (0.0, 1.2)), ((0.0, 1.2), (20.0, 1.2))];
        for t in &kept {
            let rect = crate::plabel::LabelRect::from_text(t);
            for (a, b) in segments {
                assert!(!crate::plabel::crosses_line(&rect, a, b), "label {:?} crosses a line", t.value);
            }
        }
        let first = kept.iter().find(|t| t.value == "0+000.00").unwrap();
        let second = kept.iter().find(|t| t.value == "0+010.00").unwrap();
        assert!(first.insertion_point.y < 0.0, "the first label stayed above ({:?})", first.insertion_point);
        assert!(second.insertion_point.y > 1.2, "the second label went below ({:?})", second.insertion_point);
    }

    /// #2501: a sample-line station label stands clear of the line it names,
    /// its pen box above the same half-height gap as a grade label, on a
    /// straight line and on a slanted one. Plan points are (east, north);
    /// `SampleLine` holds them as (north, east).
    #[test]
    fn sample_line_label_stands_clear_of_its_line() {
        let line = |left: (f64, f64), right: (f64, f64)| SampleLine {
            station: 0.0,
            left: Point::new(left.1, left.0),
            center: Point::new((left.1 + right.1) / 2.0, (left.0 + right.0) / 2.0),
            right: Point::new(right.1, right.0),
        };
        for (left, right, h) in [((-20.0, 0.0), (20.0, 0.0), 2.0), ((0.0, 0.0), (10.0, 10.0), 1.0)] {
            let ents = plan_entities(&[line(left, right)], h, &[]);
            let t = texts(&ents)[0];
            let rect = crate::plabel::LabelRect::from_text(t);
            let mid = ((left.0 + right.0) / 2.0, (left.1 + right.1) / 2.0);
            for (a, b) in [(left, mid), (mid, right)] {
                assert!(!crate::plabel::crosses_line(&rect, a, b), "the sample line cuts {t:?} at {a:?}-{b:?}");
            }
            // Its baseline is the same half-height gap off the line as a grade's.
            let (sin, cos) = t.rotation.sin_cos();
            let off = (t.insertion_point.x - left.0) * -sin + (t.insertion_point.y - left.1) * cos;
            assert!((off - 0.5 * h).abs() < 1e-12, "baseline {off} off the line, expected {}", 0.5 * h);
        }
    }

    /// #2461/#2501: a sample-line station label that would land on text
    /// already in the drawing (an alignment label) takes the other side of
    /// its line; it is left out only when neither side is clear. The sample
    /// line itself always stays.
    #[test]
    fn sample_line_label_thins_against_drawn_text() {
        use ocs_plugin_api::host::codec::types::Vector3;
        let line = |left: (f64, f64), right: (f64, f64)| SampleLine {
            station: 100.0,
            left: Point::new(left.1, left.0),
            center: Point::new((left.1 + right.1) / 2.0, (left.0 + right.0) / 2.0),
            right: Point::new(right.1, right.0),
        };
        let l = line((-20.0, 0.0), (20.0, 0.0));
        // The label plan_entities draws for it above: at (-20, 1), 2 high.
        let mut drawn = Text::with_value("0+100.00", Vector3::new(-20.0, 1.0, 0.0)).with_height(2.0);
        drawn.rotation = 0.0;
        let ents = plan_entities(std::slice::from_ref(&l), 2.0, std::slice::from_ref(&drawn));
        let kept = texts(&ents);
        assert_eq!(kept.len(), 1, "the label takes the side the text leaves free: {:?}", kept.iter().map(|t| &t.value).collect::<Vec<_>>());
        assert!(kept[0].insertion_point.y < 0.0, "the label stayed on the drawn text: {:?}", kept[0].insertion_point);
        // Text on both sides: the label is left out and the line stays.
        let mut below = Text::with_value("x", Vector3::new(-20.0, -3.0, 0.0)).with_height(2.0);
        below.rotation = 0.0;
        let ents = plan_entities(std::slice::from_ref(&l), 2.0, &[drawn, below]);
        assert!(texts(&ents).is_empty(), "no side is clear, yet a label was drawn: {:?}", texts(&ents));
        assert_eq!(ents.iter().filter(|e| matches!(e, EntityType::LwPolyline(_))).count(), 1, "the sample line itself stays");
    }

    #[test]
    fn views_lay_out_in_rows() {
        let (g, lines, sections) = sample(7);
        let v = SectionViews::new("A", "G", [0.0, 0.0]);
        let ents = view_entities(&v, &g, &lines, &sections, &[], &[], &set(1.0, true));
        let pls: Vec<_> = ents.iter().filter_map(|e| match e { EntityType::LwPolyline(p) => Some(p), _ => None }).collect();
        assert_eq!(pls.len(), 7);
        // A pavement shape in the first view: closed, on its layer, and the
        // view grows down past its bottom (datum 97 instead of 99).
        let pave = vec![("Pavement".to_owned(), None, vec![(0.0, 101.0), (3.0, 101.0), (3.0, 98.5), (0.0, 98.5)])];
        let ents = view_entities(&v, &g, &lines, &sections, &[], &[pave], &set(1.0, true));
        let sh: Vec<_> = ents.iter().filter_map(|e| match e { EntityType::LwPolyline(p) if p.common.layer == LAYER_SECT_SHAPE => Some(p), _ => None }).collect();
        assert_eq!(sh.len(), 1);
        assert!(sh[0].is_closed);
        assert_eq!((sh[0].vertices[2].location.x, sh[0].vertices[2].location.y), (23.0, 1.5));
        let hatches: Vec<_> = ents.iter().filter_map(|e| match e { EntityType::Hatch(h) => Some(h), _ => None }).collect();
        assert_eq!(hatches.len(), 1);
        assert_eq!(hatches[0].common.layer, LAYER_SECT_HATCH);
        assert_eq!(material_color("pavement"), material_color("Pavement"));
        assert_eq!(hatches[0].common.color, ocs_plugin_api::host::codec::types::Color::from_index(material_color("Pavement")), "no look: the palette");
        assert!(hatches[0].is_solid);
        // The subassembly's look wins: its colour and pattern.
        let look = civil_engine::corridor::ShapeLook { color: 252, pattern: Some("AR-CONC".into()) };
        let pave = vec![("Pavement".to_owned(), Some(look), vec![(0.0, 101.0), (3.0, 101.0), (3.0, 98.5), (0.0, 98.5)])];
        let ents = view_entities(&v, &g, &lines, &sections, &[], &[pave], &set(1.0, true));
        let h = ents.iter().find_map(|e| match e { EntityType::Hatch(h) => Some(h), _ => None }).unwrap();
        assert_eq!(h.common.color, ocs_plugin_api::host::codec::types::Color::from_index(252));
        assert!(!h.is_solid);
        assert_eq!(h.pattern.name, "AR-CONC");
        // First view: datum 99, so the centre point (z 101) is 2 m up, 20 m in.
        assert_eq!((pls[0].vertices[1].location.x, pls[0].vertices[1].location.y), (20.0, 2.0));
        // Sixth view starts the second row, below the first.
        assert_eq!(pls[5].vertices[0].location.x, 0.0);
        assert!(pls[5].vertices[0].location.y < 0.0);
        assert!(report(&lines, &sections).lines().count() == 1 + 21);
    }

    #[test]
    fn labels_fill_at_most_40_percent_of_a_grid_cell() {
        let (g, lines, sections) = sample(1);
        let v = SectionViews::new("A", "G", [0.0, 0.0]);
        // A project's 2 m text is cut to 40% of the 1 m vertical cell.
        let ents = view_entities(&v, &g, &lines, &sections, &[], &[], &set(2.0, false));
        assert!(texts(&ents).iter().all(|t| (t.height - 0.4).abs() < 1e-9));
        // The cap follows the smaller cell side too.
        let mut dense = v.clone();
        dense.hgrid = 0.5;
        let ents = view_entities(&dense, &g, &lines, &sections, &[], &[], &set(2.0, false));
        assert!(texts(&ents).iter().all(|t| (t.height - 0.2).abs() < 1e-9));
        // A smaller project height is kept, not grown to the cap.
        let ents = view_entities(&v, &g, &lines, &sections, &[], &[], &set(0.15, false));
        assert!(texts(&ents).iter().all(|t| (t.height - 0.15).abs() < 1e-9));
    }

    #[test]
    fn explicit_text_height_wins_and_colliding_labels_are_skipped() {
        let (g, lines, sections) = sample(1);
        let v = SectionViews::new("A", "G", [0.0, 0.0]);
        // TEXT=1 on a 1 m grid: every label keeps its size, and the ones
        // that would overlap a kept label are left out.
        let ents = view_entities(&v, &g, &lines, &sections, &[], &[], &set(1.0, true));
        let kept = texts(&ents);
        assert!(kept.iter().all(|t| (t.height - 1.0).abs() < 1e-9), "TEXT= still wins");
        let mut space = crate::draw::LabelSpace::default();
        for t in &kept {
            assert!(space.keep(t), "label '{}' overlaps another", t.value);
        }
        // The 1 m labels cannot sit on every 1 m line, so some labels the
        // grid-sized drawings keep are dropped here.
        let small = view_entities(&v, &g, &lines, &sections, &[], &[], &set(1.0, false));
        assert!(kept.len() < texts(&small).len(), "no label was skipped ({} vs {})", kept.len(), texts(&small).len());
    }

    #[test]
    fn grid_labels_on_a_dense_grid_do_not_overlap() {
        let (g, lines, sections) = sample(2);
        let mut v = SectionViews::new("A", "G", [0.0, 0.0]);
        v.vgrid = 0.25;
        v.hgrid = 1.0;
        let ents = view_entities(&v, &g, &lines, &sections, &[], &[], &set(1.0, false));
        let kept = texts(&ents);
        assert!(kept.iter().all(|t| (t.height - 0.1).abs() < 1e-9));
        let mut space = crate::draw::LabelSpace::default();
        for t in &kept {
            assert!(space.keep(t), "label '{}' overlaps another", t.value);
        }
    }

    /// Every cell's text fits inside its column with h of margin each side;
    /// a column keeps the 10·h minimum until a cell needs more (#2442).
    #[test]
    fn volume_table_columns_fit_their_text() {
        use civil_engine::section::VolumeRow;
        let h = 1.0;
        let row = |cum_cut: f64| VolumeRow { station: 1234.56, cut_area: 12.34, fill_area: 56.78, cut: 90.12, fill: 34.56, cum_cut, cum_fill: 7.89 };
        let columns = |rows: &[VolumeRow]| {
            let ents = volume_table("Volumes", rows, [0.0, 0.0], h);
            let mut xs: Vec<f64> = ents
                .iter()
                .filter_map(|e| match e {
                    EntityType::Line(l) if (l.start.x - l.end.x).abs() < 1e-12 => Some(l.start.x),
                    _ => None,
                })
                .collect();
            xs.sort_by(f64::total_cmp);
            xs.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
            assert_eq!(xs.len(), 9, "one vertical line per column edge");
            for e in &ents {
                let EntityType::Text(t) = e else { continue };
                // The title sits over the table, not in a cell.
                if t.value.starts_with("Volumes") {
                    continue;
                }
                let j = (0..xs.len() - 1).find(|&j| t.insertion_point.x >= xs[j] - 1e-9 && t.insertion_point.x <= xs[j + 1] + 1e-9).expect("a cell for every text");
                let cell = xs[j + 1] - xs[j];
                assert!(crate::plabel::width(&t.value, h) <= cell - 2.0 * h + 1e-9, "'{}' does not fit its {cell} wide cell", t.value);
            }
            xs
        };
        // Ordinary numbers keep the 10·h columns the table has always had;
        // the last one fits its heading, which says which way the net reads.
        let xs = columns(&[row(1.0)]);
        assert!(xs.windows(2).take(7).all(|w| (w[1] - w[0] - 10.0 * h).abs() < 1e-9), "a small table keeps its 10·h columns");
        assert!(((xs[8] - xs[7]) - (crate::plabel::width("Cum Net (fill positive)", h) + 2.0 * h)).abs() < 1e-9, "Cum Net is as wide as its heading: {}", xs[8] - xs[7]);
        // A long cumulative volume widens just its own column.
        let xs = columns(&[row(1234567890.12)]);
        assert!(xs[6] - xs[5] > 10.0 * h, "Cum Cut is wider: {}", xs[6] - xs[5]);
        assert!((xs[1] - xs[0] - 10.0 * h).abs() < 1e-9, "station stays 10·h wide");
    }

    /// The bottom corners of a view (#2411): the datum elevation label on
    /// each side sits beside the first and last offset label. Both are drawn
    /// — the row hangs low enough not to thin the elevation label away —
    /// and their real boxes, the ones the thinning uses, clear each other.
    #[test]
    fn corner_labels_clear_the_offset_row() {
        let (g, lines, sections) = sample(1);
        let v = SectionViews::new("A", "G", [0.0, 0.0]);
        let ents = view_entities(&v, &g, &lines, &sections, &[], &[], &set(1.0, false));
        let kept = texts(&ents);
        // Datum here is 99, so its label stands at both bottom corners.
        assert_eq!(kept.iter().filter(|t| t.value == "99").count(), 2, "a corner elevation label was thinned away: {:?}", kept.iter().map(|t| &t.value).collect::<Vec<_>>());
        assert!(kept.iter().any(|t| t.value == "-20") && kept.iter().any(|t| t.value == "20"), "an end offset label is missing");
        let clashes = crate::draw::overlapping_texts(&ents);
        assert!(clashes.is_empty(), "labels overlap: {clashes:?}");
    }
}
