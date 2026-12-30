// SPDX-License-Identifier: GPL-3.0-or-later
//! A corridor in plan, drawn with the project's corridor styles
//! ([`civil_engine::corridor_style`], Civil 3D's Code Set Style): a 3D
//! polyline per feature line in its code's colour, layer and linetype, one
//! across each station (frequency lines), and the regions: a faint tint
//! over each region's built footprint, a boundary across the corridor at
//! each region's start and end, and a label in its middle.

use civil_engine::corridor::{CorridorData, CorridorSection};
use civil_engine::corridor_style::{code_of, CorridorStyles, Display, HatchShow, Linetype, COLOR_BYLAYER};
use ocs_plugin_api::host::codec::entities::{AttachmentPoint, Line, LwPolyline, MText, Polyline3D, TextHorizontalAlignment, TextVerticalAlignment};
use ocs_plugin_api::host::codec::types::{Color, LineWeight, Vector2, Vector3};
use ocs_plugin_api::host::{EntityType, HostApi, LayerConfig, TableOperation};

use crate::draw::StationFormat;
use crate::project::Project;
use crate::sview::{LAYER_CORR_FEAT, LAYER_CORR_SECT};

/// Regions: a tint over each one's footprint and a boundary across the
/// corridor at its start and end.
pub const LAYER_CORR_RGN: &str = "C-CORR-RGN";
/// Region labels: the region's assembly and stations.
pub const LAYER_CORR_RGN_LBL: &str = "C-CORR-RGN-LBL";
/// The layers every corridor drawing may be on; a code's own layer
/// ([`layers`]) comes on top.
pub const FIXED_LAYERS: [&str; 6] = [LAYER_CORR_FEAT, LAYER_CORR_SECT, LAYER_CORR_RGN, LAYER_CORR_RGN_LBL, LAYER_CORR_HATCH, LAYER_CORR_LEGD];
/// A corridor's plan hatch legend: the colour key of the shapes its plan
/// hatch shows (`RD_CORRHATCHLEGEND`, F3.5).
pub const LAYER_CORR_LEGD: &str = "C-CORR-LEGD";
/// Corridor shapes hatched in plan (F3), under the feature lines.
pub const LAYER_CORR_HATCH: &str = "C-CORR-HATCH";
/// How see-through a plan hatch is, in percent (F3 C4: OCS blends
/// translucent hatches after the lines, so the lines show through).
pub const HATCH_TRANSPARENCY: f64 = 40.0;
/// How see-through a region's tint is, in percent: faint enough to leave
/// the corridor's lines and plan hatches readable, strong enough to tell
/// one region from the next at a glance.
pub const REGION_TINT_TRANSPARENCY: f64 = 75.0;
/// How wide a region boundary's bar is, in text heights.
const BOUNDARY_BAR: f64 = 0.15;
/// How far outside the corridor a label that does not fit inside its
/// region stands, in text heights, and how much further each next try.
const LABEL_OUT: f64 = 3.5;
const LABEL_OUT_STEP: f64 = 1.6;

/// An entity transparency of `percent` (0 opaque, 100 invisible). The
/// codec's `Transparency::from_percent` takes a fraction, 0 to 1.
pub fn transparency(percent: f64) -> ocs_plugin_api::host::codec::types::Transparency {
    ocs_plugin_api::host::codec::types::Transparency::from_percent(percent / 100.0)
}

/// A solid hatch over the closed `ring` (easting, northing) on `layer`, in
/// `color`, `percent` see-through. Associative, though it has no source
/// objects: OCS then shows one grip at its middle when it is selected, not
/// one at every corner of its boundary. `None` for a ring that is not one.
pub(crate) fn solid_hatch(ring: &[[f64; 2]], layer: &str, color: Color, percent: f64) -> Option<ocs_plugin_api::host::codec::entities::Hatch> {
    use ocs_plugin_api::host::codec::entities::{BoundaryEdge, BoundaryPath, Hatch, PolylineEdge};
    if ring.len() < 3 || ring.iter().flatten().any(|v| !v.is_finite()) {
        return None;
    }
    let mut hatch = Hatch::solid();
    let mut path = BoundaryPath::external();
    path.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(ring.iter().map(|p| Vector2::new(p[0], p[1])).collect(), true)));
    hatch.add_path(path);
    hatch.is_associative = true;
    hatch.common.layer = layer.into();
    hatch.common.color = color;
    hatch.common.transparency = transparency(percent);
    Some(hatch)
}
/// Every fixed corridor layer, as a host layer query pattern (a name
/// prefix). `C-CORR-LIVE` (the composer's region highlight, two entities)
/// is the only other layer it matches.
pub const CORR_FAMILY: &str = "C-CORR*";

/// Scale of a feature line's linetype: the catalog's patterns are sized
/// for millimetres (a 12.7 dash); at 0.2 a dash is 2.5 m in a metre drawing.
pub const LINETYPE_SCALE: f64 = 0.2;
/// The colour a code's own layer gets when the code is by layer: the
/// feature line layer's.
const OWN_LAYER_COLOR: i16 = 2;

/// Every layer a corridor of this project may be drawn on: the fixed ones,
/// then each own layer a code has or ever had.
pub fn layers(styles: &CorridorStyles) -> Vec<String> {
    let mut out: Vec<String> = FIXED_LAYERS.iter().map(|l| (*l).to_owned()).collect();
    for l in styles.own_layers() {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(&l)) {
            out.push(l);
        }
    }
    out
}

/// [`layers`] of the project's stored styles.
pub fn project_layers(p: &Project) -> Vec<String> {
    layers(&p.corridor_styles())
}

/// What one corridor is drawn with.
#[derive(Debug, Clone)]
pub struct DrawStyle {
    pub styles: CorridorStyles,
    /// Codes that exist (the project's code library): see [`code_of`].
    pub known: Vec<String>,
    pub display: Display,
    /// The corridor's regions: (start, end, assembly), displayed stations.
    /// Empty for a corridor with none: its whole length is one region of
    /// `assembly`.
    pub regions: Vec<(f64, f64, String)>,
    pub assembly: String,
    pub text_height: f64,
    pub format: StationFormat,
    /// Which shapes the plan hatch shows (`RD_CORRHATCH`).
    pub hatch: HatchShow,
    /// The corridor's name, for its legend's title.
    pub name: String,
    /// The plan hatch legend's upper-left corner (northing, easting), when
    /// one is placed (`RD_CORRHATCHLEGEND`).
    pub legend: Option<[f64; 2]>,
}

impl DrawStyle {
    /// The style of `c` from the project's files.
    pub fn of(p: &Project, c: &CorridorData) -> Self {
        let styles = p.corridor_styles();
        let set = p.label_set_for(&c.alignment);
        let styles_hatch = styles.hatch_of(&c.name);
        let styles_legend = styles.legend_of(&c.name);
        Self {
            known: known_codes(p, &styles),
            display: styles.display_of(&c.name),
            styles,
            regions: c.regions.iter().map(|r| (r.start, r.end, r.assembly.clone())).collect(),
            assembly: c.assembly.clone(),
            text_height: set.text_height,
            format: set.station_format,
            hatch: styles_hatch,
            name: c.name.clone(),
            legend: styles_legend,
        }
    }
}

/// The point codes of the project's code library (`composer/codes.json`;
/// none when it has no library) and the codes the style names.
pub fn known_codes(p: &Project, styles: &CorridorStyles) -> Vec<String> {
    let path = civil_engine::subassembly::PCodeLibrary::path(&p.dir.join("composer"));
    let mut out: Vec<String> = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<civil_engine::subassembly::PCodeLibrary>(&t).ok())
        .map(|lib| lib.points.into_iter().map(|c| c.name).collect())
        .unwrap_or_default();
    out.extend(styles.codes.keys().cloned());
    out
}

/// A corridor's entities and what they need in the drawing.
#[derive(Default)]
pub struct Drawing {
    pub entities: Vec<EntityType>,
    /// Codes' own layers in use, with the colour a new one gets.
    pub own_layers: Vec<(String, i16)>,
    /// Linetypes in use, other than continuous.
    pub linetypes: Vec<Linetype>,
}

/// The codes of the corridor's feature lines, in the order met, each once.
pub fn codes_of(sections: &[CorridorSection], known: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in sections {
        for name in s.placed.points.iter().map(|p| &p.0).chain(s.placed.also.iter().map(|a| &a.0)) {
            let code = code_of(name, known);
            if !out.iter().any(|c| c.eq_ignore_ascii_case(&code)) {
                out.push(code);
            }
        }
    }
    out
}

/// A corridor in plan with `style`.
pub fn corridor_drawing(sections: &[CorridorSection], style: &DrawStyle) -> Drawing {
    let mut d = Drawing::default();
    // First, so the lines come after them.
    d.entities.extend(hatch_entities(sections, &style.hatch));
    for (name, runs) in civil_engine::corridor::feature_lines(sections) {
        let r = style.styles.resolve(&code_of(&name, &style.known));
        if !r.visible {
            continue;
        }
        let layer = r.layer.as_deref().unwrap_or(LAYER_CORR_FEAT);
        if r.layer.is_some() && !d.own_layers.iter().any(|(l, _)| l.eq_ignore_ascii_case(layer)) {
            d.own_layers.push((layer.to_owned(), if r.color == COLOR_BYLAYER { OWN_LAYER_COLOR } else { r.color }));
        }
        if r.linetype != Linetype::Continuous && !d.linetypes.contains(&r.linetype) {
            d.linetypes.push(r.linetype);
        }
        for run in runs {
            let mut p = Polyline3D::from_points(run.iter().map(|(p, z)| Vector3::new(p.e, p.n, *z)).collect());
            p.common.layer = layer.into();
            if r.color != COLOR_BYLAYER {
                p.common.color = Color::from_index(r.color);
            }
            if let Some(lt) = r.linetype.table_name() {
                p.common.linetype = lt.into();
                p.common.linetype_scale = LINETYPE_SCALE;
            }
            d.entities.push(EntityType::Polyline3D(p));
        }
    }
    if style.display.sections {
        for s in sections {
            // Left to right through the placed points.
            let mut idx: Vec<usize> = (0..s.world.len()).collect();
            idx.sort_by(|&i, &j| s.placed.points[i].1.total_cmp(&s.placed.points[j].1));
            let mut p = Polyline3D::from_points(idx.iter().map(|&i| Vector3::new(s.world[i].0.e, s.world[i].0.n, s.world[i].1)).collect());
            p.common.layer = LAYER_CORR_SECT.into();
            d.entities.push(EntityType::Polyline3D(p));
        }
    }
    if style.display.regions || style.display.region_labels {
        d.entities.extend(region_entities(sections, style));
    }
    // The legend follows the hatches: redrawn with every corridor draw.
    if let Some(at) = style.legend {
        d.entities.extend(legend_entities(&style.name, &legend_rows(sections, &style.hatch), at, style.text_height));
    }
    d
}

/// One row of a plan hatch legend: a shape code and the look it is
/// hatched with (`None`: its material's palette colour, solid).
pub type LegendRow = (String, Option<civil_engine::corridor::ShapeLook>);

/// The rows of a corridor's plan hatch legend: the shape codes `show`
/// hatches, in the order the corridor meets them. A code its
/// subassemblies colour differently has a row per look.
pub fn legend_rows(sections: &[CorridorSection], show: &HatchShow) -> Vec<LegendRow> {
    let mut out: Vec<LegendRow> = Vec::new();
    for c in civil_engine::corridor_plan::shape_codes(sections).into_iter().filter(|c| show.shows(&c.code, c.top)) {
        for look in c.looks {
            if !out.iter().any(|(code, l)| code.eq_ignore_ascii_case(&c.code) && *l == look) {
                out.push((c.code.clone(), look));
            }
        }
    }
    out
}

/// A legend's title.
pub fn legend_title(corridor: &str) -> String {
    format!("Plan hatch: {corridor}")
}

/// The size (width, height) of a legend of `rows` under `title`, at text
/// height `h`: what [`legend_entities`] draws and the pick's frame shows.
pub fn legend_size(title: &str, rows: &[LegendRow], h: f64) -> (f64, f64) {
    let labels = rows.iter().map(|(code, _)| crate::plabel::width(code, h)).fold(0.0, f64::max);
    let inner = crate::plabel::width(title, h).max(LEGEND_SWATCH * h + h + labels);
    (inner + 2.0 * h, (rows.len() as f64 + 1.0) * LEGEND_ROW * h + h)
}

/// A legend row's height and a swatch's width, in text heights.
const LEGEND_ROW: f64 = 2.0;
const LEGEND_SWATCH: f64 = 3.0;

/// A corridor's plan hatch legend with its upper-left corner at `at`
/// (northing, easting), on [`LAYER_CORR_LEGD`]: a frame, the title, and
/// per row a swatch hatched as the plan hatch is (colour, fill and
/// transparency) beside the shape's code. Nothing without rows.
pub fn legend_entities(corridor: &str, rows: &[LegendRow], at: [f64; 2], h: f64) -> Vec<EntityType> {
    use ocs_plugin_api::host::codec::entities::{BoundaryEdge, BoundaryPath, PolylineEdge};
    use TextHorizontalAlignment as H;
    use TextVerticalAlignment as Va;
    if rows.is_empty() || !(h > 0.0) || !at[0].is_finite() || !at[1].is_finite() {
        return Vec::new();
    }
    let title = legend_title(corridor);
    let (w, height) = legend_size(&title, rows, h);
    let (x, top) = (at[1], at[0]);
    let rect = |x0: f64, y0: f64, x1: f64, y1: f64| vec![Vector2::new(x0, y0), Vector2::new(x1, y0), Vector2::new(x1, y1), Vector2::new(x0, y1)];
    let outline = |pts: Vec<Vector2>| {
        let mut l = LwPolyline::new();
        for p in pts {
            l.add_point(p);
        }
        l.is_closed = true;
        l.common.layer = LAYER_CORR_LEGD.into();
        l
    };
    let mut out = vec![EntityType::LwPolyline(outline(rect(x, top - height, x + w, top)))];
    // A row's middle: half a text height of padding, then the rows.
    let middle = |row: usize| top - 0.5 * h - (row as f64 + 0.5) * LEGEND_ROW * h;
    out.push(crate::sview::text(title, (x + h, middle(0)), h, H::Left, Va::Middle, LAYER_CORR_LEGD));
    for (i, (code, look)) in rows.iter().enumerate() {
        let y = middle(i + 1);
        let pts = rect(x + h, y - 0.6 * h, x + h + LEGEND_SWATCH * h, y + 0.6 * h);
        let color = Color::from_index(crate::sview::shape_color(code, look.as_ref()));
        let mut hatch = crate::sview::shape_hatch(look.as_ref(), 0.1 * h);
        let mut path = BoundaryPath::external();
        path.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(pts.clone(), true)));
        hatch.add_path(path);
        hatch.common.layer = LAYER_CORR_LEGD.into();
        hatch.common.color = color;
        hatch.common.transparency = transparency(HATCH_TRANSPARENCY);
        out.push(EntityType::Hatch(Box::new(hatch)));
        let mut edge = outline(pts);
        edge.common.color = color;
        out.push(EntityType::LwPolyline(edge));
        out.push(crate::sview::text(code.clone(), (x + h + LEGEND_SWATCH * h + h, y), h, H::Left, Va::Middle, LAYER_CORR_LEGD));
    }
    out
}

/// The corridor's shapes hatched in plan (F3): each shape instance `show`
/// picks, filled in its subassembly's colour and fill (else the material
/// palette) at [`HATCH_TRANSPARENCY`], with an edge in the same colour.
/// Shapes under the top go first so the top ones cover them.
pub fn hatch_entities(sections: &[CorridorSection], show: &HatchShow) -> Vec<EntityType> {
    use ocs_plugin_api::host::codec::entities::{BoundaryEdge, BoundaryPath, PolylineEdge};
    if *show == HatchShow::None {
        return Vec::new();
    }
    let mut prints: Vec<_> = civil_engine::corridor_plan::shape_footprints(sections).into_iter().filter(|f| show.shows(&f.code, f.top)).collect();
    prints.sort_by_key(|f| f.top);
    let mut out = Vec::with_capacity(prints.len() * 2);
    for f in prints {
        let pts: Vec<Vector2> = f.ring.iter().map(|p| Vector2::new(p.e, p.n)).collect();
        if pts.len() < 3 || pts.iter().any(|v| !v.x.is_finite() || !v.y.is_finite()) {
            continue;
        }
        let color = Color::from_index(crate::sview::shape_color(&f.code, f.look.as_ref()));
        let mut hatch = crate::sview::shape_hatch(f.look.as_ref(), 0.5);
        let mut path = BoundaryPath::external();
        path.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(pts.clone(), true)));
        hatch.add_path(path);
        hatch.common.layer = LAYER_CORR_HATCH.into();
        hatch.common.color = color;
        hatch.common.transparency = transparency(HATCH_TRANSPARENCY);
        out.push(EntityType::Hatch(Box::new(hatch)));
        let mut edge = LwPolyline::new();
        for p in pts {
            edge.add_point(p);
        }
        edge.is_closed = true;
        edge.common.layer = LAYER_CORR_HATCH.into();
        edge.common.color = color;
        out.push(EntityType::LwPolyline(edge));
    }
    out
}

/// The corridor's outermost points at a section, in plan: (left, right).
fn extremes(s: &CorridorSection) -> Option<([f64; 2], [f64; 2])> {
    let at = |i: usize| [s.world[i].0.e, s.world[i].0.n];
    let n = s.world.len().min(s.placed.points.len());
    let l = (0..n).min_by(|&i, &j| s.placed.points[i].1.total_cmp(&s.placed.points[j].1))?;
    let r = (0..n).max_by(|&i, &j| s.placed.points[i].1.total_cmp(&s.placed.points[j].1))?;
    let (l, r) = (at(l), at(r));
    l.iter().chain(&r).all(|v| v.is_finite()).then_some((l, r))
}

/// One region as built: its number (from 1, as the corridor lists them),
/// its first and last section, its assembly and its colour (A13).
struct Span {
    number: usize,
    first: usize,
    last: usize,
    assembly: String,
    color: [u8; 3],
}

/// Each region's built stretch. A region with no section in it (outside
/// the alignment) has none.
fn region_spans(sections: &[CorridorSection], style: &DrawStyle) -> Vec<Span> {
    if sections.is_empty() {
        return Vec::new();
    }
    if style.regions.is_empty() {
        let color = civil_engine::region_color::of_regions(&[], &style.assembly)[0];
        return vec![Span { number: 1, first: 0, last: sections.len() - 1, assembly: style.assembly.clone(), color }];
    }
    const EPS: f64 = 1e-6;
    let names: Vec<&str> = style.regions.iter().map(|r| r.2.as_str()).collect();
    let colors = civil_engine::region_color::indices(&names);
    style
        .regions
        .iter()
        .enumerate()
        .filter_map(|(k, (start, end, assembly))| {
            let (lo, hi) = (start.min(*end), start.max(*end));
            let inside: Vec<usize> = (0..sections.len()).filter(|&i| sections[i].station >= lo - EPS && sections[i].station <= hi + EPS).collect();
            let (&first, &last) = (inside.first()?, inside.last()?);
            // Where the next region starts at this one's end station there
            // are two sections at that station: each region takes its own.
            let first = inside.iter().copied().take_while(|&i| (sections[i].station - sections[first].station).abs() < EPS).last().unwrap_or(first);
            let last = inside.iter().copied().find(|&i| (sections[i].station - sections[last].station).abs() < EPS).unwrap_or(last);
            Some(Span { number: k + 1, first: first.min(last), last: last.max(first), assembly: assembly.clone(), color: civil_engine::region_color::PALETTE[colors[k]] })
        })
        .collect()
}

/// A region's label: `R2 · Basic Road · 0+120 → 0+340 · 220 m`. One line:
/// which region, what it builds, where, how long.
pub fn region_label(number: usize, assembly: &str, from: f64, to: f64, format: StationFormat) -> String {
    format!("R{number} · {assembly} · {} → {} · {} m", format.format(from), format.format(to), metres((to - from).abs()))
}

/// A length to the centimetre, without trailing zeros: `220`, `12.5`.
fn metres(v: f64) -> String {
    let t = format!("{v:.2}");
    t.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn rgb([r, g, b]: [u8; 3]) -> Color {
    Color::Rgb { r, g, b }
}

/// A region's short label: `R2 · Basic Road`. Which region, what it builds.
pub fn region_short_label(number: usize, assembly: &str) -> String {
    format!("R{number} · {assembly}")
}

/// The boundary at section `i`: its ends, two text heights past the
/// corridor's outermost points, and its unit direction (left to right;
/// `None` where the section has no width).
#[allow(clippy::type_complexity)]
fn across(sections: &[CorridorSection], i: usize, h: f64) -> Option<([f64; 2], [f64; 2], Option<[f64; 2]>)> {
    let (l, r) = extremes(&sections[i])?;
    let (dx, dy) = (r[0] - l[0], r[1] - l[1]);
    let len = dx.hypot(dy);
    if len < 1e-9 {
        return Some((l, r, None));
    }
    let u = [dx / len, dy / len];
    Some(([l[0] - 2.0 * h * u[0], l[1] - 2.0 * h * u[1]], [r[0] + 2.0 * h * u[0], r[1] + 2.0 * h * u[1]], Some(u)))
}

/// A region's footprint as built: its outermost points up the left edge
/// from its first section to its last and back down the right, one closed
/// ring per stretch without a gap.
fn span_rings(sections: &[CorridorSection], span: &Span) -> Vec<Vec<[f64; 2]>> {
    let mut rings = Vec::new();
    let (mut left, mut right): (Vec<[f64; 2]>, Vec<[f64; 2]>) = (Vec::new(), Vec::new());
    let mut close_ring = |left: &mut Vec<[f64; 2]>, right: &mut Vec<[f64; 2]>| {
        if left.len() >= 2 {
            let mut ring = std::mem::take(left);
            ring.extend(right.drain(..).rev());
            rings.push(ring);
        }
        left.clear();
        right.clear();
    };
    for i in span.first..=span.last {
        if i > span.first && sections[i].gap_before {
            close_ring(&mut left, &mut right);
        }
        if let Some((l, r)) = extremes(&sections[i]) {
            left.push(l);
            right.push(r);
        }
    }
    close_ring(&mut left, &mut right);
    rings
}

/// The middle of a region as built: the corridor's left and right edge at
/// its mid station and the unit direction the corridor runs there.
fn span_middle(sections: &[CorridorSection], span: &Span) -> Option<([f64; 2], [f64; 2], [f64; 2])> {
    let valid: Vec<(usize, [f64; 2], [f64; 2])> = (span.first..=span.last).filter_map(|i| extremes(&sections[i]).map(|(l, r)| (i, l, r))).collect();
    let (first, last) = (valid.first()?, valid.last()?);
    let mid = 0.5 * (sections[first.0].station + sections[last.0].station);
    let lerp = |a: [f64; 2], b: [f64; 2], t: f64| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
    let centre = |l: [f64; 2], r: [f64; 2]| lerp(l, r, 0.5);
    let pair = valid.windows(2).find(|w| sections[w[0].0].station <= mid && mid <= sections[w[1].0].station && sections[w[1].0].station - sections[w[0].0].station > 1e-9);
    let (l, r, along) = match pair {
        Some(w) => {
            let t = (mid - sections[w[0].0].station) / (sections[w[1].0].station - sections[w[0].0].station);
            let (ca, cb) = (centre(w[0].1, w[0].2), centre(w[1].1, w[1].2));
            (lerp(w[0].1, w[1].1, t), lerp(w[0].2, w[1].2, t), [cb[0] - ca[0], cb[1] - ca[1]])
        }
        None => (first.1, first.2, [0.0, 0.0]),
    };
    let len = along[0].hypot(along[1]);
    let forward = if len > 1e-9 {
        [along[0] / len, along[1] / len]
    } else {
        // Forward is the boundary's direction turned a quarter left.
        let (dx, dy) = (r[0] - l[0], r[1] - l[1]);
        let w = dx.hypot(dy);
        if w < 1e-9 {
            [1.0, 0.0]
        } else {
            [-dy / w, dx / w]
        }
    };
    Some((l, r, forward))
}

/// The colour of a region label's text: AutoCAD's colour 7, which every
/// viewer draws white on a dark background and black on a light one, so
/// the label reads on its mask and on any region tint.
pub const LABEL_CONTRAST: Color = Color::Index(7);

/// A region label centred on `at`, reading along `forward` (turned round
/// where that would be upside down), in the drawing's contrast colour
/// ([`LABEL_CONTRAST`]: white on a dark window, black on a light one; the
/// region's own colour was red text on its own red tint, A24), with a
/// background mask so the corridor's lines and hatches do not run through
/// it. The region's colour stays on its tint, its boundaries and the
/// label's leader. With it, a plain text of the same box for [`crate::draw::LabelSpace`].
fn region_text(value: &str, at: [f64; 2], h: f64, forward: [f64; 2]) -> Option<(MText, ocs_plugin_api::host::codec::entities::Text)> {
    let angle = forward[1].atan2(forward[0]);
    // Never upside down. (Straight up counts as readable, straight down
    // does not.)
    let readable = forward[0] > 1e-9 || (forward[0].abs() <= 1e-9 && forward[1] > 0.0);
    let rotation = if readable { angle } else { (angle + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) };
    let rotation = if (rotation - std::f64::consts::TAU).abs() < 1e-12 { 0.0 } else { rotation };
    let mut t = MText::new();
    // MText reads `\`, `{` and `}` as formatting.
    t.value = value.replace('\\', "\\\\").replace('{', "\\{").replace('}', "\\}");
    t.insertion_point = Vector3::new(at[0], at[1], 0.0);
    t.height = h;
    t.rotation = rotation;
    // No wrapping: one line however long.
    t.rectangle_width = 0.0;
    t.attachment_point = AttachmentPoint::MiddleCenter;
    // A mask in the drawing window's colour, a little larger than the text.
    t.background_fill_flags = 0x02;
    t.background_scale = 1.4;
    t.common.layer = LAYER_CORR_RGN_LBL.into();
    t.common.color = LABEL_CONTRAST;
    let EntityType::Text(mut proxy) = crate::sview::text(value.to_owned(), (at[0], at[1]), h, TextHorizontalAlignment::Center, TextVerticalAlignment::Middle, LAYER_CORR_RGN_LBL) else { return None };
    proxy.rotation = rotation;
    Some((t, proxy))
}

/// The region tints alone, as [`region_entities`] draws them (nothing with
/// the regions switched off): what the grips' watcher puts back when the
/// Delete key took them from a selected corridor (user-choices A1).
pub(crate) fn region_tints(sections: &[CorridorSection], style: &DrawStyle) -> Vec<EntityType> {
    if !style.display.regions {
        return Vec::new();
    }
    let mut out = Vec::new();
    for span in &region_spans(sections, style) {
        for ring in span_rings(sections, span) {
            if let Some(hatch) = solid_hatch(&ring, LAYER_CORR_RGN, rgb(span.color), REGION_TINT_TRANSPARENCY) {
                out.push(EntityType::Hatch(Box::new(hatch)));
            }
        }
    }
    out
}

/// The regions in plan, each in its region's colour (A13: one colour per
/// assembly), readable at a glance:
///
/// - a faint tint over the region's whole built footprint (targets and
///   daylight included), so a region is a coloured stretch of corridor;
/// - a boundary across the corridor's outermost points at the region's
///   first and last station and two text heights past each, flat at
///   elevation 0: a line (the region grips sit on its end) under a bar
///   wide enough to see without lineweights shown; where two regions meet,
///   the one boundary is the colour of the region that starts there;
/// - a label in the middle of the region, reading along the corridor, on
///   a background mask: the long form (`R2 · Basic Road · 0+120 → 0+340 ·
///   220 m`) where the region is long enough for it, else the short one
///   (`R2 · Basic Road`). A region too short even for that gets the short
///   label beside the corridor at its middle, with a leader to it; labels
///   never overlap and none is left out.
fn region_entities(sections: &[CorridorSection], style: &DrawStyle) -> Vec<EntityType> {
    let h = style.text_height;
    let spans = region_spans(sections, style);
    let mut out = Vec::new();
    if style.display.regions {
        for span in &spans {
            for ring in span_rings(sections, span) {
                if let Some(hatch) = solid_hatch(&ring, LAYER_CORR_RGN, rgb(span.color), REGION_TINT_TRANSPARENCY) {
                    out.push(EntityType::Hatch(Box::new(hatch)));
                }
            }
        }
        // Boundary lines drawn: their ends and where they are in `out`
        // (the line, then its bar).
        let mut lines: Vec<([f64; 2], [f64; 2], usize)> = Vec::new();
        for span in &spans {
            for i in [span.first, span.last] {
                let Some((a, b, Some(_))) = across(sections, i, h) else { continue };
                // Two regions meeting at a station share one boundary: it
                // takes the colour of the region starting there.
                if let Some((_, _, at)) = lines.iter().find(|(p, q, _)| close(*p, a) && close(*q, b)) {
                    if i == span.first {
                        for e in &mut out[*at..*at + 2] {
                            e.common_mut().color = rgb(span.color);
                        }
                    }
                    continue;
                }
                lines.push((a, b, out.len()));
                let mut line = Line::from_points(Vector3::new(a[0], a[1], 0.0), Vector3::new(b[0], b[1], 0.0));
                line.common.layer = LAYER_CORR_RGN.into();
                line.common.color = rgb(span.color);
                line.common.line_weight = LineWeight::Value(50);
                out.push(EntityType::Line(line));
                let mut bar = LwPolyline::new();
                bar.add_point(Vector2::new(a[0], a[1]));
                bar.add_point(Vector2::new(b[0], b[1]));
                bar.constant_width = BOUNDARY_BAR * h;
                bar.common.layer = LAYER_CORR_RGN.into();
                bar.common.color = rgb(span.color);
                out.push(EntityType::LwPolyline(bar));
            }
        }
    }
    if style.display.region_labels {
        let mut space = crate::draw::LabelSpace::default();
        for span in &spans {
            let Some((l, r, forward)) = span_middle(sections, span) else { continue };
            let (from, to) = (sections[span.first].station, sections[span.last].station);
            let length = (to - from).abs();
            let long = region_label(span.number, &span.assembly, from, to, style.format);
            let short = region_short_label(span.number, &span.assembly);
            let centre = [0.5 * (l[0] + r[0]), 0.5 * (l[1] + r[1])];
            // Inside the region where a form of the label fits its length.
            let inside = if crate::plabel::width(&long, h) + 2.0 * h <= length {
                Some(&long)
            } else if crate::plabel::width(&short, h) + h <= length {
                Some(&short)
            } else {
                None
            };
            if let Some((t, proxy)) = inside.and_then(|value| region_text(value, centre, h, forward)) {
                if space.keep(&proxy) {
                    out.push(EntityType::MText(Box::new(t)));
                    continue;
                }
            }
            // Beside the corridor, with a leader: left, right, then further
            // out each time, until it is clear of the labels before it.
            let (dx, dy) = (l[0] - r[0], l[1] - r[1]);
            let w = dx.hypot(dy);
            let to_left = if w > 1e-9 { [dx / w, dy / w] } else { [-forward[1], forward[0]] };
            let spot = |k: usize| {
                let (edge, away) = if k % 2 == 0 { (l, 1.0) } else { (r, -1.0) };
                let out_by = (LABEL_OUT + LABEL_OUT_STEP * (k / 2) as f64) * h;
                let at = [edge[0] + away * out_by * to_left[0], edge[1] + away * out_by * to_left[1]];
                // The leader stops short of the label's mask.
                let stop = out_by - 0.9 * h;
                (edge, [edge[0] + away * stop * to_left[0], edge[1] + away * stop * to_left[1]], at)
            };
            let mut kept = None;
            for k in 0..16 {
                let (edge, stop, at) = spot(k);
                let Some((t, proxy)) = region_text(&short, at, h, forward) else { break };
                if space.keep(&proxy) {
                    kept = Some((edge, stop, t));
                    break;
                }
            }
            // Nowhere clear within reach: the first spot, rather than no label.
            let kept = kept.or_else(|| {
                let (edge, stop, at) = spot(0);
                region_text(&short, at, h, forward).map(|(t, _)| (edge, stop, t))
            });
            if let Some((edge, stop, t)) = kept {
                let mut leader = Line::from_points(Vector3::new(edge[0], edge[1], 0.0), Vector3::new(stop[0], stop[1], 0.0));
                leader.common.layer = LAYER_CORR_RGN_LBL.into();
                leader.common.color = rgb(span.color);
                out.push(EntityType::Line(leader));
                out.push(EntityType::MText(Box::new(t)));
            }
        }
    }
    out
}

fn close(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6
}

/// A linetype's table operation: making one that exists is refused, and
/// that refusal is the "already there" answer (the host loads its catalog,
/// which has these names, before it looks).
pub fn linetype_operation(l: Linetype) -> Option<TableOperation> {
    Some(TableOperation::LinetypeCreate { name: l.table_name()?.to_owned(), description: l.name().to_owned(), pattern: l.pattern().to_vec() })
}

/// Make sure the drawing has what `d` names: its codes' own layers and its
/// linetypes. The fixed layers come from [`crate::draw::ensure_layers`].
pub fn ensure(host: &mut dyn HostApi, d: &Drawing) {
    for (name, color) in &d.own_layers {
        host.add_layer(LayerConfig { name: name.clone(), color: Some(Color::from_index(*color)), ..Default::default() });
    }
    for op in d.linetypes.iter().filter_map(|l| linetype_operation(*l)) {
        let _ = host.table_operation(op);
    }
}

/// What one watcher redraw has already asked the host to make, so a batch
/// of corridors asks once (the host answers a request per tick).
#[derive(Default)]
pub struct Sent(Vec<String>);

impl Sent {
    /// A batch whose caller already added the fixed corridor layers.
    pub fn with_fixed_layers() -> Self {
        Self(vec![LAYER_CORR_RGN.to_owned(), LAYER_CORR_RGN_LBL.to_owned(), LAYER_CORR_HATCH.to_owned()])
    }

    /// Whether `name` is new to this batch; it is remembered.
    fn first(&mut self, name: &str) -> bool {
        let new = !self.0.iter().any(|n| n.eq_ignore_ascii_case(name));
        if new {
            self.0.push(name.to_owned());
        }
        new
    }
}

/// [`ensure`] through a worker's request sender (the watchers' redraws),
/// with the region layers: a drawing made by an older plugin has none. A
/// refusal is "already there".
pub fn ensure_sent(sender: &dyn ocs_plugin_api::host::PluginRequestSender, d: &Drawing, sent: &mut Sent) {
    use ocs_plugin_api::ipc::protocol::PluginRequest;
    let color_of = |layer: &str| crate::draw::LAYER_COLORS.iter().find(|(n, _)| *n == layer).map_or(7, |(_, c)| *c);
    let fixed = [LAYER_CORR_RGN, LAYER_CORR_RGN_LBL, LAYER_CORR_HATCH].map(|l| (l.to_owned(), color_of(l)));
    for (name, color) in fixed.iter().chain(&d.own_layers) {
        if sent.first(name) {
            let _ = sender.request(PluginRequest::AddLayer(LayerConfig { name: name.clone(), color: Some(Color::from_index(*color)), ..Default::default() }));
        }
    }
    for l in &d.linetypes {
        if let Some(op) = linetype_operation(*l).filter(|_| sent.first(&format!("linetype {}", l.name()))) {
            let _ = sender.request(PluginRequest::TableOperation { operation: op });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::corridor::Placed;
    use civil_engine::corridor_style::DisplayOverrides;
    use civil_engine::Point;

    /// A section at `station` on a west-to-east baseline along y = 0 (left
    /// is north): points (name, offset) at elevation 100.
    fn section(station: f64, points: &[(&str, f64)], gap_before: bool) -> CorridorSection {
        CorridorSection {
            station,
            grade: 100.0,
            placed: Placed { points: points.iter().map(|(n, o)| ((*n).to_owned(), *o, 0.0)).collect(), ..Default::default() },
            world: points.iter().map(|(_, o)| (Point::new(-*o, station), 100.0)).collect(),
            gap_before,
        }
    }

    fn style() -> DrawStyle {
        DrawStyle {
            styles: CorridorStyles::default(),
            known: vec!["EOP".into(), "CL".into()],
            display: Display::default(),
            regions: Vec::new(),
            assembly: "Basic".into(),
            text_height: 2.0,
            format: StationFormat::default(),
            hatch: HatchShow::default(),
            name: "Main Road".into(),
            legend: None,
        }
    }

    /// `road()` with a pavement (top, its own look) and a base under it
    /// (no look) on the right lane.
    fn paved() -> Vec<CorridorSection> {
        use civil_engine::corridor::{PlacedShape, ShapeLook};
        let mut r = road();
        for s in &mut r {
            s.placed.shapes.push(("Base".into(), "Base".into(), vec![(0.0, -0.1), (3.6, -0.1), (3.6, -0.3), (0.0, -0.3)]));
            s.placed.shape_info.push(PlacedShape { piece: "LaneR".into(), look: None, top: false });
            s.placed.shapes.push(("Pave".into(), "Pave1".into(), vec![(0.0, 0.0), (3.5, 0.0), (3.5, -0.1), (0.0, -0.1)]));
            s.placed.shape_info.push(PlacedShape { piece: "LaneR".into(), look: Some(ShapeLook { color: 252, pattern: None }), top: true });
        }
        r
    }

    /// F1.0 spike: drawing a whole corridor after a rebuild (the plugin's
    /// share of a region edit). Run with `--release -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn whole_corridor_drawing_time() {
        use civil_engine::alignment::build::{from_pis, Pi};
        use civil_engine::alignment::{Alignment, AlignmentData};
        use civil_engine::corridor::{build, Assembly, CorridorData, GroundAt, Targets};
        use civil_engine::profile::{ProfileData, Pvi, Source};
        use civil_engine::Point;
        for len in [2000.0, 5000.0] {
            let a = Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, len), None)]).unwrap(), ..Default::default() }).unwrap();
            let prof = ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(len, 100.0)], gaps: vec![], offset_of: None, superimposed_of: None };
            let d = CorridorData { name: "C".into(), alignment: "A".into(), profile: "FG".into(), assembly: "Road".into(), surface: Some("EG".into()), start: None, end: None, frequency: 10.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
            let g = |_: &civil_engine::section::SampleLine| vec![vec![(-60.0, 99.0), (60.0, 101.0)]];
            let secs = build(&a, &prof.profile().unwrap(), &[Assembly::basic("Road", 3.5, -2.0, 1.5, -4.0, 50.0, 33.0)], &d, Some(&g as GroundAt), &Targets::default()).unwrap();
            let t = std::time::Instant::now();
            let drawing = corridor_drawing(&secs, &style());
            println!("F1.0 drawing {len} m: {} sections, {} entities, {:.1} ms", secs.len(), drawing.entities.len(), t.elapsed().as_secs_f64() * 1000.0);
        }
    }

    #[test]
    fn plan_hatches_follow_the_choice_colour_and_order() {
        use ocs_plugin_api::host::codec::types::Transparency;
        let hatches = |show: HatchShow| {
            let mut st = style();
            st.hatch = show;
            let d = corridor_drawing(&paved(), &st);
            let first_line = d.entities.iter().position(|e| e.common().layer != LAYER_CORR_HATCH).unwrap();
            assert!(d.entities[first_line..].iter().all(|e| e.common().layer != LAYER_CORR_HATCH), "hatches come before the lines");
            d.entities
                .iter()
                .filter_map(|e| match e {
                    EntityType::Hatch(h) if h.common.layer == LAYER_CORR_HATCH => Some((h.common.color.clone(), h.common.transparency, h.common.layer.clone())),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let top = hatches(HatchShow::Top);
        assert_eq!(top.len(), 1, "only the pavement reaches the top");
        assert_eq!(top[0].0, Color::from_index(252), "the subassembly's colour");
        assert_eq!(top[0].1, transparency(HATCH_TRANSPARENCY));
        assert_eq!(top[0].2, LAYER_CORR_HATCH);
        let all = hatches(HatchShow::All);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].0, Color::from_index(crate::sview::material_color("Base")), "base first (under), in the palette");
        assert_eq!(all[1].0, Color::from_index(252));
        assert!(hatches(HatchShow::None).is_empty());
        assert_eq!(hatches(HatchShow::Custom(vec!["BASE".into()])).len(), 1);
        // Each hatch has its edge on the same layer.
        let mut st = style();
        st.hatch = HatchShow::All;
        let d = corridor_drawing(&paved(), &st);
        assert_eq!(on(&d, LAYER_CORR_HATCH).len(), 4);
        // No shapes: nothing on the layer.
        assert!(on(&corridor_drawing(&road(), &style()), LAYER_CORR_HATCH).is_empty());
    }

    const LANE: [(&str, f64); 5] = [("DL_L", -8.0), ("ETW_L", -3.5), ("CL", 0.0), ("ETW_R", 3.5), ("Odd_R", 6.0)];

    fn road() -> Vec<CorridorSection> {
        vec![section(0.0, &LANE, false), section(10.0, &LANE, false), section(20.0, &LANE, false)]
    }

    fn on<'a>(d: &'a Drawing, layer: &str) -> Vec<&'a EntityType> {
        d.entities.iter().filter(|e| e.common().layer == layer).collect()
    }

    /// Night hunt 6: a rebuild makes only the corridor's layers
    /// (`draw::ensure_layers_of` with [`layers`], then [`ensure`]) and
    /// finds its old drawing with one query of [`CORR_FAMILY`]. So every
    /// fixed layer must be one `ensure_layers_of` knows (it makes only
    /// those in `draw::LAYER_COLORS`) and one the family pattern matches,
    /// and whatever a drawing puts elsewhere must be in its `own_layers`.
    #[test]
    fn every_layer_a_corridor_draws_on_is_made_and_found_by_a_rebuild() {
        let prefix = CORR_FAMILY.trim_end_matches('*');
        for l in FIXED_LAYERS {
            assert!(crate::draw::LAYER_COLORS.iter().any(|(n, _)| *n == l), "{l} is not a layer ensure_layers_of makes");
            assert!(l.starts_with(prefix), "{l} is outside {CORR_FAMILY}");
        }
        let mut hatched = style();
        hatched.hatch = HatchShow::All;
        let mut own = style();
        own.styles.codes.insert("ETW".into(), civil_engine::corridor_style::CodeStyle { layer: Some("ROAD-EDGE".into()), ..Default::default() });
        let asked = layers(&own.styles);
        assert!(asked.iter().any(|l| l == "ROAD-EDGE"), "a code's own layer is one of the corridor's layers: {asked:?}");
        for (what, d) in [("plain", corridor_drawing(&road(), &style())), ("hatched", corridor_drawing(&paved(), &hatched)), ("own layer", corridor_drawing(&road(), &own))] {
            for e in &d.entities {
                let layer = e.common().layer.as_str();
                assert!(FIXED_LAYERS.contains(&layer) || d.own_layers.iter().any(|(n, _)| n == layer), "{what}: an entity on '{layer}', which a rebuild does not make");
            }
        }
        assert!(on(&corridor_drawing(&road(), &own), "ROAD-EDGE").len() == 2, "the code's lines are on its own layer");
    }

    #[test]
    fn feature_lines_take_their_codes_colour_layer_and_linetype() {
        let mut st = style();
        st.display = Display { regions: false, region_labels: false, sections: true };
        let d = corridor_drawing(&road(), &st);
        let feats = on(&d, LAYER_CORR_FEAT);
        assert_eq!(feats.len(), 5);
        let color = |i: usize| feats[i].common().color.clone();
        // DL green, ETW white, CL red and center, ETW white, unknown by layer.
        assert_eq!(color(0), Color::from_index(3));
        assert_eq!(color(1), Color::from_index(7));
        assert_eq!(color(2), Color::from_index(1));
        assert_eq!(feats[2].common().linetype, "CENTER");
        assert_eq!(feats[2].common().linetype_scale, LINETYPE_SCALE);
        assert_eq!(color(3), Color::from_index(7));
        let plain = Polyline3D::from_points(vec![]);
        assert_eq!(color(4), plain.common.color, "an unknown code stays by layer");
        assert_eq!(feats[4].common().linetype, plain.common.linetype);
        assert_eq!(d.linetypes, [Linetype::Center]);
        assert!(d.own_layers.is_empty());
        assert_eq!(on(&d, LAYER_CORR_SECT).len(), 3);
        assert_eq!(d.entities.len(), 8, "no region entities when both are off");

        // The user's own style: ETW on its own layer, dashed; DL hidden from view.
        st.styles.set_code("ETW", |c| {
            c.layer = Some("C-CORR-FEAT-ETW".into());
            c.linetype = Some(Linetype::Dashed);
            c.color = Some(COLOR_BYLAYER);
        });
        st.styles.set_code("dl", |c| c.visible = Some(false));
        st.display.sections = false;
        let d = corridor_drawing(&road(), &st);
        assert_eq!(on(&d, "C-CORR-FEAT-ETW").len(), 2);
        assert_eq!(on(&d, LAYER_CORR_FEAT).len(), 2, "CL and the unknown code; DL is off");
        assert!(on(&d, LAYER_CORR_SECT).is_empty());
        assert_eq!(d.own_layers, [("C-CORR-FEAT-ETW".to_owned(), OWN_LAYER_COLOR)]);
        assert_eq!(d.linetypes, [Linetype::Dashed, Linetype::Center]);
        assert_eq!(layers(&st.styles), ["C-CORR-FEAT", "C-CORR-SECT", "C-CORR-RGN", "C-CORR-RGN-LBL", "C-CORR-HATCH", "C-CORR-LEGD", "C-CORR-FEAT-ETW"]);
        assert_eq!(codes_of(&road(), &st.known), ["DL", "ETW", "CL", "Odd"]);
    }

    /// Palette indices as drawing colours.
    trait MapColors {
        fn map_colors(self) -> Vec<Color>;
    }
    impl MapColors for Vec<usize> {
        fn map_colors(self) -> Vec<Color> {
            self.into_iter().map(|i| rgb(civil_engine::region_color::PALETTE[i])).collect()
        }
    }

    #[test]
    fn the_label_is_one_line_with_number_assembly_stations_and_length() {
        let fmt = StationFormat::default();
        assert_eq!(region_label(2, "Basic Road", 120.0, 340.0, fmt), format!("R2 · Basic Road · {} → {} · 220 m", fmt.format(120.0), fmt.format(340.0)));
        assert_eq!(region_label(1, "A", 0.0, 12.5, fmt), format!("R1 · A · {} → {} · 12.5 m", fmt.format(0.0), fmt.format(12.5)));
        assert!(!region_label(1, "A", 0.0, 12.5, fmt).contains('\n'));
    }

    /// The boundary lines on the region layer (the region grips read them).
    fn rgn_lines(d: &Drawing) -> Vec<&EntityType> {
        on(d, LAYER_CORR_RGN).into_iter().filter(|e| matches!(e, EntityType::Line(_))).collect()
    }

    fn labels(d: &Drawing) -> Vec<&MText> {
        on(d, LAYER_CORR_RGN_LBL).into_iter().filter_map(|e| if let EntityType::MText(t) = e { Some(&**t) } else { None }).collect()
    }

    /// The label's box, as a text [`crate::draw::LabelSpace`] can keep.
    fn boxed(t: &MText) -> ocs_plugin_api::host::codec::entities::Text {
        let EntityType::Text(mut x) = crate::sview::text(t.value.clone(), (t.insertion_point.x, t.insertion_point.y), t.height, TextHorizontalAlignment::Center, TextVerticalAlignment::Middle, LAYER_CORR_RGN_LBL) else { panic!() };
        x.rotation = t.rotation;
        x
    }

    #[test]
    fn labels_of_short_regions_stand_beside_the_corridor_and_never_overlap() {
        // Five regions 1 m long with 2 m text: none fits inside its region.
        let sections: Vec<CorridorSection> = (0..=5).flat_map(|k| [section(f64::from(k), &LANE, false), section(f64::from(k), &LANE, false)]).collect();
        let mut st = style();
        st.regions = (0..5).map(|k| (f64::from(k), f64::from(k + 1), format!("Asm {}", k % 2))).collect();
        let d = corridor_drawing(&sections, &st);
        let found = labels(&d);
        assert_eq!(found.len(), 5, "none is left out");
        assert_eq!(found[0].value, "R1 · Asm 0", "the short form");
        let mut space = crate::draw::LabelSpace::default();
        for t in &found {
            assert!(space.keep(&boxed(t)), "'{}' overlaps a label before it", t.value);
            // Outside the corridor (8 m left, 6 m right of y = 0).
            assert!(t.insertion_point.y > 8.0 + 2.0 || t.insertion_point.y < -6.0 - 2.0, "{}", t.insertion_point.y);
            assert_eq!(t.background_fill_flags & 0x02, 0x02, "masked");
        }
        // Each has its leader from the corridor's edge.
        let leaders = on(&d, LAYER_CORR_RGN_LBL).into_iter().filter(|e| matches!(e, EntityType::Line(_))).count();
        assert_eq!(leaders, 5);
        // The text is in the contrast colour whatever the region's (A24);
        // the leaders keep the region's: same assembly, same colour, the
        // other assembly another.
        assert!(found.iter().all(|t| t.common.color == LABEL_CONTRAST));
        let leader: Vec<Color> = on(&d, LAYER_CORR_RGN_LBL).into_iter().filter(|e| matches!(e, EntityType::Line(_))).map(|e| e.common().color).collect();
        assert_eq!(leader[0], leader[2]);
        assert_ne!(leader[0], leader[1]);
        assert!(leader.iter().all(|c| *c != LABEL_CONTRAST));
        // Drawn above the tint: every label comes after every hatch of
        // the drawing, so no tint or plan hatch is laid over one.
        let last_hatch = d.entities.iter().rposition(|e| matches!(e, EntityType::Hatch(_))).expect("region tints");
        let first_label = d.entities.iter().position(|e| e.common().layer == LAYER_CORR_RGN_LBL).unwrap();
        assert!(first_label > last_hatch, "label {first_label} under hatch {last_hatch}");
    }

    fn line_ends(e: &EntityType) -> ([f64; 2], [f64; 2]) {
        let EntityType::Line(l) = e else { panic!("not a line") };
        ([l.start.x, l.start.y], [l.end.x, l.end.y])
    }

    /// The user's case: a corridor from station 100990.007 that a target
    /// widens to 10 m on the right, in two regions, one of them 28.8 m.
    #[test]
    fn a_widened_corridor_shows_each_region_at_a_glance() {
        let stations = [100_990.007, 101_090.0, 101_190.0, 101_280.0, 101_280.0, 101_308.82];
        let sections: Vec<CorridorSection> = stations.iter().map(|&s| section(s, &[("L", -0.5), ("CL", 0.0), ("R", 3.75), ("TARGET", 10.0)], false)).collect();
        let mut st = style();
        st.regions = vec![(100_990.007, 101_280.0, "L101".into()), (101_280.0, 101_308.82, "L101 Wide".into())];
        let d = corridor_drawing(&sections, &st);
        // A tint per region over the built width (to the target, not 3.75).
        let tints: Vec<_> = on(&d, LAYER_CORR_RGN).into_iter().filter_map(|e| if let EntityType::Hatch(h) = e { Some(h) } else { None }).collect();
        assert_eq!(tints.len(), 2);
        assert!(tints.iter().all(|h| h.common.transparency == transparency(REGION_TINT_TRANSPARENCY) && h.is_solid && h.is_associative));
        assert_ne!(tints[0].common.color, tints[1].common.color);
        // Boundaries: the shared one once; each a line and its bar, 10 m
        // right (y = -10) plus two text heights.
        let lines: Vec<_> = rgn_lines(&d).into_iter().map(line_ends).collect();
        assert_eq!(lines.len(), 3);
        assert!(lines.iter().all(|(a, b)| (a[1] - 4.5).abs() < 1e-9 && (b[1] + 14.0).abs() < 1e-9), "{lines:?}");
        let bars = on(&d, LAYER_CORR_RGN).into_iter().filter(|e| matches!(e, EntityType::LwPolyline(p) if p.constant_width > 0.0)).count();
        assert_eq!(bars, 3);
        // Both labels inside their region, mid-length, in the middle of
        // the built width, reading along the corridor; they do not overlap.
        let found = labels(&d);
        assert_eq!(found.len(), 2);
        let fmt = StationFormat::default();
        assert_eq!(found[0].value, region_label(1, "L101", 100_990.007, 101_280.0, fmt), "long enough for the long form");
        assert_eq!(found[1].value, "R2 · L101 Wide", "28.8 m: the short form");
        assert!((found[0].insertion_point.x - 101_135.0035).abs() < 1e-6 && (found[0].insertion_point.y + 4.75).abs() < 1e-9);
        assert!((found[1].insertion_point.x - 101_294.41).abs() < 1e-6 && (found[1].insertion_point.y + 4.75).abs() < 1e-9);
        assert!(found.iter().all(|t| t.rotation.abs() < 1e-9 && t.height == 2.0 && t.background_fill_flags & 0x02 != 0));
        let mut space = crate::draw::LabelSpace::default();
        assert!(found.iter().all(|t| space.keep(&boxed(t))));
        assert!(on(&d, LAYER_CORR_RGN_LBL).iter().all(|e| !matches!(e, EntityType::Line(_))), "no leader needed");
    }

    #[test]
    fn two_regions_with_a_gap_get_their_boundaries_and_labels() {
        let wide: [(&str, f64); 3] = [("ETW_L", -5.0), ("CL", 0.0), ("ETW_R", 7.0)];
        let sections = vec![
            section(0.0, &LANE, false),
            section(10.0, &LANE, false),
            section(20.0, &LANE, false),
            section(40.0, &wide, true),
            section(50.0, &wide, false),
        ];
        let mut st = style();
        st.regions = vec![(0.0, 20.0, "Basic".into()), (40.0, 60.0, "Wide Road".into())];
        let d = corridor_drawing(&sections, &st);
        let lines: Vec<_> = rgn_lines(&d).into_iter().map(line_ends).collect();
        // Left is north (+y); each line passes the outermost points by 2 h = 4.
        assert_eq!(lines, [
            ([0.0, 12.0], [0.0, -10.0]),
            ([20.0, 12.0], [20.0, -10.0]),
            ([40.0, 9.0], [40.0, -11.0]),
            ([50.0, 9.0], [50.0, -11.0]),
        ]);
        let found = labels(&d);
        assert_eq!(found.len(), 2);
        assert!(found[0].value.starts_with("R1 · Basic"), "{}", found[0].value);
        assert!(found[1].value.starts_with("R2 · Wide Road"), "{}", found[1].value);
        assert_eq!(found[0].height, 2.0);

        // A13: each region's lines are its assembly's colour; two
        // assemblies, two colours. A24: the label's text is in the
        // contrast colour, readable on its own region's tint.
        let colors = civil_engine::region_color::indices(&["Basic", "Wide Road"]).map_colors();
        let line_colors: Vec<Color> = rgn_lines(&d).into_iter().map(|e| e.common().color.clone()).collect();
        assert_eq!(line_colors, [colors[0].clone(), colors[0].clone(), colors[1].clone(), colors[1].clone()]);
        assert_eq!([found[0].common.color.clone(), found[1].common.color.clone()], [LABEL_CONTRAST, LABEL_CONTRAST]);
        assert_ne!(colors[0], colors[1]);

        // Boundaries off, labels on, and the other way round.
        st.display = DisplayOverrides { regions: Some(false), ..Default::default() }.apply(Display::default());
        let d = corridor_drawing(&sections, &st);
        assert_eq!((on(&d, LAYER_CORR_RGN).len(), labels(&d).len()), (0, 2));
        st.display = Display { regions: true, region_labels: false, sections: true };
        let d = corridor_drawing(&sections, &st);
        // Per region: its tint, two lines and two bars.
        assert_eq!((on(&d, LAYER_CORR_RGN).len(), rgn_lines(&d).len(), on(&d, LAYER_CORR_RGN_LBL).len()), (10, 4, 0));
    }

    #[test]
    fn regions_that_meet_share_a_line_and_no_regions_is_one() {
        // Two sections at station 20: the first region's end and the
        // second's start.
        let sections = vec![section(0.0, &LANE, false), section(20.0, &LANE, false), section(20.0, &LANE, false), section(30.0, &LANE, false)];
        let mut st = style();
        st.regions = vec![(0.0, 20.0, "A".into()), (20.0, 30.0, "B".into()), (500.0, 600.0, "Beyond".into())];
        let d = corridor_drawing(&sections, &st);
        assert_eq!(rgn_lines(&d).len(), 3, "0, 20 once, 30; nothing for the region with no stations");
        assert_eq!(labels(&d).len(), 2);
        // The shared line at 20 is the colour of the region starting there,
        // and so is its bar.
        let colors = civil_engine::region_color::indices(&["A", "B", "Beyond"]).map_colors();
        let line_colors: Vec<Color> = rgn_lines(&d).into_iter().map(|e| e.common().color.clone()).collect();
        assert_eq!(line_colors, [colors[0].clone(), colors[1].clone(), colors[1].clone()]);
        let bar_colors: Vec<Color> = on(&d, LAYER_CORR_RGN).into_iter().filter(|e| matches!(e, EntityType::LwPolyline(_))).map(|e| e.common().color.clone()).collect();
        assert_eq!(bar_colors, line_colors);

        st.regions.clear();
        let d = corridor_drawing(&sections, &st);
        assert_eq!(rgn_lines(&d).len(), 2);
        assert!(labels(&d)[0].value.starts_with("R1 · Basic"), "{}", labels(&d)[0].value);
        assert!(corridor_drawing(&[], &st).entities.is_empty());
    }

    #[test]
    fn a_label_never_reads_upside_down() {
        // A baseline heading south along x = 0: the label reads upwards.
        let south = |station: f64| CorridorSection {
            station,
            grade: 0.0,
            placed: Placed { points: vec![("A_L".into(), -4.0, 0.0), ("A_R".into(), 4.0, 0.0)], ..Default::default() },
            world: vec![(Point::new(-station, 4.0), 0.0), (Point::new(-station, -4.0), 0.0)],
            gap_before: false,
        };
        let d = corridor_drawing(&[south(0.0), south(100.0)], &style());
        let t = labels(&d)[0];
        assert!((t.rotation - std::f64::consts::FRAC_PI_2).abs() < 1e-9, "{}", t.rotation);
        assert!(t.insertion_point.x.abs() < 1e-9 && (t.insertion_point.y + 50.0).abs() < 1e-9);
        // Heading west along y = 0: turned round to read left to right.
        let west = |station: f64| CorridorSection {
            station,
            grade: 0.0,
            placed: Placed { points: vec![("A_L".into(), -4.0, 0.0), ("A_R".into(), 4.0, 0.0)], ..Default::default() },
            world: vec![(Point::new(-4.0, -station), 0.0), (Point::new(4.0, -station), 0.0)],
            gap_before: false,
        };
        let d = corridor_drawing(&[west(0.0), west(100.0)], &style());
        assert!(labels(&d)[0].rotation.abs() < 1e-9, "{}", labels(&d)[0].rotation);
    }
}
