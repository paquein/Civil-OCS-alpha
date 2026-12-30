// SPDX-License-Identifier: GPL-3.0-or-later
//! The Civil-OCS panel's inventory of everything else the project folder
//! holds (Civil 3D's Prospector): points, point groups, description keys,
//! figures, profile views, superelevation, sample line groups, section
//! views, volume tables, polyline sections, assemblies, gradings, drainage,
//! imagery, terrain downloads, the coordinate system and reports.
//!
//! [`crate::panels`] owns the alignments, profiles, surfaces and corridors
//! tables (they have Drawn columns read from the drawing); this module adds
//! the rest. Each kind is a read-only table in its own collapsed section,
//! with buttons that run commands the ribbon also runs bare. Every read here
//! is a small JSON file of the project folder (or a directory listing); no
//! surface is loaded and the drawing is never read.

use std::path::Path;

use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::corridor::CorridorData;
use civil_engine::points::{PointGroup, PointStore, Rule};
use ocs_plugin_api::dialog::DialogControl;

use crate::draw;
use crate::panels::{buttons, section, table};
use crate::project::Project;
use crate::pview::ProfileView;

// Table ids.
pub const POINTS_TABLE: &str = "points";
pub const POINT_GROUPS_TABLE: &str = "point_groups";
pub const DESC_KEYS_TABLE: &str = "desc_keys";
pub const FIGURES_TABLE: &str = "figures";
pub const PROFILE_VIEWS_TABLE: &str = "profile_views";
pub const SUPER_TABLE: &str = "superelevation";
pub const SAMPLE_LINES_TABLE: &str = "sample_lines";
pub const SECTION_VIEWS_TABLE: &str = "section_views";
pub const VOLUME_TABLES_TABLE: &str = "volume_tables";
pub const MASS_HAULS_TABLE: &str = "mass_hauls";
pub const VIEW_FRAMES_TABLE: &str = "view_frames";
pub const SHEETS_TABLE: &str = "sheets";
pub const POLYSECTIONS_TABLE: &str = "polysections";
pub const ASSEMBLIES_TABLE: &str = "assemblies";
pub const GRADINGS_TABLE: &str = "gradings";
pub const FEATURE_LINES_TABLE: &str = "feature_lines";
pub const FEAT_GRADINGS_TABLE: &str = "feature_gradings";
pub const PARCELS_TABLE: &str = "parcels";
pub const SURVEY_TABLE: &str = "traverses";
pub const INTERSECTIONS_TABLE: &str = "intersections";
pub const DRAINAGE_TABLE: &str = "drainage";
pub const RIVERS_TABLE: &str = "rivers";
pub const PIPENETS_TABLE: &str = "pipe_networks";
pub const IMAGERY_TABLE: &str = "imagery";
pub const TERRAIN_TABLE: &str = "terrain";
pub const COORDSYS_TABLE: &str = "coordsys";
pub const REPORTS_TABLE: &str = "reports";
pub const DATAREFS_TABLE: &str = "datarefs";

/// The word a kind's table shows when the project has none of it.
pub const NONE: &str = "none";

pub fn points_section() -> DialogControl {
    section(
        "section_points",
        "Points",
        vec![
            table(POINTS_TABLE, &["Point group", "Points", "Numbers", "Elev. (m)"]),
            buttons("points", &[("draw", "Draw Points", "RD_POINTDRAW"), ("list", "List Points", "RD_POINTLIST"), ("import", "Import Points…", "RD_POINTIMPORT"), ("table", "Point Table", "RD_POINTTABLE")]),
        ],
    )
}

pub fn point_groups_section() -> DialogControl {
    section(
        "section_point_groups",
        "Point groups",
        vec![
            table(POINT_GROUPS_TABLE, &["Point group", "Fixed points", "Include", "Exclude", "Style"]),
            buttons("point_group", &[("edit", "Point Groups…", "RD_POINTGROUP"), ("style", "Point Styles…", "RD_POINTSTYLE")]),
        ],
    )
}

pub fn desc_keys_section() -> DialogControl {
    section(
        "section_desc_keys",
        "Description keys",
        vec![
            table(DESC_KEYS_TABLE, &["Code", "Full description", "Layer", "Marker", "Point group"]),
            buttons("desc_key", &[("edit", "Description Keys…", "RD_DESCKEY")]),
        ],
    )
}

pub fn figures_section() -> DialogControl {
    section(
        "section_figures",
        "Figures (from point descriptions)",
        vec![table(FIGURES_TABLE, &["Code", "Figures", "Points", "Closed", "Length (m)"]), buttons("figure", &[("draw", "Survey Figures", "RD_FIGURES")])],
    )
}

/// The profile views, folded inside Profiles.
pub fn profile_views_section() -> DialogControl {
    section(
        "section_profile_views",
        "Profile views",
        vec![
            table(PROFILE_VIEWS_TABLE, &["View", "Alignment", "Stations", "V. exag.", "Grid (m)"]),
            buttons("profile_view", &[("new", "Profile View…", "RD_PROFILEVIEW"), ("style", "View Style…", "RD_PROFVIEWSTYLE"), ("redraw", "Redraw Profile Views", "RD_PROFILEDRAW")]),
        ],
    )
}

/// Superelevation, a step of its own after the profiles.
pub fn superelevation_section() -> DialogControl {
    section(
        "section_superelevation",
        "Superelevation",
        vec![
            table(SUPER_TABLE, &["Alignment", "Type", "Speed (km/h)", "Max", "Curve overrides"]),
            buttons(
                "super",
                &[("calc", "Calculate Superelevation…", "RD_SUPERELEV"), ("table", "Superelevation Table…", "RD_SUPEREDIT"), ("window", "Edit Superelevation", "RD_SUPERWINDOW"), ("view", "Draw Superelevation", "RD_SUPERVIEW")],
            ),
        ],
    )
}

/// The sample line groups (the section views and polyline sections fold inside).
pub fn sample_lines_section() -> DialogControl {
    section(
        "section_sample_lines",
        "Sample line groups",
        vec![
            table(SAMPLE_LINES_TABLE, &["Group", "Alignment", "Lines", "Stations", "Swath L/R (m)"]),
            buttons("sample_lines", &[("new", "Sample Lines…", "RD_SAMPLELINES"), ("edit", "Edit Sample Line Group…", "RD_SLEDIT"), ("window", "Section Viewer", "RD_SECTIONWINDOW")]),
        ],
    )
}

/// The section view groups.
pub fn section_views_section() -> DialogControl {
    section(
        "section_section_views",
        "Section view groups",
        vec![
            table(SECTION_VIEWS_TABLE, &["Sample line group", "Alignment", "Per row", "V. exag.", "Grid (m)"]),
            buttons("section_views", &[("draw", "Section Views…", "RD_SECTIONVIEWS"), ("window", "Section Viewer", "RD_SECTIONWINDOW"), ("report", "Section Report…", "RD_SECTIONREPORT")]),
        ],
    )
}

/// The volume tables (Quantities; the mass haul views fold inside).
pub fn volume_tables_section() -> DialogControl {
    section(
        "section_volume_tables",
        "Volume tables",
        vec![
            table(VOLUME_TABLES_TABLE, &["Corridor", "Sample line group", "Alignment", "Surface"]),
            buttons("volume_table", &[("draw", "Volume Table…", "RD_VOLUMETABLE"), ("volumes", "Earthwork", "RD_VOLUMES"), ("quantities", "Material Quantities", "RD_QUANTITIES")]),
        ],
    )
}

/// The mass haul views.
pub fn mass_hauls_section() -> DialogControl {
    section(
        "section_mass_hauls",
        "Mass haul views",
        vec![
            table(MASS_HAULS_TABLE, &["View", "Alignment", "Corridor", "Sample line group", "Swell / shrink", "Free haul (m)"]),
            buttons("mass_haul", &[("draw", "Mass Haul…", "RD_MASSHAUL")]),
        ],
    )
}

/// The view frame groups (Sheets; the sheets fold inside).
pub fn view_frames_section() -> DialogControl {
    section(
        "section_view_frames",
        "View frame groups",
        vec![
            table(VIEW_FRAMES_TABLE, &["Group", "Alignment", "Sheet", "Scale", "Type", "Stations", "Sheets"]),
            buttons("view_frames", &[("new", "Create View Frames…", "RD_VIEWFRAMES"), ("delete", "Delete View Frames…", "RD_VIEWFRAMES DELETE")]),
        ],
    )
}

/// The sheets.
pub fn sheets_section() -> DialogControl {
    section(
        "section_sheets",
        "Sheets",
        vec![
            table(SHEETS_TABLE, &["Layout", "View frame group", "Profile view"]),
            buttons("sheets", &[("new", "Create Sheets…", "RD_SHEETS")]),
        ],
    )
}


pub fn polysections_section() -> DialogControl {
    section(
        "section_polysections",
        "Polyline sections",
        vec![table(POLYSECTIONS_TABLE, &["Path", "Surface", "Length (m)", "V. exag."]), buttons("polysection", &[("new", "Polyline Section…", "RD_POLYSECTION")])],
    )
}

pub fn assemblies_section() -> DialogControl {
    section(
        "section_assemblies",
        "Assemblies",
        vec![
            table(ASSEMBLIES_TABLE, &["Assembly", "Stored as", "Used by corridors"]),
            buttons("assembly", &[("composer", "Assembly Composer", "RD_COMPOSER"), ("insert", "Insert Assembly…", "RD_ASSEMBLYINSERT")]),
        ],
    )
}

pub fn intersections_section() -> DialogControl {
    section(
        "section_intersections",
        "Intersections",
        vec![
            table(INTERSECTIONS_TABLE, &["Name", "Kind", "Roads", "R (m)", "Pieces"]),
            buttons(
                "intersection",
                &[
                    ("new", "Create Intersection…", "RD_INTERSECTION"),
                    ("culdesac", "Create Cul-de-sac…", "RD_CULDESAC"),
                    ("rebuild", "Rebuild Intersections", "RD_INTERSECTION REBUILD"),
                ],
            ),
        ],
    )
}

/// Intersections then cul-de-sacs (`intersections/`, `culdesacs/`).
fn intersection_rows(p: &Project) -> Vec<Vec<String>> {
    let core = p.core();
    let mut out: Vec<Vec<String>> = core
        .intersections()
        .into_iter()
        .map(|x| {
            let corridors = x.returns.iter().filter(|r| r.corridor.is_some()).count();
            vec![
                x.name,
                "Intersection".into(),
                format!("{} × {}", x.primary, x.secondary),
                format!("{}", x.radius),
                format!("{} curb returns, {corridors} corridors", x.returns.len()),
            ]
        })
        .collect();
    out.extend(core.culdesacs().into_iter().map(|x| {
        vec![x.name, "Cul-de-sac".into(), x.alignment, format!("{} / {}", x.radius, x.return_radius), x.loop_alignment]
    }));
    out
}

pub fn gradings_section() -> DialogControl {
    section(
        "section_gradings",
        "Gradings (pads)",
        vec![
            table(GRADINGS_TABLE, &["Pad", "Ground", "Vertices", "Cut/Fill", "Elev. (m)", "Raise (m)"]),
            buttons("grading", &[("new", "Create Pad…", "RD_PAD"), ("volume", "Pad Volumes", "RD_PADVOLUME")]),
        ],
    )
}

/// Feature lines (`featurelines/`, RD_FEATLINE) and the gradings made
/// from them (RD_FEATGRADE).
pub fn feature_lines_section() -> DialogControl {
    section(
        "section_feature_lines",
        "Feature lines",
        vec![
            table(FEATURE_LINES_TABLE, &["Feature line", "Site", "Points", "Closed", "Length (m)", "Elev. (m)"]),
            buttons("featline", &[("new", "Create Feature Line…", "RD_FEATLINE"), ("edit", "Edit Feature Line…", "RD_FEATEDIT"), ("list", "Feature Line Elevations", "RD_FEATLIST")]),
        ],
    )
}

/// Gradings from feature lines (`featgradings/`, RD_FEATGRADE).
pub fn feat_gradings_section() -> DialogControl {
    section(
        "section_feat_gradings",
        "Feature line gradings",
        vec![
            table(FEAT_GRADINGS_TABLE, &["Grading", "Feature line", "Side", "Criteria", "Ground"]),
            buttons("featgrade", &[("new", "Grade from Feature Line…", "RD_FEATGRADE"), ("volume", "Feature Line Grading Volumes", "RD_FEATVOLUME")]),
        ],
    )
}

/// Parcels by site (`parcels/<site>/site.json`, RD_PARCEL).
pub fn parcels_section() -> DialogControl {
    section(
        "section_parcels",
        "Parcels",
        vec![
            table(PARCELS_TABLE, &["Site", "Parcel", "Name", "Use", "Area (m²)", "Perimeter (m)"]),
            buttons("parcel", &[("new", "Create Parcels…", "RD_PARCEL"), ("list", "List Parcels", "RD_PARCELLIST"), ("report", "Parcel Reports", "RD_PARCELREPORT *")]),
        ],
    )
}

/// Survey traverses (`survey/<name>.json`, RD_TRAVERSE).
pub fn survey_section() -> DialogControl {
    section(
        "section_survey",
        "Traverses (survey)",
        vec![
            table(SURVEY_TABLE, &["Traverse", "Setups", "Sideshots", "Method", "Precision", "Points"]),
            buttons("traverse", &[("new", "Create Traverse…", "RD_TRAVERSE"), ("adjust", "Adjust Traverse…", "RD_TRAVADJUST"), ("draw", "Draw Traverse", "RD_TRAVDRAW *"), ("report", "Traverse Reports", "RD_TRAVREPORT *")]),
        ],
    )
}

pub fn drainage_section() -> DialogControl {
    section(
        "section_drainage",
        "Drainage",
        vec![table(DRAINAGE_TABLE, &["Alignment", "Settings", "Report"]), buttons("drainage", &[("window", "Road Drainage", "RD_DRAINAGE")])],
    )
}

/// River models (`hydraulics/rivers/`, RD_RIVER) and whether their
/// results are current.
pub fn rivers_section() -> DialogControl {
    section(
        "section_rivers",
        "Rivers (hydraulics)",
        vec![
            table(RIVERS_TABLE, &["River", "Alignment", "Sections", "Profiles", "Regime", "Results"]),
            buttons("river", &[("new", "River Model…", "RD_RIVER"), ("run", "Compute River…", "RD_RIVERRUN"), ("list", "List", "RD_RIVER LIST")]),
        ],
    )
}

/// One row per river model: its alignment, sample line group on surface,
/// profiles, regime and results status (`current`, `out of date`, `not
/// computed`). Checking the status hashes the surface file.
fn river_rows(p: &Project) -> Vec<Vec<String>> {
    use civil_engine::hydraulics::river;
    let core = p.core();
    river::river_names(&p.dir)
        .into_iter()
        .map(|n| match river::load_river(&p.dir, &n) {
            Ok((real, m)) => {
                let status = match river::out_of_date(&core, &real) {
                    None => "not computed",
                    Some(true) => "out of date",
                    Some(false) => "current",
                };
                vec![real, m.alignment.clone(), format!("{} on {}", m.group, m.surface), m.profiles.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", "), m.regime.label().into(), status.into()]
            }
            Err(e) => vec![n, format!("unreadable: {e}"), String::new(), String::new(), String::new(), String::new()],
        })
        .collect()
}

/// Pipe networks (`hydraulics/pipes/`, RD_PIPENET) and whether their
/// results are current.
pub fn pipenets_section() -> DialogControl {
    section(
        "section_pipenets",
        "Pipe networks",
        vec![
            table(PIPENETS_TABLE, &["Network", "Kind", "Structures", "Pipes", "Surface", "Alignment", "Results"]),
            buttons("pipenet", &[("new", "Pipe Network…", "RD_PIPENET"), ("run", "Compute Pipe Network…", "RD_PIPERUN"), ("list", "List", "RD_PIPENET LIST"), ("draw", "Draw Pipe Network", "RD_PIPEDRAW *")]),
        ],
    )
}

/// One row per pipe network: its part counts, surface, alignment and
/// results status (`current`, `out of date` with the violation count,
/// `not computed`).
fn pipenet_rows(p: &Project) -> Vec<Vec<String>> {
    use civil_engine::hydraulics::pipenet;
    let core = p.core();
    pipenet::network_names(&p.dir)
        .into_iter()
        .map(|n| match pipenet::load_network(&p.dir, &n) {
            Ok((real, m)) => {
                let status = match (pipenet::out_of_date(&core, &real), pipenet::load_results(&p.dir, &real)) {
                    (Some(false), Some(r)) => format!("current, {}", civil_engine::format::plural(r.violations.len(), "violation")),
                    (Some(true), _) => "out of date".into(),
                    _ => "not computed".into(),
                };
                let or_none = |s: &str| if s.is_empty() { "none".to_owned() } else { s.to_owned() };
                vec![real, m.kind.label().to_owned(), m.structures.len().to_string(), m.pipes.len().to_string(), or_none(&m.surface), or_none(&m.alignment), status]
            }
            Err(e) => vec![n, String::new(), format!("unreadable: {e}"), String::new(), String::new(), String::new(), String::new()],
        })
        .collect()
}

pub fn imagery_section() -> DialogControl {
    section(
        "section_imagery",
        "Imagery",
        vec![
            table(IMAGERY_TABLE, &["Image", "Source", "Resolution (m/px)", "Size (px)", "Fetched"]),
            buttons("imagery", &[("fetch", "Aerial Imagery…", "RD_IMAGERY"), ("adjust", "Adjust Picture Position…", "RD_IMAGERYADJUST"), ("draw", "Draw", "RD_IMAGERY DRAW"), ("list", "List", "RD_IMAGERY LIST")]),
        ],
    )
}

pub fn terrain_section() -> DialogControl {
    section(
        "section_terrain",
        // A12: nested under Surfaces, and the host draws its bar like a
        // top-level section's, so the title says where it belongs.
        "Surfaces: online terrain",
        vec![table(TERRAIN_TABLE, &["Download", "Surface", "Source", "Cell (m)", "Grid"]), buttons("terrain", &[("fetch", "Online Terrain…", "RD_TERRAIN")])],
    )
}

pub fn coordsys_section() -> DialogControl {
    section(
        "section_coordsys",
        "Coordinate system",
        vec![
            table(COORDSYS_TABLE, &["Name", "EPSG", "Horizontal datum", "Vertical datum"]),
            buttons("coordsys", &[("edit", "Coordinate System…", "RD_COORDSYS"), ("show", "Show", "RD_COORDSYS LIST")]),
        ],
    )
}

pub fn reports_section() -> DialogControl {
    section("section_reports", "Reports", vec![table(REPORTS_TABLE, &["File", "Size (KB)"])])
}

/// Data references (Civil 3D's data shortcuts): another project's objects
/// used here, read-only, with whether their source changed since the last
/// sync.
pub fn datarefs_section() -> DialogControl {
    section(
        "section_datarefs",
        "Data references",
        vec![
            table(DATAREFS_TABLE, &["Kind", "Name here", "Source project", "Source name", "Status"]),
            buttons("dataref", &[("add", "Data Reference…", "RD_DATAREF"), ("list", "List", "RD_DATAREF LIST"), ("sync", "Sync All", "RD_DATAREF SYNC ALL")]),
        ],
    )
}

/// One row per data reference; the status is `current`, `out of date` or
/// `broken: …` (the source gone).
pub(crate) fn dataref_rows(p: &Project) -> Vec<Vec<String>> {
    let core = p.core();
    core.references()
        .iter()
        .map(|r| {
            let local = match &r.on {
                Some(on) => format!("{on} / {}", r.local),
                None => r.local.clone(),
            };
            let source = match &r.align {
                Some(a) => format!("{a} / {}", r.name),
                None => r.name.clone(),
            };
            vec![r.kind.as_str().into(), local, core.ref_source_name(r), source, core.ref_status(r).text()]
        })
        .collect()
}

/// Every inventory table's rows, read from the project folder. `alignments`
/// and `corridors` are the ones the panel already read. Kinds the project
/// has none of get no rows here; [`crate::panels`] puts the `none` row in.
pub fn rows(p: &Project, alignments: &[AlignmentData], corridors: &[CorridorData], views: &[ProfileView]) -> Vec<(&'static str, Vec<Vec<String>>)> {
    let names: Vec<&str> = alignments.iter().filter_map(|a| a.name.as_deref()).collect();
    let store = p.points();
    vec![
        (POINTS_TABLE, store.as_ref().map(point_rows).unwrap_or_else(|e| vec![unreadable(e)])),
        (POINT_GROUPS_TABLE, store.as_ref().map(group_rows).unwrap_or_else(|e| vec![unreadable(e)])),
        (DESC_KEYS_TABLE, desc_key_rows(p)),
        (FIGURES_TABLE, store.as_ref().map(|s| figure_rows(p, s)).unwrap_or_default()),
        (PROFILE_VIEWS_TABLE, profile_view_rows(views)),
        (SUPER_TABLE, super_rows(p, &names)),
        (SAMPLE_LINES_TABLE, sample_line_rows(p, alignments)),
        (SECTION_VIEWS_TABLE, section_view_rows(p)),
        (VOLUME_TABLES_TABLE, p.volume_tables().into_iter().map(|t| vec![t.corridor, t.group, t.alignment, t.surface]).collect()),
        (MASS_HAULS_TABLE, mass_haul_rows(p)),
        (VIEW_FRAMES_TABLE, view_frame_rows(p)),
        (SHEETS_TABLE, sheet_rows(p)),
        (POLYSECTIONS_TABLE, polysection_rows(p)),
        (ASSEMBLIES_TABLE, assembly_rows(p, corridors)),
        (INTERSECTIONS_TABLE, intersection_rows(p)),
        (GRADINGS_TABLE, grading_rows(p)),
        (FEATURE_LINES_TABLE, feature_line_rows(p)),
        (FEAT_GRADINGS_TABLE, feat_grading_rows(p)),
        (PARCELS_TABLE, parcel_rows(p)),
        (SURVEY_TABLE, survey_rows(p)),
        (DRAINAGE_TABLE, drainage_rows(p, &names)),
        (RIVERS_TABLE, river_rows(p)),
        (PIPENETS_TABLE, pipenet_rows(p)),
        (IMAGERY_TABLE, imagery_rows(&p.dir)),
        (TERRAIN_TABLE, terrain_rows(&p.dir)),
        (COORDSYS_TABLE, coordsys_rows(p)),
        (REPORTS_TABLE, report_rows(&p.dir)),
        (DATAREFS_TABLE, dataref_rows(p)),
    ]
}

/// One row per recorded mass haul view.
fn mass_haul_rows(p: &Project) -> Vec<Vec<String>> {
    p.mass_hauls()
        .into_iter()
        .map(|v| vec![v.name, v.alignment, v.corridor, v.group, format!("{} / {}", v.swell, v.shrink), v.freehaul.map(|f| f.to_string()).unwrap_or_else(|| "none".into())])
        .collect()
}

/// One row per view frame group.
fn view_frame_rows(p: &Project) -> Vec<Vec<String>> {
    let st = |s: Option<f64>, end: &str| s.map(|v| civil_engine::format::format_station(v, 2)).unwrap_or_else(|| end.into());
    p.view_frame_groups()
        .into_iter()
        .map(|g| {
            vec![
                g.name.clone(),
                g.alignment.clone(),
                civil_engine::plan_production::sheet_name(g.sheet),
                g.scale_text(),
                g.template.as_str().into(),
                format!("{} to {}", st(g.start, "start"), st(g.end, "end")),
                match &g.sheets {
                    None => "none".into(),
                    Some(s) if g.sheets_out_of_date(p) => format!("{} (out of date)", s.layouts.len()),
                    Some(s) => s.layouts.len().to_string(),
                },
            ]
        })
        .collect()
}

/// One row per sheet layout `RD_SHEETS` made, by group.
pub(crate) fn sheet_rows(p: &Project) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    for g in p.view_frame_groups() {
        let Some(s) = &g.sheets else { continue };
        for (i, l) in s.layouts.iter().enumerate() {
            out.push(vec![l.clone(), g.name.clone(), s.profile_views.get(i).cloned().unwrap_or_default()]);
        }
    }
    out
}

fn unreadable(e: &String) -> Vec<String> {
    vec![format!("unreadable: {e}")]
}

fn number_range(numbers: impl Iterator<Item = u32>) -> String {
    let (lo, hi) = numbers.fold((u32::MAX, 0), |(lo, hi), n| (lo.min(n), hi.max(n)));
    match (lo, hi) {
        (u32::MAX, _) => String::new(),
        (lo, hi) if lo == hi => lo.to_string(),
        (lo, hi) => format!("{lo}-{hi}"),
    }
}

fn elevation_range(elevations: impl Iterator<Item = f64>) -> String {
    let (lo, hi) = elevations.filter(|z| z.is_finite()).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), z| (lo.min(z), hi.max(z)));
    if lo > hi {
        String::new()
    } else {
        format!("{lo:.1} to {hi:.1}")
    }
}

/// One row per point group (the built-in All Points last, as stored): how
/// many points it holds now, their number range and elevations.
fn point_rows(store: &PointStore) -> Vec<Vec<String>> {
    if store.points.is_empty() {
        return Vec::new();
    }
    let mut rows: Vec<Vec<String>> = store
        .groups
        .iter()
        .map(|g| match store.select(Some(&g.name)) {
            Ok(pts) => vec![
                g.name.clone(),
                pts.len().to_string(),
                number_range(pts.iter().map(|q| q.number)),
                elevation_range(pts.iter().filter_map(|q| q.elevation)),
            ],
            Err(e) => vec![g.name.clone(), String::new(), e.to_string(), String::new()],
        })
        .collect();
    // A store saved before All Points existed: still show the total.
    if !store.groups.iter().any(PointGroup::is_all_points) {
        rows.push(vec![
            civil_engine::points::ALL_POINTS_GROUP.into(),
            store.points.len().to_string(),
            number_range(store.points.iter().map(|q| q.number)),
            elevation_range(store.points.iter().filter_map(|q| q.elevation)),
        ]);
    }
    rows
}

fn rule_text(r: &Rule) -> String {
    if r.all {
        return "all points".into();
    }
    let mut parts = Vec::new();
    if let Some(n) = &r.numbers {
        parts.push(format!("numbers {n}"));
    }
    if !r.desc.is_empty() {
        parts.push(format!("desc {}", r.desc.join(",")));
    }
    if let Some((lo, hi)) = r.elev {
        let f = |z: Option<f64>| z.map(|z| format!("{z}")).unwrap_or_default();
        parts.push(format!("elev {}:{}", f(lo), f(hi)));
    }
    if !r.groups.is_empty() {
        parts.push(format!("groups {}", r.groups.join(",")));
    }
    parts.join("; ")
}

fn group_rows(store: &PointStore) -> Vec<Vec<String>> {
    if store.points.is_empty() && store.groups.iter().all(PointGroup::is_all_points) {
        return Vec::new();
    }
    store
        .groups
        .iter()
        .map(|g| {
            let style = match &g.style {
                None => String::new(),
                Some(s) if !s.draw => "not drawn".into(),
                Some(s) => format!("{:?}", s.marker.unwrap_or_default()).to_lowercase(),
            };
            let include = if g.is_all_points() { "all points".into() } else { rule_text(&g.include) };
            vec![g.name.clone(), g.points.len().to_string(), include, rule_text(&g.exclude), style]
        })
        .collect()
}

fn desc_key_rows(p: &Project) -> Vec<Vec<String>> {
    p.desc_keys()
        .into_iter()
        .map(|k| {
            let marker = k.marker.map(|m| format!("{m:?}").to_lowercase()).unwrap_or_default();
            vec![k.code, k.full.unwrap_or_default(), k.layer.unwrap_or_default(), marker, k.group.unwrap_or_default()]
        })
        .collect()
}

/// Figures by code: built from the points' descriptions as `RD_FIGURES`
/// builds them (nothing is saved; a project with no figure code has none).
fn figure_rows(p: &Project, store: &PointStore) -> Vec<Vec<String>> {
    let Ok((set, _)) = p.figure_code_set() else { return Vec::new() };
    let pts: Vec<_> = store.points.iter().collect();
    let Ok(figs) = civil_engine::figures::build(&pts, None, &set) else { return Vec::new() };
    let mut by_code: Vec<(String, usize, usize, usize, f64)> = Vec::new();
    for f in &figs.figures {
        let i = match by_code.iter().position(|r| r.0.eq_ignore_ascii_case(&f.code)) {
            Some(i) => i,
            None => {
                by_code.push((f.code.clone(), 0, 0, 0, 0.0));
                by_code.len() - 1
            }
        };
        let r = &mut by_code[i];
        r.1 += 1;
        r.2 += f.points.len();
        r.3 += usize::from(f.closed);
        r.4 += f.plan_length();
    }
    by_code.into_iter().map(|(code, n, pts, closed, len)| vec![code, n.to_string(), pts.to_string(), closed.to_string(), format!("{len:.1}")]).collect()
}

fn station_span(from: Option<f64>, to: Option<f64>) -> String {
    match (from, to) {
        (None, None) => "whole".into(),
        (a, b) => format!(
            "{}-{}",
            a.map(|s| draw::format_station(s, 0)).unwrap_or_else(|| "start".into()),
            b.map(|s| draw::format_station(s, 0)).unwrap_or_else(|| "end".into())
        ),
    }
}

fn profile_view_rows(views: &[ProfileView]) -> Vec<Vec<String>> {
    views
        .iter()
        .map(|v| vec![v.name.clone(), v.alignment.clone(), station_span(v.from, v.to), format!("{}", v.vexag), format!("{} / {}", v.hgrid, v.vgrid)])
        .collect()
}

/// One row per alignment with superelevation, one per alignment with rail
/// cant.
fn super_rows(p: &Project, names: &[&str]) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    for name in names {
        if let Some(f) = p.load_super_file(name) {
            let s = &f.settings;
            rows.push(vec![(*name).into(), "Superelevation".into(), format!("{}", s.design_speed_kmh), format!("e {}%", s.e_max), f.overrides.len().to_string()]);
        }
        if let Some(r) = p.load_rail(name) {
            rows.push(vec![(*name).into(), "Rail cant".into(), format!("{}", r.design_speed_kmh), String::new(), String::new()]);
        }
    }
    rows
}

fn sample_line_rows(p: &Project, alignments: &[AlignmentData]) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    for a in alignments {
        let Some(name) = a.name.as_deref() else { continue };
        let built = Alignment::new(a).ok();
        for g in p.sample_groups(name) {
            let stations = built.as_ref().and_then(|al| g.stations(al).ok());
            let (count, span) = match &stations {
                Some(s) if !s.is_empty() => (s.len().to_string(), format!("{}-{}", draw::format_station(s[0], 0), draw::format_station(s[s.len() - 1], 0))),
                Some(_) => ("0".into(), String::new()),
                None => (String::new(), "alignment does not build".into()),
            };
            rows.push(vec![g.name.clone(), g.alignment.clone(), count, span, format!("{} / {}", g.left, g.right)]);
        }
    }
    rows
}

fn section_view_rows(p: &Project) -> Vec<Vec<String>> {
    p.section_views()
        .into_iter()
        .map(|v| vec![v.group, v.alignment, v.columns.to_string(), format!("{}", v.vexag), format!("{} / {}", v.hgrid, v.vgrid)])
        .collect()
}

fn polysection_rows(p: &Project) -> Vec<Vec<String>> {
    p.polyline_sections()
        .into_iter()
        .map(|s| {
            let len = s.path.last().map_or(0.0, |q| q.station);
            vec![format!("#{}", s.handle), s.surface, format!("{len:.1}"), format!("{}", s.vexag)]
        })
        .collect()
}

/// The project's assemblies: the composer's copies (`composer/assemblies`),
/// the plain assembly files (`assembly/`), and any a corridor names that is
/// in neither (`missing`), each with the corridors (or regions) using it.
fn assembly_rows(p: &Project, corridors: &[CorridorData]) -> Vec<Vec<String>> {
    let core = civil_engine::project::Project::new(&p.name, &p.dir);
    let mut found: Vec<(String, &str)> = core.assembly_copies().into_iter().map(|n| (n, "composer")).collect();
    for a in core.assemblies() {
        if !found.iter().any(|(n, _)| n.eq_ignore_ascii_case(&a.name)) {
            found.push((a.name, "assembly file"));
        }
    }
    for c in corridors {
        for used in std::iter::once(&c.assembly).chain(c.regions.iter().map(|r| &r.assembly)) {
            if !used.is_empty() && !found.iter().any(|(n, _)| n.eq_ignore_ascii_case(used)) {
                found.push((used.clone(), "missing"));
            }
        }
    }
    found
        .into_iter()
        .map(|(name, stored)| {
            let users: Vec<&str> = corridors
                .iter()
                .filter(|c| c.assembly.eq_ignore_ascii_case(&name) || c.regions.iter().any(|r| r.assembly.eq_ignore_ascii_case(&name)))
                .map(|c| c.name.as_str())
                .collect();
            vec![name, stored.into(), users.join(", ")]
        })
        .collect()
}

fn grading_rows(p: &Project) -> Vec<Vec<String>> {
    p.gradings()
        .into_iter()
        .map(|g| {
            let elev = g.elev.map(|z| format!("{z:.2}")).unwrap_or_else(|| "footprint".into());
            vec![g.name, g.surface, g.footprint.len().to_string(), format!("{}:1 / {}:1", g.cut, g.fill), elev, format!("{}", g.raise)]
        })
        .collect()
}

fn feature_line_rows(p: &Project) -> Vec<Vec<String>> {
    civil_engine::featureline::all(&p.dir)
        .into_iter()
        .map(|f| {
            let zs: Vec<f64> = f.pis.iter().map(|q| q[2]).collect();
            vec![f.name.clone(), f.site_name().to_owned(), f.pis.len().to_string(), if f.closed { "yes" } else { "no" }.into(), format!("{:.3}", f.length()), elevation_range(zs.into_iter())]
        })
        .collect()
}

fn feat_grading_rows(p: &Project) -> Vec<Vec<String>> {
    civil_engine::featgrade::all(&p.dir)
        .into_iter()
        .map(|g| vec![g.name, g.feature_line, g.side.word().to_owned(), g.target.text(), g.surface.unwrap_or_else(|| "-".into())])
        .collect()
}

fn parcel_rows(p: &Project) -> Vec<Vec<String>> {
    civil_engine::parcel::sites(&p.dir)
        .iter()
        .flat_map(|site| {
            site.shapes().into_iter().map(move |sh| {
                vec![site.name.clone(), sh.parcel.number.to_string(), sh.parcel.display_name(), sh.parcel.use_.clone(), format!("{:.2}", sh.area), format!("{:.3}", sh.perimeter)]
            })
        })
        .collect()
}

fn survey_rows(p: &Project) -> Vec<Vec<String>> {
    civil_engine::survey::all(&p.dir)
        .iter()
        .map(|t| {
            let (_, side) = t.counts();
            let (method, prec) = match &t.result {
                Some(a) => (a.method.label().to_owned(), a.precision_text()),
                None => ("not adjusted".into(), String::new()),
            };
            let pts = match (t.written.iter().min(), t.written.iter().max()) {
                (Some(a), Some(b)) => format!("{a}–{b}"),
                _ => String::new(),
            };
            vec![t.name.clone(), t.setups.len().to_string(), side.to_string(), method, prec, pts]
        })
        .collect()
}

fn drainage_rows(p: &Project, names: &[&str]) -> Vec<Vec<String>> {
    let core = civil_engine::project::Project::new(&p.name, &p.dir);
    names
        .iter()
        .filter_map(|name| {
            let path = core.drainage_path(name);
            if !path.is_file() {
                return None;
            }
            let settings = match civil_engine::damaged::read::<civil_engine::drainage::DrainageSettings>(&path) {
                Some(s) => format!("{} / {}", s.text9, s.text10),
                None => "unreadable".into(),
            };
            let report = if core.drainage_report_path(name).is_file() { "yes" } else { "" };
            Some(vec![(*name).into(), settings, report.into()])
        })
        .collect()
}

fn imagery_rows(dir: &Path) -> Vec<Vec<String>> {
    crate::imagery::Sidecar::list(dir)
        .into_iter()
        .map(|s| {
            let source = if s.source_label.is_empty() { s.source } else { s.source_label };
            vec![s.name, source, format!("{}", s.res), format!("{} x {}", s.width, s.height), s.fetched]
        })
        .collect()
}

fn terrain_rows(dir: &Path) -> Vec<Vec<String>> {
    crate::terrain::Sidecar::list(dir)
        .into_iter()
        .map(|s| {
            let source = if s.source_label.is_empty() { s.source } else { s.source_label };
            vec![s.name, s.surface, source, format!("{}", s.cell), format!("{} x {}", s.ncols, s.nrows)]
        })
        .collect()
}

fn coordsys_rows(p: &Project) -> Vec<Vec<String>> {
    match p.coord_system() {
        Some(cs) => vec![vec![
            cs.name.unwrap_or_default(),
            cs.epsg_code.unwrap_or_default(),
            cs.horizontal_datum.unwrap_or_default(),
            cs.vertical_datum.unwrap_or_default(),
        ]],
        None => Vec::new(),
    }
}

fn report_rows(dir: &Path) -> Vec<Vec<String>> {
    civil_engine::names::sorted_paths(&dir.join("reports"))
        .into_iter()
        .filter_map(|path| {
            let meta = std::fs::metadata(&path).ok().filter(|m| m.is_file())?;
            let name = path.file_name()?.to_string_lossy().into_owned();
            Some(vec![name, format!("{:.1}", meta.len() as f64 / 1024.0)])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::points::CogoPoint;
    use civil_engine::Point;

    fn alignment(name: &str, length: f64) -> AlignmentData {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, length), None)];
        AlignmentData { name: Some(name.to_owned()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }
    }

    fn table<'a>(rows: &'a [(&'static str, Vec<Vec<String>>)], id: &str) -> &'a [Vec<String>] {
        &rows.iter().find(|(t, _)| *t == id).unwrap_or_else(|| panic!("no {id}")).1
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_string()).collect()
    }

    /// An empty project has no rows in any inventory table (the panel then
    /// shows `none`), and nothing fails.
    #[test]
    fn an_empty_project_lists_nothing() {
        let root = civil_engine::test_support::TempDir::new("ocs-inventory-empty");
        let p = Project::create(root.path(), "Empty").unwrap();
        let rows = rows(&p, &[], &[], &[]);
        assert_eq!(rows.len(), 28);
        for (id, r) in &rows {
            assert!(r.is_empty(), "{id}: {r:?}");
        }
    }

    /// Each kind's rows from a project folder that holds one or two of it.
    #[test]
    fn every_kind_reads_its_rows_from_the_project_folder() {
        let root = civil_engine::test_support::TempDir::new("ocs-inventory");
        let p = Project::create(root.path(), "Job").unwrap();
        let main = alignment("Main", 200.0);
        p.save_alignment(&main).unwrap();

        // Points: two groups plus All Points; one figure code.
        let point = |number: u32, z: f64, desc: &str| CogoPoint { number, name: None, northing: number as f64, easting: 0.0, elevation: Some(z), desc: desc.into(), layer: None };
        let mut store = PointStore { points: vec![point(1, 10.0, "EP"), point(2, 12.0, "EP"), point(5, 11.0, "TREE")], ..Default::default() };
        store.push_group(PointGroup { name: "Edge".into(), include: Rule { desc: vec!["EP".into()], ..Default::default() }, ..Default::default() });
        store.push_group(PointGroup { name: "Fixed".into(), points: vec![5], ..Default::default() });
        store.ensure_all_points();
        p.save_points(&store).unwrap();
        p.save_desc_keys(&[civil_engine::points::DescKey { code: "EP*".into(), layer: Some("C-EDGE".into()), full: Some("Edge $1".into()), marker: None, size: None, group: Some("Edge".into()) }])
            .unwrap();

        let views = vec![ProfileView::new("Main PV", "Main", [0.0, 0.0])];
        p.save_super("Main", &Default::default()).unwrap();
        p.save_rail("Main", &Default::default()).unwrap();
        p.save_sample_group(&civil_engine::section::SampleLines::new("SL 1", "Main")).unwrap();
        p.save_section_views(&[crate::sview::SectionViews::new("Main", "SL 1", [0.0, 0.0])]).unwrap();
        p.save_volume_table(&crate::sview::VolumeTable { alignment: "Main".into(), group: "SL 1".into(), corridor: "C1".into(), surface: "EG".into(), at: [0.0, 0.0] }).unwrap();
        p.save_mass_haul(&crate::masshaul::MassHaulView {
            name: "MH 1".into(),
            alignment: "Main".into(),
            group: "SL 1".into(),
            corridor: "C1".into(),
            surface: "EG".into(),
            swell: 1.2,
            shrink: 1.0,
            freehaul: Some(150.0),
            at: [0.0, 0.0],
        })
        .unwrap();
        p.save_view_frame_group(&crate::planprod::ViewFrameGroup {
            name: "VF 1".into(),
            alignment: "Main".into(),
            profile: None,
            scale: 500.0,
            sheet: [841.0, 594.0],
            template: Default::default(),
            overlap: 5.0,
            snap: 10.0,
            start: Some(100.0),
            end: None,
            sheets: Some(crate::planprod::SheetSet {
                prefix: "Main Sheet ".into(),
                layouts: vec!["Main Sheet 1".into(), "Main Sheet 2".into()],
                profile_views: vec!["Main Sheet 1 - PV".into(), "Main Sheet 2 - PV".into()],
                alignment_hash: None,
            }),
        })
        .unwrap();
        let path = vec![crate::polysect::PathPoint { station: 0.0, n: 0.0, e: 0.0 }, crate::polysect::PathPoint { station: 42.5, n: 42.5, e: 0.0 }];
        p.save_polyline_sections(&[crate::polysect::PolylineSection { handle: "1A".into(), surface: "EG".into(), path, origin: [0.0, 0.0], vexag: 5.0, hgrid: 10.0, vgrid: 1.0 }]).unwrap();

        let composer = p.dir.join("composer").join("assemblies");
        std::fs::create_dir_all(&composer).unwrap();
        std::fs::write(composer.join("Two lanes.json"), "{}").unwrap();
        let corridor = |name: &str, assembly: &str| CorridorData {
            name: name.into(),
            alignment: "Main".into(),
            profile: "FG".into(),
            assembly: assembly.into(),
            surface: None,
            start: None,
            end: None,
            frequency: 10.0,
            targets: Vec::new(),
            elevation_targets: Vec::new(),
            regions: Vec::new(),
            slots: Default::default(),
            curve_frequency: None,
        };
        let corridors = vec![corridor("C1", "two lanes"), corridor("C2", "Gone")];

        p.save_grading(&crate::project::GradingData {
            name: "Pad 1".into(),
            footprint: vec![[0.0, 0.0, 10.0], [0.0, 10.0, 10.0], [10.0, 10.0, 10.0]],
            surface: "EG".into(),
            cut: 2.0,
            fill: 3.0,
            step: 5.0,
            max_dist: 100.0,
            elev: Some(12.5),
            raise: 0.5,
        })
        .unwrap();
        std::fs::create_dir_all(p.dir.join("drainage")).unwrap();
        std::fs::write(p.dir.join("drainage").join("Main.json"), r#"{"text9":0.002,"text10":5.0}"#).unwrap();
        std::fs::create_dir_all(p.dir.join("reports")).unwrap();
        std::fs::write(p.dir.join("reports").join("Main_Drainage.csv"), vec![b'x'; 2048]).unwrap();
        std::fs::create_dir_all(p.dir.join("imagery")).unwrap();
        crate::imagery::Sidecar {
            name: "Site".into(),
            image: "Site.png".into(),
            source: "osm".into(),
            source_label: "OpenStreetMap".into(),
            url_template: String::new(),
            attribution: String::new(),
            licence: String::new(),
            fetched: "2026-11-13".into(),
            epsg: 2154,
            extent: [0.0, 0.0, 100.0, 100.0],
            res: 0.5,
            width: 200,
            height: 100,
            zoom: 18,
            tiles: 4,
            resampling: "bilinear".into(),
            adjust: None,
        }
        .save(&p.dir)
        .unwrap();
        p.save_coord_system(Some(&civil_engine::coords::CoordSystem { name: Some("Lambert 93".into()), epsg_code: Some("2154".into()), ..Default::default() })).unwrap();

        let rows = rows(&p, &[main], &corridors, &views);
        assert_eq!(
            table(&rows, POINTS_TABLE),
            [s(&["Edge", "2", "1-2", "10.0 to 12.0"]), s(&["Fixed", "1", "5", "11.0 to 11.0"]), s(&["All Points", "3", "1-5", "10.0 to 12.0"])]
        );
        let groups = table(&rows, POINT_GROUPS_TABLE);
        assert_eq!(groups[0], s(&["Edge", "0", "desc EP", "", ""]));
        assert_eq!(groups[1], s(&["Fixed", "1", "", "", ""]));
        assert_eq!(groups[2][2], "all points");
        assert_eq!(table(&rows, DESC_KEYS_TABLE), [s(&["EP*", "Edge $1", "C-EDGE", "", "Edge"])]);
        let figures = table(&rows, FIGURES_TABLE);
        assert_eq!(figures[0][..3], s(&["EP", "1", "2"])[..], "{figures:?}");
        assert_eq!(table(&rows, PROFILE_VIEWS_TABLE)[0][..3], s(&["Main PV", "Main", "whole"])[..]);
        let sup = table(&rows, SUPER_TABLE);
        assert_eq!((sup[0][0].as_str(), sup[0][1].as_str(), sup[1][1].as_str()), ("Main", "Superelevation", "Rail cant"));
        let sl = table(&rows, SAMPLE_LINES_TABLE);
        assert_eq!(sl[0][..2], s(&["SL 1", "Main"])[..]);
        assert!(sl[0][2].parse::<usize>().unwrap() > 0, "{sl:?}");
        assert_eq!(sl[0][3], "0+000-0+200");
        assert_eq!(sl[0][4], "20 / 20");
        assert_eq!(table(&rows, SECTION_VIEWS_TABLE), [s(&["SL 1", "Main", "5", "1", "5 / 1"])]);
        assert_eq!(table(&rows, VOLUME_TABLES_TABLE), [s(&["C1", "SL 1", "Main", "EG"])]);
        assert_eq!(table(&rows, MASS_HAULS_TABLE), [s(&["MH 1", "Main", "C1", "SL 1", "1.2 / 1", "150"])]);
        assert_eq!(table(&rows, VIEW_FRAMES_TABLE), [s(&["VF 1", "Main", "A1", "1:500", "plan-profile", "0+100.00 to end", "2"])]);
        assert_eq!(table(&rows, SHEETS_TABLE), [s(&["Main Sheet 1", "VF 1", "Main Sheet 1 - PV"]), s(&["Main Sheet 2", "VF 1", "Main Sheet 2 - PV"])]);
        assert_eq!(table(&rows, POLYSECTIONS_TABLE), [s(&["#1A", "EG", "42.5", "5"])]);
        assert_eq!(table(&rows, ASSEMBLIES_TABLE), [s(&["Two lanes", "composer", "C1"]), s(&["Gone", "missing", "C2"])]);
        assert_eq!(table(&rows, GRADINGS_TABLE), [s(&["Pad 1", "EG", "3", "2:1 / 3:1", "12.50", "0.5"])]);
        assert_eq!(table(&rows, DRAINAGE_TABLE), [s(&["Main", "0.002 / 5", "yes"])]);
        assert_eq!(table(&rows, IMAGERY_TABLE), [s(&["Site", "OpenStreetMap", "0.5", "200 x 100", "2026-11-13"])]);
        assert!(table(&rows, TERRAIN_TABLE).is_empty());
        assert_eq!(table(&rows, COORDSYS_TABLE), [s(&["Lambert 93", "2154", "", ""])]);
        assert_eq!(table(&rows, REPORTS_TABLE), [s(&["Main_Drainage.csv", "2.0"])]);
    }

    /// Feature lines and parcels list from their project files.
    #[test]
    fn feature_lines_and_parcels_are_listed() {
        use civil_engine::parcel::geom::Seg;
        let root = civil_engine::test_support::TempDir::new("ocs-inventory-sites");
        let p = Project::create(root.path(), "Sites").unwrap();
        let fl = civil_engine::featureline::FeatureLine::new("Kerb", vec![[0.0, 0.0, 100.0], [30.0, 40.0, 101.0]], false).unwrap();
        civil_engine::featureline::save(&p.dir, &fl).unwrap();
        let mut site = civil_engine::parcel::Site::new("Las Flores");
        let q = [[0.0, 0.0], [20.0, 0.0], [20.0, 30.0], [0.0, 30.0]];
        site.add_segments(&(0..4).map(|i| Seg::line(q[i], q[(i + 1) % 4])).collect::<Vec<_>>());
        site.resolve();
        civil_engine::parcel::save(&p.dir, &site).unwrap();
        let rows = rows(&p, &[], &[], &[]);
        assert_eq!(table(&rows, FEATURE_LINES_TABLE), [s(&["Kerb", "default", "2", "no", "50.000", "100.0 to 101.0"])]);
        assert_eq!(table(&rows, PARCELS_TABLE), [s(&["Las Flores", "1", "Lot 1", "", "600.00", "100.000"])]);
        assert!(table(&rows, FEAT_GRADINGS_TABLE).is_empty());
    }

    /// A damaged points file says so in both point tables instead of
    /// looking empty.
    #[test]
    fn unreadable_points_say_so() {
        let root = civil_engine::test_support::TempDir::new("ocs-inventory-bad");
        let p = Project::create(root.path(), "Bad").unwrap();
        std::fs::write(p.dir.join("points.json"), "[").unwrap();
        let rows = rows(&p, &[], &[], &[]);
        for id in [POINTS_TABLE, POINT_GROUPS_TABLE] {
            assert!(table(&rows, id)[0][0].starts_with("unreadable:"), "{id}");
        }
    }
}
