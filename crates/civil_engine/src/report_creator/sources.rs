// SPDX-License-Identifier: GPL-3.0-or-later
//! The Report Creator's data sources: each turns project objects into a
//! [`RowSet`], typed rows under named, typed fields, that a template's
//! columns, filters, sort and groups read.
//!
//! The builders (`alignment_stations`, `corridor_points`, …) are headless
//! and take objects already loaded, so they are tested on small known
//! objects; [`load`] reads them from a project folder for a source and its
//! [`Params`].

use serde::{Deserialize, Serialize};

use crate::alignment::{Alignment, Element};
use crate::corridor::{CorridorData, CorridorSection};
use crate::masshaul::MassHaul;
use crate::names::find_named;
use crate::points::{shown_description, CogoPoint, DescKey, PointStore};
use crate::profile::{Profile, ProfileData, Source};
use crate::project::Project;
use crate::report::{Cell, ColKind};
use crate::report_sources::{groups_of, sections_in, stepped, Range};
use crate::section::{SampleLine, VolumeRow};
use crate::superelevation::{cross_slopes, CurveSuper, SuperelevationSettings};
use crate::surface::{Definition, SurfaceData, Tin, TinIndex};
use crate::Point;

/// How a field's or a column's values read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Text,
    /// A whole number.
    Int,
    /// A number with decimals.
    Number,
    /// A station, in the report's station format.
    Station,
    /// A fraction written as a percent (0.025 reads 2.500).
    Percent,
    /// An azimuth in radians, written as a quadrant bearing.
    Bearing,
    /// An angle in degrees, written d°mm'ss.s".
    Angle,
}

impl Format {
    pub const ALL: [Format; 7] = [Format::Text, Format::Int, Format::Number, Format::Station, Format::Percent, Format::Bearing, Format::Angle];

    pub fn label(self) -> &'static str {
        match self {
            Format::Text => "text",
            Format::Int => "whole number",
            Format::Number => "number",
            Format::Station => "station",
            Format::Percent => "%",
            Format::Bearing => "bearing",
            Format::Angle => "angle",
        }
    }

    /// Whether decimals mean anything for it.
    pub fn has_decimals(self) -> bool {
        matches!(self, Format::Number | Format::Station | Format::Percent)
    }

    /// The report column kind: `decimals`, and `unit` for a number.
    pub fn kind(self, decimals: u8, unit: Option<&str>) -> ColKind {
        match self {
            Format::Text => ColKind::Text,
            Format::Int => ColKind::Int,
            Format::Number => ColKind::num(decimals, unit.unwrap_or("")),
            Format::Station => ColKind::Station { decimals: Some(decimals) },
            Format::Percent => ColKind::Grade { decimals },
            Format::Bearing => ColKind::Bearing,
            Format::Angle => ColKind::Angle,
        }
    }
}

/// One field of a source: its name, how it reads by default, its unit.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub name: String,
    pub format: Format,
    pub decimals: u8,
    pub unit: Option<String>,
}

impl Field {
    pub fn new(name: &str, format: Format, decimals: u8, unit: Option<&str>) -> Self {
        Self { name: name.to_owned(), format, decimals, unit: unit.map(str::to_owned) }
    }
    fn text(name: &str) -> Self {
        Self::new(name, Format::Text, 0, None)
    }
    fn int(name: &str) -> Self {
        Self::new(name, Format::Int, 0, None)
    }
    fn m(name: &str) -> Self {
        Self::new(name, Format::Number, 3, Some("m"))
    }
    fn num(name: &str, decimals: u8, unit: &str) -> Self {
        Self::new(name, Format::Number, decimals, (!unit.is_empty()).then_some(unit))
    }
    fn sta(name: &str) -> Self {
        Self::new(name, Format::Station, 2, None)
    }
    fn pct(name: &str) -> Self {
        Self::new(name, Format::Percent, 3, None)
    }
}

/// A source's rows: the fields, then one row of cells per record, in
/// field order; header lines and notes for the report.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RowSet {
    pub fields: Vec<Field>,
    pub rows: Vec<Vec<Cell>>,
    /// (label, value) header lines: the object, the stations…
    pub header: Vec<(String, String)>,
    pub notes: Vec<String>,
}

/// The index of `name` in `names`, as [`crate::names::find_named`] finds a
/// typed name: exact, `_` read as a space, ignoring case, and last with
/// `_` read as a space on both sides (a template `hunt_ex Example 1` is
/// found from `hunt_ex_Example_1`, which the older three-step match missed).
pub fn find_name<S: AsRef<str>>(names: &[S], name: &str) -> Option<usize> {
    crate::names::find_named(names, name.trim())
}

impl RowSet {
    pub fn with(fields: Vec<Field>) -> Self {
        Self { fields, ..Default::default() }
    }

    /// The field named `name` (see [`find_name`]).
    pub fn field(&self, name: &str) -> Option<usize> {
        let names: Vec<&str> = self.fields.iter().map(|f| f.name.as_str()).collect();
        find_name(&names, name)
    }

    pub fn push(&mut self, mut row: Vec<Cell>) {
        row.resize(self.fields.len(), Cell::Empty);
        self.rows.push(row);
    }

    fn head(mut self, label: &str, value: impl Into<String>) -> Self {
        self.header.push((label.to_owned(), value.into()));
        self
    }
}

/// A Report Creator data source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    #[default]
    AlignmentStations,
    ProfileStations,
    CorridorPoints,
    CorridorLinks,
    SectionPoints,
    SampleVolumes,
    MassHaul,
    Points,
    Surfaces,
    Alignments,
    Profiles,
    Corridors,
    CurbReturns,
    HydraulicCalcs,
    RiverResults,
    PipeNetworkPipes,
    PipeNetworkStructures,
    RiverStructures,
    StormSewer,
    SanitarySewer,
    PipeQuantities,
    WaterNodes,
    WaterLinks,
    WaterFittings,
    FeatureLineVertices,
    FeatureGradings,
    Parcels,
    ParcelSegments,
    SurveyObservations,
    SurveyStations,
    UtilityConflicts,
    UtilityCrossings,
}

/// What a source's object is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectKind {
    None,
    Alignment,
    Corridor,
}

/// The parameters a source takes, for the window to show the right ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Param {
    /// From and to stations.
    Range,
    Step,
    /// The surface (corridor cut/fill, section points, volumes).
    Surface,
    /// The alignment points get stations and offsets from.
    Alignment,
    /// The sample line group, or the point group for points.
    Group,
    /// The corridor (volumes, mass haul).
    Corridor,
    /// Swell, shrink and free haul (mass haul).
    Haul,
}

impl SourceKind {
    pub const ALL: [SourceKind; 32] = [
        SourceKind::AlignmentStations,
        SourceKind::ProfileStations,
        SourceKind::CorridorPoints,
        SourceKind::CorridorLinks,
        SourceKind::SectionPoints,
        SourceKind::SampleVolumes,
        SourceKind::MassHaul,
        SourceKind::Points,
        SourceKind::Surfaces,
        SourceKind::Alignments,
        SourceKind::Profiles,
        SourceKind::Corridors,
        SourceKind::CurbReturns,
        SourceKind::HydraulicCalcs,
        SourceKind::RiverResults,
        SourceKind::PipeNetworkPipes,
        SourceKind::PipeNetworkStructures,
        SourceKind::RiverStructures,
        SourceKind::StormSewer,
        SourceKind::SanitarySewer,
        SourceKind::PipeQuantities,
        SourceKind::WaterNodes,
        SourceKind::WaterLinks,
        SourceKind::WaterFittings,
        SourceKind::FeatureLineVertices,
        SourceKind::FeatureGradings,
        SourceKind::Parcels,
        SourceKind::ParcelSegments,
        SourceKind::SurveyObservations,
        SourceKind::SurveyStations,
        SourceKind::UtilityConflicts,
        SourceKind::UtilityCrossings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SourceKind::AlignmentStations => "Alignment stations",
            SourceKind::ProfileStations => "Profile stations",
            SourceKind::CorridorPoints => "Corridor points",
            SourceKind::CorridorLinks => "Corridor links and shapes",
            SourceKind::SectionPoints => "Section points",
            SourceKind::SampleVolumes => "Sample line volumes",
            SourceKind::MassHaul => "Mass haul",
            SourceKind::Points => "COGO points",
            SourceKind::Surfaces => "Surfaces",
            SourceKind::Alignments => "Alignments",
            SourceKind::Profiles => "Profiles",
            SourceKind::Corridors => "Corridors",
            SourceKind::CurbReturns => "Curb returns",
            SourceKind::HydraulicCalcs => "Hydraulic calcs",
            SourceKind::RiverResults => "River results",
            SourceKind::PipeNetworkPipes => "Pipe network pipes",
            SourceKind::PipeNetworkStructures => "Pipe network structures",
            SourceKind::RiverStructures => "River structures",
            SourceKind::StormSewer => "Storm sewer design",
            SourceKind::SanitarySewer => "Sanitary sewer design",
            SourceKind::PipeQuantities => "Pipe network quantities",
            SourceKind::WaterNodes => "Water network nodes",
            SourceKind::WaterLinks => "Water network links",
            SourceKind::WaterFittings => "Water network fittings",
            SourceKind::FeatureLineVertices => "Feature line vertices",
            SourceKind::FeatureGradings => "Feature line gradings",
            SourceKind::Parcels => "Parcels",
            SourceKind::ParcelSegments => "Parcel segments",
            SourceKind::SurveyObservations => "Survey observations",
            SourceKind::SurveyStations => "Survey adjusted stations",
            SourceKind::UtilityConflicts => "Utility conflicts",
            SourceKind::UtilityCrossings => "Utility crossings",
        }
    }

    /// What one row is, for the window's hint.
    pub fn row_is(self) -> &'static str {
        match self {
            SourceKind::AlignmentStations => "one row per station, every STEP (default 10 m)",
            SourceKind::ProfileStations => "one row per station; every profile of the alignment gives an Elevation and a Grade field",
            SourceKind::CorridorPoints => "one row per corridor point code at each section",
            SourceKind::CorridorLinks => "one row per link and per shape at each section",
            SourceKind::SectionPoints => "one row per surface point along each sample line",
            SourceKind::SampleVolumes => "one row per sample line: end areas and average-end-area volumes",
            SourceKind::MassHaul => "one row per sample line: volumes and the mass ordinate",
            SourceKind::Points => "one row per COGO point",
            SourceKind::Surfaces => "one row per surface",
            SourceKind::Alignments => "one row per alignment",
            SourceKind::Profiles => "one row per profile",
            SourceKind::Corridors => "one row per corridor",
            SourceKind::CurbReturns => "one row per curb return (intersections) and cul-de-sac loop",
            SourceKind::HydraulicCalcs => "one row per saved hydraulics calculation (hydraulics/calcs/, RD_HYDROCALC)",
            SourceKind::RiverResults => "one row per cross section per flow profile of every computed river (RD_RIVERRUN)",
            SourceKind::PipeNetworkPipes => "one row per pipe of every computed pipe network (RD_PIPERUN)",
            SourceKind::PipeNetworkStructures => "one row per structure of every computed pipe network (RD_PIPERUN)",
            SourceKind::RiverStructures => "one row per culvert or weir per flow profile of every computed river (RD_RIVERRUN)",
            SourceKind::StormSewer => "one row per pipe of every pipe network computed with rational-method flows (RD_PIPEFLOW, RD_PIPERUN)",
            SourceKind::SanitarySewer => "one row per pipe of every pipe network computed with sanitary loads (RD_PIPEFLOW, RD_PIPERUN)",
            SourceKind::PipeQuantities => "one row per material and size of pipe, and per kind and size of structure, of every pipe network (computed or not)",
            SourceKind::WaterNodes => "one row per node of every water network run (RD_WATERRUN): elevation, demand, head, pressure in m and kPa, flags",
            SourceKind::WaterLinks => "one row per pipe, valve, PRV and pump of every water network run (RD_WATERRUN): size, length, C, flow, velocity, head loss, status",
            SourceKind::WaterFittings => "one row per fitting type and size of every water network (computed or not): tees, bends, valves, hydrants, air valves, drains",
            SourceKind::FeatureLineVertices => "one row per feature line point (PIs and elevation points): station, x, y, elevation and grade to the next (RD_FEATLINE)",
            SourceKind::FeatureGradings => "one row per feature-line grading: criteria and cut, fill and net volumes against its ground (RD_FEATGRADE)",
            SourceKind::Parcels => "one row per parcel: number, name, use, area, perimeter, frontage and centroid (RD_PARCEL)",
            SourceKind::ParcelSegments => "one row per parcel course from the north-west corner, clockwise: bearing and distance, or radius, length and delta (RD_PARCEL)",
            SourceKind::SurveyObservations => "one row per traverse observation: setup, backsight, target, role (course, closing, sideshot), readings, heights, horizontal distance and height difference (RD_TRAVERSE)",
            SourceKind::SurveyStations => "one row per adjusted traverse station and sideshot: coordinates, unadjusted coordinates, least squares standard deviations, method and precision (RD_TRAVADJUST)",
            SourceKind::UtilityConflicts => "one row per conflict of the last interference check (RD_CONFLICTS): type, networks, parts, station, location, measured and required distance, suggested fix",
            SourceKind::UtilityCrossings => "one row per crossing of two networks' pipes in the last interference check (RD_CONFLICTS), OK or not: both inverts, centres and outside diameters, angle, clear distance",
        }
    }

    pub fn object(self) -> ObjectKind {
        match self {
            SourceKind::AlignmentStations | SourceKind::ProfileStations | SourceKind::SectionPoints | SourceKind::SampleVolumes | SourceKind::MassHaul => ObjectKind::Alignment,
            SourceKind::CorridorPoints | SourceKind::CorridorLinks => ObjectKind::Corridor,
            _ => ObjectKind::None,
        }
    }

    pub fn params(self) -> &'static [Param] {
        match self {
            SourceKind::AlignmentStations | SourceKind::ProfileStations => &[Param::Range, Param::Step],
            SourceKind::CorridorPoints => &[Param::Range, Param::Step, Param::Surface],
            SourceKind::CorridorLinks => &[Param::Range, Param::Step],
            SourceKind::SectionPoints => &[Param::Range, Param::Group, Param::Surface],
            SourceKind::SampleVolumes => &[Param::Range, Param::Group, Param::Corridor, Param::Surface],
            SourceKind::MassHaul => &[Param::Group, Param::Corridor, Param::Surface, Param::Haul],
            SourceKind::Points => &[Param::Group, Param::Alignment],
            _ => &[],
        }
    }

    pub fn uses(self, p: Param) -> bool {
        self.params().contains(&p)
    }
}

/// A source's parameters, as a template saves them. Names may be typed
/// with `_` for spaces; a blank object takes the project's only one.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Params {
    /// The alignment or corridor the source reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<String>,
    /// Displayed stations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alignment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corridor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swell: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shrink: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freehaul: Option<f64>,
}

impl Params {
    pub fn range(&self) -> Range {
        Range { from: self.from, to: self.to, step: self.step }
    }
}

fn name_of(a: &Alignment) -> String {
    a.name.clone().unwrap_or_default()
}

fn opt_text(s: Option<&str>) -> Cell {
    s.filter(|t| !t.is_empty()).map_or(Cell::Empty, |t| Cell::Text(t.to_owned()))
}

// ── Builders ────────────────────────────────────────────────────────────

/// Every `step` (default 10 m) along the alignment within the range, both
/// ends included: station, plan point, bearing, the element there, its
/// radius (curves), the design speed and, with superelevation, the left
/// and right cross slopes.
pub fn alignment_stations(a: &Alignment, sup: Option<(&[CurveSuper], &SuperelevationSettings)>, range: &Range) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::sta("Station"),
        Field::m("Northing"),
        Field::m("Easting"),
        Field::new("Bearing", Format::Bearing, 0, None),
        Field::text("Element"),
        Field::m("Radius"),
        Field::num("Design Speed", 0, "km/h"),
        Field::pct("Super Left"),
        Field::pct("Super Right"),
    ]);
    let (lo, hi) = (a.internal_start(), a.station_to_internal(a.sta_end()));
    for s in stepped(a, range, lo, hi, 10.0) {
        let st = a.internal_to_station(s);
        let p = a.point_at_internal(s).ok();
        let dir = a.direction_at_station(st).ok().map(|d| d.1);
        let el = a.element_at_station(st);
        let radius = match el {
            Some(Element::Curve(c)) => Cell::Num(c.radius),
            _ => Cell::Empty,
        };
        let (l, rr) = match sup {
            Some((curves, set)) => {
                let (l, rr) = cross_slopes(curves, set, s);
                (Cell::Num(l / 100.0), Cell::Num(rr / 100.0))
            }
            None => (Cell::Empty, Cell::Empty),
        };
        r.push(vec![
            st.into(),
            p.map(|p| p.n).into(),
            p.map(|p| p.e).into(),
            dir.into(),
            el.map_or(Cell::Empty, |e| e.type_name().into()),
            radius,
            a.speed_at(s).into(),
            l,
            rr,
        ]);
    }
    if sup.is_none() {
        r.notes.push("The alignment has no superelevation (RD_SUPERELEV); Super Left and Super Right are empty.".into());
    }
    r.head("Alignment", name_of(a)).head("Stations", range.text(&Default::default()))
}

/// Every `step` (default 10 m) over the profiles' stations: each
/// profile's elevation and grade (empty off it), as `<name> Elevation`
/// and `<name> Grade` fields.
pub fn profile_stations(a: &Alignment, profiles: &[(String, Profile)], range: &Range) -> RowSet {
    let mut fields = vec![Field::sta("Station")];
    for (n, _) in profiles {
        fields.push(Field::m(&format!("{n} Elevation")));
        fields.push(Field::pct(&format!("{n} Grade")));
    }
    let mut r = RowSet::with(fields);
    if profiles.is_empty() {
        r.notes.push("The alignment has no profiles.".into());
        return r.head("Alignment", name_of(a));
    }
    let lo = profiles.iter().map(|(_, p)| p.start()).fold(f64::INFINITY, f64::min);
    let hi = profiles.iter().map(|(_, p)| p.end()).fold(f64::NEG_INFINITY, f64::max);
    for s in stepped(a, range, lo, hi, 10.0) {
        let mut row: Vec<Cell> = vec![a.internal_to_station(s).into()];
        for (_, p) in profiles {
            row.push(p.elevation_at(s).into());
            row.push(p.grade_at(s).into());
        }
        r.push(row);
    }
    r.head("Alignment", name_of(a)).head("Profiles", profiles.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", "))
}

/// Each point code at each section (left to right): offset, elevation,
/// plan point, and with a surface the ground there and the cut/fill to it
/// (elevation − ground: fill when positive).
pub fn corridor_points(a: &Alignment, sections: &[CorridorSection], ground: Option<&dyn Fn(Point) -> Option<f64>>, range: &Range) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::sta("Station"),
        Field::text("Code"),
        Field::m("Offset"),
        Field::m("Elevation"),
        Field::m("Northing"),
        Field::m("Easting"),
        Field::m("Ground"),
        Field::m("Cut/Fill"),
    ]);
    for s in sections_in(a, sections, range) {
        let mut pts: Vec<usize> = (0..s.placed.points.len()).collect();
        pts.sort_by(|&i, &j| s.placed.points[i].1.total_cmp(&s.placed.points[j].1));
        for i in pts {
            let (code, x, _) = &s.placed.points[i];
            let (p, z) = s.world[i];
            let g = ground.and_then(|f| f(p));
            r.push(vec![s.station.into(), s.placed.label(code).into(), (*x).into(), z.into(), p.n.into(), p.e.into(), g.into(), g.map(|g| z - g).into()]);
        }
    }
    r
}

fn shoelace(pts: &[(f64, f64)]) -> f64 {
    let n = pts.len();
    (0..n).map(|i| {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        a.0 * b.1 - b.0 * a.1
    })
    .sum::<f64>()
    .abs()
        / 2.0
}

/// Each link (code, length) and each shape (material, area, perimeter)
/// at each section.
pub fn corridor_links(a: &Alignment, sections: &[CorridorSection], range: &Range) -> RowSet {
    let mut r = RowSet::with(vec![Field::sta("Station"), Field::text("Kind"), Field::text("Code"), Field::text("Name"), Field::num("Area", 3, "m²"), Field::m("Length")]);
    for s in sections_in(a, sections, range) {
        let pl = &s.placed;
        for (k, &(p, q)) in pl.links.iter().enumerate() {
            let len = (pl.points[p].1 - pl.points[q].1).hypot(pl.points[p].2 - pl.points[q].2);
            let code = pl.link_codes.get(k).cloned().flatten();
            let name = format!("{} - {}", pl.points[p].0, pl.points[q].0);
            r.push(vec![s.station.into(), "Link".into(), opt_text(code.as_deref()), name.into(), Cell::Empty, len.into()]);
        }
        for (name, material, pts) in &pl.shapes {
            let per: f64 = (0..pts.len()).map(|i| {
                let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                (b.0 - a.0).hypot(b.1 - a.1)
            })
            .sum();
            r.push(vec![s.station.into(), "Shape".into(), material.clone().into(), name.clone().into(), shoelace(pts).into(), per.into()]);
        }
    }
    r
}

/// Each surface's section points along each sample line within the range:
/// station, surface, offset and elevation.
pub fn section_points(a: &Alignment, lines: &[SampleLine], surfaces: &[(&str, &Tin)], range: &Range) -> RowSet {
    let mut r = RowSet::with(vec![Field::sta("Station"), Field::text("Surface"), Field::m("Offset"), Field::m("Elevation")]);
    let lines: Vec<SampleLine> = lines.iter().filter(|l| range.holds(a, l.station)).cloned().collect();
    for (l, secs) in lines.iter().zip(crate::section::sections(&lines, surfaces)) {
        for (name, runs) in secs {
            for &(x, z) in runs.iter().flatten() {
                r.push(vec![l.station.into(), name.into(), x.into(), z.into()]);
            }
        }
    }
    r
}

/// Average-end-area rows (displayed stations): end areas, volumes since
/// the previous line, the running totals and the net ([`crate::section::net`]:
/// fill − cut, fill positive).
pub fn volumes(a: &Alignment, rows: &[VolumeRow], range: &Range) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::sta("Station"),
        Field::num("Cut Area", 3, "m²"),
        Field::num("Fill Area", 3, "m²"),
        Field::num("Cut Volume", 3, "m³"),
        Field::num("Fill Volume", 3, "m³"),
        Field::num("Cumulative Cut", 3, "m³"),
        Field::num("Cumulative Fill", 3, "m³"),
        Field::num("Cumulative Net", 3, "m³"),
    ]);
    for v in rows.iter().filter(|v| range.holds(a, v.station)) {
        r.push(vec![v.station.into(), v.cut_area.into(), v.fill_area.into(), v.cut.into(), v.fill.into(), v.cum_cut.into(), v.cum_fill.into(), crate::section::net(v.cum_cut, v.cum_fill).into()]);
    }
    r
}

/// The mass haul rows: volumes, adjusted volumes and the mass ordinate
/// (waste when positive), at displayed stations.
pub fn mass_haul(a: &Alignment, mh: &MassHaul) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::sta("Station"),
        Field::num("Cut Volume", 3, "m³"),
        Field::num("Fill Volume", 3, "m³"),
        Field::num("Adjusted Cut", 3, "m³"),
        Field::num("Adjusted Fill", 3, "m³"),
        Field::num("Mass Ordinate", 3, "m³"),
    ]);
    for m in &mh.rows {
        r.push(vec![a.internal_to_station(m.station).into(), m.cut.into(), m.fill.into(), m.adj_cut.into(), m.adj_fill.into(), m.mass.into()]);
    }
    r
}

/// The points: number, name, coordinates, raw and full description, the
/// groups each is in, and with an alignment its station and offset (empty
/// for a point beside no element).
pub fn points(store: &PointStore, keys: &[DescKey], pts: &[&CogoPoint], alignment: Option<&Alignment>) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::int("Point"),
        Field::text("Name"),
        Field::m("Northing"),
        Field::m("Easting"),
        Field::m("Elevation"),
        Field::text("Raw Description"),
        Field::text("Full Description"),
        Field::text("Groups"),
        Field::sta("Station"),
        Field::m("Offset"),
    ]);
    let groups = groups_of(store);
    for p in pts {
        let so = alignment.and_then(|a| a.station_offset(p.point()));
        r.push(vec![
            p.number.into(),
            opt_text(p.name.as_deref()),
            p.northing.into(),
            p.easting.into(),
            p.elevation.into(),
            opt_text(Some(&p.desc)),
            opt_text(Some(&shown_description(keys, &p.desc))),
            opt_text(groups.get(&p.number).map(|v| v.join(", ")).as_deref()),
            so.map(|v| v.0).into(),
            so.map(|v| v.1).into(),
        ]);
    }
    if let Some(a) = alignment {
        r.header.push(("Station/offset from".into(), name_of(a)));
    }
    r
}

fn definition_label(d: &Definition) -> &'static str {
    match d {
        Definition::Points { .. } => "Points",
        Definition::Tin => "TIN",
        Definition::Corridor { .. } => "Corridor",
        Definition::Grading { .. } => "Grading",
        Definition::Grid { .. } => "Grid",
        Definition::GridVolume { .. } => "Grid volume",
        Definition::TinVolume { .. } => "TIN volume",
    }
}

/// Every river's saved results, with whether they are out of date.
pub fn river_runs(p: &Project) -> Vec<(crate::hydraulics::river::RiverResults, bool)> {
    use crate::hydraulics::river;
    river::river_names(&p.dir)
        .into_iter()
        .filter_map(|n| {
            let r = river::load_results(&p.dir, &n)?;
            Some((r, river::out_of_date(p, &n).unwrap_or(true)))
        })
        .collect()
}

/// One row per cross section per profile of each river's saved results.
pub fn river_results(runs: &[(crate::hydraulics::river::RiverResults, bool)]) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("River"),
        Field::text("Profile"),
        Field::sta("Station"),
        Field::num("Q Total", 3, "m³/s"),
        Field::m("Min Ch El"),
        Field::m("WS Elev"),
        Field::m("Crit WS"),
        Field::m("EG Elev"),
        Field::num("EG Slope", 6, "m/m"),
        Field::num("Vel Chnl", 3, "m/s"),
        Field::num("Vel LOB", 3, "m/s"),
        Field::num("Vel ROB", 3, "m/s"),
        Field::num("Q LOB", 3, "m³/s"),
        Field::num("Q Channel", 3, "m³/s"),
        Field::num("Q ROB", 3, "m³/s"),
        Field::num("Flow Area", 3, "m²"),
        Field::m("Top Width"),
        Field::num("Froude", 3, ""),
        Field::num("Alpha", 3, ""),
        Field::m("Friction Loss"),
        Field::m("C&E Loss"),
        Field::m("Depth"),
        Field::text("Regime"),
        Field::text("Warnings"),
        Field::text("Status"),
    ]);
    for (res, stale) in runs {
        for pf in &res.profiles {
            for x in &pf.xs {
                r.push(vec![
                    res.river.clone().into(),
                    pf.name.clone().into(),
                    x.station.into(),
                    x.q.into(),
                    x.min_el.into(),
                    x.ws.into(),
                    x.crit_ws.into(),
                    x.egl.into(),
                    x.eg_slope.into(),
                    x.v_split[1].into(),
                    x.v_split[0].into(),
                    x.v_split[2].into(),
                    x.q_split[0].into(),
                    x.q_split[1].into(),
                    x.q_split[2].into(),
                    x.area.into(),
                    x.top_width.into(),
                    x.froude.into(),
                    x.alpha.into(),
                    x.friction_loss.into(),
                    x.ce_loss.into(),
                    (x.ws - x.min_el).into(),
                    if x.supercritical { "supercritical" } else { "subcritical" }.into(),
                    x.warnings.join(" ").into(),
                    if *stale { "out of date" } else { "current" }.into(),
                ]);
            }
        }
    }
    r
}

/// One row per culvert or weir per profile of each river's saved results.
pub fn river_structure_rows(runs: &[(crate::hydraulics::river::RiverResults, bool)]) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("River"),
        Field::text("Profile"),
        Field::text("Structure"),
        Field::text("Type"),
        Field::sta("Station"),
        Field::num("Q Total", 3, "m³/s"),
        Field::num("Q Structure", 3, "m³/s"),
        Field::num("Q Road", 3, "m³/s"),
        Field::m("Headwater EG"),
        Field::m("WS Upstream"),
        Field::m("Tailwater"),
        Field::text("Control"),
        Field::m("HW Inlet"),
        Field::m("HW Outlet"),
        Field::num("Barrel Velocity", 3, "m/s"),
        Field::num("Submergence", 3, ""),
        Field::text("Warnings"),
        Field::text("Status"),
    ]);
    for (res, stale) in runs {
        for pf in &res.profiles {
            for s in &pf.structures {
                r.push(vec![
                    res.river.clone().into(),
                    pf.name.clone().into(),
                    s.name.clone().into(),
                    s.kind.clone().into(),
                    s.station.into(),
                    s.q.into(),
                    s.q_structure.into(),
                    s.q_road.into(),
                    s.hw.into(),
                    s.ws_up.into(),
                    s.tw.into(),
                    s.control.clone().into(),
                    s.hw_inlet.into(),
                    s.hw_outlet.into(),
                    s.velocity.into(),
                    s.submergence.into(),
                    s.warnings.join(" ").into(),
                    if *stale { "out of date" } else { "current" }.into(),
                ]);
            }
        }
    }
    r
}

/// One row per pipe of the storm sewer design table of each network
/// computed with rational-method flows.
pub fn storm_rows(runs: &[(crate::hydraulics::pipecalc::NetResults, bool)]) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Network"),
        Field::text("Structure"),
        Field::text("Pipe"),
        Field::num("Area", 4, "ha"),
        Field::num("C", 3, ""),
        Field::num("CA", 4, "ha"),
        Field::num("Sum Area", 4, "ha"),
        Field::num("Sum CA", 4, "ha"),
        Field::num("Tc", 2, "min"),
        Field::num("Intensity", 1, "mm/h"),
        Field::num("Base Q", 4, "m³/s"),
        Field::num("Q", 4, "m³/s"),
        Field::text("Size"),
        Field::m("Length"),
        Field::num("Slope", 3, "%"),
        Field::num("Capacity", 4, "m³/s"),
        Field::num("Velocity", 3, "m/s"),
        Field::num("Travel Time", 2, "min"),
        Field::text("Status"),
    ]);
    for (res, stale) in runs {
        for s in &res.storm {
            r.push(vec![
                res.network.clone().into(),
                s.structure.clone().into(),
                s.pipe.clone().into(),
                s.area.into(),
                s.c.into(),
                s.ca.into(),
                s.sum_area.into(),
                s.sum_ca.into(),
                s.tc.into(),
                s.intensity.into(),
                s.base.into(),
                s.q.into(),
                s.size.clone().into(),
                s.length.into(),
                (s.slope * 100.0).into(),
                s.capacity.into(),
                s.velocity.into(),
                s.travel.into(),
                run_status(*stale).into(),
            ]);
        }
    }
    r
}

/// Every pipe network's saved results, with whether they are out of date.
pub fn pipe_runs(p: &Project) -> Vec<(crate::hydraulics::pipecalc::NetResults, bool)> {
    use crate::hydraulics::pipenet;
    pipenet::network_names(&p.dir)
        .into_iter()
        .filter_map(|n| {
            let r = pipenet::load_results(&p.dir, &n)?;
            Some((r, pipenet::out_of_date(p, &n).unwrap_or(true)))
        })
        .collect()
}

fn run_status(stale: bool) -> &'static str {
    if stale { "out of date" } else { "current" }
}

/// Every saved pipe network (computed or not).
pub fn pipe_nets(p: &Project) -> Vec<(String, crate::hydraulics::pipenet::PipeNetwork)> {
    use crate::hydraulics::pipenet;
    pipenet::network_names(&p.dir).into_iter().filter_map(|n| pipenet::load_network(&p.dir, &n).ok()).collect()
}

/// One row per node of each water network run (U2).
pub fn water_node_rows(runs: &[(crate::hydraulics::pipecalc::NetResults, bool)]) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Network"),
        Field::text("Scenario"),
        Field::text("Node"),
        Field::text("Fitting"),
        Field::text("Source"),
        Field::m("Elevation"),
        Field::num("Demand", 3, "l/s"),
        Field::m("Head"),
        Field::num("Pressure", 2, "m"),
        Field::num("Pressure kPa", 1, "kPa"),
        Field::text("Flags"),
        Field::text("Status"),
    ]);
    for (res, stale) in runs {
        let Some(w) = &res.water else { continue };
        for n in &w.nodes {
            r.push(vec![
                res.network.clone().into(),
                w.scenario.clone().into(),
                n.id.clone().into(),
                n.fitting.clone().into(),
                n.source.clone().into(),
                n.elevation.into(),
                (n.demand * 1000.0).into(),
                n.head.into(),
                n.pressure.into(),
                n.kpa().into(),
                n.flags.join("; ").into(),
                run_status(*stale).into(),
            ]);
        }
    }
    r
}

/// One row per link (pipe, valve, PRV, pump) of each water network run.
pub fn water_link_rows(runs: &[(crate::hydraulics::pipecalc::NetResults, bool)]) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Network"),
        Field::text("Link"),
        Field::text("Kind"),
        Field::text("From"),
        Field::text("To"),
        Field::text("Size"),
        Field::num("D", 0, "mm"),
        Field::text("Material"),
        Field::m("Length"),
        Field::num("C", 0, ""),
        Field::num("Q", 3, "l/s"),
        Field::num("Velocity", 3, "m/s"),
        Field::num("Headloss", 3, "m"),
        Field::num("Headloss per km", 3, "m/km"),
        Field::text("State"),
        Field::text("Flags"),
        Field::text("Status"),
    ]);
    for (res, stale) in runs {
        let Some(w) = &res.water else { continue };
        for l in &w.links {
            r.push(vec![
                res.network.clone().into(),
                l.id.clone().into(),
                l.kind.clone().into(),
                l.from.clone().into(),
                l.to.clone().into(),
                l.size.clone().into(),
                (l.d * 1000.0).into(),
                l.material.clone().into(),
                l.length.into(),
                l.c.into(),
                (if l.q.abs() < 1e-6 { 0.0 } else { l.q * 1000.0 }).into(),
                l.v.into(),
                l.headloss.into(),
                l.per_km.into(),
                l.status.clone().into(),
                l.flags.join("; ").into(),
                run_status(*stale).into(),
            ]);
        }
    }
    r
}

/// One row per fitting type and size of each water network.
pub fn water_fitting_rows(nets: &[(String, crate::hydraulics::pipenet::PipeNetwork)]) -> RowSet {
    let mut r = RowSet::with(vec![Field::text("Network"), Field::text("Item"), Field::text("Size"), Field::num("Count", 0, ""), Field::text("Where")]);
    for (name, net) in nets.iter().filter(|(_, n)| !n.kind.gravity()) {
        for f in crate::hydraulics::waternet::fittings_list(net) {
            r.push(vec![name.clone().into(), f.item.into(), f.size.into(), f.count.into(), f.at.join(", ").into()]);
        }
    }
    r
}

/// One row per pipe of each network's saved sanitary design table (U1).
pub fn sanitary_rows(runs: &[(crate::hydraulics::pipecalc::NetResults, bool)]) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Network"),
        Field::text("Structure"),
        Field::text("Pipe"),
        Field::num("Population", 0, ""),
        Field::num("Sum Population", 0, ""),
        Field::num("Sum Units", 0, ""),
        Field::num("Qavg", 3, "l/s"),
        Field::num("Peak Factor", 3, ""),
        Field::num("Qpeak", 3, "l/s"),
        Field::num("Qmin", 3, "l/s"),
        Field::num("Infiltration", 3, "l/s"),
        Field::num("Illicit Inflow", 3, "l/s"),
        Field::num("Qdesign", 3, "l/s"),
        Field::text("Size"),
        Field::m("Length"),
        Field::num("Slope", 3, "%"),
        Field::num("Velocity", 3, "m/s"),
        Field::num("d/D", 3, ""),
        Field::text("Status"),
    ]);
    for (res, stale) in runs {
        for s in &res.sanitary {
            r.push(vec![
                res.network.clone().into(),
                s.structure.clone().into(),
                s.pipe.clone().into(),
                s.population.into(),
                s.sum_population.into(),
                s.sum_units.into(),
                s.q_avg.into(),
                s.peak.into(),
                s.q_peak.into(),
                s.q_min.into(),
                s.q_infil.into(),
                s.q_illicit.into(),
                s.q_design.into(),
                s.size.clone().into(),
                s.length.into(),
                (s.slope * 100.0).into(),
                s.velocity.into(),
                s.fill.into(),
                run_status(*stale).into(),
            ]);
        }
    }
    r
}

/// The saved interference check with whether it is out of date (U3).
pub fn conflict_set(p: &Project) -> Option<(crate::hydraulics::interference::ConflictSet, bool)> {
    use crate::hydraulics::interference;
    let s = interference::load_conflicts(&p.dir)?;
    Some((s, interference::out_of_date(p).unwrap_or(true)))
}

fn stale_note(r: &mut RowSet, s: Option<&(crate::hydraulics::interference::ConflictSet, bool)>) {
    match s {
        None => r.notes.push("No interference check yet (RD_CONFLICTS)".into()),
        Some((_, true)) => r.notes.push("OUT OF DATE: a network, the surface or the rules changed since; run the check again (RD_CONFLICTS)".into()),
        _ => {}
    }
}

/// One row per conflict of the saved interference check (U3).
pub fn conflict_rows(s: Option<&(crate::hydraulics::interference::ConflictSet, bool)>) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Id"),
        Field::text("Type"),
        Field::text("What"),
        Field::text("Networks"),
        Field::text("Part A"),
        Field::text("Part B"),
        Field::m("OD A"),
        Field::m("OD B"),
        Field::sta("Station"),
        Field::m("Offset"),
        Field::m("X"),
        Field::m("Y"),
        Field::m("Z"),
        Field::text("Direction"),
        Field::m("Measured"),
        Field::m("Required"),
        Field::text("Fix"),
    ]);
    stale_note(&mut r, s);
    for c in s.map(|s| s.0.conflicts.as_slice()).unwrap_or_default() {
        r.push(vec![
            c.id.clone().into(),
            c.kind.word().into(),
            c.what.clone().into(),
            c.networks().into(),
            c.a.label().into(),
            c.b.as_ref().map_or(Cell::Empty, |b| b.label().into()),
            c.a.od.into(),
            c.b.as_ref().map(|b| b.od).into(),
            c.station.into(),
            c.offset.into(),
            c.x.into(),
            c.y.into(),
            c.z.into(),
            c.direction.clone().into(),
            c.measured.into(),
            c.required.into(),
            c.fix.text.clone().into(),
        ]);
    }
    r
}

/// One row per crossing of the saved interference check (U3).
pub fn crossing_rows(s: Option<&(crate::hydraulics::interference::ConflictSet, bool)>) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Network A"),
        Field::text("Pipe A"),
        Field::m("OD A"),
        Field::m("Invert A"),
        Field::m("Centre A"),
        Field::text("Network B"),
        Field::text("Pipe B"),
        Field::m("OD B"),
        Field::m("Invert B"),
        Field::m("Centre B"),
        Field::sta("Station"),
        Field::m("X"),
        Field::m("Y"),
        Field::num("Angle", 1, "°"),
        Field::m("Clear"),
        Field::m("Required"),
        Field::text("Status"),
    ]);
    stale_note(&mut r, s);
    for c in s.map(|s| s.0.crossings.as_slice()).unwrap_or_default() {
        r.push(vec![
            c.a.network.clone().into(),
            c.a.id.clone().into(),
            c.a.od.into(),
            c.inv_a.into(),
            c.a.z.into(),
            c.b.network.clone().into(),
            c.b.id.clone().into(),
            c.b.od.into(),
            c.inv_b.into(),
            c.b.z.into(),
            c.station.into(),
            c.x.into(),
            c.y.into(),
            c.angle.into(),
            c.clear.into(),
            c.required.into(),
            if c.ok { "OK".to_owned() } else { format!("conflict {}", c.conflict) }.into(),
        ]);
    }
    r
}

/// One row per pipe material and size, and per structure kind and size,
/// of each network (U1 quantities).
pub fn quantity_rows(nets: &[(String, crate::hydraulics::pipenet::PipeNetwork)]) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Network"),
        Field::text("Kind"),
        Field::text("Part"),
        Field::text("Material or Kind"),
        Field::text("Size"),
        Field::num("Inside", 0, "mm"),
        Field::num("Outside", 0, "mm"),
        Field::num("Count", 0, ""),
        Field::m("Length"),
        Field::m("Total Depth"),
    ]);
    for (name, net) in nets {
        let (pipes, structs) = crate::hydraulics::pipe_out::quantities(net);
        for q in pipes {
            r.push(vec![name.clone().into(), net.kind.label().into(), "pipe".into(), q.material.into(), q.size.into(), (q.inside * 1000.0).into(), (q.outside * 1000.0).into(), q.count.into(), q.length.into(), None::<f64>.into()]);
        }
        for q in structs {
            r.push(vec![name.clone().into(), net.kind.label().into(), "structure".into(), q.kind.into(), format!("{:.2} m", q.size).into(), (q.size * 1000.0).into(), (q.outside * 1000.0).into(), q.count.into(), None::<f64>.into(), q.depth.into()]);
        }
    }
    r
}

/// One row per pipe of each network's saved results.
pub fn pipe_rows(runs: &[(crate::hydraulics::pipecalc::NetResults, bool)]) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Network"),
        Field::text("Kind"),
        Field::text("Pipe"),
        Field::text("From"),
        Field::text("To"),
        Field::text("Size"),
        Field::m("Rise"),
        Field::num("Inside Diameter", 0, "mm"),
        Field::num("Outside Diameter", 0, "mm"),
        Field::text("Material"),
        Field::num("Manning n", 4, ""),
        Field::m("Length"),
        Field::num("Slope", 3, "%"),
        Field::m("Invert Up"),
        Field::m("Invert Down"),
        Field::m("Cover Up"),
        Field::m("Cover Down"),
        Field::num("Q", 4, "m³/s"),
        Field::num("Q Full", 4, "m³/s"),
        Field::num("Q/Qfull", 3, ""),
        Field::m("Normal Depth"),
        Field::m("Critical Depth"),
        Field::num("Velocity", 3, "m/s"),
        Field::num("Froude", 3, ""),
        Field::m("HGL Up"),
        Field::m("HGL Down"),
        Field::m("EGL Up"),
        Field::m("EGL Down"),
        Field::text("Surcharged"),
        Field::text("Flags"),
        Field::text("Status"),
    ]);
    for (res, stale) in runs {
        for x in &res.pipes {
            r.push(vec![
                res.network.clone().into(),
                res.kind.label().into(),
                x.id.clone().into(),
                x.from.clone().into(),
                x.to.clone().into(),
                x.size.clone().into(),
                x.rise.into(),
                (x.rise * 1000.0).into(),
                (crate::hydraulics::pipe_out::outside(x) * 1000.0).into(),
                x.material.clone().into(),
                x.n.into(),
                x.length.into(),
                (x.slope * 100.0).into(),
                x.inv_up.into(),
                x.inv_dn.into(),
                x.cover_up.into(),
                x.cover_dn.into(),
                x.q.into(),
                x.q_full.into(),
                x.q_ratio.into(),
                x.normal_depth.into(),
                x.critical_depth.into(),
                x.velocity.into(),
                x.froude.into(),
                x.hgl_up.into(),
                x.hgl_dn.into(),
                x.egl_up.into(),
                x.egl_dn.into(),
                if x.surcharged { "yes" } else { "no" }.into(),
                x.flags.join("; ").into(),
                run_status(*stale).into(),
            ]);
        }
    }
    r
}

/// One row per structure of each network's saved results.
pub fn structure_rows(runs: &[(crate::hydraulics::pipecalc::NetResults, bool)]) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Network"),
        Field::text("Structure"),
        Field::text("Kind"),
        Field::m("Easting"),
        Field::m("Northing"),
        Field::m("Rim"),
        Field::m("Invert In"),
        Field::m("Invert Out"),
        Field::m("Floor"),
        Field::m("Depth"),
        Field::num("Q", 4, "m³/s"),
        Field::m("HGL"),
        Field::m("EGL"),
        Field::num("K", 2, ""),
        Field::m("Loss"),
        Field::text("Flags"),
        Field::text("Status"),
    ]);
    for (res, stale) in runs {
        for x in &res.structures {
            r.push(vec![
                res.network.clone().into(),
                x.id.clone().into(),
                x.kind.clone().into(),
                x.x.into(),
                x.y.into(),
                x.rim.into(),
                x.inv_in.into(),
                x.inv_out.into(),
                x.bottom.into(),
                x.depth.into(),
                x.q.into(),
                x.hgl.into(),
                x.egl.into(),
                x.k.into(),
                x.loss.into(),
                x.flags.join("; ").into(),
                run_status(*stale).into(),
            ]);
        }
    }
    r
}

/// One row per surface: its kind, vertex and triangle counts, lowest,
/// highest and mean vertex elevation, and its plan and 3D areas.
/// One row per saved hydraulics calculation: what it is and its main
/// results (a calculation with no result says why under Problem).
pub fn hydraulic_calcs(list: &[crate::hydraulics::calc_out::CalcSummary]) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Name"),
        Field::text("Calculation"),
        Field::text("Section"),
        Field::num("Discharge", 4, "m³/s"),
        Field::num("Manning n", 4, ""),
        Field::num("Slope", 6, "m/m"),
        Field::m("Depth"),
        Field::m("Normal Depth"),
        Field::m("Critical Depth"),
        Field::num("Area", 4, "m²"),
        Field::num("Velocity", 4, "m/s"),
        Field::num("Froude", 4, ""),
        Field::m("Specific Energy"),
        Field::text("Regime"),
        Field::text("Problem"),
    ]);
    for s in list {
        let Some(c) = &s.calc else {
            let mut row = vec![s.name.clone().into()];
            row.extend(std::iter::repeat_n(Cell::Empty, 13));
            row.push(s.out.clone().err().unwrap_or_default().into());
            r.push(row);
            continue;
        };
        let mut row: Vec<Cell> = vec![s.name.clone().into(), c.kind.label().into(), c.section_text().into(), c.q.into(), c.n.into(), c.s.into()];
        match &s.out {
            Ok(o) => {
                row.push(crate::hydraulics::calc_out::main_depth(c, o).into());
                for k in ["yn", "yc", "A", "V", "Fr", "E"] {
                    row.push(o.value(k).into());
                }
                row.push(opt_text(o.text("regime").as_deref()));
                row.push(Cell::Empty);
            }
            Err(e) => {
                row.extend(std::iter::repeat_n(Cell::Empty, 8));
                row.push(e.clone().into());
            }
        }
        r.push(row);
    }
    r
}

pub fn surfaces(list: &[SurfaceData]) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Name"),
        Field::text("Kind"),
        Field::text("Description"),
        Field::int("Points"),
        Field::int("Triangles"),
        Field::m("Minimum Elevation"),
        Field::m("Maximum Elevation"),
        Field::m("Mean Elevation"),
        Field::num("2D Area", 3, "m²"),
        Field::num("3D Area", 3, "m²"),
    ]);
    for s in list {
        let t = &s.tin;
        let zs: Vec<f64> = t.vertices.iter().map(|v| v[2]).collect();
        let (mut a2, mut a3) = (0.0, 0.0);
        for tri in &t.triangles {
            let [p, q, w] = tri.map(|i| t.vertices[i as usize]);
            let (u, v) = ([q[0] - p[0], q[1] - p[1], q[2] - p[2]], [w[0] - p[0], w[1] - p[1], w[2] - p[2]]);
            let c = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            a2 += c[2].abs() / 2.0;
            a3 += (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt() / 2.0;
        }
        let mean = (!zs.is_empty()).then(|| zs.iter().sum::<f64>() / zs.len() as f64);
        r.push(vec![
            s.name.clone().into(),
            definition_label(&s.definition).into(),
            opt_text(s.desc.as_deref()),
            t.vertices.len().into(),
            t.triangles.len().into(),
            zs.iter().copied().reduce(f64::min).into(),
            zs.iter().copied().reduce(f64::max).into(),
            mean.into(),
            a2.into(),
            a3.into(),
        ]);
    }
    r
}

/// One row per alignment (with its number of profiles): kind, stations,
/// length, element counts and the smallest curve radius.
pub fn alignments(list: &[(Alignment, usize)]) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Name"),
        Field::text("Kind"),
        Field::text("Description"),
        Field::sta("Start Station"),
        Field::sta("End Station"),
        Field::m("Length"),
        Field::int("Elements"),
        Field::int("Lines"),
        Field::int("Curves"),
        Field::int("Spirals"),
        Field::m("Minimum Radius"),
        Field::int("Profiles"),
    ]);
    for (a, profiles) in list {
        let count = |k: &str| a.elements.iter().filter(|e| e.type_name() == k).count();
        let min_r = a.elements.iter().filter_map(|e| if let Element::Curve(c) = e { Some(c.radius) } else { None }).reduce(f64::min);
        r.push(vec![
            name_of(a).into(),
            a.kind.label().into(),
            opt_text(a.desc.as_deref()),
            a.sta_start.into(),
            a.sta_end().into(),
            a.length.into(),
            a.elements.len().into(),
            count("Line").into(),
            count("Curve").into(),
            count("Spiral").into(),
            min_r.into(),
            (*profiles).into(),
        ]);
    }
    r
}

/// One row per profile: its alignment, kind (and surface), displayed
/// start and end stations, length, PVI count, lowest and highest
/// elevation (sampled every metre) and its steepest tangent grade.
pub fn profiles(list: &[(&Alignment, &ProfileData)]) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Alignment"),
        Field::text("Profile"),
        Field::text("Kind"),
        Field::text("Surface"),
        Field::sta("Start Station"),
        Field::sta("End Station"),
        Field::m("Length"),
        Field::int("PVIs"),
        Field::m("Minimum Elevation"),
        Field::m("Maximum Elevation"),
        Field::pct("Steepest Grade"),
    ]);
    for (a, d) in list {
        let (kind, surf) = match &d.source {
            Source::Layout => ("Layout", None),
            Source::Surface { surface, .. } => ("Surface", Some(surface.as_str())),
        };
        let p = d.profile().ok();
        let zs: Vec<f64> = p.as_ref().map(|p| p.polylines(1.0).into_iter().flatten().map(|v| v.1).collect()).unwrap_or_default();
        let steep = d.pvis.windows(2).filter(|w| w[1].station - w[0].station > 1e-9).map(|w| (w[1].elevation - w[0].elevation) / (w[1].station - w[0].station)).max_by(|x, y| x.abs().total_cmp(&y.abs()));
        let (s0, s1) = p.as_ref().map_or((None, None), |p| (Some(a.internal_to_station(p.start())), Some(a.internal_to_station(p.end()))));
        r.push(vec![
            d.alignment.clone().into(),
            d.name.clone().into(),
            kind.into(),
            opt_text(surf),
            s0.into(),
            s1.into(),
            p.as_ref().map(|p| p.end() - p.start()).into(),
            d.pvis.len().into(),
            zs.iter().copied().reduce(f64::min).into(),
            zs.iter().copied().reduce(f64::max).into(),
            steep.into(),
        ]);
    }
    r
}

/// One row per corridor: baseline, assembly, target, extent, length, the
/// number of regions and every assembly they use.
pub fn corridors(list: &[(&CorridorData, Option<&Alignment>)]) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Name"),
        Field::text("Alignment"),
        Field::text("Profile"),
        Field::text("Assembly"),
        Field::text("Target Surface"),
        Field::sta("Start Station"),
        Field::sta("End Station"),
        Field::m("Length"),
        Field::int("Regions"),
        Field::text("Assemblies"),
        Field::m("Frequency"),
    ]);
    for (c, a) in list {
        let regions = a.map(|a| c.effective_regions(a)).unwrap_or_default();
        let (s0, s1) = (regions.first().map(|g| g.start), regions.last().map(|g| g.end));
        let len = a.and_then(|a| Some(a.station_to_internal(s1?) - a.station_to_internal(s0?)));
        let mut used: Vec<String> = Vec::new();
        for g in &regions {
            if !used.iter().any(|u| u.eq_ignore_ascii_case(&g.assembly)) {
                used.push(g.assembly.clone());
            }
        }
        r.push(vec![
            c.name.clone().into(),
            c.alignment.clone().into(),
            c.profile.clone().into(),
            c.assembly.clone().into(),
            opt_text(c.surface.as_deref()),
            s0.into(),
            s1.into(),
            len.into(),
            regions.len().into(),
            used.join(", ").into(),
            c.frequency.into(),
        ]);
    }
    r
}

// ── Loading from a project ──────────────────────────────────────────────

fn alignment_of(p: &Project, name: Option<&str>) -> Result<Alignment, String> {
    let data = match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => p.alignment(n)?,
        None => {
            let mut all = p.alignments();
            match all.len() {
                1 => all.remove(0),
                0 => return Err(format!("Project '{}' has no alignments", p.name)),
                _ => return Err(format!("Pick the alignment: {}", all.iter().filter_map(|d| d.name.clone()).collect::<Vec<_>>().join(", "))),
            }
        }
    };
    let n = data.name.clone().unwrap_or_default();
    Alignment::new(&data).map_err(|e| format!("{n}: {e}"))
}

fn corridor_of(p: &Project, name: Option<&str>, on: Option<&str>) -> Result<CorridorData, String> {
    let mut all: Vec<CorridorData> = p.corridors().into_iter().filter(|c| on.is_none_or(|a| c.alignment.eq_ignore_ascii_case(a))).collect();
    let names: Vec<String> = all.iter().map(|c| c.name.clone()).collect();
    match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => find_named(&names, n).map(|i| all.swap_remove(i)).ok_or_else(|| format!("No corridor '{}' ({})", n.replace('_', " "), names.join(", "))),
        None => match all.len() {
            1 => Ok(all.remove(0)),
            0 => Err(match on {
                Some(a) => format!("'{a}' has no corridor (RD_CORRIDOR)"),
                None => format!("Project '{}' has no corridors (RD_CORRIDOR)", p.name),
            }),
            _ => Err(format!("Pick the corridor: {}", names.join(", "))),
        },
    }
}

fn surface_of(p: &Project, surfaces: &[SurfaceData], name: &str) -> Result<usize, String> {
    let names: Vec<&str> = surfaces.iter().map(|s| s.name.as_str()).collect();
    find_named(&names, name).ok_or_else(|| format!("No surface '{}' in project '{}' ({})", name.replace('_', " "), p.name, names.join(", ")))
}

fn sample_group_of(p: &Project, alignment: &str, name: Option<&str>) -> Result<crate::section::SampleLines, String> {
    let mut groups = p.sample_groups(alignment);
    let names: Vec<String> = groups.iter().map(|g| g.name.clone()).collect();
    match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => find_named(&names, n).map(|i| groups.swap_remove(i)).ok_or_else(|| format!("'{alignment}' has no sample line group '{}'", n.replace('_', " "))),
        None => match groups.len() {
            1 => Ok(groups.remove(0)),
            0 => Err(format!("'{alignment}' has no sample lines (RD_SAMPLELINES)")),
            _ => Err(format!("Pick the sample line group: {}", names.join(", "))),
        },
    }
}

fn sections_of(p: &Project, c: &CorridorData) -> Result<(Alignment, Vec<CorridorSection>), String> {
    let a = alignment_of(p, Some(&c.alignment))?;
    let surfaces = p.surfaces();
    let sections = p.corridor_inputs(c, &surfaces)?.build(&a, c)?;
    Ok((a, sections))
}

/// The volume rows of a sample line group against a corridor's datum
/// (subgrade) and a surface (the corridor's target by default), as
/// RD_VOLUMES computes them; displayed stations, internal stations for the
/// mass haul, and notes on lines left out.
pub fn volume_rows(p: &Project, a: &Alignment, params: &Params) -> Result<(Vec<VolumeRow>, Vec<f64>, Vec<String>, Vec<(String, String)>), String> {
    use crate::section::{area_between, average_end_area};
    let an = name_of(a);
    let g = sample_group_of(p, &an, params.group.as_deref())?;
    let c = corridor_of(p, params.corridor.as_deref(), Some(&an))?;
    let surfaces = p.surfaces();
    let eg = match params.surface.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(n) => surface_of(p, &surfaces, n)?,
        None => {
            let t = c.surface.as_deref().ok_or("Pick the existing ground surface (the corridor has no target)")?;
            surface_of(p, &surfaces, t)?
        }
    };
    let eg = &surfaces[eg];
    let inp = p.corridor_inputs(&c, &surfaces)?;
    let ground = inp.surface.as_ref().map(crate::corridor_inputs::ground_of);
    let idx = TinIndex::new(&eg.tin);
    let tg = inp.targets();
    let glines = g.lines(a).map_err(|e| e.to_string())?;
    let mut areas = Vec::new();
    let mut notes = Vec::new();
    inp.with_slots(|slotted, slines| -> Result<(), String> {
        for l in &glines {
            let gfn = ground.as_ref().map(|f| f as crate::corridor::GroundAt);
            let Some(sec) = crate::corridor::section_slotted(a, &inp.profile, slotted, &c, l.station, gfn, &tg, slines).map_err(|e| e.to_string())? else {
                notes.push(format!("Sample line at {:.2} has no section on corridor '{}' and is left out.", l.station, c.name));
                continue;
            };
            let design = vec![crate::corridor::datum_line(&sec)];
            let eg_runs = l.section(&idx);
            areas.push((a.station_to_internal(l.station), area_between(&eg_runs, &design), area_between(&design, &eg_runs)));
        }
        Ok(())
    })?;
    let mut rows = average_end_area(&areas);
    let internal: Vec<f64> = rows.iter().map(|r| r.station).collect();
    for r in &mut rows {
        r.station = a.internal_to_station(r.station);
    }
    let header = vec![("Sample lines".to_owned(), g.name.clone()), ("Corridor".to_owned(), c.name.clone()), ("Surface".to_owned(), eg.name.clone())];
    Ok((rows, internal, notes, header))
}

/// The rows of `kind` from project `p` with `params`, or why not.
pub fn load(p: &Project, kind: SourceKind, params: &Params) -> Result<RowSet, String> {
    let range = params.range();
    let all_surfaces = || p.surfaces();
    Ok(match kind {
        SourceKind::AlignmentStations => {
            let a = alignment_of(p, params.object.as_deref())?;
            range.check_on(&a, &Default::default())?;
            let n = name_of(&a);
            match p.read_super_file(&n)? {
                Some(f) => {
                    let (curves, warnings) = crate::superelevation::calculate_file(&a, &f);
                    let mut r = alignment_stations(&a, Some((&curves, &f.settings)), &range);
                    r.notes.extend(warnings);
                    r
                }
                None => alignment_stations(&a, None, &range),
            }
        }
        SourceKind::ProfileStations => {
            let a = alignment_of(p, params.object.as_deref())?;
            range.check_on(&a, &Default::default())?;
            let mut list = Vec::new();
            let mut notes = Vec::new();
            for d in p.profiles(&name_of(&a)) {
                match d.profile() {
                    Ok(pr) => list.push((d.name.clone(), pr)),
                    Err(e) => notes.push(format!("Profile '{}' left out: {e}", d.name)),
                }
            }
            let mut r = profile_stations(&a, &list, &range);
            r.notes.extend(notes);
            r
        }
        SourceKind::CorridorPoints | SourceKind::CorridorLinks => {
            let c = corridor_of(p, params.object.as_deref(), None)?;
            let (a, sections) = sections_of(p, &c)?;
            range.check_on(&a, &Default::default())?;
            let r = if kind == SourceKind::CorridorLinks {
                corridor_links(&a, &sections, &range)
            } else {
                let all = all_surfaces();
                let surf = params.surface.clone().filter(|s| !s.trim().is_empty()).or_else(|| c.surface.clone());
                match surf {
                    Some(s) => {
                        let sd = &all[surface_of(p, &all, &s)?];
                        let idx = TinIndex::new(&sd.tin);
                        let g = |pt: Point| idx.elevation_at(pt);
                        corridor_points(&a, &sections, Some(&g), &range).head("Surface", sd.name.clone())
                    }
                    None => {
                        let mut r = corridor_points(&a, &sections, None, &range);
                        r.notes.push("No surface: the corridor has no target and none was picked, so Ground and Cut/Fill are empty.".into());
                        r
                    }
                }
            };
            let mut r = r;
            r.header.insert(0, ("Corridor".into(), c.name.clone()));
            r.header.insert(1, ("Stations".into(), range.text(&Default::default())));
            r
        }
        SourceKind::SectionPoints => {
            let a = alignment_of(p, params.object.as_deref())?;
            range.check_on(&a, &Default::default())?;
            let g = sample_group_of(p, &name_of(&a), params.group.as_deref())?;
            let lines = g.lines(&a).map_err(|e| e.to_string())?;
            let all = all_surfaces();
            let picked: Vec<&SurfaceData> = match params.surface.as_deref().filter(|s| !s.trim().is_empty()) {
                Some(s) => vec![&all[surface_of(p, &all, s)?]],
                None => all.iter().collect(),
            };
            let tins: Vec<(&str, &Tin)> = picked.iter().map(|s| (s.name.as_str(), &s.tin)).collect();
            section_points(&a, &lines, &tins, &range).head("Alignment", name_of(&a)).head("Sample lines", g.name.clone())
        }
        SourceKind::SampleVolumes => {
            let a = alignment_of(p, params.object.as_deref())?;
            range.check_on(&a, &Default::default())?;
            let (rows, _, notes, header) = volume_rows(p, &a, params)?;
            let mut r = volumes(&a, &rows, &range);
            r.header.push(("Alignment".into(), name_of(&a)));
            r.header.extend(header);
            r.notes.extend(notes);
            r
        }
        SourceKind::MassHaul => {
            let a = alignment_of(p, params.object.as_deref())?;
            let (rows, internal, notes, header) = volume_rows(p, &a, params)?;
            let tuples: Vec<(f64, f64, f64)> = internal.iter().zip(&rows).map(|(&s, r)| (s, r.cut, r.fill)).collect();
            let (swell, shrink) = (params.swell.unwrap_or(1.0), params.shrink.unwrap_or(1.0));
            let mh = crate::masshaul::mass_haul(&tuples, swell, shrink, params.freehaul)?;
            let mut r = mass_haul(&a, &mh);
            r.header.push(("Alignment".into(), name_of(&a)));
            r.header.extend(header);
            r.header.push(("Swell / shrink".into(), format!("{swell} / {shrink}")));
            r.notes.extend(notes);
            r
        }
        SourceKind::Points => {
            let store = p.points()?;
            let g = params.group.as_deref().map(str::trim).filter(|g| !g.is_empty() && *g != "*");
            let pts = store.select(g).map_err(|e| e.to_string())?;
            let a = match params.alignment.as_deref().filter(|n| !n.trim().is_empty()) {
                Some(n) => Some(alignment_of(p, Some(n))?),
                None => None,
            };
            let mut r = points(&store, &p.desc_keys(), &pts, a.as_ref());
            r.header.insert(0, ("Points".into(), g.map_or("all points".to_owned(), |g| store.group(g).map_or(g.to_owned(), |x| x.name.clone()))));
            r
        }
        SourceKind::Surfaces => surfaces(&p.surfaces()),
        SourceKind::Alignments => {
            let list: Vec<(Alignment, usize)> = p
                .alignments()
                .iter()
                .filter_map(|d| {
                    let a = Alignment::new(d).ok()?;
                    let n = p.profiles(&name_of(&a)).len();
                    Some((a, n))
                })
                .collect();
            alignments(&list)
        }
        SourceKind::Profiles => {
            let aligns: Vec<Alignment> = p.alignments().iter().filter_map(|d| Alignment::new(d).ok()).collect();
            let profs: Vec<Vec<ProfileData>> = aligns.iter().map(|a| p.profiles(&name_of(a))).collect();
            let list: Vec<(&Alignment, &ProfileData)> = aligns.iter().zip(&profs).flat_map(|(a, ps)| ps.iter().map(move |d| (a, d))).collect();
            profiles(&list)
        }
        SourceKind::Corridors => {
            let cs = p.corridors();
            let aligns: Vec<Option<Alignment>> = cs.iter().map(|c| alignment_of(p, Some(&c.alignment)).ok()).collect();
            let list: Vec<(&CorridorData, Option<&Alignment>)> = cs.iter().zip(&aligns).map(|(c, a)| (c, a.as_ref())).collect();
            corridors(&list)
        }
        SourceKind::CurbReturns => curb_returns(p),
        SourceKind::HydraulicCalcs => hydraulic_calcs(&crate::hydraulics::calc_out::summaries(&p.dir)),
        SourceKind::RiverResults => river_results(&river_runs(p)),
        SourceKind::PipeNetworkPipes => pipe_rows(&pipe_runs(p)),
        SourceKind::PipeNetworkStructures => structure_rows(&pipe_runs(p)),
        SourceKind::RiverStructures => river_structure_rows(&river_runs(p)),
        SourceKind::StormSewer => storm_rows(&pipe_runs(p)),
        SourceKind::SanitarySewer => sanitary_rows(&pipe_runs(p)),
        SourceKind::PipeQuantities => quantity_rows(&pipe_nets(p)),
        SourceKind::WaterNodes => water_node_rows(&pipe_runs(p)),
        SourceKind::WaterLinks => water_link_rows(&pipe_runs(p)),
        SourceKind::WaterFittings => water_fitting_rows(&pipe_nets(p)),
        SourceKind::FeatureLineVertices => sites::feature_line_rows(&crate::featureline::all(&p.dir)),
        SourceKind::FeatureGradings => sites::feat_grading_rows(p, &crate::featgrade::all(&p.dir)),
        SourceKind::Parcels => sites::parcel_rows(&crate::parcel::sites(&p.dir)),
        SourceKind::ParcelSegments => sites::parcel_segment_rows(&crate::parcel::sites(&p.dir)),
        SourceKind::SurveyObservations => survey::observation_rows(&crate::survey::all(&p.dir)),
        SourceKind::SurveyStations => survey::station_rows(&crate::survey::all(&p.dir)),
        SourceKind::UtilityConflicts => conflict_rows(conflict_set(p).as_ref()),
        SourceKind::UtilityCrossings => crossing_rows(conflict_set(p).as_ref()),
    })
}

/// Every curb return of the project's intersections and every cul-de-sac
/// loop: the roads, radius, stations on them, its length and the plan
/// point and elevation of its ends.
pub fn curb_returns(p: &Project) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Kind"),
        Field::text("Name"),
        Field::text("Roads"),
        Field::text("Return"),
        Field::text("Quadrant"),
        Field::m("Radius"),
        Field::sta("Primary Station"),
        Field::sta("Secondary Station"),
        Field::m("Length"),
        Field::m("Start Northing"),
        Field::m("Start Easting"),
        Field::m("Start Elevation"),
        Field::m("End Northing"),
        Field::m("End Easting"),
        Field::m("End Elevation"),
    ]);
    let ends = |alignment: &str, profile: &str| -> Vec<Cell> {
        let Some(a) = p.alignment_stored(alignment).ok().and_then(|d| Alignment::new(&d).ok()) else {
            return vec![Cell::Empty; 7];
        };
        let pr = p.profiles(alignment).into_iter().find(|x| x.name.eq_ignore_ascii_case(profile)).and_then(|x| x.profile().ok());
        let (s0, s1) = (a.internal_start(), a.station_to_internal(a.sta_end()));
        let z = |s: f64| pr.as_ref().and_then(|q| q.elevation_at(s));
        let (s, e) = (a.start, a.end());
        vec![a.length.into(), s.n.into(), s.e.into(), z(s0).into(), e.n.into(), e.e.into(), z(s1).into()]
    };
    for x in p.intersections() {
        for rr in &x.returns {
            let mut row: Vec<Cell> = vec![
                "Intersection".into(),
                x.name.clone().into(),
                format!("{} × {}", x.primary, x.secondary).into(),
                rr.alignment.clone().into(),
                format!("{:+} {:+}", rr.quadrant[0], rr.quadrant[1]).into(),
                x.radius.into(),
                rr.sta_primary.into(),
                rr.sta_secondary.into(),
            ];
            row.extend(ends(&rr.alignment, &rr.profile));
            r.push(row);
        }
    }
    for x in p.culdesacs() {
        let mut row: Vec<Cell> = vec!["Cul-de-sac".into(), x.name.clone().into(), x.alignment.clone().into(), x.loop_alignment.clone().into(), "loop".into(), x.radius.into(), x.sta_road.into(), Cell::Empty];
        row.extend(ends(&x.loop_alignment, &x.loop_profile));
        r.push(row);
    }
    if r.rows.is_empty() {
        r.notes.push("The project has no intersections or cul-de-sacs (RD_INTERSECTION, RD_CULDESAC).".into());
    }
    r
}

/// The fields a source has before any data is read (profile stations has
/// only Station: its profile fields come with the alignment's profiles).
pub fn fields_of(kind: SourceKind) -> Vec<Field> {
    let a = Alignment::new(&crate::alignment::AlignmentData {
        coord_geom: crate::alignment::build::from_pis(&[crate::alignment::build::Pi::new(Point::new(0.0, 0.0), None), crate::alignment::build::Pi::new(Point::new(0.0, 1.0), None)]).unwrap_or_default(),
        ..Default::default()
    });
    let Ok(a) = a else { return Vec::new() };
    let range = Range::default();
    match kind {
        SourceKind::AlignmentStations => alignment_stations(&a, None, &range).fields,
        SourceKind::ProfileStations => profile_stations(&a, &[], &range).fields,
        SourceKind::CorridorPoints => corridor_points(&a, &[], None, &range).fields,
        SourceKind::CorridorLinks => corridor_links(&a, &[], &range).fields,
        SourceKind::SectionPoints => section_points(&a, &[], &[], &range).fields,
        SourceKind::SampleVolumes => volumes(&a, &[], &range).fields,
        SourceKind::MassHaul => mass_haul(&a, &MassHaul { rows: vec![], balance: vec![], reaches: vec![], end: 0.0, freehaul: None }).fields,
        SourceKind::Points => points(&PointStore::default(), &[], &[], None).fields,
        SourceKind::Surfaces => surfaces(&[]).fields,
        SourceKind::Alignments => alignments(&[]).fields,
        SourceKind::Profiles => profiles(&[]).fields,
        SourceKind::Corridors => corridors(&[]).fields,
        SourceKind::HydraulicCalcs => hydraulic_calcs(&[]).fields,
        SourceKind::RiverResults => river_results(&[]).fields,
        SourceKind::PipeNetworkPipes => pipe_rows(&[]).fields,
        SourceKind::PipeNetworkStructures => structure_rows(&[]).fields,
        SourceKind::RiverStructures => river_structure_rows(&[]).fields,
        SourceKind::StormSewer => storm_rows(&[]).fields,
        SourceKind::SanitarySewer => sanitary_rows(&[]).fields,
        SourceKind::PipeQuantities => quantity_rows(&[]).fields,
        SourceKind::WaterNodes => water_node_rows(&[]).fields,
        SourceKind::WaterLinks => water_link_rows(&[]).fields,
        SourceKind::WaterFittings => water_fitting_rows(&[]).fields,
        SourceKind::FeatureLineVertices => sites::feature_line_rows(&[]).fields,
        SourceKind::FeatureGradings => sites::feat_grading_rows(&Project::new("", ""), &[]).fields,
        SourceKind::Parcels => sites::parcel_rows(&[]).fields,
        SourceKind::ParcelSegments => sites::parcel_segment_rows(&[]).fields,
        SourceKind::SurveyObservations => survey::observation_rows(&[]).fields,
        SourceKind::SurveyStations => survey::station_rows(&[]).fields,
        SourceKind::UtilityConflicts => conflict_rows(None).fields,
        SourceKind::UtilityCrossings => crossing_rows(None).fields,
        SourceKind::CurbReturns => {
            let mut r = RowSet::default();
            for n in ["Kind", "Name", "Roads", "Return", "Quadrant"] {
                r.fields.push(Field::text(n));
            }
            r.fields.push(Field::m("Radius"));
            r.fields.push(Field::sta("Primary Station"));
            r.fields.push(Field::sta("Secondary Station"));
            for n in ["Length", "Start Northing", "Start Easting", "Start Elevation", "End Northing", "End Easting", "End Elevation"] {
                r.fields.push(Field::m(n));
            }
            r.fields
        }
    }
}

#[path = "sources_sites.rs"]
pub mod sites;

#[path = "sources_survey.rs"]
pub mod survey;
